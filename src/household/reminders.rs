mod controls;

use super::{
    Scope,
    calendar::{self, Availability, EventRef, local},
    telegram,
    turn::{Card, Part, ReplySpec},
    worker,
};
use crate::config::services::{Huisie, Telegram};
use laravel::{Result, db};
use std::collections::HashMap;

pub use controls::{Action, Reply, accept_reminder};
pub(super) use controls::{after_booking, callback, edit, prepare, resolve, review_correction, source};

#[derive(db::FromRow)]
struct Event {
    id: i64,
    chat_id: i64,
    calendar_id: String,
    google_id: String,
    operation: String,
    etag: String,
    revision: i64,
    start_at: i64,
    end_at: i64,
    title: String,
    guests: Option<i64>,
    reminder_request: Option<String>,
}

#[derive(db::FromRow)]
struct Reminder {
    id: i64,
    chat_id: i64,
    event_id: Option<i64>,
    update_id: i64,
    requester_id: i64,
    recipient_id: Option<i64>,
    owner_id: Option<i64>,
    purpose: String,
    status: String,
    lead_minutes: Option<i64>,
    due_at: i64,
    quiet_start: Option<i64>,
    quiet_end: Option<i64>,
    occurrence: i64,
    revision: i64,
    event_revision: i64,
    start_at: i64,
    title: String,
}

fn stale() -> laravel::Error {
    laravel::Error::msg("Reminder no longer available")
}

async fn event(chat: i64, id: i64) -> Result<Option<Event>> {
    db::query!(
        "SELECT * FROM events e WHERE chat_id={chat} AND id={id} AND status='active'
        AND NOT EXISTS (SELECT 1 FROM event_operations o WHERE o.chat_id=e.chat_id
            AND o.calendar_id=e.calendar_id AND o.google_id=e.google_id AND o.state IN ('pending','uncertain'))"
    )
    .select_one_as()
    .await
}

async fn reminder(chat: i64, id: i64) -> Result<Option<Reminder>> {
    db::query!(
        "SELECT r.*,COALESCE(e.revision,0) AS event_revision,
        COALESCE(e.start_at,r.due_at+86400) AS start_at,COALESCE(e.title,'') AS title FROM reminders r
        LEFT JOIN events e ON e.chat_id=r.chat_id AND e.id=r.event_id AND e.etag=r.etag
        JOIN household h ON h.chat_id=r.chat_id AND h.partner_a=r.partner_a AND h.partner_b=r.partner_b
        JOIN inbox i ON i.chat_id=r.chat_id AND i.id=r.update_id AND i.bot_id=h.bot_id
        WHERE r.chat_id={chat} AND r.id={id} AND (r.event_id IS NULL OR e.status='active')
        AND NOT EXISTS (SELECT 1 FROM event_operations o WHERE o.chat_id=e.chat_id
            AND o.calendar_id=e.calendar_id AND o.google_id=e.google_id AND o.state IN ('pending','uncertain'))"
    )
    .select_one_as()
    .await
}

impl Reminder {
    fn scope(&self, epoch: i64) -> Scope {
        Scope {
            chat_id: self.chat_id,
            actor_id: self.requester_id,
            update_id: self.update_id,
            access_epoch: epoch,
            inbox_attempt: None,
        }
    }

    fn ready_at(&self, now: i64) -> Result<i64> {
        let (Some(from), Some(to)) = (self.quiet_start, self.quiet_end) else {
            return Ok(now);
        };
        let time = local(now)?;
        let minute = i64::from(time.hour()) * 60 + i64::from(time.minute());
        let quiet = if from < to {
            (from..to).contains(&minute)
        } else {
            minute >= from || minute < to
        };
        if !quiet {
            return Ok(now);
        }
        let day = if minute >= to {
            time.date().tomorrow()?
        } else {
            time.date()
        };
        let end = day.at((to / 60) as i8, (to % 60) as i8, 0, 0);
        // Recheck local quiet hours next minute when the boundary is skipped or occurs twice.
        Ok(time
            .time_zone()
            .to_ambiguous_timestamp(end)
            .unambiguous()
            .map(|instant| instant.as_second())
            .unwrap_or(now + 60))
    }
}

pub async fn refresh_events(now_utc: i64) -> Result<()> {
    if let Some(tg) = &laravel::config().section::<Huisie>().telegram {
        refresh_pending(tg, now_utc).await?;
    }
    Ok(())
}

// The successful revisions are private to this run. A concurrent or older poll cannot clear a failed lookup.
async fn refresh_pending(tg: &Telegram, now: i64) -> Result<HashMap<i64, i64>> {
    let events = db::query!(
        "SELECT e.* FROM events e WHERE e.chat_id={tg.chat_id} AND e.status='active'
        AND EXISTS (SELECT 1 FROM reminders r WHERE r.chat_id=e.chat_id AND r.event_id=e.id
            AND r.partner_a={tg.a} AND r.partner_b={tg.b} AND r.status IN ('pending','review'))"
    )
    .select_as::<Event>()
    .await?;
    let mut verified = HashMap::new();
    for old in events {
        if let Some(current) = refresh(&old, now).await? {
            verified.insert(current.id, current.revision);
        }
    }
    Ok(verified)
}

async fn refresh(old: &Event, now: i64) -> Result<Option<Event>> {
    let Ok(result) = calendar::latest(&old.calendar_id, &old.google_id, &old.operation).await else {
        return Ok(None);
    };
    let chat = old.chat_id;
    let id = old.id;
    db::transaction(async |tx| {
        let Some(current) = event(chat, id).await?.filter(|e| e.revision == old.revision) else {
            return Ok(None);
        };
        let Some(latest) = result else {
            db::query!(
                tx,
                "UPDATE events SET status='cancelled',revision=revision+1,reminder_request=NULL
                WHERE chat_id={chat} AND id={id} AND revision={old.revision}"
            )
            .update()
            .await?;
            reconcile(chat, id, now, None).await?;
            return Ok(None);
        };
        if latest.etag == current.etag && latest.start_at == current.start_at && latest.end_at == current.end_at {
            return Ok(Some(current));
        }
        db::query!(
            tx,
            "UPDATE events SET revision=revision+1,etag={latest.etag},start_at={latest.start_at},
            end_at={latest.end_at},title={latest.title},html_link={latest.html_link},place={latest.place},
            guests={latest.guests},notes={latest.notes} WHERE chat_id={chat} AND id={id} AND revision={old.revision}"
        )
        .update()
        .await?;
        reconcile(chat, id, now, None).await?;
        event(chat, id).await
    })
    .await
}

// A send keeps its original revision until the provider outcome is recorded. Reconcile
// just that row at settlement if the calendar changed while Telegram was answering.
pub(super) async fn reconcile(chat: i64, event_id: i64, now: i64, settling: Option<i64>) -> Result<()> {
    let rows = db::query!(
        "UPDATE reminders AS r SET etag=e.etag,revision=r.revision+1,
        due_at=CASE WHEN r.status='sent' OR e.status='cancelled' THEN r.due_at
            ELSE COALESCE(e.start_at-r.lead_minutes*60,r.due_at) END,
        status=CASE WHEN e.status='cancelled' THEN 'cancelled'
            WHEN r.status='sent' THEN r.status WHEN e.start_at<={now} THEN 'expired'
            WHEN r.lead_minutes IS NULL AND r.due_at>=e.start_at THEN 'review' ELSE r.status END
        FROM events e WHERE r.chat_id={chat} AND r.event_id={event_id}
        AND e.chat_id=r.chat_id AND e.id=r.event_id AND r.status IN ('pending','review','sent')
        AND ({settling} IS NULL OR (r.id={settling} AND (r.etag<>e.etag OR e.status='cancelled')))
        RETURNING id,status"
    )
    .update_returning_all()
    .await?;
    for row in rows {
        let id = row.try_get("id")?;
        controls::retire(chat, id).await?;
        if row.try_get::<String>("status")? == "review"
            && let Some(r) = reminder(chat, id).await?
        {
            controls::ask_again(&r, None).await?;
        }
    }
    Ok(())
}

pub async fn tick(now_utc: i64) -> Result<usize> {
    // Preserve the supplied domain clock while counting time spent checking Google and Telegram.
    let tick_offset = now_utc.saturating_sub(super::wall_now());
    let config = laravel::config();
    let Some(tg) = &config.section::<Huisie>().telegram else {
        return Ok(0);
    };
    if super::home::enabled() {
        super::alerts::payday(tg, now_utc).await?;
        return Ok(usize::from(super::alerts::deliver(tg).await?));
    }
    worker::expire(tg, super::wall_now()).await?;
    let Some(epoch) = telegram::proven_epoch(tg).await? else {
        return Ok(0);
    };
    super::planning::payday::queue(tg, epoch, now_utc).await?;
    let verified = refresh_pending(tg, now_utc).await?;
    let due = db::query!(
        "SELECT id,revision FROM reminders WHERE chat_id={tg.chat_id}
        AND status='pending' AND due_at<={now_utc} ORDER BY due_at,id"
    )
    .select()
    .await?;
    let mut count = 0;
    for row in due {
        let Some(r) = reminder(tg.chat_id, row.try_get("id")?).await? else {
            continue;
        };
        if r.revision != row.try_get::<i64>("revision")?
            || r.event_id
                .is_some_and(|id| verified.get(&id) != Some(&r.event_revision))
        {
            continue;
        }
        let ready = r.ready_at(now_utc)?;
        if ready >= r.start_at {
            db::transaction(async |tx| {
                let expired = db::query!(
                    tx,
                    "UPDATE reminders SET status='expired' WHERE chat_id={r.chat_id} AND id={r.id}
                     AND revision={r.revision} AND status='pending'"
                )
                .update()
                .await?;
                if expired == 1 {
                    controls::retire(r.chat_id, r.id).await?;
                }
                Ok(())
            })
            .await?;
            continue;
        }
        if r.status != "pending" || ready > now_utc || r.due_at > now_utc {
            continue;
        }
        let availability = if r.event_id.is_some() {
            calendar::reminder_slot(now_utc, r.start_at).await
        } else {
            Availability::Free
        };
        let scope = r.scope(epoch);
        let id = db::transaction(async |tx| {
            if !scope.is_current().await? {
                return Ok(None);
            }
            let Some(current) = reminder(r.chat_id, r.id).await?.filter(|item| {
                item.revision == r.revision && item.event_revision == r.event_revision && item.status == "pending"
            }) else {
                return Ok(None);
            };
            match availability {
                Availability::Unknown => return Ok(None),
                Availability::Busy(alternative) => {
                    controls::ask_again(&current, alternative.map(|w| w.start)).await?;
                    return Ok(None);
                }
                Availability::Free => {}
            }
            let occurrence = format!("reminder:{}:{}:", r.id, r.occurrence);
            let key = format!("{occurrence}{}", r.revision);
            let reply = ReplySpec::new(vec![Part::Reminder(Reply::Due {
                id: r.id,
                occurrence: r.occurrence,
                revision: r.revision,
            })])?;
            worker::queue(&scope, &key, &[reply]).await?;
            let key = format!("{key}:0");
            // A new revision inherits Telegram's wait. Only a new occurrence resets the retry limit.
            let pattern = format!("{occurrence}*");
            db::query!(
                tx,
                "UPDATE effects SET lease_until=prior.lease_until,
                    failures=CASE WHEN prior.operation_key GLOB {pattern} THEN prior.failures ELSE 0 END
                 FROM (SELECT operation_key,failures,lease_until FROM effects
                       WHERE chat_id={tg.chat_id} AND bot_id={tg.bot_id} AND reminder_id={r.id}
                       AND state='superseded' ORDER BY id DESC LIMIT 1) prior
                 WHERE chat_id={tg.chat_id} AND bot_id={tg.bot_id} AND reminder_id={r.id}
                 AND effects.operation_key={key} AND state='new' AND attempts=0"
            )
            .update()
            .await?;
            db::query!(
                tx,
                "SELECT id FROM effects WHERE chat_id={tg.chat_id} AND bot_id={tg.bot_id}
                AND reminder_id={r.id} AND operation_key={key}"
            )
            .scalar()
            .await
        })
        .await?;
        if let Some(id) = id
            && worker::deliver_reminder(tg, id, tick_offset).await?
        {
            count += 1;
        }
    }
    Ok(count)
}

pub(super) fn delivery_id(spec: &ReplySpec) -> Option<i64> {
    spec.parts.iter().find_map(|part| match part {
        Part::Reminder(Reply::Due { id, .. }) => Some(*id),
        _ => None,
    })
}

pub(super) async fn begin(scope: &Scope, card: &mut Card, now: i64) -> Result<bool> {
    let [
        Part::Reminder(Reply::Due {
            id,
            occurrence,
            revision,
        }),
    ] = card.sources.parts.as_slice()
    else {
        return Ok(false);
    };
    let Some(r) = reminder(scope.chat_id, *id).await? else {
        return Ok(false);
    };
    if r.revision != *revision
        || r.occurrence != *occurrence
        || r.status != "pending"
        || now < r.due_at
        || now >= r.start_at
        || r.ready_at(now)? > now
    {
        return Ok(false);
    }
    let target = controls::delivery_menu(scope, &r).await?;
    controls::buttons(&r, target, &mut card.buttons, card.sources.recipients, true);
    let changed = db::query!(
        "UPDATE reminders SET status='sending' WHERE chat_id={scope.chat_id} AND id={r.id}
        AND status='pending' AND revision={r.revision} AND occurrence={r.occurrence}"
    )
    .update()
    .await?;
    Ok(changed == 1)
}

pub(super) async fn settle(scope: &Scope, spec: &ReplySpec, state: &str) -> Result<()> {
    if let [
        Part::Reminder(Reply::Due {
            id,
            occurrence,
            revision,
        }),
    ] = spec.parts.as_slice()
    {
        let status = match state {
            "done" => "sent",
            "new" => "pending",
            "failed" => "failed",
            _ => "uncertain",
        };
        let settled = db::query!(
            "UPDATE reminders SET status={status} WHERE chat_id={scope.chat_id} AND id={id}
            AND status='sending' AND revision={revision} AND occurrence={occurrence} RETURNING event_id"
        )
        .update_returning()
        .await?;
        if let Some(row) = settled
            && let Some(event_id) = row.try_get::<Option<i64>>("event_id")?
        {
            reconcile(scope.chat_id, event_id, super::domain_now(), Some(*id)).await?;
        }
    }
    Ok(())
}
