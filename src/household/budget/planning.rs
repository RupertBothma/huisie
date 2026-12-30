use super::{Balance, Reply, menu_fields, merchant, snapshot, unavailable};
use crate::household::{
    Scope, amsterdam_now,
    decisions::{self, Change, Kind, Origin},
    intake::{Intent, euros},
    turn::{self, Action, DraftRef, Part, Purpose, ReplySpec},
    wall_now,
    worker::queue,
};
use laravel::{Result, db};
use serde::{Deserialize, Serialize};

#[derive(Clone, Deserialize, Serialize, PartialEq, Eq)]
pub struct Simulation {
    pub(in crate::household) change: Change,
    pub(in crate::household) revision: i64,
    pub(in crate::household) proposed: bool,
    pub(in crate::household) target: Option<DraftRef>,
}

pub(in crate::household) fn inquiry(
    balance: &Balance,
    purpose: Option<String>,
    simulation: Option<Simulation>,
) -> Reply {
    Reply::Summary {
        target: None,
        period: balance.period.clone(),
        expense_id: None,
        revision: balance.revision,
        pending: balance.pending,
        purpose: merchant(purpose),
        simulation: simulation.map(Box::new),
    }
}

pub(in crate::household) async fn bind(scope: &Scope, index: i64, reply: &mut Reply) -> Result<()> {
    let Reply::Summary {
        target,
        period,
        purpose,
        simulation,
        ..
    } = reply
    else {
        return Err(unavailable());
    };
    let fields = menu_fields(period, purpose.clone());
    *target = turn::draft(scope, index, Purpose::BudgetMenu, &fields).await?;
    if let Some(simulation) = simulation
        && simulation.proposed
        && !already_reserved(scope, &simulation.change).await?
        && simulation.revision == snapshot(scope, period).await?.revision
    {
        simulation.target = turn::draft(scope, 100 + index, Purpose::Offer, &simulation.change).await?;
    }
    Ok(())
}

pub(in crate::household) fn dinner(purpose: &str) -> bool {
    purpose
        .split(|c: char| !c.is_alphabetic())
        .any(|word| matches!(word.to_lowercase().as_str(), "dinner" | "ete" | "avondeten"))
}

pub(in crate::household) async fn link(scope: &Scope, message: i64) -> Result<Option<(DraftRef, Intent)>> {
    let Some(spec) = turn::delivered(scope, message).await? else {
        return Ok(None);
    };
    let mut summaries = spec.parts.into_iter().filter_map(|part| match part {
        Part::Budget(Reply::Summary {
            target: Some(target),
            purpose: Some(purpose),
            period,
            ..
        }) => Some((target, purpose, period)),
        _ => None,
    });
    let (Some((target, purpose, period)), None) = (summaries.next(), summaries.next()) else {
        return Ok(None);
    };
    let now = wall_now();
    let payload: Option<String> = db::query!(
        "SELECT payload FROM drafts WHERE chat_id={scope.chat_id} AND access_epoch={scope.access_epoch}
         AND reply_message_id={message} AND id={target.id} AND version={target.version}
         AND purpose='budget_menu' AND status='pending' AND expires_at>{now}"
    )
    .scalar()
    .await?;
    let Some(payload) = payload else { return Ok(None) };
    let request: Intent = serde_json::from_str(&payload)?;
    if matches!(&request,Intent::Budget{purpose:Some(p),category:Some(c),period:Some(month),checks}
        if *p==purpose && c=="groceries" && *month==period && checks.uncertain.is_empty())
    {
        return Ok(Some((target, request)));
    }
    Ok(None)
}

async fn offered(scope: &Scope, target: DraftRef) -> Result<Option<(Change, i64)>> {
    let now = wall_now();
    let Some(row) = db::query!(
        "SELECT payload,update_id FROM drafts WHERE chat_id={scope.chat_id} AND id={target.id} AND version={target.version}
            AND access_epoch={scope.access_epoch} AND purpose='offer' AND status='pending' AND expires_at>{now}"
    ).select_one().await? else { return Ok(None) };
    Ok(Some((
        serde_json::from_str(&row.try_get::<String>("payload")?)?,
        row.try_get("update_id")?,
    )))
}

async fn already_reserved(scope: &Scope, change: &Change) -> Result<bool> {
    Ok(db::query!(
        "SELECT 1 FROM reservations WHERE chat_id={scope.chat_id} AND period={change.period}
         AND category='groceries' AND purpose={change.purpose} COLLATE NOCASE LIMIT 1"
    )
    .scalar::<i64>()
    .await?
    .is_some())
}

impl Simulation {
    pub(super) async fn describe(
        &self,
        scope: &Scope,
        balance: &Balance,
        purpose: &str,
        button: &mut impl FnMut(DraftRef, Action, String),
    ) -> Result<String> {
        let change = &self.change;
        if change.period != balance.period
            || change.kind != Kind::Hold
            || change.purpose != purpose
            || change.period < amsterdam_now()?.strftime("%Y-%m").to_string()
            || already_reserved(scope, change).await?
        {
            return Ok(String::new());
        }
        let suggested = change.origin == Origin::Suggested;
        if suggested && self.revision != balance.revision {
            return Ok(String::new());
        }
        let amount = euros(change.amount);
        let Some(after) = change.simulate(balance)?.after else {
            return Ok(String::new());
        };
        let origin = if suggested {
            "Suggested by Huisie"
        } else {
            "Amount supplied by you"
        };
        if after < 0 {
            return Ok(format!(
                "\n{origin} · {amount} for {purpose} would leave a {} shortfall.",
                euros(after)
            ));
        }
        if let Some(target) = self.target
            && self.revision == balance.revision
            && offered(scope, target)
                .await?
                .is_some_and(|(current, _)| current == *change)
        {
            button(target, Action::ProposeHold, format!("Propose {amount}"));
        }
        Ok(format!(
            "\n{origin} · Setting aside {amount} for {purpose} would leave {} available. Nothing changed.",
            euros(after)
        ))
    }
}

pub(in crate::household) async fn choose(scope: &Scope, target: DraftRef, action: Action) -> Result<()> {
    if action == Action::PlanDinner {
        let now = wall_now();
        let purpose = db::query!(
            "SELECT json_extract(payload,'$.budget.purpose') FROM drafts WHERE chat_id={scope.chat_id}
             AND id={target.id} AND version={target.version} AND access_epoch={scope.access_epoch}
             AND purpose='budget_menu' AND status='pending' AND expires_at>{now}"
        )
        .scalar::<Option<String>>()
        .await?
        .flatten();
        if purpose.as_deref().is_some_and(dinner) {
            queue(
                scope,
                &format!("dinner:{}", scope.update_id),
                &[ReplySpec::new(vec![Part::DinnerPrompt])?],
            )
            .await?;
        }
        return Ok(());
    }
    let Some((change, source)) = offered(scope, target).await? else {
        return Ok(());
    };
    turn::consume(scope, target, action, async || {
        if already_reserved(scope, &change).await? {
            let balance = snapshot(scope, &change.period).await?;
            let mut answer = inquiry(&balance, Some(change.purpose), None);
            bind(scope, 0, &mut answer).await?;
            return Ok((target.id, vec![ReplySpec::new(vec![Part::Budget(answer)])?]));
        }
        let draft = turn::draft(scope, 0, Purpose::Decision, &())
            .await?
            .ok_or_else(unavailable)?;
        decisions::amount_source(scope, draft, source).await?;
        let reply = decisions::open(scope, draft, change).await?;
        Ok((draft.id, vec![reply]))
    })
    .await?;
    Ok(())
}
