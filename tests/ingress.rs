pub mod support;

use app::household::telegram::{bind_challenge, verify_group};
use laravel::{db, http::client, testing::prelude::*};
use serde_json::json;
use support::*;

async fn inbox_count() -> laravel::Result<i64> {
    Ok(db::query!("SELECT count(*) FROM inbox").scalar().await?.unwrap())
}

#[laravel::test(app = household)]
async fn reject_before_download(app: Application) -> laravel::Result<()> {
    let http = client::fake().prevent_stray_requests();
    let ids = &cases()["actors"];
    let mut media = message(1, "a", "");
    media["message"]["reply_to_message"] = bot_message(10);
    media["message"]["voice"] = json!({"file_id": "fictional"});
    app.post("/api/telegram")
        .header(HEADER, "wrong")
        .json(&media)
        .await
        .assert_forbidden();
    let mut wrong_chat = media.clone();
    wrong_chat["message"]["chat"]["id"] = ids["other_chat"].clone();
    let mut stranger = media.clone();
    stranger["message"]["from"]["id"] = ids["stranger"].clone();
    let mut bot = media;
    bot["message"]["from"]["is_bot"] = json!(true);
    let callback = json!({"update_id":2, "callback_query": {
        "id":"tap","message":bot_message(10),"data":"token",
        "from":{"id":ids["stranger"],"is_bot":false}
    }});
    for update in [wrong_chat, stranger, bot, callback, message(3, "a", "ordinary chat")] {
        post(&app, update).await;
    }
    let inbox_rows = inbox_count().await?;
    let media_fetches = http.sent().iter().filter(|r| r.url().contains("getFile")).count();
    let disclosures = http.sent().iter().filter(|r| r.url().contains("send")).count();
    assert_eq!((inbox_rows, media_fetches, disclosures), (0, 0, 0));
    http.assert_nothing_sent();
    Ok(())
}

#[laravel::test(app = household)]
async fn same_update_twice(app: Application) -> laravel::Result<()> {
    let http = client::fake().prevent_stray_requests();
    for _ in 0..2 {
        post(&app, message(1, "a", "/start")).await;
    }
    let inbox_rows = inbox_count().await?;
    assert_eq!(inbox_rows, 1);
    http.assert_nothing_sent();
    Ok(())
}

#[laravel::test(app = household)]
async fn malformed_and_oversized(app: Application) {
    app.post("/api/telegram")
        .header("content-type", "application/json")
        .body("{")
        .await
        .assert_forbidden();
    app.post("/api/telegram")
        .header(HEADER, SECRET)
        .header("content-type", "application/json")
        .body("{")
        .await
        .assert_status(400);
    app.post("/api/telegram")
        .header(HEADER, SECRET)
        .json(json!({"payload": "x".repeat(256 * 1024)}))
        .await
        .assert_status(413);
}

#[laravel::test]
async fn failed_commit_can_retry(_app: Application) -> laravel::Result<()> {
    let _disk = laravel::storage::fake("local")?;
    let path = laravel::storage::disk("local")?.path("test.sqlite")?.unwrap();
    let database = format!("sqlite://{}?mode=rwc", path.display());
    let app = committed(&database);
    app.command("migrate").await.assert_successful();
    app.scope(async || -> laravel::Result<()> {
        let http = client::fake().prevent_stray_requests();
        // The extra row violates its foreign key at COMMIT, after the update has been recorded.
        db::query!(
            "CREATE TABLE fail_commit (id INTEGER REFERENCES inbox(id) DEFERRABLE INITIALLY DEFERRED);
            CREATE TRIGGER fail_insert AFTER INSERT ON inbox BEGIN INSERT INTO fail_commit VALUES(-1); END;"
        )
        .unprepared()
        .await?;
        app.post("/api/telegram")
            .header(HEADER, SECRET)
            .json(message(1, "a", "/start"))
            .await
            .assert_status(503);
        assert_eq!(inbox_count().await?, 0);
        assert_eq!(
            db::query!("SELECT count(*) FROM household").scalar::<i64>().await?,
            Some(0)
        );
        db::query!("DROP TRIGGER fail_insert").statement().await?;
        post(&app, message(1, "a", "/start")).await;
        http.assert_nothing_sent();
        Ok(())
    })
    .await?;
    drop(app);
    let reopened = committed(&database);
    reopened
        .scope(async || -> laravel::Result<()> {
            let http = client::fake().prevent_stray_requests();
            assert_eq!(inbox_count().await?, 1);
            post(&reopened, message(1, "a", "/start")).await;
            assert_eq!(inbox_count().await?, 1);
            http.assert_nothing_sent();
            Ok(())
        })
        .await
}

#[laravel::test(app = household)]
async fn fresh_challenge_preserves_the_first_partner_and_rejects_stale_replies(
    app: Application,
) -> laravel::Result<()> {
    let http = telegram();
    assert_eq!(verify_group().await?, None);
    let scope = scope("a", 1, 1);
    post(&app, message(1, "a", "/start")).await;
    assert!(!bind_challenge(&scope, 0).await?);
    assert!(bind_challenge(&scope, 80).await?);
    prove(&app, 2, "a", 80).await;
    prove(&app, 3, "a", 80).await;
    assert_eq!(verify_group().await?, None);
    assert!(bind_challenge(&scope, 81).await?);
    prove(&app, 4, "b", 80).await;
    assert_eq!(verify_group().await?, None);
    http.assert_nothing_sent();
    prove(&app, 5, "b", 81).await;
    assert_eq!(verify_group().await?, Some(1));
    assert!(scope.is_current().await?);
    http.assert_sent_count(5);
    assert_eq!(
        db::query!("SELECT opt_in_a + opt_in_b FROM household")
            .scalar::<i64>()
            .await?,
        Some(0)
    );
    Ok(())
}

#[laravel::test(app = household)]
async fn member_join_pauses_pending_send(app: Application) -> laravel::Result<()> {
    let http = telegram();
    let pending = proofs(&app).await?;
    assert_eq!(verify_group().await?, Some(1));
    let mut join = message(4, "stranger", "");
    join["message"]["new_chat_members"] = json!([{"id":cases()["actors"]["stranger"]}]);
    post(&app, join.clone()).await;
    let verified = verify_group().await?.is_some();
    let sent = http.sent().iter().filter(|r| r.url().contains("send")).count();
    assert!(!verified && sent == 0);
    assert!(!pending.is_current().await?);
    assert!(!bind_challenge(&pending, 81).await?);
    post(&app, message(5, "b", "/start")).await;
    assert!(bind_challenge(&scope("b", 5, 2), 81).await?);
    prove(&app, 6, "a", 81).await;
    post(&app, join).await;
    prove(&app, 7, "b", 81).await;
    assert_eq!(verify_group().await?, Some(2));
    assert!(!pending.is_current().await?);
    Ok(())
}

#[laravel::test(app = household)]
async fn missing_update_and_status_changes(app: Application) -> laravel::Result<()> {
    let http = telegram();
    proofs(&app).await?;
    post(&app, message(6, "a", "/start")).await;
    assert_eq!(verify_group().await?, None);
    let status = json!({"update_id":7,"my_chat_member":{"chat":message(7,"a","")["message"]["chat"]}});
    post(&app, status.clone()).await;
    post(&app, status).await;
    let mut left = message(8, "stranger", "");
    left["message"]["left_chat_member"] = json!({"id":cases()["actors"]["stranger"]});
    post(&app, left).await;
    assert_eq!(
        db::query!("SELECT access_epoch FROM household").scalar::<i64>().await?,
        Some(4)
    );
    http.assert_nothing_sent();
    Ok(())
}

#[laravel::test(app = household)]
async fn a_replacement_revokes_access_but_a_connection_failure_only_blocks_the_lookup(
    app: Application,
) -> laravel::Result<()> {
    let http = client::fake()
        .with("*/getMe", bot_identity())
        .with("*/getChatMemberCount", json!({"ok":true,"result":3}))
        .with("*/getChatMember", |request: &client::Request| {
            let ids = &cases()["actors"];
            let mut id = request.data()["user_id"].clone();
            if id == ids["b"] {
                id = ids["stranger"].clone();
            }
            json!({"ok":true,"result":{"status":"member","user":{"id":id,"is_bot":id==ids["bot"]}}})
        })
        .prevent_stray_requests();
    proofs(&app).await?;
    assert_eq!(verify_group().await?, None);
    assert_eq!(verify_group().await?, None);
    assert_eq!(
        db::query!("SELECT access_epoch FROM household").scalar::<i64>().await?,
        Some(2)
    );
    http.assert_sent_count(5);
    drop(http);
    let unavailable = client::fake()
        .with("*/getMe", client::failed_connection())
        .prevent_stray_requests();
    post(&app, message(4, "a", "/start")).await;
    assert!(bind_challenge(&scope("a", 4, 2), 82).await?);
    prove(&app, 5, "a", 82).await;
    prove(&app, 6, "b", 82).await;
    assert!(verify_group().await.is_err());
    unavailable.assert_sent_count(1);
    drop(unavailable);
    let restored = telegram();
    assert_eq!(verify_group().await?, Some(2));
    restored.assert_sent_count(5);
    Ok(())
}

#[laravel::test(app = household)]
async fn identifies_the_source_message(app: Application) -> laravel::Result<()> {
    let http = client::fake().prevent_stray_requests();
    let mut voice = message(7, "a", "");
    voice["message"]["message_id"] = json!(37);
    voice["message"]["reply_to_message"] = bot_message(12);
    voice["message"]["voice"] = json!({"file_id":"fictional","duration":5});
    post(&app, voice).await;
    let row = db::query!("SELECT update_id,source_message_id,payload FROM inbox")
        .select_one()
        .await?
        .unwrap();
    let payload: serde_json::Value = serde_json::from_str(&row.try_get::<String>("payload")?)?;
    assert_eq!(
        (
            row.try_get::<i64>("update_id")?,
            row.try_get::<i64>("source_message_id")?,
            payload["voice"]["reply_to"].as_i64()
        ),
        (7, 37, Some(12))
    );
    assert_eq!(payload, json!({"voice":{"reply_to":12,"file_id":"fictional"}}));
    http.assert_nothing_sent();
    Ok(())
}

#[laravel::test(app = household)]
async fn addressed_commands(app: Application) -> laravel::Result<()> {
    let http = telegram();
    post(&app, message(10, "a", "/start@ElsewhereBot")).await;
    assert_eq!(inbox_count().await?, 0);
    post(&app, message(11, "a", "/start@HuisieBot")).await;
    let payload = db::query!("SELECT payload FROM inbox")
        .scalar::<String>()
        .await?
        .unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&payload)?,
        json!({"command":{"text":"/start","reply_to":null}})
    );
    assert!(bind_challenge(&scope("a", 11, 1), 30).await?);
    for (id, actor, command) in [
        (12, "a", "/verify@huisiebot"),
        (13, "b", "/verify@ElsewhereBot"),
        (14, "b", "/verify@HuisieBot"),
    ] {
        assert_eq!(verify_group().await?, None);
        let mut reply = message(id, actor, command);
        reply["message"]["reply_to_message"] = bot_message(30);
        post(&app, reply).await;
    }
    assert_eq!(verify_group().await?, Some(1));
    http.assert_sent_count(5);
    Ok(())
}

#[laravel::test(app = household)]
async fn known_ignored_messages_do_not_break_coverage(app: Application) -> laravel::Result<()> {
    let http = telegram();
    proofs(&app).await?;
    post(&app, message(4, "a", "ordinary chat")).await;
    post(&app, message(5, "b", "/start@ElsewhereBot")).await;
    post(&app, message(6, "a", "/start")).await;
    assert_eq!(inbox_count().await?, 4);
    assert_eq!(verify_group().await?, Some(1));
    post(&app, message(8, "a", "ordinary chat")).await;
    assert_eq!(verify_group().await?, None);
    http.assert_sent_count(5);
    Ok(())
}

#[laravel::test(app = household)]
async fn a_legacy_prompt_still_works_after_the_original_deadline(app: Application) -> laravel::Result<()> {
    let http = telegram();
    post(&app, message(1, "a", "/start")).await;
    assert!(bind_challenge(&scope("a", 1, 1), 90).await?);
    prove(&app, 2, "a", 90).await;
    db::query!("UPDATE household SET challenge_until=1").update().await?;
    app.travel(2.days());
    assert_eq!(verify_group().await?, None);
    http.assert_nothing_sent();
    prove(&app, 3, "b", 90).await;
    assert_eq!(verify_group().await?, Some(1));
    http.assert_sent_count(5);
    Ok(())
}

#[laravel::test(app = household)]
async fn current_member_statuses(app: Application) -> laravel::Result<()> {
    let ids = &cases()["actors"];
    let member = |actor: &str, status: &str, current: bool| json!({"ok":true,"result":{"status":status,"is_member":current,"user":{"id":ids[actor],"is_bot":actor=="bot"}}});
    let http = client::fake()
        .with("*/getMe", bot_identity())
        .with("*/getChatMemberCount", json!({"ok":true,"result":3}))
        .with(
            "*/getChatMember",
            client::sequence()
                .push(member("bot", "member", true))
                .push(member("a", "administrator", true))
                .push(member("b", "restricted", true))
                .push(member("bot", "member", true))
                .push(member("a", "creator", true))
                .push(member("b", "restricted", false)),
        )
        .prevent_stray_requests();
    proofs(&app).await?;
    assert_eq!(verify_group().await?, Some(1));
    assert_eq!(verify_group().await?, None);
    http.assert_sent_count(10);
    Ok(())
}

fn same_partner() -> Application {
    configured()
        .with_env("PARTNER_B_ID", cases()["actors"]["a"].to_string())
        .create()
}

#[laravel::test(app = same_partner)]
async fn requires_distinct_partners(app: Application) -> laravel::Result<()> {
    let http = client::fake().prevent_stray_requests();
    app.post("/api/telegram")
        .header(HEADER, SECRET)
        .json(message(1, "a", "/start"))
        .await
        .assert_forbidden();
    assert_eq!(verify_group().await?, None);
    assert_eq!(inbox_count().await?, 0);
    http.assert_nothing_sent();
    Ok(())
}

#[laravel::test(app = household)]
async fn wrong_bot_or_count_pauses_access(app: Application) -> laravel::Result<()> {
    let mut wrong_bot = bot_identity();
    wrong_bot["result"]["id"] = cases()["actors"]["stranger"].clone();
    let http = client::fake()
        .with("*/getMe", client::sequence().push(wrong_bot).push(bot_identity()))
        .with("*/getChatMemberCount", json!({"ok":true,"result":4}))
        .prevent_stray_requests();
    proofs(&app).await?;
    assert_eq!(verify_group().await?, None);
    post(&app, message(4, "a", "/start")).await;
    assert!(bind_challenge(&scope("a", 4, 2), 81).await?);
    prove(&app, 5, "a", 81).await;
    prove(&app, 6, "b", 81).await;
    assert_eq!(verify_group().await?, None);
    assert_eq!(
        db::query!("SELECT access_epoch FROM household").scalar::<i64>().await?,
        Some(3)
    );
    http.assert_sent_count(3);
    Ok(())
}

fn unrelated(id: i64) -> serde_json::Value {
    let mut other = message(id, "stranger", "unrelated");
    other["message"]["chat"]["id"] = cases()["actors"]["other_chat"].clone();
    other
}

#[laravel::test(app = household)]
async fn coverage_counts_every_authenticated_update(app: Application) -> laravel::Result<()> {
    let http = telegram();
    proofs(&app).await?;
    post(&app, unrelated(4)).await;
    post(&app, message(5, "a", "/start")).await;
    assert_eq!(verify_group().await?, Some(1));
    post(
        &app,
        json!({"update_id":6,"edited_message":message(6, "a", "edited")["message"]}),
    )
    .await;
    post(&app, message(7, "a", "/start")).await;
    assert_eq!(verify_group().await?, Some(1));
    assert_eq!(inbox_count().await?, 5);
    http.assert_sent_count(10);
    Ok(())
}

#[laravel::test(app = household)]
async fn unrelated_update_reveals_gap_immediately(app: Application) -> laravel::Result<()> {
    let http = telegram();
    let pending = proofs(&app).await?;
    app.post("/api/telegram").json(unrelated(4)).await.assert_forbidden();
    post(&app, unrelated(5)).await;
    assert!(!pending.is_current().await?);
    assert_eq!(verify_group().await?, None);
    assert_eq!(inbox_count().await?, 3);
    http.assert_nothing_sent();
    Ok(())
}

#[laravel::test(app = household)]
async fn late_jobs_do_not_rewind_or_authorise(app: Application) -> laravel::Result<()> {
    let http = telegram();
    proofs(&app).await?;
    post(&app, message(5, "a", "/start")).await;
    assert!(bind_challenge(&scope("a", 5, 2), 81).await?);
    post(&app, message(4, "a", "/spend")).await;
    prove(&app, 6, "a", 81).await;
    prove(&app, 7, "b", 81).await;
    assert_eq!(verify_group().await?, Some(2));
    assert_eq!(
        db::query!("SELECT count(*) FROM inbox WHERE update_id=4 AND (state='new' OR payload IS NOT NULL)")
            .scalar::<i64>()
            .await?,
        Some(0)
    );
    post(&app, message(9, "a", "/start")).await;
    assert!(bind_challenge(&scope("a", 9, 3), 82).await?);
    prove(&app, 8, "a", 82).await;
    prove(&app, 10, "b", 82).await;
    assert_eq!(verify_group().await?, None);
    prove(&app, 11, "a", 82).await;
    assert_eq!(verify_group().await?, Some(3));
    http.assert_sent_count(10);
    Ok(())
}

#[laravel::test(app = household)]
async fn late_membership_pauses_once_without_rewinding(app: Application) -> laravel::Result<()> {
    let http = telegram();
    proofs(&app).await?;
    post(&app, message(5, "a", "/start")).await;
    assert!(bind_challenge(&scope("a", 5, 2), 81).await?);
    let mut join = message(4, "stranger", "");
    join["message"]["new_chat_members"] = json!([{"id":cases()["actors"]["stranger"]}]);
    post(&app, join.clone()).await;
    post(&app, message(6, "a", "/start")).await;
    assert!(bind_challenge(&scope("a", 6, 3), 82).await?);
    prove(&app, 7, "a", 82).await;
    post(&app, join).await;
    prove(&app, 8, "b", 82).await;
    assert_eq!(verify_group().await?, Some(3));
    http.assert_sent_count(5);
    Ok(())
}

fn shifted() -> Application {
    configured().with_env("HUISIE_DEMO_OFFSET_SECONDS", "864000").create()
}

#[laravel::test(app = shifted)]
async fn telegram_can_restart_numbering_after_a_quiet_week_without_losing_enrolment(
    app: Application,
) -> laravel::Result<()> {
    let http = telegram();
    app.freeze_second();
    post(&app, message(100, "a", "/start")).await;
    assert!(bind_challenge(&scope("a", 100, 1), 90).await?);
    prove(&app, 101, "a", 90).await;
    prove(&app, 102, "b", 90).await;
    assert_eq!(
        db::query!("SELECT last_update_at FROM household")
            .scalar::<i64>()
            .await?,
        Some(app::household::wall_now())
    );
    app.travel(604_799.seconds());
    post(&app, message(40, "b", "/spend")).await;
    assert_eq!(verify_group().await?, Some(1));
    app.travel(1.second());
    post(&app, message(50, "b", "/start")).await;
    assert_eq!(verify_group().await?, Some(1));
    assert_eq!(
        db::query!("SELECT last_update_id FROM household")
            .scalar::<i64>()
            .await?,
        Some(50)
    );
    post(&app, message(52, "b", "/start")).await;
    assert_eq!(verify_group().await?, None);
    http.assert_sent_count(10);
    Ok(())
}

#[laravel::test]
async fn replacement_bot_can_start_lower(_app: Application) -> laravel::Result<()> {
    replace_bot(100).await
}

#[laravel::test]
async fn replacement_bot_can_reuse_update_id(_app: Application) -> laravel::Result<()> {
    replace_bot(999_998).await
}

async fn replace_bot(first_id: i64) -> laravel::Result<()> {
    let _disk = laravel::storage::fake("local")?;
    let path = laravel::storage::disk("local")?.path("bot-switch.sqlite")?.unwrap();
    let database = format!("sqlite://{}?mode=rwc", path.display());
    let original = committed_config(&database)
        .with_env("TELEGRAM_BOT_TOKEN", "505:fixture")
        .create();
    original.command("migrate").await.assert_successful();
    let original_id = original
        .scope(async || -> laravel::Result<i64> {
            let http = client::fake().prevent_stray_requests();
            post(&original, message(999_998, "a", "/start")).await;
            let id = db::query!("SELECT id FROM inbox").scalar::<i64>().await?.unwrap();
            let pending = scope("a", id, 1);
            assert!(bind_challenge(&pending, 80).await?);
            for (id, actor) in [(999_999, "a"), (1_000_000, "b")] {
                let mut proof = message(id, actor, "/verify");
                proof["message"]["reply_to_message"] = bot_message(80);
                proof["message"]["reply_to_message"]["from"]["id"] = json!(505);
                post(&original, proof).await;
            }
            assert!(pending.is_current().await?);
            db::query!("UPDATE household SET opt_in_a=1,opt_in_b=1")
                .update()
                .await?;
            http.assert_nothing_sent();
            Ok(id)
        })
        .await?;
    let replacement = committed(&database);
    replacement
        .scope(async || -> laravel::Result<()> {
            let http = telegram();
            for _ in 0..2 {
                post(&replacement, message(first_id, "b", "/start")).await;
            }
            let row = db::query!(
                "SELECT access_epoch, last_update_id, proof_a+proof_b+opt_in_a+opt_in_b AS flags FROM household"
            )
            .select_one()
            .await?
            .unwrap();
            assert_eq!(
                (
                    row.try_get::<i64>("access_epoch")?,
                    row.try_get::<i64>("last_update_id")?,
                    row.try_get::<i64>("flags")?
                ),
                (2, first_id, 0)
            );
            assert_eq!(verify_group().await?, None);
            assert_eq!(inbox_count().await?, 4);
            let id = db::query!("SELECT id FROM inbox WHERE update_id={first_id} AND bot_id=404 AND state='new'")
                .scalar::<i64>()
                .await?
                .unwrap();
            assert_ne!(id, original_id);
            assert!(bind_challenge(&scope("b", id, 2), 81).await?);
            prove(&replacement, first_id + 1, "a", 81).await;
            prove(&replacement, first_id + 2, "b", 81).await;
            assert_eq!(verify_group().await?, Some(2));
            http.assert_sent_count(5);
            Ok(())
        })
        .await?;
    original
        .scope(async || -> laravel::Result<()> {
            let http = client::fake().prevent_stray_requests();
            post(&original, message(999_998, "a", "/start")).await;
            assert_eq!(
                db::query!("SELECT access_epoch FROM household").scalar::<i64>().await?,
                Some(3)
            );
            assert_eq!(inbox_count().await?, 6);
            post(&original, message(1_000_001, "a", "/start")).await;
            assert_eq!(
                db::query!("SELECT access_epoch FROM household").scalar::<i64>().await?,
                Some(3)
            );
            http.assert_nothing_sent();
            Ok(())
        })
        .await
}
