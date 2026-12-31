use super::{
    Funding, Goal, NewGoal, Plan, duration, month, period_today, shift, simulate, snapshot, trip, trip_description,
    unavailable,
};
use crate::household::{
    Scope, amsterdam_now, calendar,
    decisions::{self, Change, Kind, Origin},
    intake::{self, Intent, Recipients, euros},
    turn::{self, Button, DraftRef, Part, Purpose, ReplySpec},
    wall_now,
    worker::queue,
};
use laravel::{Result, ai::Schema, db};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Schema, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Operation {
    Save,
    Add,
    Show,
    Pause,
    Resume,
    Reprioritise,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Save,
    Deposit(i64),
    Choose(u8),
    Review,
    Discuss,
    Actuals,
    Redirect(i64),
}

impl Action {
    pub(in crate::household) fn purpose(self) -> Purpose {
        match self {
            Self::Deposit(_) | Self::Save => Purpose::Intake,
            Self::Actuals => Purpose::NoteMenu,
            _ => Purpose::Goals,
        }
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reply {
    Comparison {
        target: Option<DraftRef>,
        compact: bool,
        #[serde(skip)]
        projection: Option<Box<Inquiry>>,
    },
    Preview {
        target: DraftRef,
    },
    Actuals {
        target: DraftRef,
        deposit: Option<i64>,
    },
    Saved {
        goal: i64,
    },
    List,
    Invalid,
    Missing,
    Protected,
}

impl Reply {
    fn spec(self) -> Result<ReplySpec> {
        ReplySpec::new(vec![Part::Goals(self)])
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Inquiry {
    source: i64,
    period: String,
    amount: i64,
    months: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    basis: Option<([i64; 3], i64)>,
    #[serde(skip)]
    slot: Option<calendar::Window>,
}

impl Inquiry {
    fn current<'a>(&self, goals: &'a [Goal]) -> Option<[&'a Goal; 3]> {
        let current = trip(goals).ok()?;
        if self.basis.is_some_and(|(ids, _)| ids != current.map(|g| g.id)) {
            return None;
        }
        Some(current)
    }
}

pub(in crate::household) fn project(
    scope: &Scope,
    goals: &[Goal],
    amount: i64,
    months: u8,
    slot: Option<calendar::Window>,
) -> Result<ReplySpec> {
    let active = trip(goals)?;
    let projection = Inquiry {
        source: scope.update_id,
        period: active[0].period.clone(),
        amount,
        months,
        basis: Some((active.map(|g| g.id), active[0].revision)),
        slot,
    };
    Reply::Comparison {
        target: None,
        compact: slot.is_some(),
        projection: Some(Box::new(projection)),
    }
    .spec()
}

#[derive(PartialEq, Eq)]
pub(in crate::household) struct Link {
    inquiry: Inquiry,
    pub(in crate::household) target: DraftRef,
    event: Option<DraftRef>,
}

async fn menu<T: serde::de::DeserializeOwned>(scope: &Scope, target: DraftRef) -> Result<Option<T>> {
    let now = wall_now();
    let payload: Option<String> = db::query!(
        "SELECT payload FROM drafts WHERE chat_id={scope.chat_id} AND id={target.id} AND version={target.version}
            AND access_epoch={scope.access_epoch} AND purpose='goals' AND status='pending' AND expires_at>{now}"
    )
    .scalar()
    .await?;
    payload
        .map(|s| serde_json::from_str(&s).map_err(Into::into))
        .transpose()
}

pub(in crate::household) async fn link(scope: &Scope, message: i64) -> Result<Option<Link>> {
    let Some(spec) = turn::delivered(scope, message).await? else {
        return Ok(None);
    };
    let mut source = None;
    let mut event = None;
    for part in spec.parts {
        match part {
            Part::Goals(Reply::Comparison {
                target: Some(target), ..
            }) => {
                if source.replace(target).is_some() {
                    return Ok(None);
                }
            }
            Part::Calendar(calendar::Reply::Preview { target }) => {
                if event.replace(target).is_some() {
                    return Ok(None);
                }
            }
            _ => {}
        }
    }
    let Some(target) = source else {
        return Ok(None);
    };
    let Some(inquiry) = menu::<Inquiry>(scope, target).await? else {
        return Ok(None);
    };
    if inquiry.period != period_today()? || !bound(scope, target, message).await? {
        return Ok(None);
    }
    if let Some(meeting) = event
        && !bound(scope, meeting, message).await?
    {
        event = None;
    }
    Ok(Some(Link { inquiry, target, event }))
}

async fn bound(scope: &Scope, target: DraftRef, message: i64) -> Result<bool> {
    let now = wall_now();
    Ok(db::query!(
        "SELECT 1 FROM drafts WHERE chat_id={scope.chat_id} AND id={target.id} AND version={target.version}
        AND access_epoch={scope.access_epoch} AND reply_message_id={message} AND status='pending' AND expires_at>{now}"
    )
    .scalar::<i64>()
    .await?
    .is_some())
}

async fn comparison(scope: &Scope, index: i64, inquiry: &Inquiry, compact: bool) -> Result<(DraftRef, Part)> {
    let target = turn::draft(scope, index, Purpose::Goals, inquiry)
        .await?
        .ok_or_else(unavailable)?;
    let part = Part::Goals(Reply::Comparison {
        target: Some(target),
        compact,
        projection: None,
    });
    Ok((target, part))
}

pub(in crate::household) async fn after_meeting(
    scope: &Scope,
    target: DraftRef,
    compact: bool,
) -> Result<Option<Part>> {
    if let Some(inquiry) = menu::<Inquiry>(scope, target).await?
        && inquiry.period == period_today()?
    {
        return Ok(Some(comparison(scope, 100, &inquiry, compact).await?.1));
    }
    Ok(None)
}

fn trip_topic(name: &str) -> bool {
    let topic = name.trim().to_lowercase();
    topic.contains("efteling") || matches!(topic.as_str(), "" | "trip" | "savings" | "holiday")
}

fn trip_fields(request: &Intent) -> Option<(Option<i64>, Option<&str>)> {
    match request {
        Intent::Scenario {
            purpose: name,
            amount,
            date,
            ..
        }
        | Intent::Goal {
            operation: None,
            name,
            amount,
            date,
            ..
        } if request.checks().uncertain.is_empty() && trip_topic(name) => Some((*amount, date.as_deref())),
        _ => None,
    }
}

fn meeting_request(request: &Intent) -> bool {
    if !request.checks().uncertain.is_empty() {
        return false;
    }
    if trip_fields(request).is_some() {
        return true;
    }
    match request {
        Intent::Event {
            change: None | Some(intake::Change::Add),
            ..
        } => true,
        Intent::Goal {
            operation: None | Some(Operation::Show),
            name,
            amount: None,
            ..
        }
        | Intent::Scenario {
            purpose: name,
            amount: None,
            ..
        } => {
            trip_topic(name)
                || matches!(
                    name.trim().to_lowercase().as_str(),
                    "cape town" | "emergency" | "emergency fund"
                )
        }
        _ => false,
    }
}

pub(in crate::household) async fn continuation(
    scope: &Scope,
    message: i64,
    requests: &mut Vec<Intent>,
) -> Result<Option<Link>> {
    let Some(mut link) = link(scope, message).await? else {
        return Ok(None);
    };
    let meeting = requests.iter().filter(|r| matches!(r, Intent::Event { .. })).count() == 1
        && requests.iter().all(|r| meeting_request(r) && calendar::valid_fields(r));
    let mut changes = requests.iter().filter_map(trip_fields);
    let (amount, date) = match (changes.next(), changes.next()) {
        (Some(fields), None) if requests.len() == 1 || meeting => fields,
        (None, None) if meeting => (None, None),
        _ => return Ok(None),
    };
    if let Some(amount) = amount {
        link.inquiry.amount = amount;
        link.inquiry.source = scope.update_id;
    }
    if let Some(day) = date {
        let Ok(months @ 1..=12) = duration(&link.inquiry.period, &day[..7]) else {
            // Let the regular dated-trip preview ask for valid dates and keep any meeting independent.
            for request in requests {
                if let Intent::Scenario { purpose: name, .. } | Intent::Goal { name, .. } = request
                    && trip_topic(name)
                {
                    *name = "Efteling".into();
                }
            }
            return Ok(None);
        };
        // A meeting shows only the first option. A full comparison can retain either visible month.
        if meeting || months != link.inquiry.months + 1 {
            link.inquiry.months = months;
        }
    }
    let through = month(&link.inquiry.period, i64::from(link.inquiry.months) - 1)?.last_of_month();
    requests.retain(|r| matches!(r, Intent::Event { .. }));
    requests.insert(
        0,
        Intent::Scenario {
            purpose: "Efteling".into(),
            amount: Some(link.inquiry.amount),
            date: Some(through.to_string()),
            checks: Default::default(),
        },
    );
    Ok(Some(link))
}

pub(in crate::household) async fn continue_inquiry(
    scope: &Scope,
    message: i64,
    previous: Option<Link>,
    projection: Option<Vec<ReplySpec>>,
    plans: &mut HashMap<i64, calendar::Proposal>,
) -> Result<Vec<ReplySpec>> {
    let projected = projection.and_then(|replies| {
        replies
            .into_iter()
            .next()?
            .parts
            .into_iter()
            .find_map(|part| match part {
                Part::Goals(Reply::Comparison { projection, .. }) => projection.map(|p| *p),
                _ => None,
            })
    });
    let mut event = None;
    let inquiry = if let Some(previous) = previous {
        let current = link(scope, message)
            .await?
            .filter(|current| current.target == previous.target);
        let Some(current) = current else {
            let mut replies = vec![ReplySpec::new(vec![Part::WhichPlan])?];
            if let Some((&index, plan)) = plans.iter().next() {
                replies.push(plan.draft_event(scope, index).await?.1);
            }
            return Ok(replies);
        };
        event = current.event;
        let mut inquiry = previous.inquiry;
        if let Some(projected) = projected {
            inquiry.basis = projected.basis;
        }
        inquiry
    } else {
        projected.ok_or_else(unavailable)?
    };
    if let Some((&index, plan)) = plans.iter_mut().next() {
        let (target, savings) = comparison(scope, 100, &inquiry, true).await?;
        plan.inquiry = Some(target);
        let (_, mut reply) = plan.draft_event(scope, index).await?;
        if matches!(
            reply.parts.as_slice(),
            [Part::Calendar(calendar::Reply::Question { .. })]
        ) {
            return Ok(vec![ReplySpec::new(vec![savings])?, reply]);
        }
        reply.parts.push(savings);
        return Ok(vec![reply]);
    }
    let mut parts = vec![];
    if let Some(target) = event {
        parts.push(Part::Calendar(calendar::Reply::Preview { target }));
    }
    parts.push(comparison(scope, 0, &inquiry, false).await?.1);
    Ok(vec![ReplySpec::new(parts)?])
}

fn valid(value: &str) -> bool {
    !value.trim().is_empty() && value.encode_utf16().count() <= 80 && !value.contains(char::is_control)
}

fn change(goal: &Goal, plan: Plan, purpose: String, amount: i64, through: String) -> Change {
    Change {
        kind: Kind::Allocation(Funding {
            goal_id: Some(goal.id),
            new: None,
            through,
            plan,
        }),
        period: goal.period.clone(),
        amount,
        purpose,
        origin: Origin::Explicit,
    }
}

fn details(intent: &Intent, actor: i64) -> Result<Option<NewGoal>> {
    let Intent::Goal {
        name,
        priority,
        owner,
        next_task,
        review_date,
        date,
        ..
    } = intent
    else {
        return Ok(None);
    };
    if !valid(name)
        || priority.is_some_and(|n| n <= 0)
        || !next_task.as_deref().is_none_or(valid)
        || !review_date.as_deref().is_none_or(intake::valid_date)
    {
        return Ok(None);
    }
    Ok(Some(NewGoal {
        name: name.clone(),
        priority: priority.unwrap_or(1),
        deadline: date.clone(),
        owner: owner_label(*owner, actor, ReplySpec::new(vec![])?.recipients).map(String::from),
        next_task: next_task.clone(),
        review_date: review_date.clone(),
    }))
}

async fn base_period(scope: &Scope) -> Result<String> {
    let period = period_today()?;
    let last = db::query!(
        "SELECT max(period) FROM goal_overrides WHERE chat_id={scope.chat_id} AND period>={period} HAVING count(*)>0"
    )
    .scalar::<String>()
    .await?;
    match last {
        Some(last) => shift(&last, 1),
        None => Ok(period),
    }
}

pub(in crate::household) async fn preview(
    scope: &Scope,
    target: DraftRef,
    intent: &Intent,
) -> Result<Option<ReplySpec>> {
    let period = period_today()?;
    let result = match intent {
        Intent::Goal {
            operation: Some(Operation::Show),
            ..
        } => Reply::List,
        Intent::Goal {
            operation: Some(Operation::Save),
            ..
        } => {
            if details(intent, scope.actor_id)?.is_some() {
                Reply::Preview { target }
            } else {
                Reply::Invalid
            }
        }
        Intent::Deposit {
            name,
            amount: Some(_),
            date: Some(day),
            ..
        } if valid(name) && *day <= amsterdam_now()?.date().to_string() => Reply::Preview { target },
        Intent::Deposit { .. } => Reply::Invalid,
        Intent::Scenario {
            purpose: name,
            amount,
            date,
            ..
        }
        | Intent::Goal {
            operation: None,
            name,
            amount,
            date,
            ..
        } if name.to_lowercase().contains("efteling") => {
            let goals = snapshot(scope, &period).await?;
            let Ok([holiday, ..]) = trip(&goals) else {
                return Ok(Some(Reply::Missing.spec()?));
            };
            let Some(amount) = amount.or(holiday.target) else {
                return Ok(Some(Reply::Invalid.spec()?));
            };
            let Some(day) = date.as_ref().or(holiday.deadline.as_ref()) else {
                return Ok(Some(Reply::List.spec()?));
            };
            if !intake::valid_date(day) {
                return Ok(Some(Reply::Invalid.spec()?));
            }
            let Ok(months @ 1..=12) = duration(&period, &day[..7]) else {
                return Ok(Some(Reply::Invalid.spec()?));
            };
            let source = db::query!(
                "SELECT coalesce(amount_update_id,update_id) FROM drafts WHERE chat_id={scope.chat_id}
                  AND id={target.id} AND version={target.version} AND access_epoch={scope.access_epoch}"
            )
            .scalar::<i64>()
            .await?
            .ok_or_else(unavailable)?;
            let params = serde_json::to_string(&Inquiry {
                source,
                period,
                months,
                amount,
                basis: None,
                slot: None,
            })?;
            db::query!(
                "UPDATE drafts SET payload={params},purpose='goals' WHERE chat_id={scope.chat_id}
                AND id={target.id} AND version={target.version} AND purpose='intake' AND status='pending'"
            )
            .update()
            .await?;
            Reply::Comparison {
                target: Some(target),
                compact: false,
                projection: None,
            }
        }
        Intent::Goal {
            operation: Some(operation),
            name,
            amount,
            priority,
            ..
        } => {
            let period = base_period(scope).await?;
            let goals = snapshot(scope, &period).await?;
            let Some(goal) = goals.iter().find(|g| g.name.eq_ignore_ascii_case(name)) else {
                if let (Operation::Add, Some(cents), Some(new)) = (operation, amount, details(intent, scope.actor_id)?)
                {
                    let change = Change {
                        kind: Kind::Allocation(Funding {
                            goal_id: None,
                            new: Some(Box::new(new)),
                            through: period.clone(),
                            plan: Plan::Add,
                        }),
                        period,
                        amount: *cents,
                        purpose: format!("Start funding {name}"),
                        origin: Origin::Explicit,
                    };
                    return Ok(Some(decisions::open(scope, target, change).await?));
                }
                return Ok(Some(Reply::Invalid.spec()?));
            };
            if goal.protected > 0 {
                return Ok(Some(Reply::Protected.spec()?));
            }
            let (action, purpose, cents) = match (operation, amount, priority) {
                (Operation::Add, Some(cents), _) => (Plan::Add, format!("Start funding {name}"), *cents),
                (Operation::Pause, ..) => (Plan::Pause, format!("Pause {name}"), goal.base),
                (Operation::Resume, ..) => (Plan::Resume, format!("Resume {name}"), goal.base),
                (Operation::Reprioritise, _, Some(rank)) if *rank > 0 => {
                    (Plan::Reprioritise(*rank), format!("Change {name} priority"), goal.base)
                }
                _ => return Ok(Some(Reply::Invalid.spec()?)),
            };
            return Ok(Some(
                decisions::open(scope, target, change(goal, action, purpose, cents, period)).await?,
            ));
        }
        Intent::Goal { .. } => Reply::List,
        _ => return Ok(None),
    };
    Ok(Some(result.spec()?))
}

fn owner_label(owner: Option<Recipients>, actor: i64, partners: [i64; 2]) -> Option<&'static str> {
    match owner? {
        Recipients::Both => Some("Both"),
        who => Some(if (who == Recipients::Me) == (actor == partners[0]) {
            "Partner A"
        } else {
            "Partner B"
        }),
    }
}

async fn actual_card(scope: &Scope, goal: i64, deposit: Option<i64>) -> Result<ReplySpec> {
    let target = turn::draft(scope, 0, Purpose::Goals, &goal)
        .await?
        .ok_or_else(unavailable)?;
    Reply::Actuals { target, deposit }.spec()
}

pub(in crate::household) async fn actuals(scope: &Scope, proposal_id: i64) -> Result<Option<i64>> {
    db::query!(
        "SELECT g.id FROM decisions d JOIN proposals p
        ON p.chat_id=d.chat_id AND p.proposal_id=d.proposal_id AND p.version=d.version
        JOIN goals g ON g.chat_id=d.chat_id AND (g.id=json_extract(p.details,'$.kind.allocation.goal_id')
            OR g.name=json_extract(p.details,'$.kind.allocation.new.name'))
        WHERE d.chat_id={scope.chat_id} AND d.proposal_id={proposal_id} AND p.status='applied'"
    )
    .scalar()
    .await
}

async fn confirm(scope: &Scope, target: DraftRef, action: Action) -> Result<(i64, Vec<ReplySpec>)> {
    let row = db::query!(
        "SELECT payload,actor_id FROM drafts WHERE chat_id={scope.chat_id} AND id={target.id} AND version={target.version}
            AND purpose='intake' AND status='consumed'"
    )
    .select_one()
    .await?
    .ok_or_else(unavailable)?;
    let intent: Intent = serde_json::from_str(&row.try_get::<String>("payload")?)?;
    if !intent.checks().uncertain.is_empty() {
        return Err(unavailable());
    }
    match (action, intent) {
        (
            Action::Save,
            ref idea @ Intent::Goal {
                operation: Some(Operation::Save),
                amount,
                ..
            },
        ) => {
            let new = details(idea, row.try_get("actor_id")?)?.ok_or_else(unavailable)?;
            let Some(goal) = new.save(scope, amount).await? else {
                return Ok((0, vec![Reply::Invalid.spec()?]));
            };
            let mut replies = vec![Reply::Saved { goal }.spec()?];
            replies.extend(decisions::refresh_goals(scope).await?);
            Ok((goal, replies))
        }
        (
            Action::Deposit(goal),
            Intent::Deposit {
                name,
                amount: Some(amount),
                date: Some(day),
                ..
            },
        ) if amount > 0 && intake::valid_date(&day) && day <= amsterdam_now()?.date().to_string() => {
            let action = serde_json::to_string(&turn::Action::Goals(action))?;
            let limit = crate::household::planning::MAX_AMOUNT - amount;
            if !snapshot(scope, &period_today()?)
                .await?
                .iter()
                .any(|g| g.id == goal && g.status != "idea" && g.target.is_none_or(|t| g.actual <= t - amount))
            {
                return Ok((0, vec![Reply::Invalid.spec()?]));
            }
            let Some(id) = db::query!(
                "INSERT INTO goal_deposits(chat_id,goal_id,amount,deposit_date,draft_id,version,action)
                 SELECT chat_id,id,{amount},{day},{target.id},{target.version},{action} FROM goals g
                 WHERE g.chat_id={scope.chat_id} AND id={goal} AND name={name}
                   AND (SELECT coalesce(sum(amount),0) FROM goal_deposits d WHERE d.chat_id=g.chat_id AND d.goal_id=g.id)<={limit}
                 RETURNING id"
            )
            .insert_returning_id()
            .await?
            else {
                return Ok((0, vec![Reply::Invalid.spec()?]));
            };
            let mut replies = vec![actual_card(scope, goal, Some(id)).await?];
            replies.extend(decisions::refresh_goals(scope).await?);
            Ok((id, replies))
        }
        _ => Err(unavailable()),
    }
}

async fn propose(scope: &Scope, change: Change, source: i64) -> Result<(i64, Vec<ReplySpec>)> {
    let draft = turn::draft(scope, 0, Purpose::Decision, &())
        .await?
        .ok_or_else(unavailable)?;
    decisions::amount_source(scope, draft, source).await?;
    let reply = decisions::open(scope, draft, change).await?;
    Ok((draft.id, vec![reply]))
}

pub(in crate::household) async fn callback(scope: &Scope, target: DraftRef, action: Action) -> Result<()> {
    let tap = turn::Action::Goals(action);
    match action {
        Action::Deposit(_) | Action::Save => {
            turn::consume(scope, target, tap, async || confirm(scope, target, action).await).await?;
        }
        Action::Actuals => {
            let now = wall_now();
            let Some(decision) = db::query!(
                "SELECT n.approved_decision_id FROM drafts d JOIN notes n
                    ON n.chat_id=d.chat_id AND n.id=d.note_id AND n.version=d.note_version
                  WHERE d.chat_id={scope.chat_id} AND d.id={target.id} AND d.version={target.version}
                    AND d.purpose='note_menu' AND d.access_epoch={scope.access_epoch} AND d.status='pending'
                    AND d.expires_at>{now} AND n.approved_decision_id IS NOT NULL"
            )
            .scalar::<i64>()
            .await?
            else {
                return Ok(());
            };
            if let Some(id) = actuals(scope, decision).await? {
                let reply = actual_card(scope, id, None).await?;
                queue(scope, &format!("actuals:{}", scope.update_id), &[reply]).await?;
            }
        }
        Action::Redirect(to) => {
            let Some(id) = menu::<i64>(scope, target).await? else {
                return Ok(());
            };
            let start = base_period(scope).await?;
            let goals = snapshot(scope, &start).await?;
            let Some(from) = goals.iter().find(|g| {
                g.id == id && g.status == "active" && g.base > 0 && g.target.is_some_and(|target| g.actual >= target)
            }) else {
                return Ok(());
            };
            let Some(other) = goals.iter().find(|g| g.id == to) else {
                return Ok(());
            };
            let reason = format!(
                "Direct {} per month from {} to {}",
                euros(from.base),
                from.name,
                other.name
            );
            let next = change(from, Plan::Redirect(to), reason, from.base, start);
            turn::consume(scope, target, tap, async || propose(scope, next, scope.update_id).await).await?;
        }
        Action::Choose(_) | Action::Discuss | Action::Review => {
            let Some(inquiry) = menu::<Inquiry>(scope, target).await? else {
                return Ok(());
            };
            if inquiry.period != period_today()? {
                return Ok(());
            }
            if let Action::Choose(months) = action {
                if ![inquiry.months, inquiry.months + 1].contains(&months) {
                    return Ok(());
                }
                let goals = snapshot(scope, &inquiry.period).await?;
                let Some([holiday, ..]) = inquiry.current(&goals) else {
                    return queue(scope, &format!("goals:{}", scope.update_id), &[Reply::Missing.spec()?]).await;
                };
                let through = shift(&inquiry.period, i64::from(months) - 1)?;
                let purpose = format!("{} · {} trip", holiday.name, month(&through, 1)?.strftime("%B"));
                let change = change(holiday, Plan::Trip, purpose, inquiry.amount, through);
                turn::consume(scope, target, tap, async || {
                    propose(scope, change, inquiry.source).await
                })
                .await?;
            } else {
                let (_, part) = comparison(scope, 0, &inquiry, action == Action::Discuss).await?;
                queue(
                    scope,
                    &format!("goals:{}", scope.update_id),
                    &[ReplySpec::new(vec![part])?],
                )
                .await?;
            }
        }
    }
    Ok(())
}

pub(super) fn metadata(
    target: Option<i64>,
    deadline: Option<&str>,
    priority: i64,
    owner: Option<&str>,
    task: Option<&str>,
    review: Option<&str>,
) -> String {
    format!(
        "Target {} · deadline {} · priority {} · owner {} · next task {} · review {}",
        target.map(euros).as_deref().unwrap_or("unset"),
        deadline.unwrap_or("unset"),
        priority,
        owner.unwrap_or("unassigned"),
        task.unwrap_or("unset"),
        review.unwrap_or("unset")
    )
}

fn describe(goal: &Goal, names: &super::super::PartnerNames) -> String {
    format!(
        "{} · {} · {} actual deposits · {} monthly\n{}",
        goal.name,
        goal.status,
        euros(goal.actual),
        euros(goal.monthly),
        metadata(
            goal.target,
            goal.deadline.as_deref(),
            goal.priority,
            goal.owner.as_deref().map(|role| names.label(role)),
            goal.next_task.as_deref(),
            goal.review_date.as_deref()
        )
    )
}

pub(in crate::household) async fn resolve(
    scope: &Scope,
    reply: &Reply,
    buttons: &mut Vec<Button>,
    permitted: [i64; 2],
) -> Result<Option<String>> {
    let mut button = |target, action, label: &str| {
        buttons.push(Button {
            target,
            action: turn::Action::Goals(action),
            label: label.into(),
            permitted,
        })
    };
    let names = scope.names().await?;
    let period = if matches!(reply, Reply::Actuals { .. }) {
        base_period(scope).await?
    } else {
        period_today()?
    };
    let goals = snapshot(scope, &period).await?;
    let text = match *reply {
        Reply::Comparison {
            target,
            compact,
            ref projection,
        } => {
            let inquiry = match target {
                Some(target) => menu::<Inquiry>(scope, target).await?,
                None => projection.as_deref().cloned(),
            };
            let Some(inquiry) = inquiry else {
                return Ok(None);
            };
            if inquiry.period != period_today()? {
                return Ok(None);
            }
            let Some([holiday, cape, emergency]) = inquiry.current(&goals) else {
                return Ok(Some("I need the current savings plan before comparing dates.".into()));
            };
            let mut answer = format!(
                "{} · {} actual deposits · {} target\nCurrent monthly plan · {} {} · {} {} · {} {} · {} capacity.",
                holiday.name,
                euros(holiday.actual),
                euros(inquiry.amount),
                holiday.name,
                euros(holiday.monthly),
                cape.name,
                euros(cape.monthly),
                emergency.name,
                euros(emergency.monthly),
                euros(holiday.capacity)
            );
            if holiday.actual >= inquiry.amount {
                answer.push_str("\nThe target is already funded by actual deposits.");
            } else {
                for months in inquiry.months..=inquiry.months + u8::from(!compact) {
                    let Ok(plan) = simulate(&goals, inquiry.amount, months, holiday.capacity) else {
                        answer.push_str(
                            "\nI can’t fit the trip around the protected savings. Please check the monthly capacity.",
                        );
                        break;
                    };
                    answer.push_str(&format!("\n\n{}", trip_description(&goals, &plan)?));
                    if !compact
                        && plan.shortfall == 0
                        && let Some(target) = target
                    {
                        button(
                            target,
                            Action::Choose(months),
                            &format!("Choose {}", month(&inquiry.period, i64::from(months))?.strftime("%B")),
                        );
                    }
                }
                answer.push_str("\nAssumes all planned deposits are made. No savings changed.");
                if let Some(target) = target {
                    if compact {
                        button(target, Action::Review, "Review savings");
                    } else {
                        button(target, Action::Discuss, "Keep discussing");
                    }
                }
            }
            answer
        }
        Reply::Preview { target } => {
            let Some(intent) = intake::pending(scope, target).await? else {
                return Ok(None);
            };
            if !intent.checks().uncertain.is_empty() {
                return Ok(None);
            }
            match intent {
                Intent::Deposit {
                    name,
                    amount: Some(amount),
                    date: Some(day),
                    ..
                } => {
                    if let Some(goal) = goals
                        .iter()
                        .find(|g| g.name.eq_ignore_ascii_case(&name) && g.status != "idea")
                    {
                        button(target, Action::Deposit(goal.id), "Confirm deposit");
                        format!(
                            "Record a {} deposit for {} on {}? The monthly plan stays separate.",
                            euros(amount),
                            goal.name,
                            day
                        )
                    } else {
                        format!(
                            "I couldn’t find a funded goal named {name}. The {} deposit was not recorded.",
                            euros(amount)
                        )
                    }
                }
                Intent::Goal {
                    operation: Some(Operation::Save),
                    name,
                    amount,
                    date,
                    priority,
                    owner,
                    next_task,
                    review_date,
                    ..
                } => {
                    if goals.iter().any(|g| g.name.eq_ignore_ascii_case(&name)) {
                        format!("{name} already exists. No changes.")
                    } else {
                        button(target, Action::Save, "Save idea");
                        format!(
                            "Save {name} as an unfunded idea?\n{}",
                            metadata(
                                amount,
                                date.as_deref(),
                                priority.unwrap_or(1),
                                owner_label(owner, scope.actor_id, permitted).map(|role| names.label(role)),
                                next_task.as_deref(),
                                review_date.as_deref()
                            )
                        )
                    }
                }
                _ => return Ok(None),
            }
        }
        Reply::Actuals { target, deposit } => {
            let Some(id) = menu::<i64>(scope, target).await? else {
                return Ok(None);
            };
            let Some(goal) = goals.iter().find(|g| g.id == id) else {
                return Ok(None);
            };
            let mut text = String::new();
            if let Some(deposit) = deposit {
                let row = db::query!(
                    "SELECT amount,deposit_date FROM goal_deposits WHERE chat_id={scope.chat_id} AND id={deposit}
                    AND goal_id={id}"
                )
                .select_one()
                .await?
                .ok_or_else(unavailable)?;
                text.push_str(&format!(
                    "Recorded {} on {}.\n",
                    euros(row.try_get("amount")?),
                    row.try_get::<String>("deposit_date")?
                ));
            }
            text.push_str("Actual deposits");
            for g in &goals {
                text.push_str(&format!("\n{} · {}", g.name, euros(g.actual)));
            }
            if goal.status == "active"
                && goal.base > 0
                && goal.protected == 0
                && goal.target.is_some_and(|target| goal.actual >= target)
            {
                text.push_str(&format!(
                    "\n{} is funded. Where should the next {} go? Both approvals are needed.",
                    goal.name,
                    euros(goal.base)
                ));
                for other in goals
                    .iter()
                    .filter(|g| g.id != id && g.status == "active" && g.protected == 0)
                {
                    button(target, Action::Redirect(other.id), &format!("Direct to {}", other.name));
                }
            }
            text
        }
        Reply::List if goals.is_empty() => "There are no shared savings goals yet.".into(),
        Reply::List => goals
            .iter()
            .map(|g| describe(g, &names))
            .collect::<Vec<_>>()
            .join("\n\n"),
        Reply::Saved { goal } => {
            let Some(saved) = goals.iter().find(|g| g.id == goal) else {
                return Ok(None);
            };
            format!("Saved the idea. No funding changed.\n{}", describe(saved, &names))
        }
        Reply::Invalid => "Please check the goal, amount and dates. Nothing changed.".into(),
        Reply::Protected => "This contribution is protected. No funding changed.".into(),
        Reply::Missing => "I need the current Efteling, Cape Town and emergency savings plan to compare dates.".into(),
    };
    Ok(Some(text))
}
