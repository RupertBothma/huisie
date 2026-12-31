pub mod authkit;
pub mod ledger;

use app::household::{Scope, telegram::bind_challenge};
use laravel::foundation::ApplicationBuilder;
use laravel::http::client;
use laravel::testing::prelude::*;
use serde_json::{Value, json};

pub const SECRET: &str = "fictional_secret";
pub const HEADER: &str = "X-Telegram-Bot-Api-Secret-Token";
// Laravel shares migrated test copies by database URL. Keep the two installation modes separate.
pub const TEST_DB: &str = "sqlite://storage/app/fictional.sqlite?mode=rwc";

pub fn cases() -> Value {
    serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/docs/superpowers/plans/2026-12-29-huisie-cases.json"
    )))
    .unwrap()
}

pub fn configured() -> ApplicationBuilder {
    fixture_env(app::testing::configure(), TEST_DB)
}

pub fn committed(database: &str) -> Application {
    committed_config(database).create()
}

pub fn committed_config(database: &str) -> ApplicationBuilder {
    fixture_env(app::configure().for_testing(env!("CARGO_MANIFEST_DIR")), database)
}

fn fixture_env(builder: ApplicationBuilder, database: &str) -> ApplicationBuilder {
    let ids = &cases()["actors"];
    builder
        .with_envs([
            ("DB_CONNECTION", "sqlite"),
            ("DATABASE_URL", database),
            ("HUISIE_FICTIONAL_DATABASE_URL", database),
            ("HUISIE_TEST_TELEGRAM_PORT", "1"),
            ("HUISIE_DEMO_OFFSET_SECONDS", ""),
            ("HUISIE_SPRITE", "false"),
            ("OPENAI_BASE_URL", ""),
            ("OPENAI_API_KEY", ""),
            ("HUISIE_PHOTO_DIR", ""),
            ("GOOGLE_CALENDAR_ID", ""),
            ("GOOGLE_APPLICATION_CREDENTIALS", ""),
            ("TELEGRAM_WEBHOOK_SECRET", SECRET),
            ("TELEGRAM_BOT_USERNAME", "HuisieBot"),
            ("DB_WRITE_URL", ""),
            ("DB_READ_HOSTS", ""),
        ])
        .with_env("TELEGRAM_CHAT_ID", ids["chat"].to_string())
        .with_env("TELEGRAM_BOT_TOKEN", format!("{}:fixture", ids["bot"]))
        .with_env("PARTNER_A_ID", ids["a"].to_string())
        .with_env("PARTNER_B_ID", ids["b"].to_string())
}

pub fn household() -> Application {
    configured().create()
}

pub fn message(id: i64, actor: &str, text: &str) -> Value {
    let ids = &cases()["actors"];
    json!({"update_id": id, "message": {
        "message_id": id, "chat": {"id": ids["chat"], "type":"supergroup"},
        "from": {"id": ids[actor], "is_bot": actor == "bot"}, "text": text
    }})
}

pub fn bot_message(id: i64) -> Value {
    message(id, "bot", "Huisie")["message"].take()
}

pub async fn post(app: &Application, update: Value) {
    app.post("/api/telegram")
        .header(HEADER, SECRET)
        .json(update)
        .await
        .assert_ok();
}

pub fn scope(actor: &str, inbox_id: i64, access_epoch: i64) -> Scope {
    let ids = &cases()["actors"];
    Scope {
        chat_id: ids["chat"].as_i64().unwrap(),
        actor_id: ids[actor].as_i64().unwrap(),
        update_id: inbox_id,
        access_epoch,
        inbox_attempt: None,
    }
}

pub async fn prove(app: &Application, id: i64, actor: &str, reply_to: i64) {
    let mut reply = message(id, actor, "/verify");
    reply["message"]["reply_to_message"] = bot_message(reply_to);
    post(app, reply).await;
}

pub async fn proofs(app: &Application) -> laravel::Result<Scope> {
    let scope = scope("a", 1, 1);
    post(app, message(1, "a", "/start")).await;
    assert!(bind_challenge(&scope, 80).await?);
    // The setup message above stands in for a completed /start delivery.
    laravel::db::query!("UPDATE inbox SET state='done',payload=NULL WHERE update_id=1 AND state='new'")
        .update()
        .await?;
    prove(app, 2, "a", 80).await;
    prove(app, 3, "b", 80).await;
    Ok(scope)
}

pub fn bot_identity() -> Value {
    json!({"ok":true,"result":{
        "id":cases()["actors"]["bot"],"username":"HuisieBot","is_bot":true,"can_read_all_group_messages":false
    }})
}

pub fn telegram() -> client::HttpFake {
    client::fake()
        .with("*/getMe", bot_identity())
        .with("*/getChatMemberCount", json!({"ok":true,"result":3}))
        .with("*/getChatMember", |request: &client::Request| {
            let ids = &cases()["actors"];
            let data = request.data();
            assert_eq!(data["chat_id"], ids["chat"]);
            let user = &data["user_id"];
            json!({"ok":true,"result":{"user":{"id":user,"is_bot":user==&ids["bot"]},"status":"member"}})
        })
        .prevent_stray_requests()
}
