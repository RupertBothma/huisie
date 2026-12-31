use super::{
    Scope, amsterdam_now, decisions, domain_now,
    intake::{self, Intent},
    telegram,
    turn::{self, Action, Button, DraftRef, Part, Purpose, ReplySpec},
    wall_now,
};
use laravel::{Result, db, stream::TryStreamExt, time::civil::Date};
use serde::{Deserialize, Serialize};

#[derive(db::FromRow)]
pub struct Evidence {
    pub id: i64,
    pub chat_id: i64,
    pub version: i64,
    pub author: i64,
    pub editor: Option<i64>,
    pub source_message_id: Option<i64>,
    pub on_date: String,
    pub recorded_at: i64,
    pub review_on: Option<String>,
    pub wording: String,
    #[db(json)]
    pub labels: Vec<String>,
    pub quantity: Option<i64>,
    pub unit: Option<String>,
    pub serves: Option<i64>,
    pub receipt_id: Option<i64>,
    pub event_id: Option<i64>,
    pub decision_id: Option<i64>,
    pub approved_decision_id: Option<i64>,
}

#[derive(Clone, Deserialize, Serialize, PartialEq, Eq)]
pub struct Source {
    pub id: i64,
    pub version: i64,
    pub target: Option<DraftRef>,
}

#[derive(Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Topic {
    Saved,
    Decision,
    Bread,
    Filter,
    Warranty,
    Favourites,
    Other,
}

#[derive(Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Reply {
    Preview { target: DraftRef },
    Edit { target: DraftRef },
    Forget { target: DraftRef },
    Found { topic: Topic, sources: Vec<Source> },
    Unchanged,
    Forgotten,
}

fn stale() -> laravel::Error {
    laravel::Error::msg("Note or preview no longer current")
}

const BREAD: &[&str] = &["bread", "sourdough", "suurdeegbrood", "brood", "zuurdesembrood"];
const WARRANTY: &[&str] = &["warranty", "garantie", "waarborg"];
const FAVOURITES: &[&str] = &[
    "favourite",
    "favourites",
    "favorite",
    "favorites",
    "favoriet",
    "gunsteling",
];

fn mentions(text: &str, terms: &[&str]) -> bool {
    text.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .any(|s| terms.contains(&s))
}

fn negated_or_uncertain(word: &str) -> bool {
    matches!(
        word,
        "not" | "no" | "never" | "isn" | "wasn" | "aren" | "weren" | "don" | "didn"
    ) || matches!(word, "maybe" | "perhaps" | "possibly" | "whether" | "if" | "probably")
        || matches!(word, "unsure" | "uncertain" | "unknown" | "unclear" | "doubt")
        || matches!(word, "niet" | "geen" | "nooit" | "misschien" | "wellicht" | "mogelijk")
        || matches!(word, "onzeker" | "onbekend" | "onduidelijk" | "twijfel")
        || matches!(word, "nie" | "dalk" | "miskien" | "onseker" | "onduidelik" | "moontlik")
}

// Require an unqualified assertion in the same statement as the supporting evidence.
fn stated(text: &str, check: impl Fn(&[&str]) -> bool) -> bool {
    text.to_lowercase()
        .split_inclusive(['.', '!', '?', ';', '\n'])
        .any(|sentence| {
            let words = sentence
                .split(|c: char| !c.is_alphanumeric() && c != '-')
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>();
            !sentence.ends_with('?') && !words.iter().any(|w| negated_or_uncertain(w)) && check(&words)
        })
}

fn favourite(text: &str) -> bool {
    stated(text, |words| {
        let named = matches!(words, [owner, noun, ..]
            if matches!(*owner, "my" | "our" | "ons" | "onze" | "mijn") && FAVOURITES.contains(noun));
        named
            || words.windows(3).any(|w| {
                matches!(w[0], "is" | "was" | "are" | "were" | "zijn")
                    && matches!(w[1], "a" | "the" | "my" | "our" | "een" | "ons" | "onze" | "mijn" | "n")
                    && FAVOURITES.contains(&w[2])
            })
    })
}

fn fitted(text: &str) -> bool {
    stated(text, |words| {
        let Some(i) = words.iter().position(|w| *w == "filter") else {
            return false;
        };
        matches!(
            &words[i + 1..],
            [
                "was" | "is" | "werd",
                "fitted" | "installed" | "replaced" | "changed" | "vervang" | "vervangen" | "geplaatst",
                ..
            ]
        ) || matches!(
            &words[..i],
            ["we" | "i", "fitted" | "installed" | "replaced" | "changed", modifiers @ ..]
                if matches!(modifiers, [] | ["a" | "the" | "my" | "our"] | ["a" | "the" | "my" | "our", _])
        )
    })
}

fn explicit_expiry(text: &str) -> bool {
    stated(text, |words| {
        let Some(i) = words.iter().position(|w| WARRANTY.contains(w)) else {
            return false;
        };
        match &words[i + 1..] {
            [
                "expires" | "expiry" | "vervalt" | "verval",
                "on" | "op" | "date" | "is",
                date,
                ..,
            ]
            | ["valid" | "geldig", "until" | "tot", date, ..]
            | ["is", "valid" | "geldig", "until" | "tot", date, ..]
            | ["expires" | "expiry" | "vervalt" | "verval" | "until" | "tot", date, ..] => date.parse::<Date>().is_ok(),
            _ => false,
        }
    })
}

impl Topic {
    fn relevant(self, hit: &Evidence, version: i64) -> bool {
        let names = |terms: &[&str]| mentions(&hit.wording, terms) || hit.labels.iter().any(|s| mentions(s, terms));
        match self {
            Self::Bread => names(BREAD),
            Self::Filter => names(&["filter"]),
            Self::Warranty => names(WARRANTY),
            Self::Favourites => favourite(&hit.wording),
            Self::Saved => true,
            Self::Decision => hit.approved_decision_id.is_some(),
            // No free-form query survives the turn, so an edited unclassified match cannot be verified.
            Self::Other => hit.version == version,
        }
    }
}

fn topic(terms: &[String]) -> Topic {
    let query = terms.join(" ");
    if mentions(&query, FAVOURITES) {
        Topic::Favourites
    } else if mentions(&query, BREAD) {
        Topic::Bread
    } else if mentions(&query, &["filter"]) {
        Topic::Filter
    } else if mentions(&query, WARRANTY) {
        Topic::Warranty
    } else {
        Topic::Other
    }
}

async fn verified(scope: &Scope) -> Result<bool> {
    Ok(scope.is_current().await? && telegram::verify_group().await? == Some(scope.access_epoch))
}

pub async fn find_notes(scope: &Scope, terms: &[String]) -> Result<Vec<Evidence>> {
    if !verified(scope).await? {
        return Ok(vec![]);
    }
    search(scope, terms, topic(terms)).await
}

fn search_terms(terms: &[String], separator: &str) -> String {
    terms
        .iter()
        .take(12)
        .map(|s| s.trim())
        .filter(|s| !s.contains('\0') && s.len() <= 128 && s.chars().any(char::is_alphanumeric))
        .map(|s| format!("\"{}\"", s.replace('"', "\"\"")))
        .collect::<Vec<_>>()
        .join(separator)
}

async fn search(scope: &Scope, terms: &[String], topic: Topic) -> Result<Vec<Evidence>> {
    let query = search_terms(terms, " OR ");
    if query.is_empty() {
        return Ok(vec![]);
    }
    let mut rows = db::query!(
        "SELECT n.* FROM memory_fts JOIN notes n ON n.id=memory_fts.rowid AND n.chat_id={scope.chat_id}
            WHERE memory_fts MATCH {query} ORDER BY rank,n.on_date DESC,n.id DESC"
    )
    .cursor_as::<Evidence>();
    let mut hits = vec![];
    while let Some(hit) = rows.try_next().await? {
        if topic.relevant(&hit, hit.version) {
            hits.push(hit);
            if hits.len() == 5 {
                break;
            }
        }
    }
    Ok(hits)
}

pub(super) async fn bread_source(scope: &Scope, guests: i64) -> Result<Option<Evidence>> {
    let terms = BREAD.iter().map(|term| term.to_string()).collect::<Vec<_>>();
    let mut notes = search(scope, &terms, Topic::Bread).await?;
    if notes.len() != 1 {
        return Ok(None);
    }
    let today = amsterdam_now()?.date().to_string();
    let partners = ReplySpec::new(vec![])?.recipients;
    Ok(notes.pop().filter(|hit| {
        hit.source_message_id.is_some_and(|id| id > 0)
            && partners.contains(&hit.author)
            && hit.on_date <= today
            && hit.review_on.as_ref().is_none_or(|date| date > &today)
            && hit.approved_decision_id.is_none()
            && hit.serves == Some(guests)
            && hit.quantity.is_some()
            && stated(&hit.wording, |words| words.iter().any(|w| BREAD.contains(w)))
    }))
}

async fn current(scope: &Scope, id: i64) -> Result<Option<Evidence>> {
    db::query!(
        "SELECT * FROM notes n WHERE n.chat_id={scope.chat_id} AND n.id={id}
         AND (n.approved_decision_id IS NULL OR EXISTS (
           SELECT 1 FROM decisions d JOIN proposals p
             ON p.chat_id=d.chat_id AND p.proposal_id=d.proposal_id AND p.version=d.version
           WHERE d.chat_id=n.chat_id AND d.proposal_id=n.approved_decision_id AND p.status='applied'))"
    )
    .select_one_as()
    .await
}

pub(super) async fn index_decision(scope: &Scope, target: DraftRef, wording: &str) -> Result<()> {
    let date = amsterdam_now()?.date().to_string();
    let recorded = domain_now();
    db::query!(
        "INSERT INTO notes(chat_id,author,source_message_id,on_date,recorded_at,wording,labels,approved_decision_id)
         SELECT p.chat_id,i.actor_id,i.source_message_id,{date},{recorded},{wording},'[]',p.proposal_id
         FROM proposals p JOIN inbox i ON i.chat_id=p.chat_id AND i.id=p.source_update_id
         JOIN decisions x ON x.chat_id=p.chat_id AND x.proposal_id=p.proposal_id AND x.version=p.version
         WHERE p.chat_id={scope.chat_id} AND p.proposal_id={target.id} AND p.version={target.version} RETURNING id"
    )
    .insert_returning_id()
    .await?
    .ok_or_else(stale)?;
    Ok(())
}

pub(super) async fn why(scope: &Scope, index: i64, terms: &[String], cents: Option<i64>) -> Result<ReplySpec> {
    // FTS splits on decimal separators. A price question must match the exact approved amount.
    let query = search_terms(terms, " AND ");
    let price_only = i64::from(terms.is_empty() && cents.is_some());
    let hits = if query.is_empty() && price_only == 0 {
        vec![]
    } else {
        db::query!(
            "SELECT n.* FROM notes n
            JOIN decisions x ON x.chat_id=n.chat_id AND x.proposal_id=n.approved_decision_id
            JOIN proposals p ON p.chat_id=x.chat_id AND p.proposal_id=x.proposal_id AND p.version=x.version
            WHERE n.chat_id={scope.chat_id} AND ({cents} IS NULL OR json_extract(p.details,'$.amount')={cents})
              AND ({price_only} OR n.id IN (SELECT rowid FROM memory_fts WHERE memory_fts MATCH {query}))
            ORDER BY x.applied_at DESC,n.id DESC LIMIT 5"
        )
        .select_as()
        .await?
    };
    found(scope, index, Topic::Decision, hits).await
}

pub(super) async fn lookup(scope: &Scope, index: i64, terms: &[String]) -> Result<ReplySpec> {
    let topic = topic(terms);
    found(scope, index, topic, search(scope, terms, topic).await?).await
}

pub(super) fn references(terms: &[String], hits: &[Evidence]) -> Reply {
    Reply::Found {
        topic: topic(terms),
        sources: hits
            .iter()
            .map(|hit| Source {
                id: hit.id,
                version: hit.version,
                target: None,
            })
            .collect(),
    }
}

pub(super) async fn bind(scope: &Scope, index: i64, reply: &mut Reply) -> Result<()> {
    let Reply::Found { topic, sources } = reply else {
        return Err(stale());
    };
    let mut hits = vec![];
    for source in sources.iter() {
        if let Some(hit) = current(scope, source.id).await?
            && topic.relevant(&hit, source.version)
        {
            hits.push(hit);
        }
    }
    *sources = menus(scope, index, *topic, hits).await?;
    Ok(())
}

async fn found(scope: &Scope, index: i64, topic: Topic, hits: Vec<Evidence>) -> Result<ReplySpec> {
    let sources = menus(scope, index, topic, hits).await?;
    ReplySpec::new(vec![Part::Memory(Reply::Found { topic, sources })])
}

async fn menus(scope: &Scope, index: i64, topic: Topic, hits: Vec<Evidence>) -> Result<Vec<Source>> {
    let mut sources = vec![];
    for (offset, hit) in hits.into_iter().enumerate() {
        // Extra controls share an inbox entry but must never take a sibling request's index.
        let slot = if offset == 0 {
            index
        } else {
            -(index * 5 + offset as i64)
        };
        sources.push(source(scope, slot, &hit, topic).await?);
    }
    Ok(sources)
}

async fn source(scope: &Scope, slot: i64, hit: &Evidence, topic: Topic) -> Result<Source> {
    let target = if hit.approved_decision_id.is_some() && topic != Topic::Decision {
        None
    } else {
        let target = turn::draft(scope, slot, Purpose::NoteMenu, &topic)
            .await?
            .ok_or_else(stale)?;
        db::query!(
            "UPDATE drafts SET note_id={hit.id},note_version={hit.version},note_author={hit.author}
            WHERE chat_id={scope.chat_id} AND id={target.id}"
        )
        .update()
        .await?;
        Some(target)
    };
    Ok(Source {
        id: hit.id,
        version: hit.version,
        target,
    })
}

pub async fn confirm_note(scope: &Scope, draft_id: i64) -> Result<i64> {
    if !verified(scope).await? {
        return Err(stale());
    }
    let version = db::query!(
        "SELECT version FROM drafts WHERE chat_id={scope.chat_id} AND id={draft_id}
        AND purpose='intake' AND access_epoch={scope.access_epoch} AND reply_message_id IS NOT NULL"
    )
    .scalar()
    .await?
    .ok_or_else(stale)?;
    let target = DraftRef { id: draft_id, version };
    turn::consume(scope, target, Action::Remember, async || {
        apply(scope, target, Action::Remember).await
    })
    .await?
    .ok_or_else(stale)
}

pub async fn forget(scope: &Scope, note_id: i64, version: i64) -> Result<()> {
    if !verified(scope).await? {
        return Err(stale());
    }
    db::transaction(async |_| {
        let action = serde_json::to_string(&Action::Forget)?;
        let consumed = db::query!(
            "SELECT d.id,d.version FROM drafts d JOIN confirmations c
                ON c.chat_id=d.chat_id AND c.draft_id=d.id AND c.version=d.version
             WHERE d.chat_id={scope.chat_id} AND d.access_epoch={scope.access_epoch} AND d.purpose='forget_note'
               AND d.status='consumed' AND d.note_id={note_id} AND d.note_version={version}
               AND c.action={action} AND c.result_id={note_id}"
        )
        .select_one()
        .await?;
        let target = if let Some(row) = consumed {
            DraftRef {
                id: row.try_get("id")?,
                version: row.try_get("version")?,
            }
        } else {
            let Some((target, Action::Forget)) = turn::leased_callback(scope, None).await? else {
                return Err(stale());
            };
            target
        };
        turn::consume(scope, target, Action::Forget, async || {
            // More than one open review can refer to this version. Check the one actually tapped.
            db::query!(
                "SELECT 1 FROM drafts WHERE chat_id={scope.chat_id} AND id={target.id} AND version={target.version}
                    AND note_id={note_id} AND note_version={version}"
            )
            .scalar::<i64>()
            .await?
            .ok_or_else(stale)?;
            apply(scope, target, Action::Forget).await
        })
        .await?
        .ok_or_else(stale)?;
        Ok(())
    })
    .await
}

#[derive(db::FromRow)]
struct Draft {
    author: i64,
    actor_id: i64,
    source_message_id: Option<i64>,
    note_id: Option<i64>,
    note_version: Option<i64>,
    payload: String,
}

// The callback or direct confirmation already owns the one-shot transaction.
pub(super) async fn apply(scope: &Scope, target: DraftRef, action: Action) -> Result<(i64, Vec<ReplySpec>)> {
    let draft = db::query!(
        "SELECT coalesce(d.note_author,d.actor_id) AS author,d.actor_id,i.source_message_id,
        d.note_id,d.note_version,d.payload FROM drafts d JOIN inbox i ON i.chat_id=d.chat_id AND i.id=d.update_id
        WHERE d.chat_id={scope.chat_id} AND d.id={target.id} AND d.version={target.version} AND d.status='consumed'"
    )
    .select_one_as::<Draft>()
    .await?
    .ok_or_else(stale)?;
    let mut review = None;
    let (result, reply) = match action {
        Action::Remember => {
            let hit = save(scope, draft).await?;
            if hit.version > 1 {
                review = Box::pin(super::reminders::review_correction(scope, &hit)).await?;
            }
            let source = source(scope, -100 - target.id, &hit, Topic::Saved).await?;
            (
                hit.id,
                Reply::Found {
                    topic: Topic::Saved,
                    sources: vec![source],
                },
            )
        }
        Action::EditNote | Action::CorrectNote | Action::PreviewForget => {
            let forget = action == Action::PreviewForget;
            let purpose = if forget { Purpose::ForgetNote } else { Purpose::EditNote };
            let date = if let Some(id) = draft.note_id {
                let hit = current(scope, id)
                    .await?
                    .filter(|n| Some(n.version) == draft.note_version && n.approved_decision_id.is_none())
                    .ok_or_else(stale)?;
                Some(hit.on_date)
            } else if let Intent::Note { date, .. } = serde_json::from_str(&draft.payload)? {
                date
            } else {
                return Err(stale());
            };
            let target = turn::draft(scope, 0, purpose, &date).await?.ok_or_else(stale)?;
            db::query!(
                "UPDATE drafts SET note_id={draft.note_id},note_version={draft.note_version},note_author={draft.author}
                WHERE chat_id={scope.chat_id} AND id={target.id}"
            )
            .update()
            .await?;
            (
                target.id,
                if forget {
                    Reply::Forget { target }
                } else {
                    Reply::Edit { target }
                },
            )
        }
        Action::Forget => {
            let id = draft.note_id.ok_or_else(stale)?;
            db::query!(
                "DELETE FROM notes WHERE chat_id={scope.chat_id} AND id={id}
                AND version={draft.note_version} AND approved_decision_id IS NULL RETURNING id"
            )
            .delete_returning()
            .await?
            .ok_or_else(stale)?;
            invalidate(scope, id, None).await?;
            (id, Reply::Forgotten)
        }
        Action::KeepNote | Action::SkipNote => (target.id, Reply::Unchanged),
        _ => return Err(stale()),
    };
    let mut parts = vec![Part::Memory(reply)];
    parts.extend(review);
    Ok((result, vec![ReplySpec::new(parts)?]))
}

async fn save(scope: &Scope, draft: Draft) -> Result<Evidence> {
    let Intent::Note {
        wording,
        mut labels,
        quantity,
        unit,
        serves,
        date,
        checks,
    } = serde_json::from_str(&draft.payload)?
    else {
        return Err(stale());
    };
    if !checks.uncertain.is_empty() || wording.trim().is_empty() {
        return Err(stale());
    }
    if mentions(&wording, BREAD) || labels.iter().any(|label| mentions(label, BREAD)) {
        labels.extend(BREAD.iter().map(|s| s.to_string()));
    }
    if favourite(&wording) {
        labels.extend(FAVOURITES.iter().map(|s| s.to_string()));
    }
    labels.sort();
    labels.dedup();
    let labels = serde_json::to_string(&labels)?;
    let recorded_at = domain_now();
    if let Some(id) = draft.note_id {
        let hit = db::query!(
            "UPDATE notes SET wording={wording},labels={labels},quantity={quantity},unit={unit},serves={serves},
              on_date=coalesce({date},on_date),editor={draft.actor_id},source_message_id={draft.source_message_id},
              recorded_at={recorded_at},version=version+1
            WHERE chat_id={scope.chat_id} AND id={id} AND version={draft.note_version}
              AND approved_decision_id IS NULL RETURNING *"
        )
        .update_returning_as::<Evidence>()
        .await?
        .ok_or_else(stale)?;
        invalidate(scope, id, Some(&hit)).await?;
        Ok(hit)
    } else {
        let on_date = date.unwrap_or(amsterdam_now()?.date().to_string());
        let editor = (draft.actor_id != draft.author).then_some(draft.actor_id);
        db::query!("INSERT INTO notes(chat_id,author,editor,source_message_id,on_date,recorded_at,wording,labels,quantity,unit,serves)
            VALUES ({scope.chat_id},{draft.author},{editor},{draft.source_message_id},{on_date},{recorded_at},
               {wording},{labels},{quantity},{unit},{serves}) RETURNING *")
            .insert_returning_as::<Evidence>().await?.ok_or_else(stale)
    }
}

pub(super) async fn editing(scope: &Scope, target: DraftRef) -> Result<bool> {
    let now = wall_now();
    Ok(db::query!(
        "SELECT 1 FROM drafts WHERE chat_id={scope.chat_id} AND id={target.id} AND version={target.version}
        AND purpose='edit_note' AND status='pending' AND expires_at>{now} AND actor_id={scope.actor_id}
        AND access_epoch={scope.access_epoch}"
    )
    .scalar::<i64>()
    .await?
    .is_some())
}

pub(super) async fn replace_draft(scope: &Scope, edit: DraftRef, target: DraftRef) -> Result<()> {
    if !editing(scope, edit).await? {
        return Err(stale());
    }
    db::query!(
        "UPDATE drafts SET (note_id,note_version,note_author,payload)=(
         SELECT e.note_id,e.note_version,e.note_author,CASE WHEN json_extract(drafts.payload,'$.note.date') IS NULL
           AND json_array_length(drafts.payload,'$.note.checks.uncertain')=0
           THEN json_set(drafts.payload,'$.note.date',json(e.payload)) ELSE drafts.payload END
         FROM drafts e WHERE e.chat_id={scope.chat_id} AND e.id={edit.id})
         WHERE chat_id={scope.chat_id} AND id={target.id}"
    )
    .update()
    .await?;
    db::query!("UPDATE drafts SET status='consumed',payload=NULL WHERE chat_id={scope.chat_id} AND id={edit.id}")
        .update()
        .await?;
    Ok(())
}

async fn invalidate(scope: &Scope, id: i64, updated: Option<&Evidence>) -> Result<()> {
    let version = updated.map(|hit| hit.version);
    let pending = db::query!(
        "SELECT id,note_version,CASE WHEN purpose='note_menu' AND reply_message_id IS NULL THEN payload END AS menu
         FROM drafts WHERE chat_id={scope.chat_id} AND note_id={id} AND status='pending'"
    )
    .select()
    .await?;
    let mut drafts = vec![];
    for row in pending {
        let draft_id: i64 = row.try_get("id")?;
        drafts.push(draft_id);
        if let Some(hit) = updated
            && let Some(menu) = row.try_get::<Option<String>>("menu")?
            && let Some(topic) = serde_json::from_str::<Option<Topic>>(&menu)?
            && topic.relevant(hit, row.try_get("note_version")?)
        {
            db::query!(
                "UPDATE drafts SET note_version={hit.version},version=version+1
                 WHERE chat_id={scope.chat_id} AND id={draft_id}"
            )
            .update()
            .await?;
        }
    }
    db::query!(
        "UPDATE drafts SET status='superseded',payload=NULL
            WHERE chat_id={scope.chat_id} AND note_id={id} AND status='pending'
              AND ({version} IS NULL OR purpose!='note_menu' OR note_version IS NOT {version})"
    )
    .update()
    .await?;

    let effects = db::query!("SELECT id,spec FROM effects WHERE chat_id={scope.chat_id} AND state IN ('new','leased')")
        .select()
        .await?;
    for row in effects {
        let effect: i64 = row.try_get("id")?;
        let mut reply: ReplySpec = serde_json::from_str(&row.try_get::<String>("spec")?)?;
        let mut changed = false;
        reply.parts.retain_mut(|part| match part {
            Part::Memory(Reply::Found { sources, topic }) => {
                sources.retain_mut(|source| {
                    if source.id != id {
                        return true;
                    }
                    changed = true;
                    if let Some(hit) = updated.filter(|hit| topic.relevant(hit, source.version)) {
                        source.version = hit.version;
                        true
                    } else {
                        false
                    }
                });
                !sources.is_empty() || *topic != Topic::Saved
            }
            Part::Memory(Reply::Preview { target } | Reply::Edit { target } | Reply::Forget { target })
            | Part::Reminder(super::reminders::Reply::Menu { target } | super::reminders::Reply::Edit { target })
            | Part::Review { target, .. }
                if drafts.contains(&target.id) =>
            {
                changed = true;
                false
            }
            _ => true,
        });
        if changed {
            let spec = serde_json::to_string(&reply)?;
            let state = if reply.parts.is_empty() { "done" } else { "new" };
            db::query!(
                "UPDATE effects SET spec={spec},state={state},
                  lease_until=CASE WHEN state='leased' THEN NULL ELSE lease_until END
                WHERE chat_id={scope.chat_id} AND id={effect} AND state IN ('new','leased')"
            )
            .update()
            .await?;
        }
    }
    Ok(())
}

pub(super) async fn open(scope: &Scope, target: DraftRef) -> Result<()> {
    let now = wall_now();
    let Some(hit) = db::query!(
        "SELECT n.* FROM notes n JOIN drafts d ON d.chat_id=n.chat_id AND d.note_id=n.id AND d.note_version=n.version
        WHERE d.chat_id={scope.chat_id} AND d.id={target.id} AND d.version={target.version}
        AND d.access_epoch={scope.access_epoch} AND d.purpose='note_menu' AND d.status='pending' AND d.expires_at>{now}"
    )
    .select_one_as::<Evidence>()
    .await?
    else {
        return Ok(());
    };
    let answer = if let Some(proposal_id) = hit.approved_decision_id {
        Part::Decision(decisions::Reply::Record { proposal_id })
    } else {
        Part::Memory(Reply::Found {
            topic: Topic::Other,
            sources: vec![source(scope, 0, &hit, Topic::Other).await?],
        })
    };
    super::worker::queue(
        scope,
        &format!("note:{}", scope.update_id),
        &[ReplySpec::new(vec![answer])?],
    )
    .await
}

pub(super) async fn resolve(
    scope: &Scope,
    reply: &mut Reply,
    buttons: &mut Vec<Button>,
    permitted: [i64; 2],
    combined: bool,
) -> Result<Option<String>> {
    let mut button = |target, action, label: &str| {
        buttons.push(Button {
            label: label.to_owned(),
            action,
            target,
            permitted,
        })
    };
    let text = match reply {
        Reply::Preview { target } => {
            let Some(Intent::Note {
                wording,
                date,
                quantity,
                unit,
                serves,
                checks,
                ..
            }) = intake::pending(scope, *target).await?
            else {
                return Ok(None);
            };
            if !checks.uncertain.is_empty() {
                return Ok(None);
            }
            button(*target, Action::Remember, "Remember for both of us");
            button(*target, Action::EditNote, "Edit");
            button(*target, Action::SkipNote, "Skip");
            let details = facts(quantity, unit.as_deref(), serves);
            let replacing = db::query!(
                "SELECT 1 FROM drafts WHERE chat_id={scope.chat_id}
                AND id={target.id} AND note_id IS NOT NULL"
            )
            .scalar::<i64>()
            .await?
            .is_some();
            let question = if replacing {
                "Replace the saved note for both partners?"
            } else {
                "Save this note for both partners?"
            };
            format!("{question}\n{wording}\n{}{details}", date.unwrap_or_default())
        }
        Reply::Edit { target } => {
            if !editing(scope, *target).await? {
                return Ok(None);
            }
            "Reply to this message with the complete replacement wording. Both partners will see a preview.".into()
        }
        Reply::Forget { target } => {
            let now = wall_now();
            let Some(wording) = db::query!(
                "SELECT n.wording FROM drafts d JOIN notes n
                    ON n.chat_id=d.chat_id AND n.id=d.note_id AND n.version=d.note_version
                WHERE d.chat_id={scope.chat_id} AND d.id={target.id} AND d.version={target.version}
                   AND d.purpose='forget_note' AND d.status='pending' AND d.expires_at>{now}
                   AND d.access_epoch={scope.access_epoch} AND n.approved_decision_id IS NULL"
            )
            .scalar::<String>()
            .await?
            else {
                return Ok(None);
            };
            button(*target, Action::Forget, "Forget");
            button(*target, Action::KeepNote, "Keep");
            format!(
                "Forget this shared note?\n{wording}\nIts search entry and dependent suggestions will disappear. \
                Accepted records stay. Manage the original Telegram message and linked records separately."
            )
        }
        Reply::Found { sources, topic } => return answer(scope, sources, *topic, buttons, permitted, combined).await,
        Reply::Unchanged => "No change made.".into(),
        Reply::Forgotten => "Shared note forgotten. Accepted records remain. \
            Manage the original Telegram message and linked records separately."
            .into(),
    };
    Ok(Some(text))
}

// The worker has claimed this unsent card and rechecked its sources in the same transaction.
pub(super) async fn renew(scope: &Scope, reply: &Reply) -> Result<bool> {
    let Reply::Found { sources, .. } = reply else {
        return Ok(false);
    };
    let now = wall_now();
    let mut renewed = false;
    for source in sources {
        let Some(target) = source.target else { continue };
        renewed |= db::query!(
            "UPDATE drafts SET access_epoch={scope.access_epoch},version=version+1
             WHERE chat_id={scope.chat_id} AND id={target.id} AND version={target.version}
               AND update_id={scope.update_id} AND actor_id={scope.actor_id} AND access_epoch<{scope.access_epoch}
               AND purpose='note_menu' AND note_id={source.id} AND note_version={source.version}
               AND status='pending' AND expires_at>{now} AND reply_message_id IS NULL
               AND NOT EXISTS (SELECT 1 FROM buttons WHERE chat_id={scope.chat_id} AND draft_id={target.id})"
        )
        .update()
        .await?
            == 1;
    }
    Ok(renewed)
}

async fn answer(
    scope: &Scope,
    sources: &mut Vec<Source>,
    topic: Topic,
    buttons: &mut Vec<Button>,
    permitted: [i64; 2],
    combined: bool,
) -> Result<Option<String>> {
    let names = scope.names().await?;
    let mut messages = vec![];
    let mut live = vec![];
    let multiple = sources.len() > 1;
    let now = wall_now();
    let payload = serde_json::to_string(&topic)?;
    for mut source in sources.drain(..) {
        let Some(hit) = current(scope, source.id).await? else {
            continue;
        };
        if !topic.relevant(&hit, source.version) {
            continue;
        }
        source.version = hit.version;
        let number = messages.len() + 1;
        let prefix = if multiple { format!("{number}. ") } else { String::new() };
        let suffix = if multiple { format!(" {number}") } else { String::new() };
        if let Some(target) = &mut source.target
            && let Some(menu) = db::query!(
                "SELECT version,access_epoch FROM drafts WHERE chat_id={scope.chat_id}
                    AND id={target.id} AND actor_id={scope.actor_id} AND access_epoch<={scope.access_epoch}
                    AND purpose='note_menu' AND payload={payload} AND note_id={hit.id}
                    AND note_version={hit.version} AND note_author={hit.author}
                    AND status='pending' AND expires_at>{now} AND reply_message_id IS NULL
                    AND NOT EXISTS (SELECT 1 FROM buttons WHERE chat_id={scope.chat_id} AND draft_id={target.id})"
            )
            .select_one()
            .await?
        {
            target.version = menu.try_get("version")?;
            let active = menu.try_get::<i64>("access_epoch")? == scope.access_epoch;
            let mut add = |action, name: &str| {
                if !active {
                    return;
                }
                buttons.push(Button {
                    label: format!("{name}{suffix}"),
                    action,
                    target: *target,
                    permitted,
                })
            };
            if let Some(id) = hit.approved_decision_id {
                add(Action::OpenNote, "Open shared decision");
                if super::goals::actuals(scope, id).await?.is_some() {
                    add(Action::Goals(super::goals::Action::Actuals), "Check actual deposits");
                }
            } else {
                if combined {
                    let date = hit.on_date.parse::<Date>()?.strftime("%-d %B");
                    add(Action::OpenNote, &format!("Open {date} note"));
                } else {
                    add(Action::CorrectNote, "Correct");
                    add(Action::PreviewForget, "Forget");
                }
            }
        } else {
            source.target = None;
        }
        messages.push(format!(
            "{prefix}{}",
            describe(&hit, permitted, &names, topic, multiple)?
        ));
        live.push(source);
    }
    *sources = live;
    if messages.is_empty() {
        let missing = match topic {
            Topic::Saved => return Ok(None),
            Topic::Decision => "I couldn’t find an approved decision about that.",
            Topic::Bread => "I don’t have a saved bread quantity. How much bread should we plan for?",
            Topic::Filter => "I don’t have a confirmed fitting date. When was the filter fitted?",
            Topic::Warranty => "I don’t have a saved warranty with an explicit expiry date.",
            Topic::Favourites => "I don’t have a saved favourite for that.",
            Topic::Other => "I couldn’t find a confirmed note about that.",
        };
        return Ok(Some(missing.into()));
    }
    if messages.len() > 1 && topic != Topic::Decision {
        messages.push("Which note is current?".into());
    }
    if topic == Topic::Bread {
        messages.push("Has the menu or guest count changed?".into());
    }
    if topic == Topic::Saved {
        messages.insert(0, "Saved for both partners.".into());
    }
    Ok(Some(messages.join("\n\n")))
}

fn facts(quantity: Option<i64>, unit: Option<&str>, serves: Option<i64>) -> String {
    let mut text = String::new();
    if let Some(n) = quantity {
        text.push_str(&format!(" · {n} {}", unit.unwrap_or("items")));
    }
    if let Some(guests) = serves {
        text.push_str(&format!(" · serves {guests}"));
    }
    text
}

fn describe(
    hit: &Evidence,
    partners: [i64; 2],
    names: &super::PartnerNames,
    topic: Topic,
    multiple: bool,
) -> Result<String> {
    let partner = |id: i64| names.actor(id, partners);
    let by = match hit.approved_decision_id {
        Some(id) => format!("Approved decision #{id}"),
        None => partner(hit.author).to_owned(),
    };
    let date = hit.on_date.parse::<Date>()?.strftime("%-d %B %Y").to_string();
    let editor = hit
        .editor
        .map(|id| format!(" · edited by {}", partner(id)))
        .unwrap_or_default();
    let source = hit
        .source_message_id
        .map(|id| format!("Telegram message #{id}"))
        .unwrap_or_else(|| "source unavailable".into());
    let details = facts(hit.quantity, hit.unit.as_deref(), hit.serves);
    let excerpt = if hit.approved_decision_id.is_some() {
        names.decision(&hit.wording)
    } else if multiple && hit.wording.chars().count() > 220 {
        format!("{}…", hit.wording.chars().take(220).collect::<String>())
    } else {
        hit.wording.clone()
    };
    let mut text = format!("{by} · {date}{editor} · {source}\n{excerpt}{details}");
    match topic {
        Topic::Filter if !fitted(&hit.wording) => {
            text.push_str("\nA purchase doesn’t establish a fitting date. When was the filter fitted?");
        }
        Topic::Warranty if !explicit_expiry(&hit.wording) => {
            text.push_str("\nI need an explicit expiry date before suggesting a reminder.");
        }
        _ => {}
    }
    Ok(text)
}
