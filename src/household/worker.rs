use super::{
    Scope, budget, calendar, decisions, memory, receipts, reminders,
    telegram::{self, Delivery},
    turn::{self, Card, Part, ReplySpec},
    wall_now,
};
use crate::config::services::{Huisie, Telegram};
use laravel::{Result, db, process::Process, time::ToSpan};
use serde_json::json;
use std::{pin::Pin, time::Duration};

const LEASE_SECONDS: i64 = 60;
const MAX_RETRIES: i64 = 3;

#[derive(db::FromRow)]
struct Job {
    id: i64,
    chat_id: i64,
    bot_id: i64,
    actor_id: i64,
    update_id: i64,
    access_epoch: i64,
    attempts: i64,
    failures: i64,
    payload: String,
}

impl Job {
    fn scope(&self, inbox_attempt: Option<i64>) -> Scope {
        Scope {
            chat_id: self.chat_id,
            actor_id: self.actor_id,
            update_id: self.update_id,
            access_epoch: self.access_epoch,
            inbox_attempt,
        }
    }

    // The attempt number fences a slow worker after its lease has been reclaimed.
    // Pin before entering this async function so its callers never capture the whole task in their state.
    async fn run<T: Default>(&self, effect: bool, task: Pin<Box<impl Future<Output = Result<T>>>>) -> Result<T> {
        let task = while_awake(task);
        tokio::pin!(task);
        loop {
            tokio::select! {
                result = &mut task => return result,
                _ = tokio::time::sleep(Duration::from_secs(20)) => {
                    let now = wall_now();
                    let until = now + LEASE_SECONDS;
                    let renewed = if effect {
                        db::query!(
                            "UPDATE effects SET lease_until={until} WHERE id={self.id} AND chat_id={self.chat_id}
                               AND bot_id={self.bot_id} AND attempts={self.attempts}
                               AND state IN ('leased','sending') AND lease_until>{now}"
                        ).update().await?
                    } else {
                        db::query!(
                            "UPDATE inbox SET lease_until={until} WHERE id={self.id} AND chat_id={self.chat_id}
                               AND bot_id={self.bot_id} AND attempts={self.attempts}
                               AND state='leased' AND lease_until>{now}"
                        ).update().await?
                    };
                    if renewed != 1 { return Ok(T::default()); }
                }
            }
        }
    }
}

pub(super) async fn while_awake<T>(task: impl Future<Output = T>) -> T {
    let config = laravel::config();
    let Some(path) = &config.section::<Huisie>().sprite_path else {
        return task.await;
    };

    tokio::pin!(task);
    loop {
        let held = Process::new(["sprite-env", "keep-awake", "--for", "5m"])
            .without_inheriting_env()
            .env("PATH", path)
            .quietly()
            .timeout(3.seconds())
            .run()
            .await
            .is_ok_and(|status| status.successful());
        if !held {
            tracing::warn!("Sprite keep-awake unavailable");
        }
        tokio::select! {
            result = &mut task => return result,
            _ = tokio::time::sleep(Duration::from_secs(if held { 240 } else { 20 })) => {}
        }
    }
}

pub async fn work_once() -> Result<bool> {
    let config = laravel::config();
    let Some(tg) = config.section::<Huisie>().telegram.as_ref() else {
        return Ok(false);
    };
    if super::home::enabled() {
        return super::alerts::deliver(tg).await;
    }
    let now = wall_now();
    expire(tg, now).await?;
    receipts::reap(tg.chat_id).await?;
    if send_one(tg, None, None, None).await? {
        return Ok(true);
    }
    let until = now + LEASE_SECONDS;
    let job = db::query!(
        "UPDATE inbox SET state='leased',attempts=attempts+1,lease_until={until}
         WHERE id=(SELECT id FROM inbox WHERE chat_id={tg.chat_id} AND bot_id={tg.bot_id}
            AND state IN ('new','leased') AND (lease_until IS NULL OR lease_until<={now}) AND expires_at>{now}
            ORDER BY id LIMIT 1)
         RETURNING id,chat_id,bot_id,actor_id,id AS update_id,access_epoch,attempts,failures,payload"
    )
    .update_returning_as::<Job>()
    .await?;
    let Some(job) = job else {
        return Ok(false);
    };
    for (id, reply) in job.run(false, Box::pin(process(&job))).await? {
        send_one(tg, Some(id), Some(reply), None).await?;
    }
    Ok(true)
}

pub(super) async fn expire(tg: &Telegram, now: i64) -> Result<()> {
    decisions::expire(tg.chat_id, now).await?;
    db::query!(
        "UPDATE inbox SET state='done',payload=NULL,lease_until=NULL WHERE chat_id={tg.chat_id}
           AND state IN ('new','leased') AND expires_at<={now}"
    )
    .update()
    .await?;
    db::query!(
        "UPDATE drafts SET status='expired',payload=NULL WHERE chat_id={tg.chat_id} AND status='pending'
           AND expires_at<={now}"
    )
    .update()
    .await?;
    db::transaction(async |tx| {
        let abandoned = db::query!(
            tx,
            "UPDATE effects SET state='uncertain',lease_until=NULL WHERE chat_id={tg.chat_id} AND bot_id={tg.bot_id}
               AND state='sending' AND lease_until<={now}
             RETURNING id,chat_id,bot_id,actor_id,update_id,access_epoch,attempts,failures,spec AS payload"
        )
        .update_returning_all_as::<Job>()
        .await?;
        for job in abandoned {
            let Ok(spec) = serde_json::from_str(&job.payload) else {
                tracing::warn!("Abandoned reply could not be decoded");
                continue;
            };
            reminders::settle(&job.scope(None), &spec, "uncertain").await?;
            retire_unbound_receipts(&job.scope(None), &spec).await?;
        }
        Ok(())
    })
    .await
}

async fn retire_unbound_receipts(scope: &Scope, spec: &ReplySpec) -> Result<()> {
    for part in &spec.parts {
        if let Part::Receipt(reply) = part {
            receipts::failed(scope, reply).await?;
        }
    }
    Ok(())
}

async fn process(job: &Job) -> Result<Vec<(i64, ReplySpec)>> {
    let scope = job.scope(Some(job.attempts));
    let input = serde_json::from_str(&job.payload)?;
    let welcome = matches!(input, telegram::Input::Verified);
    let replies = match turn::handle(scope, input).await {
        Ok(replies) => replies,
        Err(_) if job.failures < MAX_RETRIES => {
            let retry = wall_now() + (1 << job.failures);
            db::query!(
                "UPDATE inbox SET state='new',lease_until={retry},failures=failures+1
                 WHERE id={job.id} AND chat_id={job.chat_id} AND bot_id={job.bot_id}
                   AND state='leased' AND attempts={job.attempts}"
            )
            .update()
            .await?;
            return Ok(vec![]);
        }
        // Keep the welcome for the next lease instead of asking the partners to retry setup.
        Err(error) if welcome && error.is::<telegram::MembershipUnavailable>() => return Ok(vec![]),
        Err(_) => {
            let mut replies = calendar::recovery(&scope, Some(job.id)).await?;
            if replies.is_empty() {
                replies.push(ReplySpec::new(vec![Part::Retry])?);
            }
            replies
        }
    };
    db::transaction(async |tx| {
        let now = wall_now();
        let finished = db::query!(
            tx,
            "UPDATE inbox SET state='done',lease_until=NULL,payload=NULL
             WHERE id={job.id} AND chat_id={job.chat_id}
               AND bot_id={job.bot_id} AND state='leased' AND attempts={job.attempts}
               AND lease_until>{now} AND expires_at>{now}"
        )
        .update()
        .await?;
        let mut immediate = Vec::new();
        if finished == 1 && !replies.is_empty() {
            queue(&scope, &format!("turn:{}", job.id), &replies).await?;
            // Alternatives never enter the outbox. A later delivery asks an open question.
            for (index, reply) in replies.into_iter().enumerate() {
                if matches!(reply.parts.as_slice(), [Part::Review { choices, .. }] if !choices.is_empty()) {
                    let key = format!("turn:{}:{index}", job.id);
                    if let Some(id) = db::query!(
                        tx,
                        "SELECT id FROM effects WHERE chat_id={job.chat_id}
                        AND bot_id={job.bot_id} AND operation_key={key} AND state='new'"
                    )
                    .scalar()
                    .await?
                    {
                        immediate.push((id, reply));
                    }
                }
            }
        }
        Ok(immediate)
    })
    .await
}

/// The caller's transaction owns the change and its outgoing references together.
pub async fn queue(scope: &Scope, operation: &str, replies: &[ReplySpec]) -> Result<()> {
    if super::home::enabled() {
        return Ok(());
    }
    let config = laravel::config();
    let Some(tg) = config
        .section::<Huisie>()
        .telegram
        .as_ref()
        .filter(|tg| scope.matches(tg))
    else {
        return Err(laravel::Error::msg("Invalid reply scope"));
    };
    for (index, reply) in replies.iter().enumerate() {
        let key = format!("{operation}:{index}");
        let spec = serde_json::to_string(reply)?;
        let setup = i64::from(reply.setup());
        let reminder = reminders::delivery_id(reply);
        db::query!(
            "INSERT INTO effects(chat_id,bot_id,actor_id,update_id,access_epoch,operation_key,spec,setup,reminder_id)
             VALUES ({scope.chat_id},{tg.bot_id},{scope.actor_id},{scope.update_id},
                     {scope.access_epoch},{key},{spec},{setup},{reminder})
             ON CONFLICT(chat_id,bot_id,operation_key) DO NOTHING"
        )
        .insert()
        .await?;
    }
    Ok(())
}

pub async fn deliver(effect_id: i64) -> Result<()> {
    let config = laravel::config();
    if let Some(tg) = config.section::<Huisie>().telegram.as_ref() {
        send_one(tg, Some(effect_id), None, None).await?;
    }
    Ok(())
}

pub(super) async fn deliver_reminder(tg: &Telegram, id: i64, tick_offset: i64) -> Result<bool> {
    send_one(tg, Some(id), None, Some(tick_offset)).await
}

async fn send_one(
    tg: &Telegram,
    effect_id: Option<i64>,
    transient: Option<ReplySpec>,
    tick_offset: Option<i64>,
) -> Result<bool> {
    let scheduled = i64::from(tick_offset.is_some());
    let now = wall_now();
    let until = now + LEASE_SECONDS;
    let job = db::query!(
        "UPDATE effects SET state='leased',attempts=attempts+1,lease_until={until}
         WHERE id=(SELECT id FROM effects WHERE chat_id={tg.chat_id} AND bot_id={tg.bot_id}
            AND (reminder_id IS NOT NULL)={scheduled} AND ({effect_id} IS NULL OR id={effect_id})
            AND state IN ('new','leased') AND provider_ref IS NULL
            AND (lease_until IS NULL OR lease_until<={now})
            AND (setup=1 OR EXISTS (SELECT 1 FROM household WHERE chat_id={tg.chat_id} AND bot_id={tg.bot_id}
               AND partner_a={tg.a} AND partner_b={tg.b} AND proof_a=1 AND proof_b=1))
            ORDER BY id LIMIT 1)
         RETURNING id,chat_id,bot_id,actor_id,update_id,access_epoch,attempts,failures,spec AS payload"
    )
    .update_returning_as::<Job>()
    .await?;
    let Some(job) = job else {
        return Ok(false);
    };
    let delivery = Box::pin(deliver_leased(tg, &job, transient, tick_offset));
    let sent = match job.run(true, delivery).await {
        // No send has started. Leave the lease in place so the worker rechecks after it expires.
        Err(error) if error.is::<telegram::MembershipUnavailable>() => return Ok(false),
        result => result?,
    };
    Ok(tick_offset.is_none() || sent)
}

async fn deliver_leased(
    tg: &Telegram,
    job: &Job,
    transient: Option<ReplySpec>,
    tick_offset: Option<i64>,
) -> Result<bool> {
    let mut scope = job.scope(None);
    let spec: ReplySpec = match transient {
        Some(reply) if serde_json::to_string(&reply)? == job.payload => reply,
        _ => serde_json::from_str(&job.payload)?,
    };
    let epoch = if spec.setup() {
        telegram::setup(tg).await?.map(|(epoch, _)| epoch)
    } else {
        telegram::proven_epoch(tg).await?
    };
    if let Some(epoch) = epoch {
        scope.access_epoch = epoch;
    }
    let card = turn::render(&scope, &spec).await?;
    let Some(card) = card else {
        release(job, &scope, &spec).await?;
        return Ok(false);
    };
    // Keep Google event details in memory between membership checks, outside the durable reply.
    let preview = if matches!(spec.parts.as_slice(), [Part::NextEvent]) {
        let preview = calendar::next_message().await.ok();
        if telegram::verify_group().await? != Some(scope.access_epoch) {
            release(job, &scope, &spec).await?;
            return Ok(false);
        }
        preview
    } else {
        None
    };
    let Some(mut card) = begin_send(job, &scope, &card, tick_offset).await? else {
        return Ok(false);
    };
    let mut params = preview.unwrap_or_else(|| json!({"text":card.text}));
    params["chat_id"] = json!(scope.chat_id);
    let tokens: Vec<_> = card.buttons.iter().map(|_| laravel::str::random(32)).collect();
    if !tokens.is_empty() {
        let keyboard: Vec<_> = card
            .buttons
            .iter()
            .zip(&tokens)
            .map(|(button, token)| json!([{"text":button.label,"callback_data":token}]))
            .collect();
        params["reply_markup"] = json!({"inline_keyboard":keyboard});
    }
    let outcome = telegram::send(tg, params, card.photo.take()).await;
    let sent = matches!(outcome, Delivery::Sent(_));
    finish_send(job, &scope, &card, tokens, outcome).await?;
    Ok(sent)
}

async fn release(job: &Job, scope: &Scope, spec: &ReplySpec) -> Result<()> {
    let state = if !spec.setup()
        && spec.addressed_to(scope)
        && (reminders::delivery_id(spec).is_some() || !scope.is_current().await?)
    {
        "new"
    } else {
        "done"
    };
    db::query!(
        "UPDATE effects SET state={state},lease_until=NULL WHERE id={job.id} AND chat_id={job.chat_id}
           AND bot_id={job.bot_id} AND state='leased' AND attempts={job.attempts}"
    )
    .update()
    .await?;
    Ok(())
}

async fn begin_send(job: &Job, scope: &Scope, card: &Card, tick_offset: Option<i64>) -> Result<Option<Card>> {
    db::transaction(async |tx| {
        let Some(mut current) = turn::resolve(scope, &card.sources).await? else {
            release(job, scope, &card.sources).await?;
            return Ok(None);
        };
        let ready = current.sources == card.sources;
        let spec = serde_json::to_string(&current.sources)?;
        let state = if ready { "sending" } else { "new" };
        let now = wall_now();
        let send_until = now + LEASE_SECONDS;
        let until = ready.then_some(send_until);
        let claimed = db::query!(
            tx,
            "UPDATE effects SET state={state},lease_until={until},access_epoch={scope.access_epoch},spec={spec}
             WHERE id={job.id} AND chat_id={job.chat_id} AND bot_id={job.bot_id} AND state='leased'
               AND attempts={job.attempts} AND lease_until>{now} AND spec={job.payload} AND provider_ref IS NULL"
        )
        .update()
        .await?;
        if !ready || claimed != 1 {
            return Ok(None);
        }
        if let Some(offset) = tick_offset
            && !reminders::begin(scope, &mut current, wall_now().saturating_add(offset)).await?
        {
            db::query!(
                tx,
                "UPDATE effects SET state='new',lease_until=NULL WHERE id={job.id} AND chat_id={job.chat_id}"
            )
            .update()
            .await?;
            return Ok(None);
        }
        let mut renewed = false;
        for part in &mut current.sources.parts {
            renewed |= match part {
                Part::Budget(reply) => budget::renew(scope, reply, send_until).await?,
                Part::Memory(reply) => memory::renew(scope, reply).await?,
                Part::Receipt(reply) => receipts::renew(scope, reply, send_until).await?,
                _ => false,
            };
        }
        if renewed {
            current = turn::resolve(scope, &current.sources)
                .await?
                .ok_or_else(|| laravel::Error::msg("Reply controls unavailable"))?;
            let spec = serde_json::to_string(&current.sources)?;
            db::query!(
                tx,
                "UPDATE effects SET spec={spec} WHERE id={job.id} AND chat_id={job.chat_id} AND bot_id={job.bot_id}"
            )
            .update()
            .await?;
        }
        Ok(Some(current))
    })
    .await
}

async fn finish_send(job: &Job, scope: &Scope, card: &Card, tokens: Vec<String>, outcome: Delivery) -> Result<()> {
    db::transaction(async |tx| {
        let (state, provider, retry) = match outcome {
            Delivery::Sent(id) => ("done", Some(id), None),
            Delivery::Uncertain => ("uncertain", None, None),
            Delivery::RetryAfter(delay) if job.failures < MAX_RETRIES => {
                ("new", None, Some(wall_now().saturating_add(delay)))
            }
            Delivery::RetryAfter(_) | Delivery::Rejected => ("failed", None, None),
        };
        let failures = job.failures + i64::from(retry.is_some());
        let recorded = db::query!(
            tx,
            "UPDATE effects SET state={state},provider_ref={provider},lease_until={retry},failures={failures}
             WHERE id={job.id} AND chat_id={job.chat_id} AND bot_id={job.bot_id}
               AND attempts={job.attempts} AND state='sending'"
        )
        .update()
        .await?;
        if recorded != 1 {
            return Ok(());
        }
        reminders::settle(scope, &card.sources, state).await?;
        if matches!(state, "failed" | "uncertain") {
            retire_unbound_receipts(scope, &card.sources).await?;
        }
        if state == "failed"
            && reminders::delivery_id(&card.sources).is_none()
            && !card.sources.setup()
            && card.sources.parts != [Part::Retry]
        {
            queue(
                scope,
                &format!("retry:{}", job.id),
                &[ReplySpec::new(vec![Part::Retry])?],
            )
            .await?;
        }
        let Some(message_id) = provider else {
            return Ok(());
        };
        if card.sources.setup() {
            telegram::bind_challenge(scope, message_id).await?;
        } else if scope.is_current().await? {
            for (button, token) in card.buttons.iter().zip(tokens) {
                let target = button.target;
                let [a, b] = button.permitted;
                let action = serde_json::to_string(&button.action)?;
                let now = wall_now();
                let bound = db::query!(
                    tx,
                    "UPDATE drafts SET reply_message_id={message_id}
                     WHERE chat_id={scope.chat_id} AND id={target.id}
                       AND version={target.version} AND access_epoch={scope.access_epoch}
                       AND status='pending' AND expires_at>{now}
                       AND (purpose<>'decision' OR reply_message_id IS NULL OR reply_message_id={message_id})"
                )
                .update()
                .await?;
                if bound == 1 {
                    db::query!(
                        tx,
                        "INSERT INTO buttons(token,chat_id,access_epoch,message_id,action,
                                             permitted_a,permitted_b,draft_id,version)
                         VALUES({token},{scope.chat_id},{scope.access_epoch},{message_id},
                                {action},{a},{b},{target.id},{target.version})"
                    )
                    .insert()
                    .await?;
                }
            }
        }
        Ok(())
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn long_work_renews_a_five_minute_hold_and_stops() {
        let app = crate::testing::configure().with_env("HUISIE_SPRITE", "true").create();
        app.scope(async || {
            tokio::time::pause();
            let hold = "sprite-env keep-awake --for 5m";
            let jobs = laravel::process::fake().with(hold, "").prevent_stray_processes();
            while_awake(async {
                tokio::time::sleep(Duration::from_secs(235)).await;
                jobs.assert_ran_times(hold, 1);
                tokio::time::sleep(Duration::from_secs(60)).await;
                jobs.assert_ran_times(hold, 2);
            })
            .await;
            tokio::time::sleep(Duration::from_secs(600)).await;
            jobs.assert_ran_times(hold, 2);
        })
        .await;
    }
}
