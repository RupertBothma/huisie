//! Opt-in alerts are separate from discussions in the verified household group.
use super::{calendar, planning::assistant, telegram, wall_now};
use crate::config::services::Telegram;
use laravel::{Result, crypt, db};
use serde::{Deserialize, Serialize};
use serde_json::json;

const PAUSE: i64 = 8;
const CHAT_WINDOW: i64 = 120;
const PREVIEW_WINDOW: i64 = 900;

// Preserve the field order for queued tuples written by earlier releases.
#[derive(Serialize, Deserialize)]
struct Question {
    actor: i64,
    id: i64,
    input: telegram::Input,
    #[serde(default)]
    source: i64,
    #[serde(default)]
    saved: Option<i64>,
    #[serde(default)]
    quote: Option<telegram::Quote>,
}

fn channel(tg: &Telegram) -> String {
    format!("{}:{}:{}:{}", tg.bot_id, tg.chat_id, tg.a, tg.b)
}

pub(super) async fn reset() -> Result<()> {
    db::transaction(async |tx| {
        tx.query("UPDATE home_access SET alerts_for=NULL").update().await?;
        tx.query(
            "UPDATE home_notices SET claimed=1,payload=NULL,cancel_token=NULL,topic=NULL,answer_id=NULL,expires_at=0",
        )
        .update()
        .await?;
        Ok(())
    })
    .await
}

async fn both(group: &str) -> Result<bool> {
    Ok(db::query!("SELECT count(*) FROM home_access WHERE alerts_for={group}")
        .scalar::<i64>()
        .await?
        == Some(2))
}

fn idea_channel() -> Option<String> {
    if super::playground::enabled() || !super::home::agent() {
        return None;
    }
    laravel::config()
        .section::<crate::config::services::Huisie>()
        .telegram
        .as_ref()
        .map(channel)
}

pub(super) async fn watch_idea(idea: &assistant::watch::Idea) -> Result<Option<String>> {
    let Some(group) = idea_channel() else { return Ok(None) };
    let key = format!("idea:{}", idea.goal);
    let payload = crypt::encrypt(idea)?;
    let expires = idea.expires()?;
    let check = wall_now() + 60;
    let cancel = laravel::str::random(24);
    // A replay of a button must not restart a completed or cancelled alert.
    db::transaction(async |tx| {
        if !both(&group).await? {
            return Ok(None);
        }
        db::query!(
            tx,
            "INSERT INTO home_notices(channel,token,kind,payload,check_after,expires_at,cancel_token)
            VALUES({group},{key},'review',{payload},{check},{expires},{cancel}) ON CONFLICT(channel,token) DO NOTHING"
        )
        .insert()
        .await?;
        db::query!(
            tx,
            "SELECT cancel_token FROM home_notices WHERE channel={group} AND token={key}
            AND payload IS NOT NULL AND claimed=0"
        )
        .scalar::<String>()
        .await
    })
    .await
}

// The button can cancel only its own alert, even after the price preview has expired.
pub(super) async fn cancel_idea(cancel: &str) -> Result<bool> {
    let Some(group) = idea_channel() else { return Ok(false) };
    let now = wall_now();
    Ok(db::query!(
        "UPDATE home_notices SET claimed=1,payload=NULL,cancel_token=NULL
        WHERE channel={group} AND cancel_token={cancel} AND expires_at>{now} AND payload IS NOT NULL"
    )
    .update()
    .await?
        == 1)
}

async fn enqueue(group: &str, token: &str, kind: &str) -> Result<bool> {
    let expires = wall_now() + 900;
    Ok(db::query!(
        "INSERT INTO home_notices(channel,token,kind,expires_at) VALUES({group},{token},{kind},{expires}) ON CONFLICT(channel,token) DO NOTHING RETURNING token"
    )
    .insert_returning().await?.is_some())
}

pub(super) async fn question(
    tg: &Telegram,
    id: i64,
    sender: i64,
    sent: i64,
    source: i64,
    input: telegram::Input,
    trigger: telegram::Trigger,
) -> Result<()> {
    let now = wall_now();
    let reaction = matches!(trigger, telegram::Trigger::Reaction);
    let (heard, saved, quote, ttl) = match trigger {
        telegram::Trigger::Conversation(quote) => (Some(now), None, quote, CHAT_WINDOW),
        telegram::Trigger::Reaction => (Some(now), None, None, CHAT_WINDOW),
        telegram::Trigger::Direct(saved, quote) => (None, saved, quote, PREVIEW_WINDOW),
    };
    if !(-30..=ttl.min(300)).contains(&now.saturating_sub(sent)) {
        return Ok(());
    }
    let actor = if sender == tg.a { 1_i64 } else { 2_i64 };
    let group = channel(tg);
    let key = format!("command:{id}");
    let payload = if reaction {
        None
    } else {
        Some(crypt::encrypt(Question {
            actor,
            id,
            input,
            source,
            saved,
            quote,
        })?)
    };
    let keep = heard.is_some() && !reaction;
    let expires = now + ttl;
    db::transaction_with_attempts(3, async |tx| {
        let inserted = db::query!(tx,
            "INSERT INTO home_notices(channel,token,kind,expires_at,payload,heard_at,claimed)
            VALUES({group},{key},'link',{expires},{payload},{heard},{reaction}) ON CONFLICT(channel,token) DO NOTHING RETURNING rowid"
        ).insert_returning().await?;
        if inserted.is_some() {
            // Only the newest turn may speak. A redelivery must never restart the pause.
            db::query!(tx,
                "UPDATE home_notices SET claimed=1, payload=CASE WHEN {keep} THEN payload ELSE NULL END
                 WHERE channel={group} AND token!={key} AND heard_at IS NOT NULL AND answer_id IS NULL AND payload IS NOT NULL"
            ).update().await?;
        }
        Ok(())
    }).await
}

pub(super) async fn command(tg: &Telegram, id: i64, sender: i64, sent: i64, text: &str) -> Result<()> {
    let age = wall_now().saturating_sub(sent);
    let command = match text.trim().split_once('@') {
        Some((command, name)) if tg.username.as_ref().is_some_and(|s| s.eq_ignore_ascii_case(name)) => command,
        None => text.trim(),
        _ => return Ok(()),
    };
    let kind = match command {
        "/board" | "/start" | "/help" | "/next" => "link",
        "/notifications" => "on",
        "/stop" => "off",
        _ => return Ok(()),
    };
    if !(-30..=300).contains(&age) && kind != "off" {
        return Ok(());
    }
    let actor = if sender == tg.a { 1_i64 } else { 2_i64 };
    let group = channel(tg);
    let key = format!("command:{id}");
    db::transaction(async |_| {
        if !enqueue(&group, &key, kind).await? {
            return Ok(());
        }
        db::query!("UPDATE home_notices SET claimed=1,payload=NULL WHERE channel={group} AND heard_at IS NOT NULL AND answer_id IS NULL AND payload IS NOT NULL").update().await?;
        if kind != "link" {
            let setting = (kind == "on").then_some(&group);
            db::query!("UPDATE home_access SET alerts_for={setting} WHERE actor={actor}")
                .update()
                .await?;
            if kind == "off" {
                db::query!("UPDATE home_notices SET claimed=1,payload=NULL,cancel_token=NULL WHERE kind IN ('payday','review')")
                    .update()
                    .await?;
            }
        }
        Ok(())
    })
    .await
}

pub(super) async fn review(tg: &Telegram, source: i64) -> Result<()> {
    let group = channel(tg);
    if both(&group).await? {
        enqueue(&group, &format!("review:{source}"), "review").await?;
    }
    Ok(())
}

pub(crate) async fn payday(tg: &Telegram, now: i64) -> Result<()> {
    let local = calendar::local(now)?;
    let day = local.date().to_string();
    let time = local.strftime("%H:%M").to_string();
    let cutoff = wall_now() - 86400;
    let current = wall_now();
    db::query!(
        "UPDATE home_notices SET payload=NULL,topic=NULL,answer_id=NULL,cancel_token=NULL WHERE (payload IS NOT NULL OR topic IS NOT NULL) AND expires_at<={current}"
    )
    .update()
    .await?;
    db::query!("DELETE FROM home_notices WHERE expires_at<{cutoff}")
        .delete()
        .await?;
    let group = channel(tg);
    if ("07:00".."22:00").contains(&time.as_str())
        && both(&group).await?
        && db::query!(
            "SELECT 1 FROM financial_profiles WHERE chat_id=0 AND json_extract(profile,'$.next_pay')={day}
                    AND json_extract(profile,'$.check_time')<={time}"
        )
        .scalar::<i64>()
        .await?
        .is_some()
    {
        enqueue(&group, &format!("payday:{day}"), "payday").await?;
    }
    Ok(())
}

pub(super) async fn preview_context(reference: &str) -> Result<Option<String>> {
    if super::playground::enabled() {
        let Some(id) = reference.parse::<i64>().ok().filter(|v| *v > 0) else {
            return Ok(None);
        };
        let now = wall_now();
        return db::query!("SELECT context FROM guest_chat WHERE id={id} AND expires>{now} AND context IS NOT NULL")
            .scalar::<String>()
            .await;
    }
    let config = laravel::config();
    let Some(tg) = &config.section::<crate::config::services::Huisie>().telegram else {
        return Ok(None);
    };
    if !reference.parse::<i64>().is_ok_and(|v| v > 0) {
        return Ok(None);
    }
    let group = channel(tg);
    let key = format!("command:{reference}");
    let now = wall_now();
    db::query!(
        "SELECT payload FROM home_notices WHERE channel={group} AND token={key}
        AND claimed=1 AND answer_id IS NOT NULL AND expires_at>{now} AND payload IS NOT NULL"
    )
    .scalar::<String>()
    .await
}

async fn current(group: &str, turn: i64) -> Result<bool> {
    let now = wall_now();
    Ok(db::query!(
        "SELECT 1 FROM home_notices WHERE channel={group} AND rowid={turn} AND expires_at>{now}
         AND (heard_at IS NULL OR (payload IS NOT NULL AND NOT EXISTS (
           SELECT 1 FROM home_notices WHERE channel={group} AND rowid>{turn} AND heard_at IS NOT NULL
         )))"
    )
    .scalar::<i64>()
    .await?
    .is_some())
}

// A side question restarts the pause without refreshing the original quote.
async fn last_preview(group: &str, turn: i64, now: i64) -> Result<(Option<String>, bool, Option<String>)> {
    let last = db::query!(
        "SELECT payload, MAX(CASE WHEN answer_id IS NOT NULL THEN expires_at END) OVER () AS last_reply,
         FIRST_VALUE(topic) OVER (ORDER BY rowid DESC) AS latest
         FROM home_notices WHERE channel={group} AND rowid<{turn} AND expires_at>{now}
         AND (answer_id IS NOT NULL OR topic='dismissed')
         ORDER BY CASE WHEN payload IS NOT NULL OR topic='dismissed' THEN 0 ELSE 1 END, rowid DESC LIMIT 1"
    )
    .select_one()
    .await?;
    Ok(match last {
        Some(row) => (
            row.try_get::<Option<String>>("payload")?,
            row.try_get::<Option<i64>>("last_reply")?
                .is_some_and(|t| t - PREVIEW_WINDOW > now - 60),
            row.try_get::<Option<String>>("latest")?,
        ),
        None => (None, false, None),
    })
}

async fn conversation(
    group: &str,
    turn: i64,
    scope: super::Scope,
    latest: Question,
) -> Result<Option<assistant::Answer>> {
    if !current(group, turn).await? {
        return Ok(None);
    }
    let now = wall_now();
    let earlier = db::query!(
        "SELECT payload FROM home_notices WHERE channel={group} AND rowid<{turn} AND heard_at IS NOT NULL
         AND answer_id IS NULL AND expires_at>{now} AND payload IS NOT NULL ORDER BY rowid DESC LIMIT 5"
    )
    .select()
    .await?;
    let id = latest.id;
    let mut messages = std::collections::BTreeMap::new();
    let mut add = |q: Question| {
        if let Some(quote) = q.quote {
            messages.entry(quote.source).or_insert((quote.actor, quote.input));
        }
        messages.insert(q.source, (q.actor, q.input));
    };
    for row in earlier.iter().rev() {
        add(crypt::decrypt(&row.try_get::<String>("payload")?)?);
    }
    add(latest);
    let skip = messages.len().saturating_sub(6);
    let messages = messages.into_values().skip(skip).collect();
    let (previous, recent, topic) = last_preview(group, turn, now).await?;
    // Let a correction or command interrupt a slow transcription or model request.
    let task = Box::pin(assistant::participate(scope, id, messages, previous, recent, topic));
    let mut task = std::pin::pin!(super::worker::while_awake(task));
    loop {
        tokio::select! {
            result = &mut task => return result,
            _ = tokio::time::sleep(std::time::Duration::from_secs(1)) => {
                if !current(group, turn).await? {
                    return Ok(None);
                }
            }
        }
    }
}

fn home_scope(actor_id: i64) -> super::Scope {
    super::Scope {
        chat_id: 0,
        actor_id,
        access_epoch: 1,
        update_id: 0,
        inbox_attempt: None,
    }
}

// Claim before sending. Losing a hint is preferable to replaying an uncertain Telegram request.
pub(super) async fn deliver(tg: &Telegram) -> Result<bool> {
    let group = channel(tg);
    let now = wall_now();
    let ready = now - PAUSE;
    let Some(row) = db::query!(
        "UPDATE home_notices SET claimed=1 WHERE rowid=(
        SELECT rowid FROM home_notices WHERE channel={group} AND claimed=0 AND expires_at>{now}
        AND (heard_at IS NULL OR heard_at<={ready}) AND (check_after IS NULL OR check_after<={now})
        ORDER BY check_after IS NOT NULL,heard_at IS NOT NULL,rowid LIMIT 1
        ) RETURNING rowid AS turn,kind,token,payload,heard_at,check_after"
    )
    .update_returning()
    .await?
    else {
        return Ok(false);
    };
    let kind = row.try_get::<String>("kind")?;
    let turn = row.try_get::<i64>("turn")?;
    let automatic = row.try_get::<Option<i64>>("heard_at")?.is_some();
    let token = row.try_get::<String>("token")?;
    let question = row.try_get::<Option<String>>("payload")?;
    let check = row.try_get::<Option<i64>>("check_after")?.is_some();
    let mut idea = None;
    if check {
        if !super::home::agent() || !both(&group).await? {
            return Ok(false);
        }
        let Some(payload) = question.as_deref() else {
            return Ok(false);
        };
        let saved: assistant::watch::Idea = crypt::decrypt(payload)?;
        let hour = calendar::local(now)?.hour();
        let ready = if (7..22).contains(&hour) {
            saved.ready(&home_scope(1)).await.unwrap_or(Some(false))
        } else {
            Some(false)
        };
        if ready == Some(false) {
            let later = now + 900;
            db::query!(
                "UPDATE home_notices SET claimed=0,check_after={later} WHERE channel={group} AND token={token}
                AND payload IS NOT NULL AND expires_at>{now}"
            )
            .update()
            .await?;
            return Ok(false);
        }
        if ready.is_none() {
            db::query!(
                "UPDATE home_notices SET payload=NULL,cancel_token=NULL WHERE channel={group} AND token={token}"
            )
            .update()
            .await?;
            return Ok(false);
        }
        idea = Some(saved);
    }
    if automatic && (!super::home::agent() || question.is_none()) {
        return Ok(false);
    }
    if question.is_some() && !automatic && !check {
        db::query!("UPDATE home_notices SET payload=NULL WHERE channel={group} AND token={token}")
            .update()
            .await?;
    }
    match telegram::members_present(tg).await {
        Ok(true) => (),
        Ok(false) => {
            reset().await?;
            return Ok(false);
        }
        Err(_) => return Ok(false),
    }
    let agreed = both(&group).await?;
    let mut context = None;
    let mut topic = None;
    let mut chart = None;
    let mut reply_to_message = None;
    let mut ask = false;
    let mut mention = None;
    let mut buttons = vec![];
    let answer;
    let message = match kind.as_str() {
        "link" if question.is_some() && super::home::agent() => {
            let payload = question.as_deref().unwrap_or_default();
            let queued: Question = crypt::decrypt(payload)?;
            let actor = queued.actor;
            let source = queued.source;
            reply_to_message = (source > 0).then_some(source);
            let scope = home_scope(actor);
            let tapped = matches!(queued.input, telegram::Input::Callback { .. });
            let mut response = if automatic {
                let Ok(Some(response)) = Box::pin(conversation(&group, turn, scope, queued)).await else {
                    return Ok(false);
                };
                response
            } else {
                let Question {
                    id,
                    input,
                    saved,
                    quote,
                    ..
                } = queued;
                let reply_to = match &input {
                    telegram::Input::Text { reply_to, .. }
                    | telegram::Input::Voice { reply_to, .. }
                    | telegram::Input::Photo { reply_to, .. } => *reply_to,
                    telegram::Input::Command { reply_to, .. } => reply_to.unwrap_or(0),
                    telegram::Input::Callback { message_id, .. } => *message_id,
                    _ => return Ok(false),
                };
                let (previous, topic) = if reply_to != 0 {
                    match db::query!(
                        "SELECT payload,topic FROM home_notices WHERE channel={group} AND answer_id={reply_to}
                         AND expires_at>{now} ORDER BY rowid DESC LIMIT 1"
                    )
                    .select_one()
                    .await?
                    {
                        Some(row) => (row.try_get("payload")?, row.try_get("topic")?),
                        None => (None, None),
                    }
                } else if matches!(&input, telegram::Input::Text { .. } | telegram::Input::Voice { .. })
                    || matches!(&input, telegram::Input::Command { text, .. } if text.starts_with("/ask ") || text.starts_with("/holiday ") || text.starts_with("/afford "))
                {
                    let (preview, _, detour) = last_preview(&group, turn, now).await?;
                    (preview, detour)
                } else {
                    (None, None)
                };
                let context = assistant::Context {
                    previous,
                    saved,
                    quote: quote.map(|q| (q.actor, q.input)),
                    topic,
                    explicit: reply_to != 0,
                };
                let task = Box::pin(assistant::answer(scope, id, input, context));
                super::worker::while_awake(task)
                    .await
                    .unwrap_or_else(|_| assistant::retry())
            };
            if response.dismissed && automatic {
                let expires = wall_now() + PREVIEW_WINDOW;
                db::transaction(async |tx| {
                    let dismissed = db::query!(
                        tx,
                        "UPDATE home_notices SET payload=NULL,topic='dismissed',expires_at={expires}
                        WHERE channel={group} AND rowid={turn} AND payload IS NOT NULL AND expires_at>{now}
                        AND NOT EXISTS (SELECT 1 FROM home_notices WHERE channel={group} AND rowid>{turn})"
                    )
                    .update()
                    .await?;
                    if dismissed > 0 {
                        clear_turns(tx, &group, turn).await?;
                    }
                    Ok(())
                })
                .await?;
                return Ok(false);
            }
            topic = response.topic()?;
            if super::planning::demo::active().await? {
                response.text = format!(
                    "{}\n\n{}",
                    response.language.pick(
                        "Demo · fictional finances",
                        "Demo · fictieve bedragen",
                        "Demo · fiktiewe bedrae"
                    ),
                    response.text
                );
            }
            ask = response.ask && !automatic;
            if ask && tapped {
                let names = scope.names().await?;
                let (name, user) = if actor == 1 { (names.a, tg.a) } else { (names.b, tg.b) };
                mention = Some(
                    json!({"type":"text_mention","offset":0,"length":name.encode_utf16().count(),"user":{"id":user,"is_bot":false,"first_name":name}}),
                );
                answer = format!("{name}, {}", response.text);
            } else {
                answer = response.text;
            }
            buttons = response.buttons;
            chart = response.chart.filter(|_| !ask && answer.encode_utf16().count() <= 1024);
            context = response.context;
            if !telegram::members_present(tg).await.unwrap_or(false) || !current(&group, turn).await? {
                return Ok(false);
            }
            answer.as_str()
        }
        "on" if agreed => "Both opted in to private board alerts. Use /stop to pause them.",
        "on" => "Both partners must send /notifications to enable private board alerts. Use /stop to pause.",
        "off" => "Private board alerts paused.",
        "review" if agreed && check => {
            let Some(saved) = idea else { return Ok(false) };
            let at = wall_now();
            if db::query!(
                "UPDATE home_notices SET payload=NULL,cancel_token=NULL WHERE channel={group} AND token={token}
                AND payload IS NOT NULL AND expires_at>{at}"
            )
            .update()
            .await?
                != 1
            {
                return Ok(false);
            }
            let lang = saved.language;
            buttons.push(vec![assistant::link(
                lang.pick("Review idea", "Bekijk idee", "Sien idee"),
                &format!("#goal-{}", saved.goal),
            )]);
            lang.pick(
                "A saved idea now fits the plan. Check it together.",
                "Een bewaard idee past nu in het plan. Bekijk het samen.",
                "’n Gestoorde idee pas nou by die plan. Kyk saam daarna.",
            )
        }
        "review" | "payday" if agreed => "There’s an update on your private board.",
        "link" => "Open your private board to plan together. Keep personal details there.",
        _ => return Ok(false),
    };
    if buttons.is_empty() {
        buttons.push(vec![json!({"text":"Open Huisie","url":laravel::url::to("/plan")})]);
    }
    let mut payload = json!({"chat_id":tg.chat_id,"text":message,"protect_content":true,
        "link_preview_options":{"is_disabled":true},
        "reply_markup":{"inline_keyboard":buttons}});
    if automatic {
        payload["disable_notification"] = json!(true);
    }
    if ask {
        payload["reply_markup"] =
            json!({"force_reply":true,"selective":true,"input_field_placeholder":"Reply to Huisie"});
        if let Some(entity) = mention {
            payload["entities"] = json!([entity]);
        }
    }
    if let Some(id) = reply_to_message {
        payload["reply_parameters"] = json!({"message_id":id,"allow_sending_without_reply":true});
    }
    let telegram::Delivery::Sent(answer_id) = telegram::send(tg, payload, chart).await else {
        return Ok(false);
    };
    if question.is_some() && !check {
        let expires = wall_now() + PREVIEW_WINDOW;
        db::transaction(async |tx| {
            db::query!(
                tx,
                "UPDATE home_notices SET payload={context},answer_id={answer_id},expires_at={expires},topic={topic}
                WHERE channel={group} AND token={token} AND expires_at>{now}"
            )
            .update()
            .await?;
            if automatic {
                clear_turns(tx, &group, turn).await?;
            }
            Ok(())
        })
        .await?;
    }
    Ok(true)
}

async fn clear_turns(tx: &mut db::Transaction<'_>, group: &str, turn: i64) -> Result<()> {
    db::query!(
        tx,
        "UPDATE home_notices SET payload=NULL WHERE channel={group} AND rowid<{turn}
         AND heard_at IS NOT NULL AND answer_id IS NULL AND payload IS NOT NULL"
    )
    .update()
    .await?;
    Ok(())
}
