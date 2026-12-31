pub mod support;

use app::household::{
    Scope,
    telegram::SETUP_PROMPT,
    turn::{Action, DraftRef, Purpose, confirm_once, draft},
    worker::work_once,
};
use laravel::{ai, db, http::client, testing::prelude::*};
use serde_json::{Value, json};
use support::*;

fn replies() -> client::HttpFake {
    telegram()
        .with("*/sendMessage", json!({"ok":true,"result":{"message_id":88}}))
        .with("*/answerCallbackQuery", json!({"ok":true,"result":true}))
}

async fn drain() -> laravel::Result<()> {
    for _ in 0..15 {
        if !work_once().await? {
            return Ok(());
        }
    }
    panic!("worker did not become idle");
}

fn tap(id: i64, actor: &str, message: i64, token: &str) -> Value {
    json!({"update_id":id,"callback_query":{
        "id":format!("tap-{id}"),"message":bot_message(message),"data":token,
        "from":{"id":cases()["actors"][actor],"is_bot":false}
    }})
}

fn callback_data(http: &client::HttpFake, index: usize) -> String {
    let send = http
        .sent()
        .into_iter()
        .rfind(|r| r.url().ends_with("/sendMessage") && !r.data()["reply_markup"].is_null())
        .unwrap();
    let value = send.data();
    let buttons: Vec<_> = value["reply_markup"]["inline_keyboard"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|row| row.as_array().unwrap())
        .collect();
    buttons[index]["callback_data"].as_str().unwrap().into()
}

#[laravel::test]
async fn one_prompt_after_crash(_app: Application) -> laravel::Result<()> {
    let _disk = laravel::storage::fake("local")?;
    let path = laravel::storage::disk("local")?.path("test.sqlite")?.unwrap();
    let database = format!("sqlite://{}?mode=rwc", path.display());
    let app = committed(&database);
    app.command("migrate").await.assert_successful();
    app.scope(async || -> laravel::Result<()> {
        let http = client::fake().prevent_stray_requests();
        let model = ai::fake().prevent_stray_prompts();
        post(&app, message(500, "a", "/start")).await;
        assert!(work_once().await?);
        model.assert_nothing_prompted();
        http.assert_nothing_sent();
        let spent: i64 = db::query!("SELECT count(*) FROM inbox WHERE state='done' AND payload IS NULL")
            .scalar()
            .await?
            .unwrap();
        assert_eq!(spent, 1);
        assert_eq!(
            db::query!("UPDATE effects SET state='leased',lease_until=0 WHERE state='new'")
                .update()
                .await?,
            1
        );
        Ok(())
    })
    .await?;
    drop(app);
    let reopened = committed(&database);
    reopened
        .scope(async || -> laravel::Result<()> {
            let http = replies();
            let model = ai::fake().prevent_stray_prompts();
            post(&reopened, message(500, "a", "/start")).await;
            drain().await?;
            let count_prompts = http.sent().iter().filter(|r| r.data()["text"] == SETUP_PROMPT).count();
            let calls_to_model = model.recorded().len();
            assert_eq!((count_prompts, calls_to_model), (1, 0));
            assert_eq!(
                db::query!("SELECT challenge_id FROM household").scalar::<i64>().await?,
                Some(88)
            );
            assert_eq!(
                db::query!("SELECT provider_ref FROM effects WHERE state='done'")
                    .scalar::<i64>()
                    .await?,
                Some(88)
            );
            Ok(())
        })
        .await
}

#[laravel::test(app = household)]
async fn wrong_message_or_old_version(app: Application) -> laravel::Result<()> {
    let http = replies();
    proofs(&app).await?;
    post(&app, message(4, "a", "/notifications")).await;
    drain().await?;
    let token = callback_data(&http, 0);
    assert!((24..=64).contains(&token.len()));
    post(&app, tap(5, "a", 89, &token)).await;
    post(&app, tap(6, "b", 88, &token)).await;
    drain().await?;
    db::query!("UPDATE drafts SET version=version+1").update().await?;
    post(&app, tap(7, "a", 88, &token)).await;
    drain().await?;
    let mutations: i64 = db::query!("SELECT count(*) FROM confirmations")
        .scalar()
        .await?
        .unwrap();
    assert_eq!(mutations, 0);
    assert_eq!(
        http.sent()
            .iter()
            .filter(|r| r.url().ends_with("/answerCallbackQuery"))
            .count(),
        3
    );
    Ok(())
}

async fn event_choice(s: Scope, target: DraftRef, action: Action) -> laravel::Result<Option<i64>> {
    let _http = replies();
    confirm_once(&s, target, action, async || {
        let id = db::query!("INSERT INTO operations DEFAULT VALUES RETURNING id")
            .insert_returning_id()
            .await?
            .unwrap();
        Ok((id, vec![]))
    })
    .await
}

#[laravel::test]
async fn one_shot_choices(_app: Application) -> laravel::Result<()> {
    let _disk = laravel::storage::fake("local")?;
    let path = laravel::storage::disk("local")?.path("test.sqlite")?.unwrap();
    let database = format!("sqlite://{}?mode=rwc", path.display());
    let first = committed(&database);
    first.command("migrate").await.assert_successful();
    let (a, b, target) = first
        .scope(async || -> laravel::Result<_> {
            let _http = replies();
            let a = proofs(&first).await?;
            let target = draft(&a, 0, Purpose::Event, &cases()["dinner"]["event"])
                .await?
                .unwrap();
            assert_eq!(draft(&a, 0, Purpose::Event, &()).await?, Some(target));
            db::query!("CREATE TABLE operations (id INTEGER PRIMARY KEY)")
                .statement()
                .await?;
            db::query!("UPDATE drafts SET reply_message_id=88 WHERE id={target.id}").update().await?;
            let mut keys = vec![];
            for choice in [Action::EventOnly, Action::AddBoth] {
                let action = serde_json::to_string(&choice)?;
                let key = laravel::str::random(32);
                db::query!("INSERT INTO buttons(token,chat_id,access_epoch,message_id,action,permitted_a,permitted_b,draft_id,version)
                        VALUES({key},{a.chat_id},1,88,{action},101,202,{target.id},{target.version})").insert().await?;
                keys.push((88,key));
            }
            assert_eq!(confirm_once(&a, target, Action::EventOnly, async || Ok((42,vec![]))).await?, None);
            let a = ledger::leased_tap(&first, 4, "a", &keys[0]).await?;
            let b = ledger::leased_tap(&first, 5, "b", &keys[1]).await?;
            assert_eq!(confirm_once(&a, target, Action::AddBoth, async || Ok((42,vec![]))).await?, None);
            let failed = confirm_once(&a, target, Action::EventOnly, async || {
                db::query!("INSERT INTO operations DEFAULT VALUES").insert().await?;
                Err(laravel::Error::msg("rolled back"))
            })
            .await;
            assert!(failed.is_err());
            assert_eq!(
                db::query!("SELECT count(*) FROM operations").scalar::<i64>().await?,
                Some(0)
            );
            assert_eq!(
                db::query!("SELECT count(*) FROM drafts WHERE status='pending' AND payload IS NOT NULL")
                    .scalar::<i64>()
                    .await?,
                Some(1)
            );
            Ok((a, b, target))
        })
        .await?;
    let second = committed(&database);
    let (a_result, b_result) = tokio::join!(
        first.scope(async || event_choice(a, target, Action::EventOnly).await),
        second.scope(async || event_choice(b, target, Action::AddBoth).await)
    );
    let (a_result, b_result) = (a_result?, b_result?);
    let accepted_choices = [a_result, b_result].into_iter().flatten().count();
    assert_eq!(accepted_choices, 1);
    second
        .scope(async || -> laravel::Result<()> {
            let (other, winning_action) = if a_result.is_some() {
                (b, Action::EventOnly)
            } else {
                (a, Action::AddBoth)
            };
            assert_eq!(
                event_choice(other, target, winning_action).await?,
                a_result.or(b_result)
            );
            assert_eq!(
                db::query!("SELECT count(*) FROM operations").scalar::<i64>().await?,
                Some(1)
            );
            assert_eq!(
                db::query!("SELECT count(*) FROM confirmations").scalar::<i64>().await?,
                Some(1)
            );
            assert_eq!(
                db::query!("SELECT count(*) FROM drafts WHERE payload IS NOT NULL")
                    .scalar::<i64>()
                    .await?,
                Some(0)
            );
            Ok(())
        })
        .await
}

#[laravel::test(app = household)]
async fn opt_ins_are_separate_reversible_and_once(app: Application) -> laravel::Result<()> {
    let http = replies();
    proofs(&app).await?;
    for (id, actor, choice, count) in [(4, "a", 0, 1), (8, "b", 0, 2), (12, "a", 1, 1)] {
        post(&app, message(id, actor, "/notifications")).await;
        drain().await?;
        let token = callback_data(&http, choice);
        let other = callback_data(&http, 1 - choice);
        post(&app, tap(id + 1, actor, 88, &token)).await;
        post(&app, tap(id + 2, actor, 88, &token)).await;
        post(&app, tap(id + 3, actor, 88, &other)).await;
        drain().await?;
        assert_eq!(
            db::query!("SELECT opt_in_a+opt_in_b FROM household")
                .scalar::<i64>()
                .await?,
            Some(count)
        );
    }
    assert_eq!(
        db::query!("SELECT count(*) FROM confirmations").scalar::<i64>().await?,
        Some(3)
    );
    assert_eq!(
        db::query!("SELECT count(*) FROM inbox WHERE payload IS NOT NULL")
            .scalar::<i64>()
            .await?,
        Some(0)
    );
    Ok(())
}

#[laravel::test(app = household)]
async fn once_runs_the_prompt_and_never_queues_raw_text(app: Application) -> laravel::Result<()> {
    let http = replies();
    post(&app, message(1, "a", "/start")).await;
    app.command("huisie:work --once").await.assert_successful();
    assert_eq!(
        http.sent().iter().filter(|r| r.data()["text"] == SETUP_PROMPT).count(),
        1
    );
    let spec: String = db::query!("SELECT spec FROM effects").scalar().await?.unwrap();
    assert!(!spec.contains(SETUP_PROMPT));
    let mut reply = message(2, "a", "ordinary private reply");
    reply["message"]["reply_to_message"] = bot_message(88);
    post(&app, reply).await;
    drain().await?;
    assert_eq!(
        db::query!("SELECT count(*) FROM inbox WHERE payload IS NOT NULL")
            .scalar::<i64>()
            .await?,
        Some(0)
    );
    assert_eq!(
        db::query!("SELECT count(*) FROM effects").scalar::<i64>().await?,
        Some(1)
    );
    Ok(())
}

#[laravel::test(app = household)]
async fn lost_ack_is_not_replayed(app: Application) -> laravel::Result<()> {
    let http = telegram().with("*/sendMessage", client::failed_connection());
    post(&app, message(1, "a", "/start")).await;
    drain().await?;
    app.travel(5.minutes());
    drain().await?;
    assert_eq!(
        db::query!("SELECT count(*) FROM effects WHERE state='uncertain'")
            .scalar::<i64>()
            .await?,
        Some(1)
    );
    http.assert_sent_count(1);
    Ok(())
}

#[laravel::test(app = household)]
async fn paused_sends_rebuild_but_old_taps_do_nothing(app: Application) -> laravel::Result<()> {
    let http = replies();
    proofs(&app).await?;
    drain().await?;
    post(&app, message(4, "a", "/notifications")).await;
    drain().await?;
    let old = callback_data(&http, 0);
    post(&app, message(5, "b", "/notifications")).await;
    assert!(work_once().await?);
    let mut join = message(6, "stranger", "");
    join["message"]["new_chat_members"] = json!([{"id":303}]);
    post(&app, join).await;
    let sends = || http.sent().iter().filter(|r| r.url().ends_with("/sendMessage")).count();
    let before = sends();
    drain().await?;
    assert_eq!(sends(), before);
    post(&app, message(7, "b", "/start")).await;
    drain().await?;
    prove(&app, 8, "a", 88).await;
    prove(&app, 9, "b", 88).await;
    drain().await?;
    assert_eq!(sends(), before + 2);
    let replacement = callback_data(&http, 0);
    assert_ne!(replacement, old);
    post(&app, tap(10, "a", 88, &old)).await;
    post(&app, tap(11, "b", 88, &replacement)).await;
    drain().await?;
    assert_eq!(
        db::query!("SELECT opt_in_a*10+opt_in_b FROM household")
            .scalar::<i64>()
            .await?,
        Some(1)
    );
    Ok(())
}

#[laravel::test(app = household)]
async fn expired_draft_and_abandoned_send(app: Application) -> laravel::Result<()> {
    let http = replies();
    proofs(&app).await?;
    post(&app, message(4, "a", "/notifications")).await;
    drain().await?;
    let token = callback_data(&http, 0);
    post(&app, message(5, "a", "/notifications")).await;
    assert!(work_once().await?);
    db::query!("UPDATE effects SET state='sending',lease_until=0 WHERE state='new'")
        .update()
        .await?;
    app.travel(24.hours());
    post(&app, tap(6, "a", 88, &token)).await;
    drain().await?;
    assert_eq!(
        db::query!("SELECT count(*) FROM effects WHERE state='uncertain'")
            .scalar::<i64>()
            .await?,
        Some(1)
    );
    assert_eq!(
        db::query!("SELECT count(*) FROM drafts WHERE payload IS NOT NULL OR status='pending'")
            .scalar::<i64>()
            .await?,
        Some(0)
    );
    assert_eq!(
        db::query!("SELECT count(*) FROM confirmations").scalar::<i64>().await?,
        Some(0)
    );
    Ok(())
}

#[laravel::test(app = household)]
async fn newer_opt_out_retires_earlier_opt_in_preview(app: Application) -> laravel::Result<()> {
    let http = replies();
    proofs(&app).await?;
    post(&app, message(4, "a", "/notifications")).await;
    drain().await?;
    let old = callback_data(&http, 0);
    post(&app, message(5, "a", "/notifications")).await;
    drain().await?;
    post(&app, tap(6, "a", 88, &callback_data(&http, 1))).await;
    drain().await?;
    post(&app, tap(7, "a", 88, &old)).await;
    drain().await?;
    assert_eq!(
        db::query!("SELECT opt_in_a FROM household").scalar::<i64>().await?,
        Some(0)
    );
    Ok(())
}

#[laravel::test(app = household)]
async fn rate_limit_honours_delay_and_caps_retries(app: Application) -> laravel::Result<()> {
    app.freeze_second();
    let http = telegram().with(
        "*/sendMessage",
        client::response()
            .status(429)
            .json(json!({"ok":false,"error_code":429,"parameters":{"retry_after":20}})),
    );
    proofs(&app).await?;
    drain().await?;
    let sent = || http.sent().iter().filter(|r| r.url().ends_with("/sendMessage")).count();
    assert_eq!(sent(), 1);
    for attempt in 1..=3 {
        app.travel(19.seconds());
        drain().await?;
        assert_eq!(sent(), attempt);
        app.travel(1.seconds());
        assert!(work_once().await?);
        assert_eq!(sent(), attempt + 1);
    }
    assert_eq!(
        db::query!("SELECT count(*) FROM effects WHERE state='failed' AND failures=3")
            .scalar::<i64>()
            .await?,
        Some(1)
    );
    assert_eq!(
        db::query!("SELECT count(*) FROM effects WHERE state='new' AND operation_key LIKE 'retry:%'")
            .scalar::<i64>()
            .await?,
        Some(1)
    );
    Ok(())
}

#[laravel::test]
async fn replacement_discards_prior_recipients_instead_of_looping(_app: Application) -> laravel::Result<()> {
    let _disk = laravel::storage::fake("local")?;
    let path = laravel::storage::disk("local")?.path("test.sqlite")?.unwrap();
    let database = format!("sqlite://{}?mode=rwc", path.display());
    let first = committed(&database);
    first.command("migrate").await.assert_successful();
    first
        .scope(async || -> laravel::Result<()> {
            let _http = replies();
            proofs(&first).await?;
            assert!(work_once().await?);
            post(&first, message(4, "a", "/notifications")).await;
            Ok(())
        })
        .await?;
    let replacement = committed_config(&database).with_env("PARTNER_A_ID", "303").create();
    replacement
        .scope(async || -> laravel::Result<()> {
            let http = replies();
            post(&replacement, message(5, "stranger", "/start")).await;
            assert!(app::household::telegram::bind_challenge(&scope("stranger", 5, 2), 81).await?);
            prove(&replacement, 6, "stranger", 81).await;
            prove(&replacement, 7, "b", 81).await;
            drain().await?;
            assert_eq!(
                http.sent().iter().filter(|r| r.url().ends_with("/sendMessage")).count(),
                1
            );
            assert_eq!(
                db::query!("SELECT count(*) FROM inbox WHERE payload IS NOT NULL")
                    .scalar::<i64>()
                    .await?,
                Some(0)
            );
            assert_eq!(
                db::query!("SELECT count(*) FROM drafts").scalar::<i64>().await?,
                Some(0)
            );
            Ok(())
        })
        .await
}

#[laravel::test(app = household)]
async fn leased_inbox_and_foreign_bot_are_not_claimed(app: Application) -> laravel::Result<()> {
    let http = replies();
    post(&app, message(29, "a", "/start")).await;
    let until = app::household::wall_now() + 60;
    db::query!("UPDATE inbox SET state='leased',lease_until={until}")
        .update()
        .await?;
    assert!(!work_once().await?);
    app.travel(61.seconds());
    assert!(work_once().await?);
    post(&app, message(30, "b", "/start")).await;
    db::query!("UPDATE inbox SET bot_id=505 WHERE state='new'")
        .update()
        .await?;
    db::query!("UPDATE effects SET bot_id=505").update().await?;
    assert!(!work_once().await?);
    http.assert_nothing_sent();
    Ok(())
}

#[laravel::test(app = household)]
async fn direct_confirmation_checks_membership_again(app: Application) -> laravel::Result<()> {
    let a = proofs(&app).await?;
    let target = draft(&a, 0, Purpose::Event, &()).await?.unwrap();
    let http = client::fake().with("*/getMe", 503).prevent_stray_requests();
    let result = confirm_once(&a, target, Action::EventOnly, async || {
        panic!("applied while disconnected")
    })
    .await;
    assert!(result.is_err());
    assert_eq!(
        db::query!("SELECT count(*) FROM confirmations").scalar::<i64>().await?,
        Some(0)
    );
    drop(http);
    let _restored = telegram();
    assert_eq!(app::household::telegram::verify_group().await?, Some(a.access_epoch));
    Ok(())
}

#[laravel::test]
async fn simultaneous_workers_send_only_once(_app: Application) -> laravel::Result<()> {
    let _disk = laravel::storage::fake("local")?;
    let path = laravel::storage::disk("local")?.path("test.sqlite")?.unwrap();
    let database = format!("sqlite://{}?mode=rwc", path.display());
    let first = committed(&database);
    first.command("migrate").await.assert_successful();
    let effect = first
        .scope(async || -> laravel::Result<i64> {
            let _http = replies();
            post(&first, message(603, "a", "/start")).await;
            assert!(work_once().await?);
            Ok(db::query!("SELECT id FROM effects").scalar().await?.unwrap())
        })
        .await?;
    let second = committed(&database);
    let deliver = async || -> laravel::Result<usize> {
        let http = telegram().with("*/sendMessage", |_: &client::Request| {
            assert!(!db::in_transaction().unwrap());
            json!({"ok":true,"result":{"message_id":88}})
        });
        app::household::worker::deliver(effect).await?;
        Ok(http.sent().len())
    };
    let (a, b) = tokio::join!(first.scope(deliver), second.scope(deliver));
    assert_eq!(a? + b?, 1);
    Ok(())
}

#[laravel::test]
async fn reclaimed_inbox_cannot_mutate_or_open_drafts(_app: Application) -> laravel::Result<()> {
    let _disk = laravel::storage::fake("local")?;
    let path = laravel::storage::disk("local")?.path("test.sqlite")?.unwrap();
    let database = format!("sqlite://{}?mode=rwc", path.display());
    let app = committed(&database);
    app.command("migrate").await.assert_successful();
    app.scope(async || -> laravel::Result<()> {
        let http = replies();
        proofs(&app).await?;
        post(&app, message(4, "a", "/notifications")).await;
        drain().await?;
        let token = callback_data(&http, 0);
        drop(http);
        let _http = client::fake()
            .with("*/answerCallbackQuery", json!({"ok":true,"result":true}))
            .with("*/getMe", move |_: &client::Request| {
                let database = database.clone();
                // Reclaim on another connection while the original worker is verifying the group.
                std::thread::spawn(move || {
                    let other = committed(&database);
                    let rt = tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()
                        .unwrap();
                    rt.block_on(other.scope(async || {
                        assert_eq!(
                            db::query!("UPDATE inbox SET attempts=attempts+1 WHERE state='leased' AND attempts=1")
                                .update()
                                .await
                                .unwrap(),
                            1
                        );
                    }));
                })
                .join()
                .unwrap();
                bot_identity()
            })
            .with("*/getChatMemberCount", json!({"ok":true,"result":3}))
            .with("*/getChatMember", |req: &client::Request| {
                let id = req.data()["user_id"].clone();
                json!({"ok":true,"result":{"user":{"id":id,"is_bot":id==404},"status":"member"}})
            })
            .prevent_stray_requests();
        post(&app, message(5, "a", "/notifications")).await;
        assert!(work_once().await?);
        post(&app, tap(6, "a", 88, &token)).await;
        assert!(work_once().await?);
        let result = db::query!(
            "SELECT opt_in_a,
                (SELECT count(*) FROM confirmations) AS actions,
                (SELECT count(*) FROM drafts) AS drafts,
                (SELECT count(*) FROM effects) AS effects,
                (SELECT count(*) FROM inbox WHERE state='leased' AND attempts=2) AS reclaimed
             FROM household"
        )
        .select_one()
        .await?
        .unwrap();
        let counts =
            ["opt_in_a", "actions", "drafts", "effects", "reclaimed"].map(|key| result.try_get::<i64>(key).unwrap());
        assert_eq!(counts, [0, 0, 1, 2, 2]);
        Ok(())
    })
    .await
}

#[laravel::test]
async fn expired_payloads_of_replaced_bot_are_purged(_app: Application) -> laravel::Result<()> {
    let _disk = laravel::storage::fake("local")?;
    let path = laravel::storage::disk("local")?.path("test.sqlite")?.unwrap();
    let database = format!("sqlite://{}?mode=rwc", path.display());
    let old = committed(&database);
    old.command("migrate").await.assert_successful();
    old.scope(async || -> laravel::Result<()> {
        let _http = replies();
        let a = proofs(&old).await?;
        assert!(
            draft(&a, 0, Purpose::Event, &cases()["dinner"]["event"])
                .await?
                .is_some()
        );
        let mut reply = message(4, "b", "ordinary private reply");
        reply["message"]["reply_to_message"] = bot_message(80);
        post(&old, reply).await;
        Ok(())
    })
    .await?;
    let chat = cases()["actors"]["chat"].as_i64().unwrap();
    let other_chat = cases()["actors"]["other_chat"].as_i64().unwrap();
    let other = committed_config(&database)
        .with_env("TELEGRAM_CHAT_ID", other_chat.to_string())
        .create();
    let mut unrelated = message(5, "a", "/start");
    unrelated["message"]["chat"]["id"] = json!(other_chat);
    post(&other, unrelated).await;
    let new = committed_config(&database)
        .with_env("TELEGRAM_BOT_TOKEN", "505:fixture")
        .create();
    new.scope(async || -> laravel::Result<()> {
        let http = client::fake().prevent_stray_requests();
        assert!(!work_once().await?);
        assert_eq!(
            db::query!("SELECT count(payload) FROM inbox WHERE chat_id={chat}")
                .scalar::<i64>()
                .await?,
            Some(2)
        );
        new.travel(24.hours());
        drain().await?;
        let old_inputs = db::query!("SELECT count(payload) FROM inbox WHERE chat_id={chat}")
            .scalar::<i64>()
            .await?;
        let old_drafts = db::query!("SELECT count(payload) FROM drafts WHERE chat_id={chat}")
            .scalar::<i64>()
            .await?;
        assert_eq!((old_inputs, old_drafts), (Some(0), Some(0)));
        assert_eq!(
            db::query!("SELECT count(*) FROM inbox WHERE state='done'")
                .scalar::<i64>()
                .await?,
            Some(4)
        );
        assert_eq!(
            db::query!("SELECT count(payload) FROM inbox WHERE chat_id={other_chat} AND state='new'")
                .scalar::<i64>()
                .await?,
            Some(1)
        );
        http.assert_nothing_sent();
        Ok(())
    })
    .await
}

#[laravel::test(app = household)]
async fn a_telegram_outage_defers_a_reply_without_repeating_setup(app: Application) -> laravel::Result<()> {
    app.freeze_second();
    proofs(&app).await?;
    let offline = client::fake().with("*/getMe", 503).prevent_stray_requests();
    for delay in [1, 2, 4, 61] {
        assert!(work_once().await?);
        assert!(!work_once().await?);
        app.travel(delay.seconds());
    }
    offline.assert_sent_count(4);
    drop(offline);

    let recovered = telegram();
    assert!(work_once().await?);
    drop(recovered);
    let limited = client::fake()
        .with("*/getMe", bot_identity())
        .with("*/getChatMemberCount", json!({"ok":true,"result":3}))
        .with("*/getChatMember", json!({"ok":false,"error_code":429}))
        .prevent_stray_requests();
    assert!(!work_once().await?);
    assert!(!work_once().await?);
    limited.assert_sent_count(3);
    drop(limited);

    app.travel(61.seconds());
    let http = replies();
    drain().await?;
    let sent: Vec<_> = http
        .sent()
        .into_iter()
        .filter(|r| r.url().ends_with("/sendMessage"))
        .collect();
    assert_eq!(sent.len(), 1);
    assert!(sent[0].data()["text"].as_str().unwrap().contains("both verified"));
    Ok(())
}

#[laravel::test(app = household)]
async fn start_after_a_wrong_bot_binds_only_current_neutral_prompt(app: Application) -> laravel::Result<()> {
    let before = replies();
    proofs(&app).await?;
    drain().await?;
    drop(before);
    let mut wrong = bot_identity();
    wrong["result"]["id"] = cases()["actors"]["stranger"].clone();
    let http = client::fake()
        .with("*/getMe", wrong)
        .with("*/sendMessage", json!({"ok":true,"result":{"message_id":89}}))
        .prevent_stray_requests();
    post(&app, message(4, "a", "/start")).await;
    drain().await?;
    let sends: Vec<_> = http
        .sent()
        .into_iter()
        .filter(|r| r.url().ends_with("/sendMessage"))
        .collect();
    assert_eq!(sends.len(), 1);
    assert_eq!(sends[0].data()["text"], SETUP_PROMPT);
    assert!(sends[0].data()["reply_markup"].is_null());
    assert_eq!(
        db::query!("SELECT challenge_id FROM household WHERE access_epoch=2 AND proof_a=0 AND proof_b=0")
            .scalar::<i64>()
            .await?,
        Some(89)
    );
    assert_eq!(
        db::query!("SELECT access_epoch FROM effects WHERE state='done' AND provider_ref=89")
            .scalar::<i64>()
            .await?,
        Some(2)
    );
    Ok(())
}

#[laravel::test(app = household)]
async fn callback_must_match_the_actual_leased_message_and_token(app: Application) -> laravel::Result<()> {
    use app::household::{telegram::Input, turn, wall_now};
    let http = replies();
    let mut s = proofs(&app).await?;
    post(&app, message(4, "a", "/notifications")).await;
    drain().await?;
    let token = callback_data(&http, 0);
    let callback = || Input::Callback {
        id: "tap-5".into(),
        message_id: 88,
        data: token.clone(),
    };
    turn::handle(s, callback()).await?;
    post(&app, tap(5, "a", 88, &callback_data(&http, 1))).await;
    let until = wall_now() + 60;
    let row = db::query!(
        "UPDATE inbox SET state='leased', attempts=1, lease_until={until}
         WHERE update_id=5 AND state='new' RETURNING id"
    )
    .update_returning()
    .await?
    .unwrap();
    s = scope("a", row.try_get("id")?, 1);
    s.inbox_attempt = Some(1);
    turn::handle(s, callback()).await?;
    assert_eq!(
        db::query!("SELECT count(*) FROM confirmations").scalar::<i64>().await?,
        Some(0)
    );
    Ok(())
}
