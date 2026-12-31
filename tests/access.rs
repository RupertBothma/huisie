pub mod support;

use app::household::{
    telegram::{SETUP_PROMPT, verify_group},
    turn::{Part, ReplySpec},
    worker::{queue, work_once},
};
use laravel::{db, http::client, testing::prelude::*};
use serde_json::{Value, json};
use support::*;

fn group(members: &Value, unavailable: bool) -> client::HttpFake {
    group_with_bot(members, unavailable, "member", bot_identity())
}

fn group_with_bot(members: &Value, unavailable: bool, role: &'static str, bot: Value) -> client::HttpFake {
    let ids = &cases()["actors"];
    let members: Vec<_> = members
        .as_array()
        .unwrap()
        .iter()
        .map(|name| ids[name.as_str().unwrap()].clone())
        .collect();
    client::fake()
        .with("*/getMe", bot)
        .with("*/getChatMemberCount", json!({"ok":true,"result":members.len()}))
        .with("*/getChatMember", move |request: &client::Request| {
            let ids = &cases()["actors"];
            let data = request.data();
            let id = &data["user_id"];
            if unavailable && id == &ids["b"] {
                return json!({"ok":false,"error_code":400});
            }
            let status = if !members.contains(id) {
                "left"
            } else if id == &ids["bot"] {
                role
            } else {
                "member"
            };
            json!({"ok":true,"result":{"status":status,"user":{"id":id,"is_bot":id==&ids["bot"]}}})
        })
        .with("*/sendMessage", json!({"ok":true,"result":{"message_id":88}}))
        .with("*/answerCallbackQuery", json!({"ok":true,"result":true}))
        .prevent_stray_requests()
}

async fn drain() -> laravel::Result<()> {
    for _ in 0..10 {
        if !work_once().await? {
            return Ok(());
        }
    }
    panic!("worker did not become idle");
}

fn tap(id: i64, token: &str) -> Value {
    json!({"update_id":id,"callback_query":{
        "id":format!("tap-{id}"),"message":bot_message(88),"data":token,
        "from":{"id":cases()["actors"]["a"],"is_bot":false}
    }})
}

async fn outcomes() -> laravel::Result<(i64, i64, i64)> {
    let row = db::query!(
        "SELECT count(*) FILTER(WHERE operation_key='receipt:42:0') AS photos,
                count(*) FILTER(WHERE operation_key='reminder:7:0') AS reminders,
                (SELECT count(*) FROM confirmations) AS votes
         FROM effects WHERE state='done' AND provider_ref IS NOT NULL"
    )
    .select_one()
    .await?
    .unwrap();
    Ok((row.try_get("photos")?, row.try_get("reminders")?, row.try_get("votes")?))
}

#[laravel::test]
async fn verification_survives_a_restart_and_another_start(_app: Application) -> laravel::Result<()> {
    let _disk = laravel::storage::fake("local")?;
    let path = laravel::storage::disk("local")?.path("enrolment.sqlite")?.unwrap();
    let database = format!("sqlite://{}?mode=rwc", path.display());
    let first = committed(&database);
    first.command("migrate").await.assert_successful();
    first
        .scope(async || -> laravel::Result<()> {
            let http = telegram().with("*/sendMessage", json!({"ok":true,"result":{"message_id":80}}));
            post(&first, message(1, "b", "/start")).await;
            drain().await?;
            http.assert_sent(|r| r.data()["text"] == SETUP_PROMPT);
            prove(&first, 2, "b", 80).await;
            db::query!("UPDATE household SET challenge_until=1").update().await?;
            Ok(())
        })
        .await?;
    drop(first);

    let restarted = committed(&database);
    restarted
        .scope(async || -> laravel::Result<()> {
            let http = group(&cases()["access"]["verified_members"], false);
            post(&restarted, message(3, "a", "/start@HuisieBot")).await;
            drain().await?;
            http.assert_sent(|r| {
                r.data()["text"]
                    .as_str()
                    .is_some_and(|text| text.contains("already verified"))
            });
            prove(&restarted, 4, "a", 80).await;
            assert_eq!(verify_group().await?, None);
            prove(&restarted, 5, "a", 88).await;
            assert_eq!(verify_group().await?, Some(1));
            prove(&restarted, 5, "a", 88).await;
            prove(&restarted, 6, "b", 88).await;
            drain().await?;
            assert_eq!(
                http.sent()
                    .iter()
                    .filter(|r| r.data()["text"]
                        .as_str()
                        .is_some_and(|text| text.contains("both verified")))
                    .count(),
                1
            );
            Ok(())
        })
        .await
}

#[laravel::test]
async fn changed_group_blocks_retrieval(_app: Application) -> laravel::Result<()> {
    let _disk = laravel::storage::fake("local")?;
    let access = &cases()["access"];
    let verified = &access["verified_members"];
    for (members, unavailable) in [(&access["replacement_members"], false), (verified, true)] {
        let path = laravel::storage::disk("local")?
            .path(&format!("access-{unavailable}.sqlite"))?
            .unwrap();
        let database = format!("sqlite://{}?mode=rwc", path.display());
        let app = committed(&database);
        app.command("migrate").await.assert_successful();
        let token = app
            .scope(async || -> laravel::Result<String> {
                let http = group(verified, false);
                let a = proofs(&app).await?;
                assert_eq!(verify_group().await?, Some(1));
                post(&app, message(4, "a", "/notifications")).await;
                drain().await?;
                let token: String = db::query!("SELECT token FROM buttons ORDER BY rowid LIMIT 1")
                    .scalar()
                    .await?
                    .unwrap();
                // Exercise real reference delivery and one-shot taps until the domain handlers land.
                for key in ["receipt:42", "reminder:7"] {
                    queue(&a, key, &[ReplySpec::new(vec![Part::Preferences { revision: 1 }])?]).await?;
                }
                drop(http);

                let http = group(members, unavailable);
                post(&app, tap(5, &token)).await;
                drain().await?;
                let (photo_sends, reminder_sends, votes) = outcomes().await?;
                assert_eq!((photo_sends, reminder_sends, votes), (0, 0, 0));
                assert!(!http.sent().iter().any(|r| r.url().ends_with("/sendMessage")));
                assert!(!a.is_current().await?);
                assert_eq!(
                    db::query!("SELECT count(*) FROM effects WHERE state='new'")
                        .scalar::<i64>()
                        .await?,
                    Some(2)
                );
                if !unavailable {
                    let mut join = message(6, "stranger", "");
                    join["message"]["new_chat_members"] = json!([{"id":cases()["actors"]["stranger"]}]);
                    post(&app, join).await;
                }
                Ok(token)
            })
            .await?;
        drop(app);

        let restart = committed(&database);
        restart
            .scope(async || -> laravel::Result<()> {
                let http = group(verified, false);
                let id = if unavailable { 6 } else { 7 };
                prove(&restart, id, "b", 80).await;
                post(&restart, message(id + 1, "a", "/start")).await;
                drain().await?;
                prove(&restart, id + 2, "a", 88).await;
                prove(&restart, id + 3, "b", 80).await;
                assert_eq!(verify_group().await?, None);
                assert!(!work_once().await?);
                assert_eq!(outcomes().await?, (0, 0, 0));
                let sends: Vec<_> = http
                    .sent()
                    .into_iter()
                    .filter(|r| r.url().ends_with("/sendMessage"))
                    .collect();
                assert_eq!(sends.len(), 1);
                assert_eq!(sends[0].data()["text"], SETUP_PROMPT);
                prove(&restart, id + 4, "b", 88).await;
                for _ in 0..2 {
                    assert!(work_once().await?);
                }
                let b = &cases()["actors"]["b"];
                assert_eq!(
                    http.sent()
                        .iter()
                        .filter(|r| r.url().ends_with("/getChatMember") && &r.data()["user_id"] == b)
                        .count(),
                    2
                );
                post(&restart, tap(id + 5, &token)).await;
                drain().await?;
                assert_eq!(outcomes().await?, (1, 1, 0));
                Ok(())
            })
            .await?;
    }
    Ok(())
}

#[tokio::test]
async fn missing_or_malformed_privacy_flag_clears_both_proofs() -> laravel::Result<()> {
    for flag in [Some(json!("false")), None, Some(Value::Null), Some(json!(0))] {
        let app = household();
        app.scope(async || -> laravel::Result<()> {
            let mut bot = bot_identity();
            let key = "can_read_all_group_messages";
            if let Some(flag) = flag {
                bot["result"][key] = flag;
            } else {
                bot["result"].as_object_mut().unwrap().remove(key);
            }
            let http = group_with_bot(&cases()["access"]["verified_members"], false, "member", bot);
            let a = proofs(&app).await?;
            assert!(a.is_current().await?);
            assert_eq!(verify_group().await?, None);
            assert_eq!(
                db::query!("SELECT proof_a+proof_b FROM household")
                    .scalar::<i64>()
                    .await?,
                Some(0)
            );
            http.assert_sent_count(1);
            Ok(())
        })
        .await?;
    }
    Ok(())
}

#[laravel::test(app = household)]
async fn elevated_or_unrestricted_bot_cannot_verify(app: Application) -> laravel::Result<()> {
    let members = &cases()["access"]["verified_members"];
    let mut bot = bot_identity();
    bot["result"]["can_read_all_group_messages"] = json!(true);
    let http = group_with_bot(members, false, "member", bot);
    proofs(&app).await?;
    assert_eq!(verify_group().await?, None);
    drop(http);
    let _http = group_with_bot(members, false, "administrator", bot_identity());
    post(&app, message(4, "a", "/start")).await;
    assert!(app::household::telegram::bind_challenge(&scope("a", 4, 2), 81).await?);
    prove(&app, 5, "a", 81).await;
    prove(&app, 6, "b", 81).await;
    assert_eq!(verify_group().await?, None);
    Ok(())
}

#[tokio::test]
async fn demo_admin_ignores_group_chat_and_still_needs_two_replies() -> laravel::Result<()> {
    let app = configured().with_env("HUISIE_DEMO_BOT_ADMIN", "true").create();
    app.scope(async || -> laravel::Result<()> {
        let members = &cases()["access"]["verified_members"];
        let http = group_with_bot(members, false, "administrator", bot_identity()).with(
            "*/getChat",
            json!({"ok":true,"result":{"id":cases()["actors"]["chat"],"type":"group"}}),
        );
        post(&app, message(1, "a", "/start@HuisieBot")).await;
        drain().await?;
        let prompt = http
            .sent()
            .into_iter()
            .find(|r| r.url().ends_with("/sendMessage"))
            .unwrap();
        let prompt = prompt.data()["text"].as_str().unwrap().to_owned();
        assert!(prompt.contains("admin") && prompt.contains(SETUP_PROMPT));
        prove(&app, 2, "a", 88).await;
        prove(&app, 3, "a", 88).await;
        assert_eq!(verify_group().await?, None);
        // Existing rehearsals can have a first reply on a prompt with an old deadline.
        db::query!("UPDATE household SET challenge_until=1").update().await?;
        app.travel(2.days());
        prove(&app, 4, "b", 88).await;
        assert_eq!(verify_group().await?, Some(1));
        drain().await?;
        assert_eq!(
            http.sent().iter().filter(|r| r.url().ends_with("/sendMessage")).count(),
            2
        );
        http.assert_sent(|r| {
            r.data()["text"]
                .as_str()
                .is_some_and(|text| text.contains("both verified") && text.contains("admin"))
        });
        post(&app, message(5, "a", "ordinary chat")).await;
        post(&app, message(6, "b", "/unrelated private text")).await;
        let mut photo = message(7, "a", "");
        photo["message"]["photo"] = json!([{"file_id":"unaddressed"}]);
        post(&app, photo).await;
        assert_eq!(
            db::query!("SELECT count(*) FROM inbox WHERE update_id>=5")
                .scalar::<i64>()
                .await?,
            Some(0)
        );
        assert!(!work_once().await?);
        assert_eq!(verify_group().await?, Some(1));
        Ok(())
    })
    .await
}

#[tokio::test]
async fn next_event_checks_both_partners_before_and_after_the_read() -> laravel::Result<()> {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };
    let app = configured()
        .with_env("HUISIE_DEMO_BOT_ADMIN", "true")
        .with_env("GOOGLE_CALENDAR_ID", "family")
        .create();
    app.scope(async || -> laravel::Result<()> {
        let changed = Arc::new(AtomicBool::new(false));
        let group = changed.clone();
        let read = changed.clone();
        let http = group_with_bot(
            &cases()["access"]["verified_members"],
            false,
            "administrator",
            bot_identity(),
        )
        .with("*/getChat", move |_: &client::Request| {
            json!({"ok":true,"result":{"id":cases()["actors"]["chat"],"type":"supergroup",
                    "is_forum":group.load(Ordering::SeqCst)}})
        })
        .with("*/calendars/family/events*", move |_: &client::Request| {
            read.store(true, Ordering::SeqCst);
            json!({"accessRole":"writer","items":[],"nextSyncToken":"end"})
        });
        post(&app, message(1, "a", "/next@HuisieBot")).await;
        drain().await?;
        http.assert_nothing_sent();
        post(&app, message(2, "a", "/start")).await;
        drain().await?;
        prove(&app, 3, "a", 88).await;
        prove(&app, 4, "b", 88).await;
        drain().await?;
        post(&app, message(5, "a", "/next")).await;
        drain().await?;
        assert!(changed.load(Ordering::SeqCst));
        assert_eq!(verify_group().await?, None);
        assert_eq!(
            http.sent().iter().filter(|r| r.url().ends_with("/sendMessage")).count(),
            2
        );
        http.assert_not_sent(|r| {
            r.data()["text"]
                .as_str()
                .is_some_and(|text| text.contains("No upcoming"))
        });
        Ok(())
    })
    .await
}

#[tokio::test]
async fn demo_admin_rejects_public_groups_topics_and_incomplete_checks() -> laravel::Result<()> {
    let chat = &cases()["actors"]["chat"];
    for group in [
        json!({"id":chat,"type":"supergroup","username":"public"}),
        json!({"id":chat,"type":"supergroup","active_usernames":["public"]}),
        json!({"id":chat,"type":"supergroup","is_forum":true}),
        json!({"id":chat,"type":"channel"}),
        json!({"id":-1,"type":"group"}),
        Value::Null,
    ] {
        let app = configured().with_env("HUISIE_DEMO_BOT_ADMIN", "true").create();
        app.scope(async || -> laravel::Result<()> {
            let members = &cases()["access"]["verified_members"];
            let _http = group_with_bot(members, false, "administrator", bot_identity())
                .with("*/getChat", json!({"ok":true,"result":group}));
            let a = proofs(&app).await?;
            assert_eq!(verify_group().await?, None);
            assert!(!a.is_current().await?);
            Ok(())
        })
        .await?;
    }
    Ok(())
}

#[tokio::test]
async fn demo_admin_needs_a_fictional_sprite_or_test_fixture() {
    for (mode, sprite, database, valid) in [
        ("production", "true", TEST_DB, false),
        ("demo", "true", "sqlite://other", false),
        ("demo", "false", TEST_DB, false),
        ("demo", "true", TEST_DB, true),
    ] {
        let app = committed_config(TEST_DB)
            .with_envs([
                ("APP_ENV", mode),
                ("HUISIE_TEST_TELEGRAM_PORT", ""),
                ("HUISIE_SPRITE", sprite),
                ("HUISIE_FICTIONAL_DATABASE_URL", database),
                ("HUISIE_DEMO_BOT_ADMIN", "true"),
            ])
            .create();
        assert_eq!(app.boot().await.is_ok(), valid, "{mode}, sprite={sprite}, {database}");
    }
}

#[laravel::test(app = household)]
async fn current_member_check_precedes_a_tap_even_without_pending_delivery(app: Application) -> laravel::Result<()> {
    let access = &cases()["access"];
    let http = group(&access["verified_members"], false);
    proofs(&app).await?;
    post(&app, message(4, "a", "/notifications")).await;
    drain().await?;
    let token: String = db::query!("SELECT token FROM buttons ORDER BY rowid LIMIT 1")
        .scalar()
        .await?
        .unwrap();
    drop(http);
    let _http = group(&access["replacement_members"], false);
    post(&app, tap(5, &token)).await;
    assert!(work_once().await?);
    assert_eq!(outcomes().await?, (0, 0, 0));
    assert_eq!(
        db::query!("SELECT proof_a+proof_b FROM household")
            .scalar::<i64>()
            .await?,
        Some(0)
    );
    Ok(())
}

#[tokio::test]
async fn only_the_sprite_can_use_the_internal_connector() -> laravel::Result<()> {
    let gateway = "http://sprite.internal/v1/gateway/deepgram/fixture";
    for (mode, base, allowed) in [
        ("true", gateway, true),
        ("false", gateway, false),
        (
            "true",
            "http://sprite.internal.attacker.test/v1/gateway/deepgram/id",
            false,
        ),
        ("true", "http://sprite.internal:9000/v1/gateway/deepgram/id", false),
        ("true", "http://sprite.internal/v1/gateway/deepgram/../other", false),
        ("true", "http://sprite.internal/v1/gateway/deepgram/%2F", false),
        ("true", "http://sprite.internal/v1/gateway/deepgram/id?token=x", false),
        ("true", "http://user@sprite.internal/v1/gateway/deepgram/id", false),
        ("true", "http://sprite.internal/v1/other", false),
        ("false", "https://gateway.test/fixture", true),
        ("false", "", true),
    ] {
        let app = configured()
            .with_envs([
                ("HUISIE_TEST_TELEGRAM_PORT", ""),
                ("HUISIE_SPRITE", mode),
                ("DEEPGRAM_GATEWAY_BASE_URL", base),
                ("DEEPGRAM_API_KEY", "fixture"),
            ])
            .create();
        app.scope(async || -> laravel::Result<()> {
            let http = client::fake()
                .with(
                    "*/v1/listen?*",
                    json!({"results":{"channels":[{"alternatives":[{"transcript":"bread"}]}]}}),
                )
                .prevent_stray_requests();
            let response = app::household::intake::transcribe(b"OggSfixture").await;
            if !allowed {
                assert!(response.is_err());
                http.assert_nothing_sent();
            } else {
                assert_eq!(response?.text, "bread");
                let (base, auth) = if base.is_empty() {
                    ("https://api.deepgram.com", Some("Token fixture"))
                } else {
                    (base, None)
                };
                http.assert_sent(|r| {
                    r.url().starts_with(&format!("{base}/v1/listen?")) && r.header("authorization") == auth
                });
            }
            Ok(())
        })
        .await?;
    }
    Ok(())
}

fn sprite() -> Application {
    configured().with_env("HUISIE_SPRITE", "true").create()
}

const HOLD: &str = "sprite-env keep-awake --for 5m";

#[laravel::test(app = sprite)]
async fn only_claimed_work_needs_a_hold(app: Application) -> laravel::Result<()> {
    let _http = telegram().with(
        "*/sendMessage",
        json!({"ok":false,"error_code":429,"parameters":{"retry_after":600}}),
    );
    let jobs = laravel::process::fake()
        .with(HOLD, laravel::process::result().timed_out())
        .prevent_stray_processes();
    assert!(!work_once().await?);
    jobs.assert_nothing_ran();

    post(&app, message(1, "a", "/start")).await;
    assert!(work_once().await?);
    jobs.assert_ran_times(HOLD, 1);
    assert!(work_once().await?);
    jobs.assert_ran_times(HOLD, 2).assert_ran_where(|cmd| {
        !cmd.inherits_env() && cmd.timeout() == Some(3.seconds().into()) && cmd.env("PATH").is_some()
    });
    let a = scope("a", 1, 1);
    queue(&a, "paused", &[ReplySpec::new(vec![Part::Welcome])?]).await?;
    assert!(!work_once().await?);
    jobs.assert_ran_times(HOLD, 2);
    Ok(())
}

#[laravel::test(app = household)]
async fn local_worker_never_contacts_sprite(app: Application) -> laravel::Result<()> {
    let jobs = laravel::process::fake().prevent_stray_processes();
    let _http = telegram().with("*/sendMessage", json!({"ok":true,"result":{"message_id":88}}));
    post(&app, message(1, "a", "/start")).await;
    drain().await?;
    jobs.assert_nothing_ran();
    Ok(())
}

#[laravel::test]
async fn startup_identifies_the_compiled_revision_privately(_app: Application) -> laravel::Result<()> {
    use std::os::{fd::OwnedFd, unix::net::UnixDatagram};

    let _disk = laravel::storage::fake("local")?;
    let root = laravel::storage::disk("local")?.path("")?.unwrap();
    let build = option_env!("HUISIE_BUILD_ID").unwrap_or("local");
    for (command, role) in [
        ("serve", "http"),
        ("huisie:work", "worker"),
        ("huisie:tick", "tick"),
        ("migrate", "cli"),
    ] {
        // A datagram preserves write boundaries, like the service logs on the Sprite.
        let (log, stderr) = UnixDatagram::pair()?;
        log.set_read_timeout(Some(std::time::Duration::from_secs(2)))?;
        let output = std::process::Command::new(env!("CARGO_BIN_EXE_huisie"))
            .env_clear()
            .current_dir(&root)
            .env("APP_BASE_PATH", &root)
            .env("APP_ENV", "testing")
            .env("HUISIE_BUILD_ID", "runtime-override")
            .stderr(OwnedFd::from(stderr))
            .args([command, "--help"])
            .output()?;
        assert!(output.status.success(), "{command} --help failed");
        let expected = format!("huisie role={role} build={build}\n");
        let mut first = vec![0; expected.len() + 1];
        let size = log.recv(&mut first)?;
        assert_eq!(String::from_utf8_lossy(&first[..size]), expected);
        assert!(!String::from_utf8_lossy(&output.stdout).contains("huisie role="));
    }
    Ok(())
}

#[tokio::test]
async fn membership_pause_blocks_a_real_receipt_and_timed_reminder_until_both_proofs() -> laravel::Result<()> {
    use app::household::{
        intake::{Intake, IntakeAgent},
        reminders::tick,
    };
    use laravel::{ai::Agent, time::Timestamp};
    use support::ledger::{button, replies, seed, send, tap};
    let access = &cases()["access"];
    for (members, unavailable) in [
        (&access["replacement_members"], false),
        (&access["verified_members"], true),
    ] {
        let dir = ledger::private_dir();
        let app = configured()
            .with_env("HUISIE_PHOTO_DIR", dir.path().display().to_string())
            .create();
        app.scope(async || -> laravel::Result<()> {
            let image = b"\xff\xd8\xff\xe0fictional\xff\xd9";
            let http = replies(100)
                .with(
                    "*/getFile",
                    json!({"ok":true,"result":{"file_path":"photos/sample.jpg"}}),
                )
                .with(
                    "*/file/bot404:fixture/photos/sample.jpg",
                    client::response()
                        .header("content-type", "image/jpeg")
                        .body(image.to_vec()),
                );
            let original = seed(&app).await?;
            let mut receipt = cases()["dinner"]["receipt"].take();
            receipt.as_object_mut().unwrap().remove("by");
            receipt["checks"] = json!({"uncertain":[],"evidence":[]});
            let intake = |request: Value| serde_json::from_value::<Intake>(json!({"requests":[request]})).unwrap();
            let _model = IntakeAgent::fake()
                .reply(intake(
                    json!({"reminder":{"purpose":"call Mum","date":"2027-01-07","local_time":"17:00",
                    "recipients":"both","checks":{"uncertain":[],"evidence":[]}}}),
                ))
                .reply(intake(json!({"receipt":receipt})))
                .prevent_stray_prompts();
            send(&app, 4, "Remind us to call Mum on Thursday at five.", 80).await;
            drain().await?;
            post(&app, tap(5, "a", &button(&http, "Accept reminder").await?)).await;
            drain().await?;
            let mut photo = message(6, "a", "");
            photo["message"]["reply_to_message"] = bot_message(80);
            photo["message"]["photo"] = json!([{"file_id":"fixture"}]);
            post(&app, photo).await;
            drain().await?;
            post(&app, tap(7, "b", &button(&http, "Save").await?)).await;
            drain().await?;
            post(&app, tap(8, "a", &button(&http, "Open receipt").await?)).await;
            assert!(work_once().await?);
            drop(http);
            let now = cases()["dinner"]["reminder"]["fixed_at"]
                .as_str()
                .unwrap()
                .parse::<Timestamp>()?;
            {
                let blocked = group(members, unavailable);
                assert_eq!(tick(now.as_second()).await?, 0);
                drain().await?;
                blocked.assert_not_sent(|r| r.url().ends_with("/sendPhoto") || r.url().ends_with("/sendMessage"));
                assert!(!original.is_current().await?);
            }
            let http = replies(200).with("*/sendPhoto", json!({"ok":true,"result":{"message_id":900}}));
            post(&app, message(9, "a", "/start")).await;
            drain().await?;
            prove(&app, 10, "a", 200).await;
            assert_eq!(tick(now.as_second() + 60).await?, 0);
            assert!(!work_once().await?);
            prove(&app, 11, "b", 200).await;
            drain().await?;
            assert_eq!(tick(now.as_second() + 120).await?, 1);
            http.assert_sent(|r| r.url().ends_with("/sendPhoto") && r.files()[0].contents() == image);
            http.assert_sent(|r| {
                r.url().ends_with("/sendMessage") && r.data()["text"].as_str().unwrap().contains("call Mum")
            });
            Ok(())
        })
        .await?;
    }
    Ok(())
}

#[laravel::test(app = household)]
async fn paused_membership_invalidates_the_first_financial_approval(app: Application) -> laravel::Result<()> {
    use app::household::intake::{Intake, IntakeAgent};
    use laravel::ai::Agent;
    use support::ledger::{button, replies, seed, send, tap};
    let http = replies(100);
    let s = seed(&app).await?;
    let request = || {
        serde_json::from_value::<Intake>(json!({"requests":[{"hold":{
            "purpose":"Friday’s dinner","amount":4500,"category":"groceries",
            "checks":{"uncertain":[],"evidence":[]}
        }}]}))
        .unwrap()
    };
    let _model = IntakeAgent::fake()
        .reply(request())
        .reply(request())
        .prevent_stray_prompts();
    send(&app, 4, "Reserve €45 for Friday’s dinner", 80).await;
    drain().await?;
    let old = button(&http, "Approve").await?;
    post(&app, tap(5, "a", &old)).await;
    drain().await?;
    assert_eq!(db::query!("SELECT count(*) FROM votes").scalar::<i64>().await?, Some(1));
    drop(http);
    {
        let blocked = group(&cases()["access"]["replacement_members"], false);
        post(&app, tap(6, "b", &old)).await;
        drain().await?;
        blocked.assert_not_sent(|r| r.url().ends_with("/sendMessage"));
        assert!(!s.is_current().await?);
    }
    let http = replies(200);
    post(&app, message(7, "a", "/start")).await;
    drain().await?;
    prove(&app, 8, "a", 200).await;
    post(&app, tap(9, "b", &old)).await;
    drain().await?;
    assert_eq!(verify_group().await?, None);
    prove(&app, 10, "b", 200).await;
    assert_eq!(verify_group().await?, Some(2));
    post(&app, tap(11, "b", &old)).await;
    drain().await?;
    assert_eq!(
        db::query!("SELECT count(*) FROM votes JOIN proposals USING(chat_id,proposal_id,version) WHERE status='open'")
            .scalar::<i64>()
            .await?,
        Some(0)
    );
    send(&app, 12, "Reserve €45 for Friday’s dinner", 200).await;
    drain().await?;
    let fresh = button(&http, "Approve").await?;
    post(&app, tap(13, "b", &fresh)).await;
    drain().await?;
    assert_eq!(
        db::query!("SELECT count(*) FROM reservations").scalar::<i64>().await?,
        Some(0)
    );
    post(&app, tap(14, "a", &fresh)).await;
    drain().await?;
    assert_eq!(
        db::query!("SELECT count(*) FROM reservations").scalar::<i64>().await?,
        Some(1)
    );
    Ok(())
}
