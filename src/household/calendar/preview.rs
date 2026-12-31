use super::{
    Action, Availability, Change, DraftRef, EventRef, Google, Lookup, Recipients, ReminderRequest, Reply, ReplySpec,
    Scope, Window, ZONE, domain_now, local, queue, turn, unavailable,
};
use crate::household::{
    intake::{self, Field, Intent},
    turn::{Button, Purpose},
    wall_now,
};
use laravel::{
    Result, db,
    time::{civil::DateTime, tz::TimeZone},
};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Serialize, Deserialize)]
pub(in crate::household) struct Proposal {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(in crate::household) inquiry: Option<DraftRef>,
    pub(super) insert_id: Option<String>,
    pub(super) calendar_id: String,
    pub(super) change: Change,
    pub(super) title: String,
    date: Option<String>,
    start: Option<String>,
    end: Option<String>,
    pub(super) place: Option<String>,
    pub(super) notes: Option<String>,
    pub(super) guests: Option<i64>,
    repeat: Option<String>,
    uncertain: Vec<Field>,
    pub(super) reminder: Option<Reminder>,
    pub(super) previous: Option<EventRef>,
    pub(super) stage: Stage,
}

#[derive(Serialize, Deserialize)]
pub(super) struct Reminder {
    requester_id: i64,
    purpose: String,
    date: Option<String>,
    time: Option<String>,
    recipients: Option<Recipients>,
}

#[derive(Clone, Copy, Serialize, Deserialize)]
pub(super) enum Stage {
    Question(Need),
    Unknown,
    Full,
    Ready { window: Window, alternative: bool },
}

#[derive(Clone, Copy, Serialize, Deserialize)]
pub(super) enum Need {
    Title,
    Date,
    Start,
    End,
    Repeat,
    Guests,
    ReminderDate,
    ReminderTime,
    Recipients,
    Edit,
}

impl Need {
    fn prompt(self) -> &'static str {
        match self {
            Self::Title => "Which event? Please reply with one specific title.",
            Self::Date => "Which date? Please reply with YYYY-MM-DD.",
            Self::Start => "What start time? Reply with a valid, unambiguous Amsterdam time in HH:MM.",
            Self::End => "When does it end? Reply with an unambiguous HH:MM after the start on the same day.",
            Self::Repeat => "I can add one occurrence. Reply once for a single event.",
            Self::Guests => "How many guests?",
            Self::ReminderDate => "Which date for the reminder before the event? Please reply with YYYY-MM-DD.",
            Self::ReminderTime => "What reminder time? Reply with a valid, unambiguous HH:MM before the event.",
            Self::Recipients => "Who should get the reminder? Reply me, partner or both.",
            Self::Edit => {
                "Reply with a field and its new value, for example start 19:00. You can change the title, date, \
                 start or end. For a new event you can also edit place, notes, guests or reminder time."
            }
        }
    }
}

pub(in crate::household) fn valid_fields(request: &Intent) -> bool {
    match request {
        Intent::Event { place, notes, .. } => {
            place.as_deref().is_none_or(|p| valid(p, 200)) && notes.as_deref().is_none_or(|n| valid(n, 600))
        }
        Intent::Reminder { purpose, .. } => valid(purpose, 180),
        _ => true,
    }
}

fn linked_reminder(requests: &[Intent]) -> Option<usize> {
    let mut events = requests.iter().filter(|r| matches!(r, Intent::Event { .. }));
    let event = events.next()?;
    let Intent::Event {
        title,
        change: None | Some(Change::Add),
        ..
    } = event
    else {
        return None;
    };
    if events.next().is_some() || !valid_fields(event) || !valid(title, 180) {
        return None;
    }
    let mut links = requests.iter().enumerate().filter(|(_, r)| {
        matches!(r, Intent::Reminder { for_event: Some(link), .. } if link == title) && valid_fields(r)
    });
    let (index, _) = links.next()?;
    links.next().is_none().then_some(index)
}

pub(in crate::household) async fn prepare(scope: &Scope, requests: &mut Vec<Intent>) -> Result<HashMap<i64, Proposal>> {
    let mut plans = HashMap::new();
    if !requests.iter().any(|r| matches!(r, Intent::Event { .. })) || !scope.is_current().await? {
        return Ok(plans);
    }
    let mut reminder = None;
    if let Some(index) = linked_reminder(requests)
        && let Intent::Reminder {
            purpose,
            date,
            local_time,
            recipients,
            checks,
            ..
        } = requests.remove(index)
    {
        let time = if checks.uncertain.contains(&Field::Time) {
            None
        } else {
            Some(local_time.unwrap_or_else(|| intake::REMINDER_PREVIEW_TIME.into()))
        };
        reminder = Some(Reminder {
            requester_id: scope.actor_id,
            purpose,
            date,
            time,
            recipients,
        });
    }
    for (index, intent) in requests.iter_mut().enumerate() {
        if !valid_fields(intent) {
            continue;
        }
        let Intent::Event {
            change,
            title,
            date,
            local_time,
            end_time,
            place,
            notes,
            guests,
            repeat,
            checks,
        } = intent
        else {
            continue;
        };
        let mut plan = Proposal {
            inquiry: None,
            insert_id: None,
            calendar_id: String::new(),
            change: change.unwrap_or(Change::Add),
            title: std::mem::take(title),
            date: date.take(),
            start: local_time.take(),
            end: end_time.take(),
            place: place.take(),
            guests: *guests,
            notes: notes.take(),
            repeat: repeat.take(),
            uncertain: std::mem::take(&mut checks.uncertain),
            reminder: reminder.take(),
            previous: None,
            stage: Stage::Unknown,
        };
        plan.check(scope).await?;
        plans.insert(index as i64, plan);
    }
    Ok(plans)
}

fn valid(value: &str, limit: usize) -> bool {
    !value.trim().is_empty() && value.encode_utf16().count() <= limit && !value.contains(char::is_control)
}

pub(in crate::household) fn instant(date: &str, time: &str) -> Option<i64> {
    let dt = format!("{date}T{time}").parse::<DateTime>().ok()?;
    Some(
        TimeZone::get(ZONE)
            .ok()?
            .to_ambiguous_timestamp(dt)
            .unambiguous()
            .ok()?
            .as_second(),
    )
}

impl Proposal {
    pub(in crate::household) async fn draft_event(&self, scope: &Scope, index: i64) -> Result<(i64, ReplySpec)> {
        let target = turn::draft(scope, index, Purpose::Event, self)
            .await?
            .ok_or_else(unavailable)?;
        Ok((target.id, self.reply(target)?))
    }

    pub(in crate::household) async fn draft(&self, scope: &Scope, index: i64) -> Result<(i64, ReplySpec)> {
        let (id, mut reply) = self.draft_event(scope, index).await?;
        if let Some(inquiry) = self.inquiry
            && !matches!(self.stage, Stage::Question(_))
            && let Some(part) = crate::household::goals::after_meeting(scope, inquiry, true).await?
        {
            reply.parts.push(part);
        }
        Ok((id, reply))
    }

    fn reply(&self, target: DraftRef) -> Result<ReplySpec> {
        match self.stage {
            Stage::Question(_) => Reply::Question { target },
            _ => Reply::Preview { target },
        }
        .spec()
    }

    pub(super) fn next_slot(&mut self, window: Window) -> Result<()> {
        let start = local(window.end)?;
        let end = local(window.end + (window.end - window.start))?;
        self.start = Some(start.strftime("%H:%M").to_string());
        self.end = (start.date() == end.date()).then(|| end.strftime("%H:%M").to_string());
        self.stage = Stage::Unknown;
        Ok(())
    }

    pub(super) async fn begin_edit(&mut self, scope: &Scope) -> Result<(i64, Vec<ReplySpec>)> {
        self.stage = Stage::Question(Need::Edit);
        let (id, reply) = self.draft(scope, 0).await?;
        Ok((id, vec![reply]))
    }

    pub(super) fn reminder_request(&self) -> std::result::Result<Option<ReminderRequest>, Need> {
        let Some(reminder) = &self.reminder else {
            return Ok(None);
        };
        let date = reminder.date.as_deref().ok_or(Need::ReminderDate)?;
        let time = reminder.time.as_deref().ok_or(Need::ReminderTime)?;
        let fixed_at = instant(date, time).ok_or(Need::ReminderTime)?;
        Ok(Some(ReminderRequest {
            requester_id: reminder.requester_id,
            purpose: reminder.purpose.clone(),
            fixed_at,
            recipients: reminder.recipients.ok_or(Need::Recipients)?,
        }))
    }

    pub(super) fn validate_reminder(&self, start: i64) -> std::result::Result<(), Need> {
        if let Some(request) = self.reminder_request()?
            && (request.fixed_at >= start || request.fixed_at <= domain_now())
        {
            return Err(
                if self.reminder.as_ref().and_then(|r| r.date.as_ref()) == self.date.as_ref() {
                    Need::ReminderTime
                } else {
                    Need::ReminderDate
                },
            );
        }
        Ok(())
    }

    fn requested(&self) -> std::result::Result<Window, Need> {
        if self.repeat.as_deref().is_some_and(|r| !matches!(r, "once" | "none")) {
            return Err(Need::Repeat);
        }
        if self.guests.is_some_and(|g| g < 1) {
            return Err(Need::Guests);
        }
        if self.change == Change::Cancel
            && let Some(old) = &self.previous
        {
            return Ok(Window {
                start: old.start_at,
                end: old.end_at,
            });
        }
        let day = self.date.as_deref().ok_or(Need::Date)?;
        let start = instant(day, self.start.as_deref().ok_or(Need::Start)?).ok_or(Need::Start)?;
        if start <= domain_now() {
            return Err(Need::Date);
        }
        let end = if let Some(time) = &self.end {
            instant(day, time).ok_or(Need::End)?
        } else if let Some(old) = &self.previous {
            start + (old.end_at - old.start_at)
        } else {
            return Err(Need::End);
        };
        if end <= start || local(end).map_err(|_| Need::End)?.date().to_string() != day {
            return Err(Need::End);
        }
        self.validate_reminder(start)?;
        Ok(Window { start, end })
    }

    pub(super) async fn check(&mut self, scope: &Scope) -> Result<()> {
        self.stage = Stage::Unknown;
        if let Some(field) = self.uncertain.first() {
            self.stage = Stage::Question(match field {
                Field::Date => Need::Date,
                Field::Time => Need::Start,
                Field::EndTime => Need::End,
                _ => return Err(unavailable()),
            });
            return Ok(());
        }
        if !valid(&self.title, 180) {
            self.stage = Stage::Question(Need::Title);
            return Ok(());
        }
        if self.change == Change::Add
            && let Err(need) = self.requested()
        {
            self.stage = Stage::Question(need);
            return Ok(());
        }
        let Ok(google) = Google::open().await else {
            return Ok(());
        };
        if !self.calendar_id.is_empty() && self.calendar_id != google.id {
            return Ok(());
        }
        self.calendar_id = google.id.clone();
        if self.change != Change::Add {
            if self.previous.is_none() {
                let matches = db::query!(
                    "SELECT * FROM events WHERE chat_id={scope.chat_id} AND calendar_id={google.id} AND status='active'
                       AND instr(lower(title),lower({self.title}))>0 ORDER BY start_at LIMIT 2"
                )
                .select_as::<EventRef>()
                .await?;
                if matches.len() != 1 {
                    self.stage = Stage::Question(Need::Title);
                    return Ok(());
                }
                self.previous = matches.into_iter().next();
            }
            let previous = self.previous.as_ref().ok_or_else(unavailable)?;
            let Ok(Lookup::Active(current)) = google.get(&previous.google_id).await else {
                return Ok(());
            };
            if current.operation != previous.operation {
                return Ok(());
            }
            if self.date.is_none() {
                self.date = Some(local(current.start_at)?.date().to_string());
            }
            self.title = current.title.clone();
            self.place = current.place.clone();
            self.notes = current.notes.clone();
            self.guests = current.guests;
            self.previous = Some(current);
        }
        match self.requested() {
            Ok(window) => self.refresh(&google, window).await,
            Err(need) => self.stage = Stage::Question(need),
        }
        Ok(())
    }

    pub(super) async fn refresh(&mut self, google: &Google, window: Window) {
        self.stage = if self.change == Change::Cancel {
            Stage::Ready {
                window,
                alternative: false,
            }
        } else {
            match google.availability(window, self.previous.as_ref()).await {
                Ok(Availability::Free) => Stage::Ready {
                    window,
                    alternative: false,
                },
                Ok(Availability::Busy(Some(window))) => Stage::Ready {
                    window,
                    alternative: true,
                },
                Ok(Availability::Busy(None)) => Stage::Full,
                _ => Stage::Unknown,
            }
        };
    }

    fn correct(&mut self, need: Need, text: &str) {
        let (field, value) = if matches!(need, Need::Edit) {
            let Some((field, value)) = text.split_once(' ') else {
                return;
            };
            (field, value.trim())
        } else {
            ("", text)
        };
        let add = self.change == Change::Add;
        match (need, field) {
            (Need::Title, _) | (_, "title") if valid(value, 180) => {
                self.title = value.into();
                self.previous = None;
            }
            (Need::Date, _) | (_, "date") if intake::valid_date(value) => self.date = Some(value.into()),
            (Need::Start, _) | (_, "start") if intake::valid_time(value) => self.start = Some(value.into()),
            (Need::End, _) | (_, "end") if intake::valid_time(value) => self.end = Some(value.into()),
            (Need::Repeat, _) if value == "once" => self.repeat = None,
            (Need::Guests, _) | (_, "guests") if add && value.parse::<i64>().is_ok_and(|g| g > 0) => {
                self.guests = value.parse().ok()
            }
            (_, "place") if add && valid(value, 200) => self.place = Some(value.into()),
            (_, "notes") if add && valid(value, 600) => self.notes = Some(value.into()),
            (Need::ReminderDate, _)
                if let Some(r) = &mut self.reminder
                    && intake::valid_date(value) =>
            {
                r.date = Some(value.into())
            }
            (Need::ReminderTime, _) | (_, "reminder")
                if let Some(r) = &mut self.reminder
                    && intake::valid_time(value) =>
            {
                r.time = Some(value.into())
            }
            (Need::Recipients, _) if let Some(r) = &mut self.reminder => {
                r.recipients = Some(match value {
                    "me" => Recipients::Me,
                    "partner" => Recipients::Partner,
                    "both" => Recipients::Both,
                    _ => return,
                });
            }
            _ => return,
        }
        if !self.uncertain.is_empty() {
            self.uncertain.remove(0);
        }
        self.stage = Stage::Unknown;
    }
}

pub(in crate::household) async fn edit(scope: &Scope, target: DraftRef, text: &str) -> Result<()> {
    let Some(mut plan) = pending(scope, target, false).await? else {
        return Ok(());
    };
    let Stage::Question(need) = plan.stage else {
        return Ok(());
    };
    plan.correct(need, text.trim());
    if !matches!(plan.stage, Stage::Question(_)) {
        plan.check(scope).await?;
    }
    db::transaction(async |tx| {
        if !scope.is_current().await? {
            return Ok(());
        }
        let now = wall_now();
        let payload = serde_json::to_string(&plan)?;
        let changed = db::query!(
            tx,
            "UPDATE drafts SET payload={payload},version=version+1,reply_message_id=NULL
               WHERE chat_id={scope.chat_id} AND id={target.id} AND version={target.version}
               AND actor_id={scope.actor_id} AND access_epoch={scope.access_epoch}
               AND purpose='event' AND status='pending' AND expires_at>{now}"
        )
        .update()
        .await?;
        if changed == 1 {
            let revised = DraftRef {
                id: target.id,
                version: target.version + 1,
            };
            let reply = plan.reply(revised)?;
            queue(
                scope,
                &format!("edit-event:{}:{}", target.id, revised.version),
                &[reply],
            )
            .await?;
        }
        Ok(())
    })
    .await
}

async fn pending(scope: &Scope, target: DraftRef, shared: bool) -> Result<Option<Proposal>> {
    let now = wall_now();
    let shared = i64::from(shared);
    let payload: Option<String> = db::query!(
        "SELECT payload FROM drafts WHERE chat_id={scope.chat_id}
           AND (actor_id={scope.actor_id} OR ({shared} AND json_type(payload,'$.inquiry')='object'))
           AND id={target.id} AND version={target.version} AND access_epoch={scope.access_epoch}
           AND purpose='event' AND status='pending' AND expires_at>{now}"
    )
    .scalar()
    .await?;
    payload
        .map(|data| serde_json::from_str(&data).map_err(|_| unavailable()))
        .transpose()
}

fn when(window: Window) -> Result<String> {
    Ok(format!(
        "{}–{}",
        local(window.start)?.strftime("%A %-d %B %Y %H:%M"),
        local(window.end)?.strftime("%H:%M")
    ))
}

pub(in crate::household) async fn resolve(
    scope: &Scope,
    reply: &Reply,
    buttons: &mut Vec<Button>,
    permitted: [i64; 2],
) -> Result<Option<String>> {
    let target = match *reply {
        Reply::Preview { target } | Reply::Question { target } => target,
        Reply::Result { operation } => return result(scope, operation).await,
        Reply::InvalidDetails => return Ok(Some(
            "I couldn’t use those calendar details. Please resend that event or reminder with a short, single line for each field.".into(),
        )),
        Reply::NoPending => return Ok(Some("No unresolved calendar changes.".into())),
        Reply::Recovery { target, operation } => {
            let now = wall_now();
            let Some(payload) = db::query!(
                "SELECT o.proposal FROM event_operations o JOIN drafts d
                   ON d.chat_id=o.chat_id AND d.payload=CAST(o.id AS TEXT)
                 WHERE o.chat_id={scope.chat_id} AND o.id={operation} AND o.state IN ('pending','uncertain')
                   AND d.id={target.id} AND d.version={target.version} AND d.access_epoch={scope.access_epoch}
                   AND d.purpose='event' AND d.status='pending' AND d.expires_at>{now}"
            )
            .scalar::<String>()
            .await?
            else {
                return Ok(None);
            };
            let plan: Proposal = serde_json::from_str(&payload)?;
            buttons.push(Button {
                label: "Check booking".into(),
                action: Action::ReconcileEvent(operation),
                target,
                permitted,
            });
            return Ok(Some(format!(
                "{} · Calendar status unknown. Check the original booking. I’ll ask again before making any change. \
                 Use /calendar to reopen this check.",
                plan.title
            )));
        }
    };
    let Some(plan) = pending(scope, target, true).await? else {
        return Ok(None);
    };
    let mut button = |action, label: String| {
        buttons.push(Button {
            label,
            action,
            target,
            permitted,
        })
    };
    let mut text = match plan.stage {
        Stage::Question(need) => return Ok(Some(need.prompt().into())),
        Stage::Full => "The calendar is busy for the rest of that day. Please choose another time.".to_owned(),
        Stage::Unknown => {
            button(Action::RecheckEvent, "Check again".into());
            "Calendar availability is unknown. Please check again before confirming.".to_owned()
        }
        Stage::Ready { window, alternative } => {
            let mut text = if alternative {
                "The requested time is busy. Here’s a free alternative.\n".to_owned()
            } else {
                String::new()
            };
            if let Some(old) = &plan.previous {
                text.push_str(&format!(
                    "Current event · {}\n",
                    when(Window {
                        start: old.start_at,
                        end: old.end_at
                    })?
                ));
            }
            text.push_str(&format!(
                "{} · {} Amsterdam\n{} · {} · Does not repeat",
                plan.title,
                when(window)?,
                plan.place.as_deref().unwrap_or("No place specified"),
                plan.notes.as_deref().unwrap_or("No notes")
            ));
            if let Some(guests) = plan.guests {
                text.push_str(&format!(" · {guests} guests"));
            }
            if let Some(reminder) = &plan.reminder {
                let Some(request) = plan.reminder_request().ok().flatten() else {
                    return Ok(None);
                };
                let names = scope.names().await?;
                let who = match request.recipients {
                    Recipients::Both => "both partners",
                    Recipients::Me if request.requester_id == permitted[0] => &names.a,
                    Recipients::Partner if request.requester_id == permitted[1] => &names.a,
                    _ => &names.b,
                };
                text.push_str(&format!(
                    "\nRemind {who} to {} on {} Amsterdam.",
                    reminder.purpose,
                    local(request.fixed_at)?.strftime("%A %-d %B at %H:%M")
                ));
                button(Action::AddBoth, "Add both".into());
                button(Action::EventOnly, "Event only".into());
            } else {
                let label = match plan.change {
                    Change::Add => {
                        text.push_str("\nNo reminders.");
                        format!("Add {}", local(window.start)?.strftime("%H:%M"))
                    }
                    Change::Move => {
                        text.push_str("\nKeep fixed reminders and adjust relative reminders.");
                        "Move event".into()
                    }
                    Change::Cancel => {
                        text.push_str("\nCancel pending reminders. Keep purchases and reserved funds.");
                        "Cancel event".into()
                    }
                };
                button(Action::EventOnly, label);
            }
            text
        }
    };
    if plan.inquiry.is_some() && matches!(plan.stage, Stage::Ready { .. }) {
        button(Action::RecheckEvent, "Find another time".into());
    } else {
        button(Action::ChangeEvent, "Change details".into());
    }
    text.push_str("\nNothing changed yet.");
    Ok(Some(text))
}

async fn result(scope: &Scope, operation: i64) -> Result<Option<String>> {
    let Some(row) = db::query!(
        "SELECT o.state,e.status,e.title,e.start_at,e.end_at,e.html_link,e.reminder_request
           FROM event_operations o LEFT JOIN events e ON e.chat_id=o.chat_id AND e.calendar_id=o.calendar_id
           AND e.google_id=o.google_id
         WHERE o.chat_id={scope.chat_id} AND o.id={operation}"
    )
    .select_one()
    .await?
    else {
        return Ok(None);
    };
    match row.try_get::<String>("state")?.as_str() {
        "failed" => Ok(Some(
            "I couldn’t save that calendar change. Please check the calendar.".into(),
        )),
        "saved" if row.try_get::<String>("status")? == "cancelled" => Ok(Some(
            "Event cancelled. Purchases and reserved funds are unchanged.".into(),
        )),
        "saved" => {
            let window = Window {
                start: row.try_get("start_at")?,
                end: row.try_get("end_at")?,
            };
            let mut message = format!(
                "Saved {} · {} Amsterdam\n{}",
                row.try_get::<String>("title")?,
                when(window)?,
                row.try_get::<String>("html_link")?
            );
            if let Some(payload) = row.try_get::<Option<String>>("reminder_request")? {
                let reminder: ReminderRequest = serde_json::from_str(&payload)?;
                if reminder.fixed_at <= domain_now() || reminder.fixed_at >= window.start {
                    message.push_str("\nThe reminder time is no longer valid. No reminder was scheduled.");
                } else {
                    message.push_str("\nThe reminder hasn’t been scheduled.");
                }
            }
            Ok(Some(message))
        }
        _ => Ok(None),
    }
}
