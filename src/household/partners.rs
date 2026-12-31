use super::Scope;
use laravel::{Result, db};
use serde::Serialize;

#[derive(db::FromRow, Serialize)]
pub(crate) struct PartnerNames {
    pub a: String,
    pub b: String,
    pub version: i64,
}

impl Scope {
    pub(crate) async fn names(&self) -> Result<PartnerNames> {
        db::query!(
            "SELECT name_a AS a, name_b AS b, names_version AS version FROM household
            WHERE chat_id={self.chat_id} AND access_epoch={self.access_epoch} AND proof_a AND proof_b
            AND {self.actor_id} IN (partner_a,partner_b)"
        )
        .select_one_as()
        .await?
        .ok_or_else(|| laravel::Error::msg("Household names unavailable"))
    }

    pub(crate) async fn rename(&self, a: &str, b: &str, version: i64) -> Result<()> {
        if !valid_names(a, b) {
            laravel::abort!(422);
        }
        let updated = db::query!(
            "UPDATE household SET name_a={a}, name_b={b}, names_version=names_version+1
            WHERE chat_id={self.chat_id} AND names_version={version} AND access_epoch={self.access_epoch}
            AND proof_a AND proof_b AND {self.actor_id} IN (partner_a,partner_b)"
        )
        .update()
        .await?;
        if updated == 0 {
            laravel::abort!(409);
        }
        Ok(())
    }
}

pub(crate) fn valid_names(a: &str, b: &str) -> bool {
    let valid = |name: &str| {
        name.chars().count() <= 32
            && name.trim() == name
            && name.chars().any(char::is_alphabetic)
            && name
                .chars()
                .all(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '.' | '\'' | '’' | '\u{300}'..='\u{36f}'))
    };
    valid(a)
        && valid(b)
        && a.to_lowercase() != b.to_lowercase()
        && !a.eq_ignore_ascii_case("Partner B")
        && !b.eq_ignore_ascii_case("Partner A")
}

impl PartnerNames {
    pub fn actor(&self, id: i64, [a, b]: [i64; 2]) -> &str {
        if id == a {
            &self.a
        } else if id == b {
            &self.b
        } else {
            "Unknown author"
        }
    }

    pub fn label<'a>(&'a self, role: &'a str) -> &'a str {
        match role {
            "Partner A" => &self.a,
            "Partner B" => &self.b,
            _ => role,
        }
    }

    // Keep approval evidence and model inputs stable. Only expand system attribution at display time.
    pub fn review(&self, text: &str) -> String {
        if let Some((body, check)) = text.rsplit_once("\nLast check · ")
            && let Some((role, date)) = check.split_once(" · ")
            && matches!(role, "Partner A" | "Partner B")
        {
            return format!("{body}\nLast check · {} · {date}", self.label(role));
        }
        text.to_owned()
    }

    pub fn decision(&self, text: &str) -> String {
        if let Some(plan) = text.strip_prefix("Approved by Partner A and Partner B.\n") {
            format!("Approved by {} and {}.\n{}", self.a, self.b, self.review(plan))
        } else if let Some(detail) = text.strip_suffix(" groceries · Approved by Partner A and Partner B.") {
            format!("{detail} groceries · Approved by {} and {}.", self.a, self.b)
        } else {
            text.to_owned()
        }
    }
}
