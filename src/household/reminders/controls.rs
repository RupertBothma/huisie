use super::{Availability, Event, EventRef, Reminder, calendar, event, local, refresh, reminder, stale};
use crate::household::{
    Scope,
    calendar::ReminderRequest,
    domain_now,
    intake::{self, Intent, Recipients},
    memory, telegram,
    turn::{self, Button, DraftRef, Part, ReplySpec},
    wall_now, worker,
};
use laravel::{Result, db};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Accept,
    Retry,
    Change,
    OtherTime,
    Before(i64),
    Recipient(Option<i64>),
    Quiet(bool),
    Take,
    Done {
        id: i64,
        occurrence: i64,
        owner: Option<i64>,
    },
    Snooze,
}

#[derive(Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Reply {
    Menu { target: DraftRef },
    Edit { target: DraftRef },
    Due { id: i64, occurrence: i64, revision: i64 },
    Done { id: i64 },
}

#[derive(Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
enum Mode {
    Suggestion,
    Retry,
    Alternative,
    Options,
    Edit,
    Active,
}

#[derive(Serialize, Deserialize)]
pub(in crate::household) struct Plan {
    event_id: Option<i64>,
    event_revision: i64,
    current: Option<(i64, i64)>,
    source: Option<(i64, i64)>,
    requester_id: i64,
    recipient_id: Option<i64>,
    purpose: String,
    due_at: i64,
    lead_minutes: Option<i64>,
    quiet_start: Option<i64>,
    quiet_end: Option<i64>,
    mode: Mode,
}

impl Plan {
    fn from_reminder(r: &Reminder) -> Self {
        Self {
            event_id: r.event_id,
            event_revision: r.event_revision,
            current: Some((r.id, r.revision)),
            source: None,
            requester_id: r.requester_id,
            recipient_id: r.recipient_id,
            purpose: r.purpose.clone(),
            due_at: r.due_at,
            lead_minutes: r.lead_minutes,
            quiet_start: r.quiet_start,
            quiet_end: r.quiet_end,
            mode: Mode::Active,
        }
    }

    fn alternative(&mut self, instant: Option<i64>, start: i64) {
        self.mode = Mode::Alternative;
        self.lead_minutes = None;
        self.due_at = instant.filter(|time| *time < start).unwrap_or(start);
    }

    // A scheduled delivery may be days after the original inbox lease. It gets fresh, message-bound controls.
    async fn draft(&self, scope: &Scope) -> Result<DraftRef> {
        let until = wall_now() + 86_400;
        let payload = serde_json::to_string(self)?;
        let note = self.source.map(|s| s.0);
        let version = self.source.map(|s| s.1);
        let id = db::query!(
            "INSERT INTO drafts(chat_id,update_id,request_index,actor_id,access_epoch,purpose,
            payload,note_id,note_version,expires_at)
            SELECT {scope.chat_id},{scope.update_id},MIN(-1000,COALESCE(MIN(request_index),0)-1),
                {scope.actor_id},{scope.access_epoch},'reminder',{payload},{note},{version},{until}
            FROM drafts WHERE chat_id={scope.chat_id} AND update_id={scope.update_id} RETURNING id"
        )
        .insert_returning_id()
        .await?
        .ok_or_else(stale)?;
        Ok(DraftRef { id, version: 1 })
    }

    async fn menu(&self, scope: &Scope) -> Result<Part> {
        let target = self.draft(scope).await?;
        Ok(Part::Reminder(if self.mode == Mode::Edit {
            Reply::Edit { target }
        } else {
            Reply::Menu { target }
        }))
    }

    async fn schedule(&self, scope: &Scope, e: Option<&Event>) -> Result<i64> {
        if self.due_at <= domain_now() || e.is_some_and(|e| self.due_at >= e.start_at) {
            return Err(stale());
        }
        let fixed = self
            .lead_minutes
            .is_none()
            .then(|| local(self.due_at).map(|d| d.strftime("%F %H:%M").to_string()))
            .transpose()?;
        if let Some((id, revision)) = self.current {
            let changed = db::query!(
                "UPDATE reminders SET status='pending',recipient_id={self.recipient_id},
                quiet_start={self.quiet_start},quiet_end={self.quiet_end},lead_minutes={self.lead_minutes},
                fixed_local={fixed},due_at={self.due_at},revision=revision+1,occurrence=occurrence+1
                WHERE chat_id={scope.chat_id} AND id={id} AND revision={revision}
                AND status IN ('pending','review','sent')"
            )
            .update()
            .await?;
            if changed != 1 {
                return Err(stale());
            }
            retire(scope.chat_id, id).await?;
            return Ok(id);
        }
        let etag = e.map(|e| e.etag.as_str());
        let id = db::query!(
            "INSERT INTO reminders(chat_id,event_id,etag,update_id,partner_a,partner_b,requester_id,
                 recipient_id,purpose,fixed_local,lead_minutes,due_at,quiet_start,quiet_end)
             SELECT chat_id,{self.event_id},{etag},{scope.update_id},partner_a,partner_b,{self.requester_id},
                 {self.recipient_id},{self.purpose},{fixed},{self.lead_minutes},{self.due_at},
                 {self.quiet_start},{self.quiet_end}
             FROM household WHERE chat_id={scope.chat_id} AND access_epoch={scope.access_epoch}
                 AND proof_a=1 AND proof_b=1 RETURNING id"
        )
        .insert_returning_id()
        .await?
        .ok_or_else(stale)?;
        db::query!("UPDATE events SET reminder_request=NULL WHERE chat_id={scope.chat_id} AND id={self.event_id}")
            .update()
            .await?;
        Ok(id)
    }
}

pub(super) async fn retire(chat: i64, id: i64) -> Result<()> {
    // A confirmed Telegram retry deadline applies to the reminder across revisions.
    db::query!(
        "UPDATE effects SET state='superseded',
        lease_until=CASE WHEN state='new' THEN lease_until END
        WHERE chat_id={chat} AND reminder_id={id} AND state IN ('new','leased')"
    )
    .update()
    .await?;
    Ok(())
}

pub(in crate::household) async fn source(
    scope: &Scope,
    title: &str,
    guests: Option<i64>,
) -> Result<Option<memory::Evidence>> {
    let Some(guests) = guests else { return Ok(None) };
    if !title
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .any(|s| matches!(s, "dinner" | "ete" | "aandete" | "avondeten" | "diner"))
    {
        return Ok(None);
    }
    let consent = db::query!(
        "SELECT 1 FROM household WHERE chat_id={scope.chat_id} AND access_epoch={scope.access_epoch}
        AND opt_in_a=1 AND opt_in_b=1 AND proof_a=1 AND proof_b=1"
    )
    .scalar::<i64>()
    .await?;
    if consent.is_none() {
        return Ok(None);
    }
    memory::bread_source(scope, guests).await
}

pub(in crate::household) async fn prepare(
    scope: &Scope,
    e: &EventRef,
    request: Option<ReminderRequest>,
) -> Result<Option<Plan>> {
    let [a, b] = ReplySpec::new(vec![])?.recipients;
    let (request, source) = if let Some(request) = request {
        (request, None)
    } else {
        let Some(hit) = source(scope, &e.title, e.guests).await? else {
            return Ok(None);
        };
        let day = local(e.start_at)?.date().yesterday()?;
        let fixed_at = day.at(17, 0, 0, 0).in_tz("Europe/Amsterdam")?.timestamp().as_second();
        (
            ReminderRequest {
                requester_id: scope.actor_id,
                purpose: "start the dough".into(),
                fixed_at,
                recipients: Recipients::Both,
            },
            Some((hit.id, hit.version)),
        )
    };
    if request.fixed_at <= domain_now() || request.fixed_at >= e.start_at || ![a, b].contains(&request.requester_id) {
        return Ok(None);
    }
    let recipient_id = recipient_for(request.requester_id, request.recipients)?;
    let mut plan = Plan {
        event_id: None,
        event_revision: 1,
        current: None,
        source,
        requester_id: request.requester_id,
        recipient_id,
        purpose: request.purpose,
        due_at: request.fixed_at,
        lead_minutes: None,
        quiet_start: None,
        quiet_end: None,
        mode: Mode::Suggestion,
    };
    match calendar::reminder_slot(plan.due_at, e.start_at).await {
        Availability::Busy(alternative) => plan.alternative(alternative.map(|w| w.start), e.start_at),
        Availability::Unknown if source.is_none() => plan.mode = Mode::Retry,
        Availability::Unknown => return Ok(None),
        Availability::Free => {}
    }
    Ok(Some(plan))
}

pub(in crate::household) async fn after_booking(scope: &Scope, id: i64, mut plan: Plan) -> Result<Option<Part>> {
    plan.event_id = Some(id);
    let e = event(scope.chat_id, id).await?.ok_or_else(stale)?;
    if let Some(note) = plan.source {
        // Forget or an opt-out can commit while Google is checking the proposed time.
        if source(scope, &e.title, e.guests).await?.map(|s| (s.id, s.version)) != Some(note) {
            return Ok(None);
        }
    } else if plan.mode == Mode::Suggestion {
        // A reminder failure must not roll back an already confirmed Google booking.
        match db::transaction(async |_| plan.schedule(scope, Some(&e)).await).await {
            Ok(id) => return active(scope, id).await.map(Some),
            Err(_) => plan.mode = Mode::Retry,
        }
    }
    plan.menu(scope).await.map(Some)
}

async fn active(scope: &Scope, id: i64) -> Result<Part> {
    let r = reminder(scope.chat_id, id).await?.ok_or_else(stale)?;
    Plan::from_reminder(&r).menu(scope).await
}

// Failed accepts and retries return the draft ID. Only a reminder created by that callback proves acceptance.
pub(in crate::household) async fn review_correction(scope: &Scope, note: &memory::Evidence) -> Result<Option<Part>> {
    let accept = serde_json::to_string(&turn::Action::Reminder(Action::Accept))?;
    let retry = serde_json::to_string(&turn::Action::Reminder(Action::Retry))?;
    let now = domain_now();
    let Some(id) = db::query!(
        "SELECT r.id FROM drafts d JOIN confirmations c
           ON c.chat_id=d.chat_id AND c.draft_id=d.id AND c.version=d.version AND c.action IN ({accept},{retry})
         JOIN effects f ON f.chat_id=d.chat_id AND f.access_epoch=d.access_epoch AND f.actor_id=c.actor_id
           AND f.operation_key=printf('confirmation:%d:%d:0',d.id,d.version)
         JOIN reminders r ON r.chat_id=c.chat_id AND r.id=c.result_id AND r.update_id=f.update_id
         WHERE d.chat_id={scope.chat_id} AND d.access_epoch={scope.access_epoch} AND d.purpose='reminder'
           AND d.status='consumed' AND d.note_id={note.id} AND d.note_version<{note.version}
           AND r.status='pending' AND r.occurrence=1 AND r.due_at>{now} AND r.event_id IS NOT NULL
         ORDER BY r.due_at,r.id LIMIT 1"
    )
    .scalar()
    .await?
    else {
        return Ok(None);
    };
    let Some(r) = reminder(scope.chat_id, id).await? else {
        return Ok(None);
    };
    let Some(e) = event(scope.chat_id, r.event_id.ok_or_else(stale)?).await? else {
        return Ok(None);
    };
    if source(scope, &e.title, e.guests)
        .await?
        .is_none_or(|hit| hit.id != note.id || hit.version != note.version)
    {
        return Ok(None);
    }
    let mut plan = Plan::from_reminder(&r);
    plan.source = Some((note.id, note.version));
    plan.menu(scope).await.map(Some)
}

pub(super) async fn delivery_menu(scope: &Scope, r: &Reminder) -> Result<DraftRef> {
    Plan::from_reminder(r).draft(scope).await
}

pub(super) async fn ask_again(r: &Reminder, alternative: Option<i64>) -> Result<()> {
    let epoch = db::query!("SELECT access_epoch FROM household WHERE chat_id={r.chat_id}")
        .scalar()
        .await?
        .ok_or_else(stale)?;
    let scope = r.scope(epoch);
    let mut plan = Plan::from_reminder(r);
    if r.status == "pending" {
        db::query!(
            "UPDATE reminders SET status='review',revision=revision+1 WHERE chat_id={r.chat_id}
            AND id={r.id} AND revision={r.revision} AND status='pending'"
        )
        .update()
        .await?;
        plan.current = Some((r.id, r.revision + 1));
        retire(r.chat_id, r.id).await?;
    }
    plan.alternative(alternative, r.start_at);
    let part = plan.menu(&scope).await?;
    worker::queue(
        &scope,
        &format!("review-reminder:{}:{}", r.id, r.revision),
        &[ReplySpec::new(vec![part])?],
    )
    .await
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Stored {
    Plan(Plan),
    Intake(Intent),
}

async fn pending(scope: &Scope, target: DraftRef, retrying: bool) -> Result<Option<(Plan, Option<Event>)>> {
    let now = wall_now();
    let data = db::query!(
        "SELECT payload,actor_id FROM drafts WHERE chat_id={scope.chat_id} AND id={target.id}
        AND version={target.version} AND purpose='reminder' AND status='pending' AND expires_at>{now}
        AND access_epoch={scope.access_epoch}"
    )
    .select_one()
    .await?;
    let Some(data) = data else { return Ok(None) };
    let mut plan = match serde_json::from_str::<Stored>(&data.try_get::<String>("payload")?)? {
        Stored::Plan(plan) => plan,
        Stored::Intake(Intent::Reminder {
            purpose,
            date: Some(day),
            local_time: Some(time),
            for_event: None,
            recipients,
            checks,
        }) if checks.uncertain.is_empty() => {
            let requester_id = data.try_get("actor_id")?;
            Plan {
                event_id: None,
                event_revision: 0,
                current: None,
                source: None,
                requester_id,
                recipient_id: recipient_for(requester_id, recipients.unwrap_or(Recipients::Both))?,
                purpose,
                due_at: calendar::instant(&day, &time).ok_or_else(stale)?,
                lead_minutes: None,
                quiet_start: None,
                quiet_end: None,
                mode: Mode::Suggestion,
            }
        }
        _ => return Ok(None),
    };
    let e = if let Some(id) = plan.event_id {
        // Only a signed reminder-only Retry can reopen a changed booking. It cannot
        // approve the new revision or reuse a sourced suggestion.
        let reopen = retrying && plan.mode == Mode::Retry && plan.current.is_none() && plan.source.is_none();
        let Some(e) = event(scope.chat_id, id)
            .await?
            .filter(|e| e.revision == plan.event_revision || reopen)
        else {
            return Ok(None);
        };
        Some(e)
    } else {
        None
    };
    if let Some((id, revision)) = plan.current {
        let Some(r) = reminder(scope.chat_id, id).await? else {
            return Ok(None);
        };
        if r.revision != revision
            || r.event_id != plan.event_id
            || !matches!(r.status.as_str(), "pending" | "sent" | "review")
        {
            return Ok(None);
        }
        // A delivered task menu may predate the claimed-recipient migration.
        if plan.mode == Mode::Active {
            plan.recipient_id = r.recipient_id;
        }
    }
    if let Some(e) = &e {
        if let Some(note) = plan.source {
            if source(scope, &e.title, e.guests).await?.map(|s| (s.id, s.version)) != Some(note) {
                return Ok(None);
            }
        } else if plan.current.is_none() && e.reminder_request.is_none() {
            return Ok(None);
        }
    }
    Ok(Some((plan, e)))
}

fn minute(value: &str) -> Option<i64> {
    let time = value.parse::<laravel::time::civil::Time>().ok()?;
    intake::valid_time(value).then_some(i64::from(time.hour()) * 60 + i64::from(time.minute()))
}

pub(in crate::household) async fn edit(scope: &Scope, target: DraftRef, text: &str) -> Result<()> {
    db::transaction(async |tx| {
        if !scope.is_current().await? {
            return Ok(());
        }
        let Some((mut plan, event)) = pending(scope, target, false).await? else {
            return Ok(());
        };
        if plan.mode != Mode::Edit {
            return Ok(());
        }
        let now = domain_now();
        let fields = text.split_whitespace().collect::<Vec<_>>();
        match fields.as_slice() {
            ["at", day, time]
                if intake::valid_date(day)
                    && intake::valid_time(time)
                    && let Some(due) = calendar::instant(day, time)
                    && due > now
                    && event.as_ref().is_none_or(|e| due < e.start_at) =>
            {
                plan.due_at = due;
                plan.lead_minutes = None;
                plan.mode = Mode::Options;
            }
            ["before", value]
                if let Some(e) = event
                    && let Ok(minutes) = value.parse::<i64>()
                    && minutes > 0
                    && minutes <= (e.start_at - now - 1) / 60 =>
            {
                plan.lead_minutes = Some(minutes);
                plan.due_at = e.start_at - minutes * 60;
                plan.mode = Mode::Options;
            }
            ["quiet", range]
                if let Some((a, b)) = range.split_once(['-', '–'])
                    && let (Some(from), Some(to)) = (minute(a), minute(b))
                    && from != to =>
            {
                plan.quiet_start = Some(from);
                plan.quiet_end = Some(to);
                plan.mode = Mode::Options;
            }
            _ => {}
        }
        let changed = db::query!(
            tx,
            "UPDATE drafts SET status='superseded',payload=NULL
            WHERE chat_id={scope.chat_id} AND id={target.id} AND version={target.version}
            AND actor_id={scope.actor_id} AND status='pending'"
        )
        .update()
        .await?;
        if changed == 1 {
            let part = plan.menu(scope).await?;
            worker::queue(
                scope,
                &format!("edit-reminder:{}", target.id),
                &[ReplySpec::new(vec![part])?],
            )
            .await?;
        }
        Ok(())
    })
    .await
}

pub async fn accept_reminder(scope: &Scope, draft_id: i64) -> Result<i64> {
    if telegram::verify_group().await? != Some(scope.access_epoch) {
        return Err(stale());
    }
    callback(scope, draft_id, Action::Accept).await?.ok_or_else(stale)
}

pub(in crate::household) async fn callback(scope: &Scope, draft_id: i64, choice: Action) -> Result<Option<i64>> {
    let action = turn::Action::Reminder(choice);
    // A time-only calendar change preserves the task. Reassignment and snoozing invalidate an old Done button.
    if let Action::Done { id, occurrence, owner } = choice {
        return db::transaction(async |_| {
            let Some((target, actual)) = turn::leased_callback(scope, None).await? else {
                return Ok(None);
            };
            if actual != action || target.id != draft_id {
                return Ok(None);
            }
            let Some(r) = reminder(scope.chat_id, id).await? else {
                return Ok(None);
            };
            if r.occurrence != occurrence || r.owner_id != owner || !matches!(r.status.as_str(), "pending" | "sent") {
                return Ok(None);
            }
            turn::consume(scope, target, action, async || {
                db::query!(
                    "UPDATE reminders SET revision=revision+1,status='done'
                    WHERE chat_id={scope.chat_id} AND id={id} AND revision={r.revision}"
                )
                .update()
                .await?;
                retire(scope.chat_id, id).await?;
                Ok((id, vec![ReplySpec::new(vec![Part::Reminder(Reply::Done { id })])?]))
            })
            .await
        })
        .await;
    }
    let retrying = choice == Action::Retry;
    let bound = db::transaction(async |_| {
        let Some((target, actual)) = turn::leased_callback(scope, None).await? else {
            return Ok(None);
        };
        if actual != action || target.id != draft_id {
            return Ok(None);
        }
        let Some((plan, e)) = pending(scope, target, retrying).await? else {
            return Ok(None);
        };
        Ok(Some((target, plan, e)))
    })
    .await?;
    let Some((target, mut plan, e)) = bound else {
        return Ok(None);
    };
    let now = domain_now();
    if choice == Action::Snooze {
        plan.due_at = now + 15 * 60;
        plan.lead_minutes = None;
    }
    let confirm = matches!(choice, Action::Accept | Action::Retry | Action::Snooze);
    let mut availability = if confirm && let Some(e) = &e {
        let Some(fresh) = refresh(e, now).await? else {
            return Ok(None);
        };
        if fresh.revision != plan.event_revision {
            Availability::Unknown
        } else if plan.due_at <= now || plan.due_at >= e.start_at {
            Availability::Busy(None)
        } else {
            calendar::reminder_slot(plan.due_at, e.start_at).await
        }
    } else {
        Availability::Free
    };
    let result = db::transaction(async |_| {
        if turn::leased_callback(scope, None).await? != Some((target, action)) {
            return Ok(None);
        }
        let Some((_, current)) = pending(scope, target, retrying).await? else {
            return Ok(None);
        };
        if let Some(changed) = current.filter(|e| e.revision != plan.event_revision) {
            plan.event_revision = changed.revision;
            if let Some(minutes) = plan.lead_minutes {
                plan.due_at = changed.start_at - minutes * 60;
            }
            availability = Availability::Unknown;
        }
        turn::consume(scope, target, action, async || {
            let (id, part) = if confirm && availability == Availability::Free {
                let id = plan.schedule(scope, e.as_ref()).await?;
                (id, active(scope, id).await?)
            } else if choice == Action::Take {
                let (id, revision) = plan.current.ok_or_else(stale)?;
                let changed = db::query!(
                    "UPDATE reminders SET revision=revision+1,owner_id={scope.actor_id},recipient_id={scope.actor_id}
                    WHERE chat_id={scope.chat_id} AND id={id} AND revision={revision}
                    AND status IN ('pending','sent') AND owner_id IS NULL"
                )
                .update()
                .await?;
                if changed != 1 {
                    return Err(stale());
                }
                retire(scope.chat_id, id).await?;
                (id, active(scope, id).await?)
            } else {
                plan.mode = Mode::Options;
                match choice {
                    Action::Before(minutes) => {
                        plan.lead_minutes = Some(minutes);
                        plan.due_at = e.as_ref().ok_or_else(stale)?.start_at - minutes * 60;
                    }
                    Action::Recipient(who) => plan.recipient_id = who,
                    Action::Quiet(on) => {
                        plan.quiet_start = on.then_some(22 * 60);
                        plan.quiet_end = on.then_some(7 * 60);
                    }
                    Action::Change => {}
                    Action::OtherTime => plan.mode = Mode::Edit,
                    _ => match availability {
                        Availability::Busy(w) => {
                            plan.alternative(w.map(|slot| slot.start), e.as_ref().ok_or_else(stale)?.start_at)
                        }
                        _ => plan.mode = Mode::Retry,
                    },
                }
                (target.id, plan.menu(scope).await?)
            };
            Ok((id, vec![ReplySpec::new(vec![part])?]))
        })
        .await
    })
    .await?;
    Ok(result.filter(|_| !confirm || availability == Availability::Free))
}

fn recipient_for(requester: i64, choice: Recipients) -> Result<Option<i64>> {
    let [a, b] = ReplySpec::new(vec![])?.recipients;
    Ok(match choice {
        Recipients::Both => None,
        Recipients::Me => Some(requester),
        Recipients::Partner => Some(if requester == a { b } else { a }),
    })
}

fn recipient(person: Option<i64>, partners: [i64; 2], names: &super::super::PartnerNames) -> &str {
    match person {
        Some(id) => names.actor(id, partners),
        None => "both partners",
    }
}

fn button(buttons: &mut Vec<Button>, target: DraftRef, permitted: [i64; 2], action: Action, label: &str) {
    buttons.push(Button {
        label: label.into(),
        action: turn::Action::Reminder(action),
        target,
        permitted,
    });
}

pub(super) fn buttons(r: &Reminder, target: DraftRef, buttons: &mut Vec<Button>, permitted: [i64; 2], due: bool) {
    if r.owner_id.is_none() {
        button(buttons, target, permitted, Action::Take, "I’ll take it");
    }
    button(
        buttons,
        target,
        permitted,
        Action::Done {
            id: r.id,
            occurrence: r.occurrence,
            owner: r.owner_id,
        },
        "Done",
    );
    if due || r.status == "sent" {
        button(buttons, target, permitted, Action::Snooze, "Snooze");
    }
    button(buttons, target, permitted, Action::Change, "Change plan");
}

fn scheduled(r: &Reminder, partners: [i64; 2], names: &super::super::PartnerNames, due: bool) -> Result<String> {
    let owner = r
        .owner_id
        .map(|id| format!("\n{} took this task.", recipient(Some(id), partners, names)))
        .unwrap_or_default();
    let who = recipient(r.recipient_id, partners, names);
    let status = if due {
        "Reminder"
    } else if r.status == "sent" {
        "Task"
    } else {
        "Reminder set"
    };
    let when = local(r.due_at)?.strftime("%A %-d %B %Y at %H:%M");
    let title = if r.title.is_empty() {
        String::new()
    } else {
        format!("{} · ", r.title)
    };
    Ok(format!(
        "{status} for {who} · {}\n{title}{when} Amsterdam{owner}",
        r.purpose
    ))
}

pub(in crate::household) async fn resolve(
    scope: &Scope,
    reply: &Reply,
    out: &mut Vec<Button>,
    partners: [i64; 2],
) -> Result<Option<String>> {
    let names = scope.names().await?;
    let target = match *reply {
        Reply::Menu { target } | Reply::Edit { target } => target,
        Reply::Done { id } => {
            let Some(r) = reminder(scope.chat_id, id).await?.filter(|r| r.status == "done") else {
                return Ok(None);
            };
            return Ok(Some(format!("Done · {}", r.purpose)));
        }
        Reply::Due {
            id,
            occurrence,
            revision,
        } => {
            let Some(r) = reminder(scope.chat_id, id)
                .await?
                .filter(|r| r.status == "pending" && r.occurrence == occurrence && r.revision == revision)
            else {
                return Ok(None);
            };
            return Ok(Some(scheduled(&r, partners, &names, true)?));
        }
    };
    let Some((plan, e)) = pending(scope, target, false).await? else {
        return Ok(None);
    };
    if plan.mode == Mode::Edit {
        let lead = if e.is_some() {
            " For a lead time in minutes, use before 90."
        } else {
            ""
        };
        return Ok(Some(format!(
            "Reply with one change. Use at YYYY-MM-DD HH:MM for a valid, unambiguous Amsterdam time \
             or quiet 21:15-06:45 for quiet hours.{lead}"
        )));
    }
    if plan.mode == Mode::Active {
        let Some((id, _)) = plan.current else { return Ok(None) };
        let Some(r) = reminder(scope.chat_id, id).await? else {
            return Ok(None);
        };
        if plan.source.is_some() {
            button(out, target, partners, Action::Change, "Change plan");
            return Ok(Some(format!(
                "The reminder to {} is unchanged. Review it for the corrected quantity?",
                r.purpose
            )));
        }
        buttons(&r, target, out, partners, false);
        return Ok(Some(scheduled(&r, partners, &names, false)?));
    }
    let mut add = |choice, label: &str| button(out, target, partners, choice, label);
    let mut message = String::new();
    if plan.source.is_some()
        && let Some(e) = &e
    {
        let Some(note) = source(scope, &e.title, e.guests).await? else {
            return Ok(None);
        };
        let date = note.on_date.parse::<laravel::time::civil::Date>()?;
        message.push_str(&format!(
            "Based on {}’s {} bread note for {} guests.\n",
            recipient(Some(note.author), partners, &names),
            date.strftime("%-d %B %Y"),
            note.serves.unwrap_or_default()
        ));
    }
    let valid = plan.due_at > domain_now() && e.as_ref().is_none_or(|e| plan.due_at < e.start_at);
    if plan.mode == Mode::Alternative {
        message.push_str(if valid {
            "That time is busy. Here’s a free alternative.\n"
        } else {
            "The old time no longer works. Please choose another time.\n"
        });
    }
    let who = recipient(plan.recipient_id, partners, &names);
    message.push_str(&format!("Remind {who} to {}", plan.purpose));
    if let Some(e) = &e {
        message.push_str(&format!(" · {}", e.title));
        if plan.mode == Mode::Retry {
            message.push_str(&format!(
                " on {} Amsterdam",
                local(e.start_at)?.strftime("%A %-d %B %Y at %H:%M")
            ));
        }
    }
    if valid {
        message.push_str(&format!(
            "\n{} Amsterdam",
            local(plan.due_at)?.strftime("%A %-d %B %Y at %H:%M")
        ));
        if let Some(lead) = plan.lead_minutes {
            let unit = if lead == 1 { "minute" } else { "minutes" };
            message.push_str(&format!(" · {lead} {unit} before"));
        }
    }
    if let (Some(from), Some(to)) = (plan.quiet_start, plan.quiet_end) {
        message.push_str(&format!(
            " · Quiet {:02}:{:02}–{:02}:{:02}",
            from / 60,
            from % 60,
            to / 60,
            to % 60
        ));
    } else {
        message.push_str(" · No quiet hours");
    }
    if plan.mode == Mode::Retry && valid {
        message.push_str("\nI couldn’t schedule this reminder. Retry just the reminder.");
        add(Action::Retry, "Retry reminder");
        return Ok(Some(message));
    }
    if valid {
        add(
            Action::Accept,
            if plan.current.is_some() {
                "Save changes"
            } else {
                "Accept reminder"
            },
        );
    }
    if plan.mode == Mode::Options || !valid {
        for (minutes, label) in [
            (15, "15 minutes before"),
            (60, "1 hour before"),
            (1440, "24 hours before"),
        ] {
            if e.as_ref().is_some_and(|e| e.start_at - minutes * 60 > domain_now()) {
                add(Action::Before(minutes), label);
            }
        }
        add(Action::OtherTime, "Other time");
        add(Action::Recipient(Some(partners[0])), &format!("For {}", names.a));
        add(Action::Recipient(Some(partners[1])), &format!("For {}", names.b));
        add(Action::Recipient(None), "For both");
        add(
            Action::Quiet(plan.quiet_start.is_none()),
            if plan.quiet_start.is_none() {
                "Quiet 22:00–07:00"
            } else {
                "No quiet hours"
            },
        );
    } else {
        add(Action::Change, "Change plan");
    }
    Ok(Some(message))
}
