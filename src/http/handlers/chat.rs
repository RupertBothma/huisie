use crate::{
    config::services::Huisie,
    household::{
        intake,
        planning::{assistant, board},
        playground,
        telegram::Input,
        wall_now,
    },
};
use base64::{Engine, engine::general_purpose::STANDARD};
use laravel::{
    Result,
    ai::Attachment,
    db,
    inertia::{self, Page, props},
    prelude::*,
};
use serde_json::{Value, json};

pub async fn show(session: Session) -> Result<Page> {
    let scope = playground::partner(&session).await?;
    let config = laravel::config();
    let settings = config.section::<Huisie>();
    let view = Box::pin(board::view(&scope)).await?;
    let expires = playground::expires().await?;
    let mut messages: Vec<Value> = vec![];
    for row in db::query!("SELECT body FROM guest_chat ORDER BY id").select().await? {
        messages.push(serde_json::from_str(&row.try_get::<String>("body")?)?);
    }
    let workos = crate::household::access::demo_ready(settings).await;
    let room = json!({
        "expires": expires, "now": wall_now(), "names":view["names"], "slot":view["slot"],
        "available":view["available"], "cards":view["ledger"]["state"]["cards"],
        "workos":workos, "signedIn":session.has("demo_workos"),
        "loginError":session.pull::<String>("login_error"), "voice":settings.deepgram.is_some()
    });
    Ok(inertia::render("Chat", props! { room, messages }).encrypt_history(true))
}

pub mod partner {
    use super::*;

    pub async fn update(session: Session) -> Result<Json<Value>> {
        let scope = playground::partner(&session).await?;
        db::query!("UPDATE guest_room SET actor=3-actor WHERE actor={scope.actor_id}")
            .update()
            .await?;
        Ok(Json(json!({"slot": if scope.actor_id == 1 { "b" } else { "a" }})))
    }
}

#[laravel::input]
#[validate(anyone)]
pub struct Message {
    #[validate(max_length(1200))]
    text: Option<String>,
    #[validate(max_length(64))]
    button: Option<String>,
    reply_to: Option<i64>,
    voice: Option<String>,
    photo: Option<String>,
}

pub async fn store(session: Session, Valid(input): Valid<Message>) -> Result<Json<Value>> {
    let scope = playground::partner(&session).await?;
    let config = laravel::config();
    let rooms = config.section::<Huisie>().playground.as_ref().or_abort(404)?;
    let now = wall_now();
    let mut question = input.text.as_deref().unwrap_or("").trim().to_owned();
    let mut callback = None;
    let (kind, audio, image) = match (input.button, input.voice, input.photo) {
        (Some(data), None, None) if question.is_empty() => {
            let message_id = input.reply_to.or_abort(422)?;
            let body = db::query!("SELECT body FROM guest_chat WHERE id={message_id} AND expires>{now}")
                .scalar::<String>()
                .await?
                .or_abort(410)?;
            let reply: Value = serde_json::from_str(&body)?;
            question = reply["buttons"]
                .as_array()
                .or_abort(422)?
                .iter()
                .flat_map(|row| row.as_array().into_iter().flatten())
                .find(|b| b["callback_data"] == data)
                .and_then(|b| b["text"].as_str())
                .or_abort(422)?
                .to_owned();
            callback = Some(Input::Callback {
                id: String::new(),
                message_id,
                data,
            });
            ("button", None, None)
        }
        (None, Some(encoded), None) if question.is_empty() => {
            let pcm = STANDARD
                .decode(encoded)
                .ok()
                .filter(|b| (3200..=960000).contains(&b.len()) && b.len().is_multiple_of(2))
                .or_abort(422)?;
            ("voice", Some(pcm), None)
        }
        (None, None, Some(encoded)) => {
            let bytes = STANDARD
                .decode(encoded)
                .ok()
                .filter(|b| b.len() <= 950000 && b.starts_with(&[255, 216, 255]) && b.ends_with(&[255, 217]))
                .or_abort(422)?;
            ("photo", None, Some(Attachment::from_bytes(bytes, "image/jpeg")))
        }
        (None, None, None) if !question.is_empty() => ("text", None, None),
        _ => laravel::abort!(422),
    };
    let mut previous = if let Some(target) = input.reply_to {
        db::query!("SELECT context FROM guest_chat WHERE id={target} AND expires>{now}")
            .scalar::<Option<String>>()
            .await?
            .or_abort(410)?
    } else {
        db::query!(
            "SELECT context FROM guest_chat WHERE expires>{now} AND context IS NOT NULL ORDER BY id DESC LIMIT 1"
        )
        .scalar::<String>()
        .await?
    };
    let _permit = rooms.reserve()?;
    let id = db::query!("UPDATE guest_room SET turns=turns+1 WHERE turns<30 RETURNING turns")
        .scalar::<i64>()
        .await?
        .or_abort(429)?;
    let reply = if let Some(action) = callback {
        Box::pin(assistant::answer(scope, id, action, previous, None)).await?
    } else {
        let words = if let Some(pcm) = audio {
            let transcript = intake::voice_note(&pcm).await.ok().or_abort(502)?;
            question = transcript.text;
            Some(transcript.words)
        } else {
            None
        };
        // A brief calendar detour must not replace the last price preview or extend its expiry.
        if previous.is_some()
            && input.reply_to.is_none()
            && image.is_none()
            && intake::conversation::date_follow_up(&question, crate::household::amsterdam_now()?.date())
            && db::query!(
                "SELECT json_extract(body,'$.calendar') FROM guest_chat WHERE expires>{now} ORDER BY id DESC LIMIT 1"
            )
            .scalar::<bool>()
            .await?
                == Some(true)
        {
            previous = None;
        }
        Box::pin(assistant::web(scope, id, (question.clone(), words, image), previous))
            .await
            .ok()
            .or_abort(503)?
    };
    let names = scope.names().await?;
    let turn = json!({
        "id":id, "kind":kind, "question":question, "author":names.actor(scope.actor_id,[1,2]),
        "slot": if scope.actor_id==1 {"a"} else {"b"}, "at":now, "replyTo":input.reply_to,
        "text":reply.text, "buttons":reply.buttons, "calendar":reply.calendar,
        "chart":reply.chart.map(|png| STANDARD.encode(png))
    });
    let body = turn.to_string();
    let expires = now + 900;
    db::query!("INSERT INTO guest_chat(id,body,context,expires) VALUES({id},{body},{reply.context},{expires})")
        .insert()
        .await?;
    Ok(Json(turn))
}
