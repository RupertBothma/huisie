mod google;
mod guest;
mod next;
mod preview;

use super::language::{Language, say};
use super::{
    Scope, budget, domain_now, goals,
    intake::{Change, Recipients},
    reminders, telegram,
    turn::{self, Action, DraftRef, Part, ReplySpec},
    worker::queue,
};
pub(crate) use google::check_access;
use google::{Google, Lookup, Write};
use laravel::{
    Result, db,
    time::{Timestamp, ToSpan, ZonedDateTime, civil::Date},
};
pub(super) use next::{next_in, next_message};
use preview::Stage;
pub(super) use preview::{Proposal, edit, instant, prepare, resolve, valid_fields};
use serde::{Deserialize, Serialize};

const ZONE: &str = "Europe/Amsterdam";

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Window {
    pub start: i64,
    pub end: i64,
}

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
pub enum Availability {
    Free,
    Busy(Option<Window>),
    Unknown,
}

#[derive(Clone, Debug, Serialize, Deserialize, db::FromRow)]
pub struct EventRef {
    pub google_id: String,
    pub operation: String,
    pub html_link: String,
    pub etag: String,
    pub start_at: i64,
    pub end_at: i64,
    pub title: String,
    pub place: Option<String>,
    pub notes: Option<String>,
    pub guests: Option<i64>,
}

#[derive(Serialize, Deserialize)]
pub(super) struct ReminderRequest {
    pub requester_id: i64,
    pub purpose: String,
    pub fixed_at: i64,
    pub recipients: Recipients,
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Reply {
    Preview { target: DraftRef },
    Question { target: DraftRef },
    Result { operation: i64 },
    Recovery { target: DraftRef, operation: i64 },
    NoPending,
    InvalidDetails,
}

#[derive(db::FromRow)]
struct Operation {
    id: i64,
    google_id: String,
    calendar_id: String,
    operation: String,
    proposal: String,
    state: String,
}

fn unavailable() -> laravel::Error {
    laravel::Error::msg("Calendar unavailable")
}

pub(super) fn local(instant: i64) -> Result<ZonedDateTime> {
    Ok(Timestamp::from_second(instant)?.in_tz(ZONE)?)
}

pub(super) async fn latest(calendar_id: &str, id: &str, operation: &str) -> Result<Option<EventRef>> {
    let google = Google::open().await?;
    if google.id != calendar_id {
        return Err(unavailable());
    }
    match google.get(id).await? {
        Lookup::Active(event) if event.operation == operation => Ok(Some(event)),
        Lookup::Cancelled(marker) if marker.as_deref().is_none_or(|value| value == operation) => Ok(None),
        _ => Err(unavailable()),
    }
}

fn next_midnight(start: &ZonedDateTime) -> Result<Timestamp> {
    Ok(start.date().tomorrow()?.at(0, 0, 0, 0).in_tz(ZONE)?.timestamp())
}

pub(super) async fn reminder_slot(instant: i64, event_start: i64) -> Availability {
    let Ok(midnight) = local(instant).and_then(|start| next_midnight(&start)) else {
        return Availability::Unknown;
    };
    let Ok(google) = Google::open().await else {
        return Availability::Unknown;
    };
    google
        .availability(
            Window {
                start: instant,
                end: (instant + 60).min(event_start).min(midnight.as_second()),
            },
            None,
        )
        .await
        .unwrap_or(Availability::Unknown)
}

pub(super) async fn travel_dates(scope: &Scope, from: &str, to: &str) -> Result<String> {
    Ok(travel_check(scope, from, to).await?.text)
}

pub(super) fn week(today: Date, next: bool) -> Result<(Date, Date)> {
    let sunday = today.checked_add((6 - today.weekday().to_monday_zero_offset()).days())?;
    if next {
        return Ok((sunday.tomorrow()?, sunday.checked_add(7.days())?));
    }
    Ok((today, sunday))
}

// An agenda describes the requested days. Only a trip comparison should look for alternative dates.
pub(super) async fn agenda(scope: &Scope, first: Date, last: Date, lang: Language) -> Result<String> {
    if last < first || !scope.is_current().await? {
        return Err(unavailable());
    }
    if last > first.checked_add(90.days())? {
        return Ok(lang
            .pick(
                "That’s more than three months. Which week should I check first?",
                "Dat is meer dan drie maanden. Welke week zal ik eerst bekijken?",
                "Dis meer as drie maande. Watter week moet ek eerste nagaan?",
            )
            .into());
    }
    let mut windows = vec![];
    let mut day = first;
    let now = domain_now();
    let today = local(now)?.date();
    while day <= last {
        let midnight = day.at(0, 0, 0, 0).in_tz(ZONE)?;
        windows.push(Window {
            start: if day == today {
                now
            } else {
                midnight.timestamp().as_second()
            },
            end: next_midnight(&midnight)?.as_second(),
        });
        day = day.tomorrow()?;
    }
    let guest = super::playground::enabled();
    let (busy, mut detail) = if guest {
        guest::check(&windows, first, last, lang).await?
    } else {
        (Google::open().await?.travel(&windows).await?, String::new())
    };
    if !scope.is_current().await? {
        return Err(unavailable());
    }
    let mut free = vec![];
    let rest = lang.pick("the rest of today", "de rest van vandaag", "die res van vandag");
    for (window, conflict) in windows.iter().zip(busy) {
        match conflict {
            None => {
                let date = local(window.start)?.date();
                free.push(if date == today {
                    rest.to_owned()
                } else {
                    lang.date(date, "%A")
                });
            }
            Some(at) if !guest => {
                let time = local(at)?;
                let day = lang.date(time.date(), "%a %-d %b");
                let hour = time.strftime("%H:%M");
                detail.push_str(&say!(
                    lang,
                    "\nBusy on {day} from {hour} (Amsterdam).",
                    "\nBezet op {day} vanaf {hour} (Amsterdam).",
                    "\nBesig op {day} vanaf {hour} (Amsterdam)."
                ));
            }
            Some(_) => (),
        }
    }

    let span = if first == last {
        lang.date(first, "%A %-d %b")
    } else {
        format!("{} – {}", lang.date(first, "%a %-d %b"), lang.date(last, "%a %-d %b"))
    };
    let summary = match free.as_slice() {
        [] => return Ok(detail.trim().to_owned()),
        _ if free.len() == windows.len() && first == today && first == last => lang
            .pick(
                "Nothing else planned today.",
                "Vandaag staat er verder niets gepland.",
                "Daar is niks verder vir vandag beplan nie.",
            )
            .into(),
        _ if free.len() == windows.len() && first == today => {
            let end = lang.date(last, "%A %-d %b");
            say!(
                lang,
                "Nothing else planned through {end}.",
                "Verder niets gepland tot en met {end}.",
                "Niks verder beplan tot en met {end} nie."
            )
        }
        _ if free.len() == windows.len() => say!(
            lang,
            "{span} looks clear on the family calendar.",
            "{span} lijkt vrij in de gezinsagenda.",
            "{span} lyk oop op die gesinskalender."
        ),
        _ if windows.len() > 7 => {
            let days = free.len();
            say!(
                lang,
                "{days} days look open · {span}.",
                "{days} dagen lijken vrij · {span}.",
                "{days} dae lyk oop · {span}."
            )
        }
        [one] if one == rest => lang
            .pick(
                "The rest of today is open.",
                "De rest van vandaag is vrij.",
                "Die res van vandag is oop.",
            )
            .into(),
        [one] => say!(lang, "{one} is open.", "{one} is vrij.", "{one} is oop."),
        _ => format!(
            "{} · {}",
            lang.pick("Open days", "Vrije dagen", "Oop dae"),
            free.join(", ")
        ),
    };
    Ok(format!("{summary}\n\n{}", detail.trim()).trim_end().to_owned())
}

pub(super) struct TravelCheck {
    pub text: String,
    pub clash: Option<String>,
    pub alternative: Option<(String, String)>,
}

pub(super) async fn travel_check(scope: &Scope, from: &str, to: &str) -> Result<TravelCheck> {
    let start = from.parse::<Date>()?;
    let end = to.parse::<Date>()?;
    if end < start || end > start.checked_add(90.days())? || !scope.is_current().await? {
        return Err(unavailable());
    }
    let mut windows = vec![];
    for offset in [0, 7, 14] {
        let first = start.checked_add(offset.days())?;
        let last = end.checked_add((offset + 1).days())?;
        windows.push(Window {
            start: instant(&first.to_string(), "00:00").ok_or_else(unavailable)?,
            end: instant(&last.to_string(), "00:00").ok_or_else(unavailable)?,
        });
    }
    let guest = super::playground::enabled();
    let (conflicts, detail) = if guest {
        guest::check(&windows, start, end, Language::English).await?
    } else {
        (Google::open().await?.travel(&windows).await?, String::new())
    };
    if !scope.is_current().await? {
        return Err(unavailable());
    }
    let Some(first) = conflicts[0] else {
        return Ok(TravelCheck {
            text: if guest && start == end {
                format!(
                    "{} looks clear on the family calendar.{detail}",
                    start.strftime("%A %-d %b")
                )
            } else {
                format!("No clash found on the family calendar, {from} to {to}.{detail}")
            },
            clash: None,
            alternative: None,
        });
    };
    let clash = local(first)?.date();
    let mut text = if guest {
        detail
    } else {
        format!("Busy on the family calendar on {clash}.")
    };
    let alternative = if let Some(i) = conflicts.iter().position(Option::is_none) {
        let offset = (i as i64 * 7).days();
        let range = (
            start.checked_add(offset)?.to_string(),
            end.checked_add(offset)?.to_string(),
        );
        if guest && start == end {
            text.push_str(&format!(
                "\n{} looks clear.",
                start.checked_add(offset)?.strftime("%A %-d %b")
            ));
        } else if guest {
            text.push_str(&format!(
                "\n{} to {} looks clear.",
                start.checked_add(offset)?.strftime("%-d %b"),
                end.checked_add(offset)?.strftime("%-d %b")
            ));
        } else {
            text.push_str(&format!(
                " {} to {} looks clear. Check the price and payment terms for those dates.",
                range.0, range.1
            ));
        }
        Some(range)
    } else {
        text.push_str(" The next two weekly alternatives also clash.");
        None
    };
    Ok(TravelCheck {
        text,
        clash: Some(clash.to_string()),
        alternative,
    })
}

// Private calendars expose only busy intervals. A name can resolve only on the fictional calendar.
pub(super) fn event_end(date: Date, phrase: &str) -> Option<String> {
    let start = only_event(date, Some(phrase))?;
    Some(local(start + 7200).ok()?.strftime("%H:%M").to_string())
}

pub(super) fn only_event(date: Date, phrase: Option<&str>) -> Option<i64> {
    if !super::playground::enabled() {
        return None;
    }
    let events = guest::events().ok()?;
    let mut matched = events.iter().filter_map(|(start, event)| {
        if local(*start).ok()?.date() != date {
            return None;
        }
        let title = event["summary"].as_str()?.to_lowercase();
        let name = title.split_once(' ').map_or(title.as_str(), |(_, name)| name);
        phrase.is_none_or(|s| s == title || s == name).then_some(*start)
    });
    let start = matched.next()?;
    if matched.next().is_some() {
        return None;
    }
    Some(start)
}

async fn busy(scope: &Scope, window: Window) -> Result<(Vec<(i64, i64)>, String)> {
    if !scope.is_current().await? {
        return Err(unavailable());
    }
    let Window { start, end } = window;
    let day = local(start)?;
    if end <= start || end > next_midnight(&day)?.as_second() {
        return Err(unavailable());
    }
    let mut detail = String::new();
    let result = if super::playground::enabled() {
        let events = guest::events()?;
        if let Some((at, event)) = events.iter().find(|(at, _)| *at < end && *at + 7200 > start) {
            let name = event["summary"].as_str().ok_or_else(unavailable)?;
            detail = format!(
                " · {name} {}–{}",
                local(*at)?.strftime("%H:%M"),
                local(at + 7200)?.strftime("%H:%M")
            );
        }
        let items = events.into_iter().map(|(_, event)| event).collect();
        Google::intervals(Some(ZONE), items, None)?
    } else {
        Google::open().await?.busy(window, None).await?
    };
    if !scope.is_current().await? {
        return Err(unavailable());
    }
    Ok((result, detail))
}

// Return the earliest fit, or the longest shorter opening inside the hard deadline.
pub(super) async fn opening(scope: &Scope, window: Window, duration: i64) -> Result<Option<Window>> {
    let (intervals, _) = busy(scope, window).await?;
    let mut at = window.start;
    let mut best = None;
    for (from, to) in intervals.into_iter().chain([(window.end, window.end)]) {
        let end = from.min(window.end).div_euclid(60) * 60;
        if end > at && best.is_none_or(|b: Window| end - at > b.end - b.start) {
            best = Some(Window {
                start: at,
                end: end.min(at + duration),
            });
            if end - at >= duration {
                break;
            }
        }
        at = at.max((to + 59).div_euclid(60) * 60);
        if at >= window.end {
            break;
        }
    }
    Ok(best)
}

pub(super) async fn check_time(
    scope: &Scope,
    date: &str,
    from: &str,
    to: Option<&str>,
    latest: Option<i64>,
    lang: Language,
) -> Result<(String, bool)> {
    let start = instant(date, from).ok_or_else(unavailable)?;
    let end = match to {
        Some(until) => instant(date, until).ok_or_else(unavailable)?,
        // A time without a duration asks about that minute only.
        None => start + 60,
    };
    let window = Window { start, end };
    let day = local(start)?;
    let (intervals, detail) = busy(scope, window).await?;
    let result = Google::first_gap(window, next_midnight(&local(window.start)?)?, intervals)?;
    let when = format!(
        "{} · {from}{}",
        lang.date(day.date(), "%A %-d %b"),
        to.map(|v| format!("–{v}")).unwrap_or_default()
    );
    match result {
        Availability::Unknown => Err(unavailable()),
        Availability::Free => Ok((
            say!(
                lang,
                "{when} looks clear on the family calendar.",
                "{when} lijkt vrij in de gezinsagenda.",
                "{when} lyk oop op die gesinskalender."
            ),
            true,
        )),
        Availability::Busy(alternative) => {
            let mut answer = say!(
                lang,
                "{when} clashes{detail}.",
                "{when} is bezet{detail}.",
                "{when} is besig{detail}."
            );
            if to.is_some()
                && let Some(later) = alternative.filter(|s| latest.is_none_or(|t| s.end <= t))
                && local(later.start)?.offset() == local(later.end)?.offset()
                && [later.start, later.end].iter().all(|t| {
                    local(*t)
                        .ok()
                        .is_some_and(|v| instant(date, &v.strftime("%H:%M").to_string()) == Some(*t))
                })
            {
                let hours = format!(
                    "{}–{}",
                    local(later.start)?.strftime("%H:%M"),
                    local(later.end)?.strftime("%H:%M")
                );
                answer.push_str(&say!(
                    lang,
                    " The next opening is {hours}.",
                    " De eerstvolgende vrije plek is {hours}.",
                    " Die volgende opening is {hours}."
                ));
            }
            Ok((answer, false))
        }
    }
}

pub async fn find_slots(scope: &Scope, window: Window) -> Result<Availability> {
    if !scope.is_current().await? || telegram::verify_group().await? != Some(scope.access_epoch) {
        return Err(unavailable());
    }
    let Ok(google) = Google::open().await else {
        return Ok(Availability::Unknown);
    };
    let availability = google.availability(window, None).await.unwrap_or(Availability::Unknown);
    if !scope.is_current().await? {
        return Err(unavailable());
    }
    Ok(availability)
}

impl Reply {
    fn spec(self) -> Result<ReplySpec> {
        ReplySpec::new(vec![Part::Calendar(self)])
    }
}

pub(super) async fn recovery(scope: &Scope, inbox: Option<i64>) -> Result<Vec<ReplySpec>> {
    let rows = db::query!(
        "SELECT o.id FROM event_operations o JOIN inbox i ON i.id=o.inbox_id AND i.chat_id=o.chat_id
         WHERE o.chat_id={scope.chat_id} AND o.state IN ('pending','uncertain')
           AND (i.id={inbox} OR ({inbox} IS NULL AND i.state='done')) ORDER BY o.id LIMIT 10"
    )
    .select()
    .await?;
    let mut replies = Vec::new();
    for row in rows {
        let operation: i64 = row.try_get("id")?;
        if let Some(target) = turn::draft(scope, operation, turn::Purpose::Event, &operation).await? {
            replies.push(Reply::Recovery { target, operation }.spec()?);
        }
    }
    if replies.is_empty() && inbox.is_none() {
        replies.push(Reply::NoPending.spec()?);
    }
    Ok(replies)
}

pub(super) async fn reserve(scope: &Scope, target: DraftRef, action: Action) -> Result<Option<i64>> {
    turn::consume(scope, target, action, async || {
        let draft = db::query!(
            "SELECT payload,reply_message_id FROM drafts WHERE chat_id={scope.chat_id} AND id={target.id} AND version={target.version}
               AND status='consumed'"
        )
        .select_one()
        .await?
        .ok_or_else(unavailable)?;
        let payload = draft.try_get::<String>("payload")?;
        if let Action::ReconcileEvent(id) = action {
            if payload != id.to_string() {
                return Err(unavailable());
            }
            db::query!(
                "UPDATE event_operations SET inbox_id={scope.update_id} WHERE chat_id={scope.chat_id} AND id={id}
                   AND state IN ('pending','uncertain') AND EXISTS (
                      SELECT 1 FROM inbox WHERE chat_id={scope.chat_id}
                        AND id=event_operations.inbox_id AND state='done')"
            )
            .update()
            .await?;
            return Ok((id, vec![]));
        }
        let mut plan: Proposal = serde_json::from_str(&payload)?;
        let linked_meeting = plan.inquiry.is_some();
        if linked_meeting {
            // A later reply can revise or consume the comparison while reusing the event draft.
            let message = draft.try_get::<i64>("reply_message_id")?;
            plan.inquiry = goals::link(scope, message).await?.map(|link| link.target);
        }
        match action {
            Action::ChangeEvent => return plan.begin_edit(scope).await,
            Action::EventOnly if matches!(plan.stage, Stage::Ready { .. }) => plan.reminder = None,
            Action::AddBoth if matches!(plan.stage, Stage::Ready { .. }) && plan.reminder.is_some() => {}
            Action::RecheckEvent if matches!(plan.stage, Stage::Unknown) => {}
            Action::RecheckEvent if linked_meeting && let Stage::Ready { window, .. } = plan.stage => {
                plan.next_slot(window)?;
            }
            _ => return Err(unavailable()),
        }
        let google_id = match &plan.previous {
            Some(old) => old.google_id.clone(),
            None => plan
                .insert_id
                .get_or_insert_with(|| laravel::str::uuid().simple().to_string())
                .clone(),
        };
        let proposal = serde_json::to_string(&plan)?;
        let action = serde_json::to_string(&action)?;
        let operation = laravel::str::uuid().simple().to_string();
        let id = db::query!(
            "INSERT INTO event_operations(chat_id,draft_id,version,action,inbox_id,
                                          calendar_id,google_id,operation,proposal,state)
             VALUES ({scope.chat_id},{target.id},{target.version},{action},{scope.update_id},{plan.calendar_id},
                     {google_id},{operation},{proposal},'pending') RETURNING id"
        )
        .insert_returning_id()
        .await?
        .ok_or_else(unavailable)?;
        Ok((id, vec![]))
    })
    .await
}

pub async fn save_event(scope: &Scope, draft_id: i64) -> Result<EventRef> {
    let target = budget::bound(scope, Action::EventOnly, draft_id).await?;
    let id = db::transaction(async |_| {
        if turn::leased_callback(scope, None).await? != Some((target, Action::EventOnly)) {
            return Ok(None);
        }
        reserve(scope, target, Action::EventOnly).await
    })
    .await?;
    if let Some(id) = id {
        resume(scope, id, Action::EventOnly).await?;
    }
    // A completed booking remains readable after its tap has been consumed and cleared.
    let action = serde_json::to_string(&Action::EventOnly)?;
    db::query!(
        "SELECT e.* FROM events e JOIN event_operations o ON o.chat_id=e.chat_id AND o.google_id=e.google_id
           AND o.calendar_id=e.calendar_id
         WHERE e.chat_id={scope.chat_id} AND o.draft_id={draft_id} AND o.version={target.version}
           AND o.action={action} AND o.state='saved'"
    )
    .select_one_as::<EventRef>()
    .await?
    .ok_or_else(unavailable)
}

// An inbox lease owns reconciliation. The original tap already reserved the operation in SQLite.
pub(super) async fn resume(scope: &Scope, id: i64, action: Action) -> Result<()> {
    let Some(mut op) = db::query!(
        "SELECT o.* FROM event_operations o JOIN inbox i ON i.chat_id=o.chat_id AND i.id=o.inbox_id
         WHERE o.chat_id={scope.chat_id} AND o.id={id} AND o.inbox_id={scope.update_id}
           AND i.access_epoch={scope.access_epoch} AND i.actor_id={scope.actor_id}
           AND o.state IN ('pending','uncertain')"
    )
    .select_one_as::<Operation>()
    .await?
    else {
        return Ok(());
    };
    if !scope.is_current().await? {
        return Ok(());
    }
    let mut plan: Proposal = serde_json::from_str(&op.proposal)?;
    let Stage::Ready { window, .. } = plan.stage else {
        plan.check(scope).await?;
        return finish(scope, &op, &plan, Outcome::Reopen).await;
    };
    let google = Google::open().await?;
    if google.id != op.calendar_id {
        return Err(unavailable());
    }
    if op.state == "uncertain" || plan.previous.is_some() {
        match reconcile(&google, &op, &plan).await? {
            Some(Outcome::Reopen) => {
                plan.check(scope).await?;
                return finish(scope, &op, &plan, Outcome::Reopen).await;
            }
            Some(outcome) => return finish(scope, &op, &plan, outcome).await,
            None => {}
        }
    }
    if matches!(action, Action::ReconcileEvent(_))
        || (plan.change != Change::Cancel
            && (window.start <= domain_now() || plan.validate_reminder(window.start).is_err()))
    {
        plan.check(scope).await?;
        return finish(scope, &op, &plan, Outcome::Reopen).await;
    }
    plan.refresh(&google, window).await;
    if !matches!(plan.stage, Stage::Ready { alternative: false, .. }) {
        return finish(scope, &op, &plan, Outcome::Reopen).await;
    }
    if telegram::verify_group().await? != Some(scope.access_epoch) {
        return Ok(());
    }
    let ready = db::transaction(async |tx| {
        if !scope.is_current().await? {
            return Ok(false);
        }
        let changed = db::query!(
            tx,
            "UPDATE event_operations SET state='uncertain' WHERE chat_id={scope.chat_id} AND id={op.id}
                AND inbox_id={scope.update_id} AND state={op.state}"
        )
        .update()
        .await?;
        Ok(changed == 1)
    })
    .await?;
    if !ready {
        return Ok(());
    }
    op.state = "uncertain".into();
    let outcome = match google.write(&op, &plan, window).await? {
        Write::Saved(event) => Outcome::Saved(event),
        Write::Cancelled => Outcome::Cancelled,
        Write::Rejected => Outcome::Failed,
        Write::Stale => {
            plan.check(scope).await?;
            Outcome::Reopen
        }
        Write::Unknown => {
            let outcome = reconcile(&google, &op, &plan).await?.ok_or_else(unavailable)?;
            if matches!(outcome, Outcome::Reopen) {
                plan.check(scope).await?;
            }
            outcome
        }
    };
    finish(scope, &op, &plan, outcome).await
}

enum Outcome {
    Saved(EventRef),
    Cancelled,
    Failed,
    Reopen,
}

// None permits a retry only after confirming absence or the exact unchanged prior version.
async fn reconcile(google: &Google, op: &Operation, plan: &Proposal) -> Result<Option<Outcome>> {
    let lookup = google.get(&op.google_id).await?;
    Ok(match (lookup, &plan.previous) {
        (Lookup::Active(event), _) if event.operation == op.operation && plan.change != Change::Cancel => {
            Some(Outcome::Saved(event))
        }
        (Lookup::Active(event), Some(old)) if event.operation == old.operation => {
            (event.etag != old.etag).then_some(Outcome::Reopen)
        }
        // Google may retain only the ID on a tombstone. Reject any conflicting marker.
        (Lookup::Cancelled(marker), Some(old))
            if plan.change == Change::Cancel && marker.as_deref().is_none_or(|value| value == old.operation) =>
        {
            Some(Outcome::Cancelled)
        }
        (Lookup::Missing, None) => None,
        (Lookup::Missing, Some(_)) if plan.change == Change::Cancel && op.state == "uncertain" => {
            Some(Outcome::Cancelled)
        }
        _ => Some(Outcome::Failed),
    })
}

async fn finish(scope: &Scope, op: &Operation, plan: &Proposal, outcome: Outcome) -> Result<()> {
    let preparation = match &outcome {
        Outcome::Saved(event) if plan.change == Change::Add => {
            Box::pin(reminders::prepare(
                scope,
                event,
                plan.reminder_request().map_err(|_| unavailable())?,
            ))
            .await?
        }
        _ => None,
    };
    db::transaction(async |tx| {
        if !scope.is_current().await? {
            return Ok(());
        }
        let state = match outcome {
            Outcome::Saved(_) | Outcome::Cancelled => "saved",
            Outcome::Failed => "failed",
            Outcome::Reopen => "superseded",
        };
        let advanced = db::query!(
            tx,
            "UPDATE event_operations SET state={state},proposal=NULL WHERE chat_id={scope.chat_id} AND id={op.id}
               AND inbox_id={scope.update_id} AND state IN ('pending','uncertain')"
        )
        .update()
        .await?;
        if advanced != 1 {
            return Ok(());
        }
        let mut reply = Reply::Result { operation: op.id }.spec()?;
        match outcome {
            Outcome::Reopen => reply = plan.draft(scope, 0).await?.1,
            Outcome::Saved(event) => {
                let id = store(scope, op, plan, &event).await?;
                if plan.change == Change::Move {
                    reminders::reconcile(scope.chat_id, id, domain_now(), None).await?;
                }
                if let Some(inquiry) = plan.inquiry
                    && let Some(part) = goals::after_meeting(scope, inquiry, false).await?
                {
                    reply.parts.push(part);
                }
                if let Some(preparation) = preparation
                    && let Some(part) = Box::pin(reminders::after_booking(scope, id, preparation)).await?
                {
                    reply.parts.push(part);
                }
            }
            Outcome::Cancelled => {
                let old = plan.previous.as_ref().ok_or_else(unavailable)?;
                let changed = db::query!(
                    tx,
                    "UPDATE events SET status='cancelled',revision=revision+1,reminder_request=NULL
                       WHERE chat_id={scope.chat_id} AND calendar_id={op.calendar_id}
                         AND google_id={op.google_id} AND operation={old.operation} RETURNING id"
                )
                .update_returning()
                .await?
                .ok_or_else(unavailable)?;
                reminders::reconcile(scope.chat_id, changed.try_get("id")?, domain_now(), None).await?;
            }
            Outcome::Failed => {}
        }
        queue(scope, &format!("event:{}", op.id), &[reply]).await
    })
    .await
}

async fn store(scope: &Scope, op: &Operation, plan: &Proposal, event: &EventRef) -> Result<i64> {
    let request = plan
        .reminder_request()
        .map_err(|_| unavailable())?
        .map(|r| serde_json::to_string(&r))
        .transpose()?;
    let old = plan.previous.as_ref().map(|e| e.operation.as_str());
    let saved = db::query!(
        "INSERT INTO events(chat_id,calendar_id,google_id,operation,html_link,etag,
                            start_at,end_at,title,place,notes,guests,status,reminder_request)
         VALUES({scope.chat_id},{op.calendar_id},{op.google_id},{op.operation},{event.html_link},{event.etag},
                {event.start_at},{event.end_at},{event.title},{event.place},{event.notes},
                {event.guests},'active',{request})
         ON CONFLICT(calendar_id,google_id) DO UPDATE SET
            operation=excluded.operation,html_link=excluded.html_link,etag=excluded.etag,
            start_at=excluded.start_at,end_at=excluded.end_at,title=excluded.title,
            place=excluded.place,notes=excluded.notes,guests=excluded.guests,revision=revision+1
         WHERE events.chat_id={scope.chat_id} AND events.operation={old} AND status='active'
         RETURNING id"
    )
    .insert_returning_id()
    .await?;
    saved.ok_or_else(unavailable)
}
