use super::*;
use laravel::{Result, ai::Schema};
use turn::{Button, DraftRef, Part, Purpose, ReplySpec};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Schema)]
#[serde(rename_all = "snake_case")]
pub enum Ask {
    Afford,
    Bought,
    Reserve,
    Holiday,
    Paid,
    Refund,
    Skip,
    Replan,
    Summary,
    Order,
    FollowUp,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Save,
    Submit,
    Reserve,
    CheckDates,
    Skip,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reply {
    Board,
    Linked(bool),
    Preview(DraftRef),
    Payday(Vec<DraftRef>),
    Recorded {
        summary: String,
        option: Option<i64>,
        idea: Option<i64>,
        expense: Option<i64>,
        goal: Option<i64>,
    },
    Details(String),
}

#[derive(Clone, Serialize, Deserialize)]
pub(super) enum Inquiry {
    Payday {
        day: String,
        goal: i64,
        amount: i64,
    },
    Buy {
        name: String,
        amount: i64,
        reservation: Option<i64>,
    },
    Compare(Edit),
    Fact(Entry),
    Trip {
        rule: Rule,
        cushion: Option<i64>,
    },
}

fn reply(item: Reply) -> Result<ReplySpec> {
    ReplySpec::new(vec![Part::Planning(item)])
}

pub(super) fn receipt(summary: String, entry: &Entry, id: i64) -> Result<ReplySpec> {
    reply(Reply::Recorded {
        summary,
        option: matches!(entry, Entry::Option { .. }).then_some(id),
        idea: matches!(entry, Entry::Idea { .. }).then_some(id),
        expense: matches!(entry, Entry::Purchase { .. }).then_some(id),
        goal: match entry {
            Entry::Deposit { goal, .. } | Entry::Payment { goal, .. } | Entry::Skip { goal } => Some(*goal),
            _ => None,
        },
    })
}

pub(in crate::household) fn board() -> Result<Vec<ReplySpec>> {
    Ok(vec![reply(Reply::Board)?])
}

async fn preview(scope: &Scope, index: i64, inquiry: Inquiry) -> Result<ReplySpec> {
    let target = turn::draft(scope, index, Purpose::Planning, &inquiry)
        .await?
        .ok_or_else(unavailable)?;
    reply(Reply::Preview(target))
}

pub(super) async fn comparison(scope: &Scope, index: i64, edit: Edit) -> Result<ReplySpec> {
    preview(scope, index, Inquiry::Compare(edit)).await
}

pub(super) async fn get(scope: &Scope, target: DraftRef) -> Result<Option<Inquiry>> {
    let now = wall_now();
    let value = db::query!(
        "SELECT payload FROM drafts WHERE chat_id={scope.chat_id} AND id={target.id} AND version={target.version}
        AND access_epoch={scope.access_epoch} AND purpose='planning' AND status='pending' AND expires_at>{now}
        AND payload IS NOT NULL"
    )
    .scalar::<String>()
    .await?;
    value.map(|s| serde_json::from_str(&s).map_err(Into::into)).transpose()
}

fn label(amount: i64) -> String {
    if amount < 0 {
        format!("{} short", euros(amount))
    } else {
        euros(amount)
    }
}

fn purchase_text(state: &Snapshot, name: &str, result: forecast::Purchase) -> String {
    let amount = result.amount;
    let mut lines = vec![format!("{name} · {} · {}", euros(amount), result.message)];
    if let Some(left) = result.left {
        lines.push(format!("Personal spending left this month · {}", label(left)));
    }
    if let (Some(low), Some(gap)) = (result.low, result.headroom) {
        lines.push(format!(
            "Cash low on {} · {} · {} {} the minimum",
            result.low_date,
            label(low),
            euros(gap),
            if gap < 0 { "below" } else { "above" }
        ));
    }
    if let Some(limit) = result.maximum {
        lines.push(format!("Maximum today · {}", euros(limit)));
    }
    lines.push(format!("{} · Nothing spent or reserved.", state.today));
    lines.join("\n")
}

pub(super) fn comparison_text(trial: &forecast::Comparison, edit: &Edit) -> String {
    let mut lines = vec![format!("Preview · {}. No changes yet.", edit.title())];
    if let Edit::Holiday { rule, .. } = edit {
        lines.push(format!(
            "{} total due by {}.",
            euros(rule.target.unwrap_or_default()),
            rule.deadline.as_deref().unwrap_or("unknown")
        ));
        if let (Some(amount), Some(due)) = (rule.deposit, &rule.deposit_by) {
            lines.push(format!("Includes {} by {due}.", euros(amount)));
        }
        if let Some(usual) = &trial.unchanged_trip
            && usual.due_gap > 0
        {
            let deposit = if usual.deposit_gap > 0 {
                format!("{} short at the deposit and ", euros(usual.deposit_gap))
            } else {
                String::new()
            };
            lines.push(format!(
                "Even with no cushion, keeping the other contributions unchanged leaves {deposit}{} short overall.",
                euros(usual.due_gap)
            ));
        }
    }
    for detail in [&trial.after.missing, &trial.after.blocked, &trial.after.warning]
        .into_iter()
        .flatten()
    {
        lines.push(detail.clone());
    }
    for c in &trial.cards {
        let Some(new) = trial.after.goal(c.rule.id) else {
            continue;
        };
        let old = trial.before.goal(c.rule.id);
        let date = match (old.and_then(|o| o.funded.as_deref()), new.funded.as_deref()) {
            (Some(was), Some(now)) if was != now => format!(" · {was} → {now}"),
            (_, Some(date)) => format!(" · {date}"),
            _ if new.remaining > 0 => format!(" · {} left after five years", euros(new.remaining)),
            _ => String::new(),
        };
        lines.push(format!(
            "{} · {} → {} next payday{date}",
            c.rule.name,
            euros(old.map_or(0, |g| g.next)),
            euros(new.next)
        ));
    }
    if let Some(row) = trial.after.schedule.first() {
        lines.push(format!("{} unassigned on {}.", label(row.free), row.date));
    }
    if let Some(price) = trial.suggested_price {
        lines.push(format!("Try {} to keep the current dates and cushion.", euros(price)));
    }
    if let Some(amount) = trial.suggested_cushion {
        lines.push(format!(
            "Keeping the higher price and dates needs a cushion of {} on the tighter paydays. The usual minimum returns on the others.",
            euros(amount)
        ));
    }
    if !super::super::home::enabled()
        && let Edit::Holiday { rule, .. } = edit
        && rule.travel_start.is_some()
    {
        lines.push("Check the travel dates separately.".into());
    }
    lines.join("\n")
}

pub(super) fn overview(l: &ledger::Ledger, url: &str, names: &super::super::PartnerNames) -> Check<String> {
    let mut lines = vec![format!("Huisie · {} & {}", names.a, names.b)];
    if !crate::household::playground::enabled() {
        lines.push(format!("{url}\nOpen in Safari or Chrome to save to your home screen."));
    }
    let state = &l.state;
    if let Some(left) = state.available() {
        lines.push(format!("{} left this month for personal spending.", label(left)));
    }
    let plan = forecast::baseline(state)?;
    if let Some(issue) = plan
        .missing
        .as_ref()
        .or(plan.blocked.as_ref())
        .or(plan.warning.as_ref())
    {
        lines.push(issue.clone());
    }
    if let Some(next) = plan.schedule.first() {
        lines.push(format!("Next payday · {} · {} unassigned", next.date, label(next.free)));
    }
    for card in state.cards.iter().take(12) {
        let r = &card.rule;
        let status = match (r.status, plan.goal(r.id)) {
            (Stage::Idea, _) => "idea".to_string(),
            (Stage::Paused, _) => "paused".to_string(),
            (_, Some(_)) if r.target.is_some_and(|t| t <= card.actual) => "funded".to_string(),
            (_, Some(goal)) if plan.missing.is_none() => {
                let date = goal.funded.as_deref().unwrap_or(if r.target.is_none() {
                    "ongoing"
                } else {
                    "beyond forecast"
                });
                format!("{} next · {date}", euros(goal.next))
            }
            _ => "check your figures".into(),
        };
        lines.push(format!("{} · {} confirmed · {status}", r.name, euros(card.actual)));
    }
    lines.push("Reply with a purchase price, a holiday idea, or ask to change your priorities.".into());
    Ok(lines.join("\n"))
}

pub(super) fn trip_question(state: &Snapshot, rule: &Rule, cushion: Option<i64>) -> String {
    if rule.deposit.is_some() != rule.deposit_by.is_some() {
        return "What is the deposit and when is it due?".into();
    }
    if let Some(end) = &rule.deadline
        && rule.target.is_none()
    {
        let free = cushion
            .or_else(|| state.profile.as_ref().map(|p| p.cushion))
            .unwrap_or_default();
        return match forecast::holiday_ceiling(state, rule, cushion) {
            Ok(Some(limit)) => format!(
                "Up to {} by {end} if we keep our current goal dates and {} free each month. \
                 This assumes income and bills stay as planned. What is the full quote?",
                euros(limit),
                euros(free)
            ),
            Ok(None) => "No price fits those terms while keeping our goal dates. Could we pay later?".into(),
            Err(message) => message,
        };
    }
    if rule.target.is_some() {
        "When are the first payment and the remaining balance due?".into()
    } else {
        "How long would you like to go for? Give me a payment date to check what we can afford, even without a quote."
            .into()
    }
}

fn describe(l: &ledger::Ledger, inquiry: Inquiry, mut button: impl FnMut(Action, &str)) -> Check<String> {
    match inquiry {
        Inquiry::Payday { .. } => Err("See /board for your payday check-in.".into()),
        Inquiry::Buy {
            name,
            amount,
            reservation,
        } => {
            let result = l.purchase(amount, reservation)?;
            button(Action::Save, "Confirm I bought it");
            if reservation.is_none() && result.fits == Some(true) {
                button(Action::Reserve, "Request a reservation");
            }
            Ok(purchase_text(&l.state, &name, result))
        }
        Inquiry::Trip { rule, cushion } => {
            if rule.id == 0 {
                button(Action::Save, "Save as an idea");
            }
            if rule.travel_start.is_some() && rule.travel_end.is_some() {
                button(Action::CheckDates, "Check family calendar");
            }
            let question = trip_question(&l.state, &rule, cushion);
            Ok(format!("{} · {question} No money allocated.", rule.name))
        }
        Inquiry::Fact(entry) => {
            entry.check(l)?;
            button(Action::Save, "Confirm");
            Ok(format!(
                "{} · {}. Confirm to record.",
                entry.description(l),
                l.state.today
            ))
        }
        Inquiry::Compare(edit) => {
            let trial = l.trial(&edit)?;
            if matches!(edit, Edit::Holiday { .. } | Edit::Fund { .. }) {
                button(Action::Save, "Save comparison");
            }
            if matches!(&edit,Edit::Holiday{rule,..} if rule.travel_start.is_some()) {
                button(Action::CheckDates, "Check family calendar");
            }
            if trial.allowed {
                button(Action::Submit, "Send for joint review");
            }
            Ok(comparison_text(&trial, &edit))
        }
    }
}

pub(in crate::household) async fn resolve(
    scope: &Scope,
    reply: &Reply,
    buttons: &mut Vec<Button>,
    permitted: [i64; 2],
) -> Result<Option<String>> {
    let url = laravel::url::to("/plan");
    let initial_buttons = buttons.len();
    let text = match reply {
        Reply::Board => overview(&ledger::read(scope).await?, &url, &scope.names().await?).unwrap_or_else(|e| e),
        // Old queued responses must never confirm a browser link.
        Reply::Linked(_) => format!("Sign in with your WorkOS passkey.\n{url}"),
        Reply::Details(message) => message.clone(),
        Reply::Payday(targets) => return payday::message(scope, targets, permitted, buttons).await,
        Reply::Recorded {
            summary,
            option,
            idea,
            expense,
            goal,
        } => {
            let mut text = format!("Recorded · {summary}");
            if let Some(id) = idea {
                text.push_str(&format!("\n{url}#goal-{id}"));
            }
            if let Some(id) = option {
                text.push_str(&format!("\n{url}#option-{id}"));
            }
            if expense.is_some() || goal.is_some() {
                let state = ledger::read(scope).await?.state;
                if expense.is_some() {
                    if let Some(left) = state.available() {
                        text.push_str(&format!(" · {} left this month", label(left)));
                    }
                    text.push_str(&format!("\nOpen Money to undo · {url}#money"));
                }
                if let Some(card) = state.cards.iter().find(|c| Some(c.rule.id) == *goal) {
                    text.push_str(&format!(
                        "\n{} paid · {} still held",
                        euros(card.paid),
                        euros(card.actual - card.paid)
                    ));
                    if let Some(target) = card.rule.target {
                        text.push_str(&format!(" · {} left to cover", euros((target - card.actual).max(0))));
                    }
                    text.push_str(&format!("\nCheck the schedule · {url}#paydays"));
                }
                if let Ok(plan) = forecast::baseline(&state)
                    && let Some(issue) = plan.blocked.or(plan.missing).or(plan.warning)
                {
                    text.push_str(&format!("\n{issue}"));
                }
            }
            text
        }
        Reply::Preview(target) => {
            let Some(inquiry) = get(scope, *target).await? else {
                return Ok(None);
            };
            let l = ledger::read(scope).await?;
            let body = describe(&l, inquiry, |action, label| {
                buttons.push(Button {
                    label: label.into(),
                    action: turn::Action::Planning(action),
                    target: *target,
                    permitted,
                })
            })
            .unwrap_or_else(|reason| reason);
            format!("{body}\n{url}")
        }
    };
    Ok(Some(if text.encode_utf16().count() <= 3800 {
        text
    } else {
        buttons.truncate(initial_buttons);
        format!("Open the board for the full comparison.\n{url}")
    }))
}

pub(in crate::household) async fn check_dates(scope: &Scope, target: DraftRef) -> Result<()> {
    let rule = match get(scope, target).await? {
        Some(Inquiry::Compare(Edit::Holiday { rule, .. }) | Inquiry::Trip { rule, .. }) => rule,
        _ => return Ok(()),
    };
    let (Some(start), Some(end)) = (rule.travel_start, rule.travel_end) else {
        return Ok(());
    };
    let response = super::super::calendar::travel_dates(scope, &start, &end)
        .await
        .unwrap_or_else(|_| {
            "Dates unknown. I couldn’t check the family calendar. The money comparison still stands.".into()
        });
    if scope.is_current().await? && get(scope, target).await?.is_some() {
        super::super::worker::queue(
            scope,
            &format!("dates:{}", scope.update_id),
            &[reply(Reply::Details(response))?],
        )
        .await?;
    }
    Ok(())
}

pub(in crate::household) async fn callback(scope: &Scope, target: DraftRef, action: Action) -> Result<()> {
    let Some(inquiry) = get(scope, target).await? else {
        return Ok(());
    };
    let choice = turn::Action::Planning(action);
    let l = ledger::read(scope).await?;
    turn::consume(scope, target, choice, async || {
        let entry = match (action, inquiry) {
            (Action::Save | Action::Skip, Inquiry::Payday { day, goal, amount }) => {
                let due = payday::expected(&l.state, goal);
                if day != l.state.today || due != Some(amount) || !payday::enabled(scope).await? {
                    return Ok((
                        0,
                        vec![reply(Reply::Details(
                            "That check-in has changed or was already answered. See /board for current savings.".into(),
                        ))?],
                    ));
                }
                if action == Action::Skip {
                    Entry::Skip { goal }
                } else {
                    Entry::Deposit {
                        goal,
                        amount,
                        opening: false,
                    }
                }
            }
            (
                Action::Save,
                Inquiry::Buy {
                    name,
                    amount,
                    reservation,
                },
            ) => Entry::Purchase {
                name,
                amount,
                reservation,
            },
            (Action::Save, Inquiry::Fact(entry)) => entry,
            (Action::Save, Inquiry::Trip { rule: r, .. }) => Entry::Idea {
                name: r.name.clone(),
                task: Some("Check the full cost and payment dates".into()),
                trip: Some(r),
                saved_check: None,
            },
            (Action::Save, Inquiry::Compare(edit)) => {
                let name = match &edit {
                    Edit::Holiday { rule, .. } | Edit::Fund { rule } => {
                        rule.target.map(euros).unwrap_or_else(|| rule.name.clone())
                    }
                    _ => return Err(unavailable()),
                };
                Entry::Option { label: name, edit }
            }
            (Action::Submit, Inquiry::Compare(edit)) => return propose(scope, &l, edit).await,
            (
                Action::Reserve,
                Inquiry::Buy {
                    name,
                    amount,
                    reservation: None,
                },
            ) => {
                return propose(scope, &l, Edit::Hold { name, amount }).await;
            }
            _ => return Err(unavailable()),
        };
        if let Err(reason) = entry.check(&l) {
            return Ok((0, vec![reply(Reply::Details(reason))?]));
        }
        entry.save(scope, target, &serde_json::to_string(&choice)?, &l).await
    })
    .await?;
    Ok(())
}

async fn propose(scope: &Scope, l: &ledger::Ledger, edit: Edit) -> Result<(i64, Vec<ReplySpec>)> {
    match l.trial(&edit) {
        Ok(trial) if trial.allowed => (),
        result => {
            let message = match result {
                Err(message) => message,
                Ok(t) => t
                    .after
                    .blocked
                    .or(t.after.missing)
                    .unwrap_or_else(|| "Check the latest figures.".into()),
            };
            return Ok((0, vec![reply(Reply::Details(message))?]));
        }
    }
    let target = turn::draft(scope, 0, Purpose::Decision, &())
        .await?
        .ok_or_else(unavailable)?;
    let spec = Box::pin(decisions::open(scope, target, edit.change(&l.state.today))).await?;
    Ok((target.id, vec![spec]))
}

#[derive(Schema, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Question {
    pub ask: Ask,
    /// The purchased item or goal name as stated. Null for an unnamed follow-up.
    pub name: Option<String>,
    /// Full amount in EUR cents, inclusive of any deposit.
    pub amount: Option<i64>,
    pub deposit: Option<i64>,
    pub deposit_by: Option<String>,
    pub deadline: Option<String>,
    pub travel_start: Option<String>,
    pub travel_end: Option<String>,
    /// A one-based rank, only for an explicit reordering.
    pub position: Option<i64>,
    /// A named active goal to put this goal ahead of.
    pub before: Option<String>,
    /// A trial monthly amount to leave unallocated, in cents.
    pub cushion: Option<i64>,
}

async fn context(scope: &Scope, reply_to: Option<i64>) -> Result<Option<Inquiry>> {
    let Some(message) = reply_to else { return Ok(None) };
    let Some(delivered) = turn::delivered(scope, message).await? else {
        return Ok(None);
    };
    match delivered.parts.as_slice() {
        [Part::Planning(Reply::Preview(target))] => get(scope, *target).await,
        [Part::Planning(Reply::Recorded { idea: Some(id), .. })] => {
            let cards = ledger::read(scope).await?.state.cards;
            Ok(cards
                .into_iter()
                .find(|c| c.rule.id == *id && c.rule.status == Stage::Idea && c.rule.fixed)
                .map(|c| Inquiry::Trip {
                    rule: c.rule,
                    cushion: None,
                }))
        }
        [Part::Planning(Reply::Recorded { option: Some(id), .. })] => {
            let value = db::query!("SELECT proposed FROM plan_options WHERE chat_id={scope.chat_id} AND id={id}")
                .scalar::<String>()
                .await?;
            value
                .map(|s| Ok(Inquiry::Compare(serde_json::from_str(&s)?)))
                .transpose()
        }
        _ => Ok(None),
    }
}

pub(super) fn update_trip(mut rule: Rule, q: &Question, previous: Option<i64>) -> Inquiry {
    let cushion = q.cushion.or(previous);
    rule.target = q.amount.or(rule.target);
    rule.deadline = q.deadline.clone().or(rule.deadline);
    rule.deposit = q.deposit.or(rule.deposit);
    rule.deposit_by = q.deposit_by.clone().or(rule.deposit_by);
    rule.travel_start = q.travel_start.clone().or(rule.travel_start);
    rule.travel_end = q.travel_end.clone().or(rule.travel_end);
    rule.status = Stage::Active;
    rule.fixed = true;
    trip(rule, cushion)
}

pub(super) fn trip(rule: Rule, cushion: Option<i64>) -> Inquiry {
    if rule.target.is_none() || rule.deadline.is_none() || rule.deposit.is_some() != rule.deposit_by.is_some() {
        Inquiry::Trip { rule, cushion }
    } else {
        Inquiry::Compare(Edit::Holiday { rule, cushion })
    }
}

pub(super) fn continued(old: Inquiry, q: &Question) -> Option<Inquiry> {
    match old {
        Inquiry::Buy {
            name,
            reservation,
            amount: quoted,
        } if matches!(q.ask, Ask::Afford | Ask::FollowUp | Ask::Bought) => {
            let amount = q.amount.or((q.ask == Ask::Bought).then_some(quoted))?;
            if q.ask == Ask::Bought {
                Some(Inquiry::Fact(Entry::Purchase {
                    name,
                    amount,
                    reservation,
                }))
            } else {
                Some(Inquiry::Buy {
                    name,
                    amount,
                    reservation,
                })
            }
        }
        Inquiry::Compare(Edit::Holiday { rule, cushion }) | Inquiry::Trip { rule, cushion }
            if matches!(q.ask, Ask::FollowUp | Ask::Holiday) =>
        {
            Some(update_trip(rule, q, cushion))
        }
        Inquiry::Compare(Edit::Fund { mut rule }) if q.ask == Ask::FollowUp => {
            rule.target = q.amount.or(rule.target);
            Some(Inquiry::Compare(Edit::Fund { rule }))
        }
        _ => None,
    }
}

pub(in crate::household) async fn follow_up(scope: &Scope, message: i64, amount: i64) -> Result<Option<ReplySpec>> {
    let Some(previous) = context(scope, Some(message)).await? else {
        return Ok(None);
    };
    if let Some(inquiry) = price_change(previous, amount) {
        return Ok(Some(preview(scope, 0, inquiry).await?));
    }
    Ok(None)
}

pub(super) fn price_change(previous: Inquiry, amount: i64) -> Option<Inquiry> {
    continued(previous, &new_price(amount))
}

pub(in crate::household) fn new_price(amount: i64) -> Question {
    Question {
        ask: Ask::FollowUp,
        name: None,
        amount: Some(amount),
        deposit: None,
        deposit_by: None,
        deadline: None,
        travel_start: None,
        travel_end: None,
        position: None,
        before: None,
        cushion: None,
    }
}

pub(in crate::household) async fn ask(
    scope: &Scope,
    index: i64,
    message: Option<i64>,
    q: &Question,
) -> Result<ReplySpec> {
    if q.ask == Ask::Summary {
        return reply(Reply::Board);
    }
    if q.ask == Ask::Replan {
        return comparison(scope, index, Edit::Replan).await;
    }
    if q.name.as_ref().is_some_and(|s| !name_ok(s))
        || q.amount.is_some_and(|v| !price(v))
        || q.deposit.is_some_and(|v| !price(v))
        || q.cushion.is_some_and(|v| !money(v))
        || q.before.as_ref().is_some_and(|s| !name_ok(s))
    {
        return reply(Reply::Details(
            "Please give a short name and a clear price in euros.".into(),
        ));
    }
    if let Some(previous) = context(scope, message).await?
        && q.name.as_ref().is_none_or(|name| match &previous {
            Inquiry::Buy { name: old, .. } => old.eq_ignore_ascii_case(name),
            Inquiry::Compare(Edit::Holiday { rule, .. } | Edit::Fund { rule }) | Inquiry::Trip { rule, .. } => {
                rule.name.eq_ignore_ascii_case(name)
            }
            _ => false,
        })
        && let Some(inquiry) = continued(previous, q)
    {
        return preview(scope, index, inquiry).await;
    }
    if q.ask == Ask::FollowUp {
        return ReplySpec::new(vec![Part::WhichPlan]);
    }
    let name = q.name.clone().unwrap_or_else(|| {
        if q.ask == Ask::Holiday {
            "Holiday".into()
        } else {
            "Purchase".into()
        }
    });
    let l = ledger::read(scope).await?;
    let card = l.state.cards.iter().find(|c| c.rule.name.eq_ignore_ascii_case(&name));
    let inquiry = match q.ask {
        Ask::Holiday => {
            let rule = card.map(|c| c.rule.clone()).unwrap_or_else(|| Rule {
                name,
                ..Rule::default()
            });
            if rule.minimum > 0 || rule.monthly > 0 {
                return reply(Reply::Details(
                    "Open the funded goal on /board to change its agreed rates.".into(),
                ));
            }
            update_trip(rule, q, None)
        }
        Ask::Order => {
            let Some(card) = card else {
                return ReplySpec::new(vec![Part::WhichPlan]);
            };
            let Some(edit) = reorder(&l.state, card, q.position, q.before.as_deref()) else {
                return reply(Reply::Details("Which active goal and position should I try?".into()));
            };
            Inquiry::Compare(edit)
        }
        Ask::Skip => {
            let Some(c) = card else {
                return ReplySpec::new(vec![Part::WhichPlan]);
            };
            Inquiry::Fact(Entry::Skip { goal: c.rule.id })
        }
        _ => {
            let Some(amount) = q.amount else {
                return reply(Reply::Details("What amount should I check in euros?".into()));
            };
            let mut matching = l.holds.iter().filter(|h| h.purpose.eq_ignore_ascii_case(&name));
            let reservation = matching.next().map(|h| h.id);
            if matching.next().is_some() && matches!(q.ask, Ask::Afford | Ask::Bought) {
                return reply(Reply::Details(
                    "There are multiple reservations with this name. Select one on /board.".into(),
                ));
            }
            match q.ask {
                Ask::Reserve => Inquiry::Compare(Edit::Hold { name, amount }),
                Ask::Bought => Inquiry::Fact(Entry::Purchase {
                    name,
                    amount,
                    reservation,
                }),
                Ask::Afford => Inquiry::Buy {
                    name,
                    amount,
                    reservation,
                },
                Ask::Paid | Ask::Refund => {
                    let Some(c) = card else {
                        return ReplySpec::new(vec![Part::WhichPlan]);
                    };
                    Inquiry::Fact(Entry::Payment {
                        goal: c.rule.id,
                        amount,
                        refund: q.ask == Ask::Refund,
                    })
                }
                _ => return Err(unavailable()),
            }
        }
    };
    preview(scope, index, inquiry).await
}

pub(super) fn reorder(state: &Snapshot, card: &Card, position: Option<i64>, before: Option<&str>) -> Option<Edit> {
    if card.rule.status != Stage::Active {
        return None;
    }
    let others: Vec<_> = state
        .cards
        .iter()
        .filter(|c| c.rule.status == Stage::Active && c.rule.id != card.rule.id)
        .collect();
    let index = match (position, before) {
        (Some(n), None) if n >= 1 && n <= others.len() as i64 + 1 => (n - 1) as usize,
        (None, Some(name)) => others.iter().position(|c| c.rule.name.eq_ignore_ascii_case(name))?,
        _ => return None,
    };
    let mut ids: Vec<_> = others.iter().map(|c| c.rule.id).collect();
    ids.insert(index, card.rule.id);
    Some(Edit::Order { ids })
}

// The original goal vocabulary still works after a household adopts the shared plan.
pub(in crate::household) async fn goal_request(
    scope: &Scope,
    index: i64,
    intent: &super::super::intake::Intent,
) -> Result<Option<ReplySpec>> {
    use super::super::{goals::Operation, intake::Intent};
    let (name, operation, amount, date, priority) = match intent {
        Intent::Goal {
            operation: Some(Operation::Save),
            ..
        } => return Ok(None),
        Intent::Goal {
            name,
            operation,
            amount,
            date,
            priority,
            ..
        } => (name, *operation, *amount, date, *priority),
        Intent::Scenario {
            purpose, amount, date, ..
        } if !purpose.is_empty() => (purpose, None, *amount, date, None),
        Intent::Deposit { name, amount, date, .. }
            if date
                .as_deref()
                .is_none_or(|d| amsterdam_now().is_ok_and(|now| d == now.date().to_string())) =>
        {
            (name, None, *amount, date, None)
        }
        _ => return Ok(None),
    };
    let l = ledger::read(scope).await?;
    if l.state.profile.is_none() {
        return Ok(None);
    }
    if operation == Some(Operation::Show) {
        return Ok(Some(reply(Reply::Board)?));
    }
    let card = l.state.cards.iter().find(|c| c.rule.name.eq_ignore_ascii_case(name));
    let clarify = || ReplySpec::new(vec![Part::WhichPlan]).map(Some);
    if matches!(intent, Intent::Deposit { .. }) {
        let (Some(c), Some(amount)) = (card, amount) else {
            return clarify();
        };
        return preview(
            scope,
            index,
            Inquiry::Fact(Entry::Deposit {
                goal: c.rule.id,
                amount,
                opening: false,
            }),
        )
        .await
        .map(Some);
    }
    if operation == Some(Operation::Reprioritise) {
        let Some(edit) = card.and_then(|c| reorder(&l.state, c, priority, None)) else {
            return clarify();
        };
        return comparison(scope, index, edit).await.map(Some);
    }
    let mut rule = card.map(|c| c.rule.clone()).unwrap_or_else(|| Rule {
        name: name.to_string(),
        ..Rule::default()
    });
    match operation {
        Some(Operation::Add) => {
            let Some(monthly) = amount else { return clarify() };
            rule.monthly = monthly;
            rule.status = Stage::Active;
            if date.is_some() {
                rule.deadline = date.clone();
            }
        }
        Some(Operation::Pause) if rule.status == Stage::Active => rule.status = Stage::Paused,
        Some(Operation::Resume) if rule.status == Stage::Paused => {
            rule.status = Stage::Active;
            if rule.fixed && rule.monthly == 0 {
                return comparison(scope, index, Edit::Holiday { rule, cushion: None })
                    .await
                    .map(Some);
            }
        }
        None if card.is_some() && (rule.travel_start.is_some() || rule.deposit.is_some() || rule.monthly == 0) => {
            rule.target = amount.or(rule.target);
            rule.deadline = date.clone().or(rule.deadline);
            rule.status = Stage::Active;
            rule.fixed = true;
            let inquiry = if rule.target.is_some() && rule.deadline.is_some() {
                Inquiry::Compare(Edit::Holiday { rule, cushion: None })
            } else {
                Inquiry::Trip { rule, cushion: None }
            };
            return preview(scope, index, inquiry).await.map(Some);
        }
        None if card.is_some() && (amount.is_some() || date.is_some()) => {
            rule.target = amount.or(rule.target);
            rule.deadline = date.clone().or(rule.deadline);
        }
        None => return Ok(Some(reply(Reply::Board)?)),
        _ => return clarify(),
    }
    comparison(scope, index, Edit::Fund { rule }).await.map(Some)
}
