use super::{Scope, wall_now};
use crate::config::services::{Huisie, Telegram};
use laravel::http::{Next, middleware};
use laravel::prelude::*;
use laravel::stream::TryStreamExt;
use laravel::{Result, db};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::time::Duration;
use subtle::ConstantTimeEq;

const SECRET_HEADER: &str = "x-telegram-bot-api-secret-token";

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Input {
    Prepared(Vec<super::turn::ReplySpec>),
    Command {
        text: String,
        reply_to: Option<i64>,
    },
    Text {
        text: String,
        reply_to: i64,
    },
    Voice {
        file_id: String,
        reply_to: i64,
    },
    Photo {
        file_id: String,
        reply_to: i64,
        caption: Option<String>,
    },
    Callback {
        id: String,
        message_id: i64,
        data: String,
    },
}

enum Update {
    Ignored,
    Membership,
    Verify(i64),
    Job(Input),
}

// Request extraction loads JSON, so authenticate in middleware before entering the handler.
#[middleware]
pub async fn authenticate(request: Request, next: Next) -> Result<Response> {
    let config = laravel::config();
    let tg = config.section::<Huisie>().telegram.as_ref().or_abort(403)?;
    let mut headers = request.headers().get_all(SECRET_HEADER).iter();
    let sent = headers.next().or_abort(403)?;
    if headers.next().is_some() || !bool::from(tg.secret.as_bytes().ct_eq(sent.as_bytes())) {
        laravel::abort!(403);
    }
    if !request
        .header("content-type")
        .is_some_and(|v| v.split(';').next() == Some("application/json"))
    {
        laravel::abort!(415);
    }
    Ok(next.run(request).await)
}

pub async fn receive(request: Request) -> Result<Response> {
    let config = laravel::config();
    let tg = config.section::<Huisie>().telegram.as_ref().or_abort(403)?;
    let body: Value = request.json()?;
    let update_id = body["update_id"].as_i64().filter(|id| *id > 0).or_abort(400)?;
    let source = body["message"]["message_id"].as_i64().filter(|id| *id > 0);
    // Telegram assigns update IDs across the entire bot, including other chats.
    let (actor, update) = classify(tg, &body).unwrap_or((None, Update::Ignored));
    if record(tg, update_id, actor, source, update).await.is_err() {
        return Ok("".with_status(503));
    }
    Ok("".into_response())
}

fn in_group(tg: &Telegram, message: &Value) -> bool {
    message["chat"]["id"] == tg.chat_id && matches!(message["chat"]["type"].as_str(), Some("group" | "supergroup"))
}

fn partner(tg: &Telegram, sender: &Value) -> Option<i64> {
    let id = sender["id"].as_i64()?;
    (sender["is_bot"] == false && [tg.a, tg.b].contains(&id)).then_some(id)
}

fn bot_message(tg: &Telegram, message: &Value) -> Option<i64> {
    if !in_group(tg, message) || message["from"]["id"] != tg.bot_id || message["from"]["is_bot"] != true {
        return None;
    }
    message["message_id"].as_i64().filter(|id| *id > 0)
}

fn classify(tg: &Telegram, body: &Value) -> Option<(Option<i64>, Update)> {
    let message = &body["message"];
    if in_group(tg, &body["my_chat_member"])
        || in_group(tg, &body["chat_member"])
        || (in_group(tg, message)
            && (message.get("new_chat_members").is_some() || message.get("left_chat_member").is_some()))
    {
        return Some((None, Update::Membership));
    }

    if let Some(callback) = body.get("callback_query") {
        let message_id = bot_message(tg, &callback["message"])?;
        let actor = partner(tg, &callback["from"])?;
        let id = callback["id"].as_str()?;
        let data = callback["data"].as_str()?;
        if id.is_empty() || !(1..=64).contains(&data.len()) {
            return None;
        }
        return Some((
            Some(actor),
            Update::Job(Input::Callback {
                id: id.into(),
                message_id,
                data: data.into(),
            }),
        ));
    }

    if !in_group(tg, message) || message.get("sender_chat").is_some() {
        return None;
    }
    let actor = Some(partner(tg, &message["from"])?);
    let reply_to = bot_message(tg, &message["reply_to_message"]);
    if let Some(text) = message["text"].as_str().filter(|s| s.starts_with('/')) {
        let command = text.split_whitespace().next()?;
        let name = match command.split_once('@') {
            Some((name, target)) if tg.username.as_ref()?.eq_ignore_ascii_case(target) => name,
            Some(_) => return None,
            None => command,
        };
        if !(2..=33).contains(&name.len()) || !name[1..].bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_') {
            return None;
        }
        let text = format!("{name}{}", &text[command.len()..]);
        if text.trim() == "/verify" {
            return Some((actor, Update::Verify(reply_to?)));
        }
        return Some((actor, Update::Job(Input::Command { text, reply_to })));
    }
    let reply_to = reply_to?;
    let input = if let Some(file_id) = message["voice"]["file_id"].as_str() {
        Input::Voice {
            file_id: file_id.into(),
            reply_to,
        }
    } else if let Some(photos) = message["photo"].as_array() {
        Input::Photo {
            file_id: photos.last()?["file_id"].as_str()?.into(),
            reply_to,
            caption: message["caption"].as_str().map(String::from),
        }
    } else {
        Input::Text {
            text: message["text"].as_str()?.into(),
            reply_to,
        }
    };
    Some((actor, Update::Job(input)))
}

async fn record(tg: &Telegram, update_id: i64, actor: Option<i64>, source: Option<i64>, update: Update) -> Result<()> {
    let now = wall_now();
    let expires_at = now + 86_400;
    let payload = match &update {
        Update::Job(input) => Some(serde_json::to_string(input)?),
        _ => None,
    };

    db::transaction(async |tx| {
        let ignored = matches!(update, Update::Ignored);
        if !ignored {
            db::query!(
                tx,
                "INSERT INTO household (chat_id,partner_a,partner_b,bot_id)
                 VALUES ({tg.chat_id},{tg.a},{tg.b},{tg.bot_id}) ON CONFLICT(chat_id) DO NOTHING"
            )
            .insert()
            .await?;
        }
        let row = db::query!(
            tx,
            "SELECT access_epoch, last_update_id, last_update_at, partner_a, partner_b, bot_id,
                EXISTS (SELECT 1 FROM inbox WHERE chat_id={tg.chat_id} AND bot_id={tg.bot_id} AND update_id={update_id}) AS duplicate
             FROM household WHERE chat_id={tg.chat_id}"
        )
        .select_one()
        .await?;
        let Some(row) = row else {
            return Ok(());
        };
        let mut epoch: i64 = row.try_get("access_epoch")?;
        let bot_changed = row.try_get::<i64>("bot_id")? != tg.bot_id;
        let changed = bot_changed || row.try_get::<i64>("partner_a")? != tg.a || row.try_get::<i64>("partner_b")? != tg.b;
        let duplicate = row.try_get::<i64>("duplicate")? != 0;
        let previous = row.try_get::<Option<i64>>("last_update_id")?.filter(|_| !bot_changed);
        let last_seen = row.try_get::<Option<i64>>("last_update_at")?.filter(|_| !bot_changed);
        // After a week of inactivity Telegram can start a new sequence at a random ID.
        let idle = last_seen.is_some_and(|then| now.saturating_sub(then) >= 7 * 86_400);
        let late = !idle && previous.is_some_and(|id| id >= update_id);
        if !changed && (duplicate || (ignored && late)) {
            return Ok(());
        }
        let gap = !late && previous.is_some_and(|id| id.checked_add(1) != Some(update_id));
        if changed || gap || matches!(update, Update::Membership) {
            pause(tg, epoch).await?;
            epoch += 1;
        }
        if changed {
            db::query!(
                tx,
                "UPDATE household SET partner_a={tg.a},partner_b={tg.b},bot_id={tg.bot_id},opt_in_a=0,opt_in_b=0,
                 last_update_id={previous},last_update_at={last_seen} WHERE chat_id={tg.chat_id}"
            )
            .update()
            .await?;
        }
        if !late && !duplicate {
            db::query!(
                tx,
                "UPDATE household SET last_update_id={update_id}, last_update_at={now} WHERE chat_id={tg.chat_id}"
            )
            .update()
            .await?;
        }
        if ignored || duplicate {
            return Ok(());
        }
        if !late && let Update::Verify(message_id) = update {
            db::query!(
                tx,
                "UPDATE household SET proof_a=proof_a OR {actor}={tg.a}, proof_b=proof_b OR {actor}={tg.b}
                 WHERE chat_id={tg.chat_id} AND access_epoch={epoch} AND challenge_id={message_id} AND challenge_until>{now}"
            )
            .update()
            .await?;
        }
        // Retain a late update's ID for replay protection without dispatching the stale input.
        let payload = payload.as_deref().filter(|_| !late);
        let state = if payload.is_some() { "new" } else { "done" };
        db::query!(
            tx,
            "INSERT INTO inbox (update_id,chat_id,bot_id,actor_id,source_message_id,access_epoch,payload,state,expires_at)
             VALUES ({update_id},{tg.chat_id},{tg.bot_id},{actor},{source},{epoch},{payload},{state},{expires_at})"
        )
        .insert()
        .await?;
        Ok(())
    })
    .await
}

async fn pause(tg: &Telegram, epoch: i64) -> Result<()> {
    db::query!(
        "UPDATE household SET access_epoch=access_epoch+1,proof_a=0,proof_b=0,challenge_id=NULL,challenge_until=NULL
        WHERE chat_id={tg.chat_id} AND access_epoch={epoch}"
    )
    .update()
    .await?;
    Ok(())
}

pub const SETUP_PROMPT: &str = "Both partners, please reply to this message with /verify within 15 minutes.";

pub async fn bind_challenge(scope: &Scope, message_id: i64) -> Result<bool> {
    let config = laravel::config();
    let Some(tg) = config.section::<Huisie>().telegram.as_ref() else {
        return Ok(false);
    };
    if !scope.matches(tg) || message_id <= 0 {
        return Ok(false);
    }
    let expires = wall_now() + 15 * 60;
    let bound = db::query!(
        "UPDATE household SET challenge_id={message_id},challenge_until={expires},proof_a=0,proof_b=0
        WHERE chat_id={scope.chat_id} AND access_epoch={scope.access_epoch} AND bot_id={tg.bot_id}
          AND partner_a={tg.a} AND partner_b={tg.b} AND NOT (proof_a AND proof_b)
          AND (challenge_id IS NULL OR challenge_id < {message_id})"
    )
    .update()
    .await?;
    Ok(bound == 1)
}

impl Scope {
    pub(super) fn matches(&self, tg: &Telegram) -> bool {
        self.chat_id == tg.chat_id && [tg.a, tg.b].contains(&self.actor_id)
    }

    /// Check inside the write transaction after verify_group has run outside it.
    pub async fn is_current(&self) -> Result<bool> {
        let config = laravel::config();
        let Some(tg) = config.section::<Huisie>().telegram.as_ref() else {
            return Ok(false);
        };
        if !self.matches(tg) || proven_epoch(tg).await? != Some(self.access_epoch) {
            return Ok(false);
        }
        let Some(attempt) = self.inbox_attempt else {
            return Ok(true);
        };
        let now = wall_now();
        Ok(db::query!(
            "SELECT 1 FROM inbox WHERE chat_id={self.chat_id} AND bot_id={tg.bot_id} AND id={self.update_id}
               AND actor_id={self.actor_id} AND access_epoch={self.access_epoch} AND attempts={attempt}
               AND state='leased' AND lease_until>{now} AND expires_at>{now}"
        )
        .scalar::<i64>()
        .await?
        .is_some())
    }
}

pub(super) async fn setup_epoch(tg: &Telegram) -> Result<Option<i64>> {
    db::query!(
        "SELECT access_epoch FROM household WHERE chat_id={tg.chat_id} AND bot_id={tg.bot_id}
         AND partner_a={tg.a} AND partner_b={tg.b} AND NOT (proof_a AND proof_b)"
    )
    .scalar()
    .await
}

pub(super) async fn proven_epoch(tg: &Telegram) -> Result<Option<i64>> {
    db::query!(
        "SELECT access_epoch FROM household WHERE chat_id={tg.chat_id} AND bot_id={tg.bot_id}
        AND partner_a={tg.a} AND partner_b={tg.b} AND proof_a=1 AND proof_b=1"
    )
    .scalar()
    .await
}

pub async fn verify_group() -> Result<Option<i64>> {
    let config = laravel::config();
    let Some(tg) = config.section::<Huisie>().telegram.as_ref() else {
        return Ok(None);
    };
    let Some(epoch) = proven_epoch(tg).await? else {
        return Ok(None);
    };
    if !members_present(tg).await {
        pause(tg, epoch).await?;
        return Ok(None);
    }
    Ok(proven_epoch(tg).await?.filter(|current| *current == epoch))
}

pub(crate) async fn members_present(tg: &Telegram) -> bool {
    let Some(bot) = call(tg, "getMe", json!({})).await else {
        return false;
    };
    if bot["id"] != tg.bot_id
        || bot["is_bot"] != true
        || bot["can_read_all_group_messages"] != false
        || tg.username.as_ref().is_some_and(|expected| {
            !bot["username"]
                .as_str()
                .is_some_and(|actual| actual.eq_ignore_ascii_case(expected))
        })
        || call(tg, "getChatMemberCount", json!({"chat_id":tg.chat_id})).await != Some(json!(3))
    {
        return false;
    }
    for id in [tg.bot_id, tg.a, tg.b] {
        let Some(member) = call(tg, "getChatMember", json!({"chat_id":tg.chat_id,"user_id":id})).await else {
            return false;
        };
        let current = match member["status"].as_str() {
            Some("member") => true,
            _ if id == tg.bot_id => false,
            Some("administrator" | "creator") => true,
            Some("restricted") => member["is_member"] == true,
            _ => false,
        };
        if !current || member["user"]["id"] != id || member["user"]["is_bot"] != (id == tg.bot_id) {
            return false;
        }
    }
    true
}

pub(super) async fn call(tg: &Telegram, method: &'static str, params: Value) -> Option<Value> {
    let (success, mut body) = request(tg, method, params).await?;
    (success && body["ok"] == true && !body["result"].is_null()).then(|| body["result"].take())
}

pub(super) enum Media {
    Voice,
    Photo,
}

pub(super) const MAX_MEDIA: usize = 5 * 1024 * 1024;

pub(super) fn jpeg(bytes: &[u8]) -> bool {
    bytes.len() <= MAX_MEDIA && bytes.starts_with(b"\xff\xd8\xff") && bytes.ends_with(b"\xff\xd9")
}

pub(super) async fn download(file_id: &str, media: Media) -> Result<Vec<u8>> {
    let config = laravel::config();
    let unavailable = || laravel::Error::msg("Media unavailable");
    let tg = config.section::<Huisie>().telegram.as_ref().ok_or_else(unavailable)?;
    if file_id.is_empty() || file_id.len() > 512 || verify_group().await?.is_none() {
        return Err(unavailable());
    }
    let file = call(tg, "getFile", json!({"file_id":file_id}))
        .await
        .ok_or_else(unavailable)?;
    let path = file["file_path"].as_str().ok_or_else(unavailable)?;
    if file["file_size"].as_u64().is_some_and(|size| size > MAX_MEDIA as u64)
        || path.split('/').any(|part| {
            matches!(part, "" | "." | "..")
                || !part
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-' | b'_'))
        })
    {
        return Err(unavailable());
    }
    tokio::time::timeout(Duration::from_secs(15), async {
        let response = tg
            .client
            .get(format!("{}/{path}", tg.files))
            .redact_url()
            .stream()
            .await
            .map_err(|_| unavailable())?;
        let mime = response
            .header("content-type")
            .and_then(|v| v.split(';').next())
            .unwrap_or_default()
            .trim();
        let expected = match media {
            Media::Voice => matches!(mime, "audio/ogg" | "application/ogg"),
            Media::Photo => mime == "image/jpeg",
        };
        if !response.status().is_success()
            || !(expected || mime == "application/octet-stream")
            || response
                .header("content-length")
                .is_some_and(|v| v.parse::<usize>().ok().is_none_or(|len| len > MAX_MEDIA))
        {
            return Err(unavailable());
        }
        let mut bytes = Vec::new();
        let mut chunks = response.chunks();
        while let Some(chunk) = chunks.try_next().await.map_err(|_| unavailable())? {
            if chunk.len() > MAX_MEDIA - bytes.len() {
                return Err(unavailable());
            }
            bytes.extend_from_slice(&chunk);
        }
        let valid = match media {
            Media::Voice => bytes.starts_with(b"OggS"),
            Media::Photo => jpeg(&bytes),
        };
        valid.then_some(bytes).ok_or_else(unavailable)
    })
    .await
    .map_err(|_| unavailable())?
}

async fn request(tg: &Telegram, method: &'static str, params: Value) -> Option<(bool, Value)> {
    let response = tg
        .client
        .post(format!("{}/{method}", tg.endpoint))
        .redact_url()
        .json(params)
        .await
        .ok()?;
    Some((response.status().is_success(), response.json().ok()?))
}

pub(super) enum Delivery {
    Sent(i64),
    RetryAfter(i64),
    Rejected,
    Uncertain,
}

pub(super) async fn send(tg: &Telegram, params: Value, photo: Option<Vec<u8>>) -> Delivery {
    let response = if let Some(bytes) = photo {
        let mut fields = vec![
            ("chat_id", tg.chat_id.to_string()),
            ("caption", params["text"].as_str().unwrap_or_default().into()),
            ("protect_content", "true".into()),
        ];
        if let Some(keyboard) = params.get("reply_markup") {
            fields.push(("reply_markup", keyboard.to_string()));
        }
        tg.client
            .post(format!("{}/sendPhoto", tg.endpoint))
            .redact_url()
            .attach(
                "photo",
                laravel::http::client::Attachment::from_data(bytes, "receipt.jpg").mime("image/jpeg"),
            )
            .form(fields)
            .await
            .ok()
            .and_then(|r| Some((r.status().is_success(), r.json().ok()?)))
    } else {
        request(tg, "sendMessage", params).await
    };
    let Some((success, body)) = response else {
        return Delivery::Uncertain;
    };
    if success
        && body["ok"] == true
        && let Some(id) = body["result"]["message_id"].as_i64().filter(|id| *id > 0)
        && body["result"]["chat"]["id"].as_i64().is_none_or(|id| id == tg.chat_id)
    {
        return Delivery::Sent(id);
    }
    if body["ok"] == false {
        match body["error_code"].as_i64() {
            Some(429) => return Delivery::RetryAfter(body["parameters"]["retry_after"].as_i64().unwrap_or(1).max(1)),
            Some(400..=499) => return Delivery::Rejected,
            _ => {}
        }
    }
    Delivery::Uncertain
}
