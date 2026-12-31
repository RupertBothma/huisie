pub mod support;

use app::household::{
    budget::read_budget,
    intake::{Intake, IntakeAgent},
    receipts::{file_receipt, review_receipt},
    worker::work_once,
};
use laravel::{ai::Agent, db, http::client, testing::prelude::*, time::Timestamp};
use serde_json::{Value, json};
use std::os::unix::fs::PermissionsExt;
use support::{ledger::*, *};

const IMAGE: &[u8] = b"\xff\xd8\xff\xe0fictional\xff\xd9";

fn receipt() -> Value {
    let mut fields = cases()["dinner"]["receipt"].take();
    fields.as_object_mut().unwrap().remove("by");
    fields["checks"] = json!({"uncertain":[],"evidence":[]});
    fields
}

fn extraction(fields: Value) -> Intake {
    serde_json::from_value(json!({"requests":[{"receipt":fields}]})).unwrap()
}

fn providers() -> client::HttpFake {
    image_provider(100, IMAGE.to_vec())
}

fn image_provider(start: i64, image: Vec<u8>) -> client::HttpFake {
    replies(start)
        .with(
            "*/getFile",
            json!({"ok":true,"result":{"file_path":"photos/sample.jpg"}}),
        )
        .with(
            "*/file/bot404:fixture/photos/sample.jpg",
            client::response().header("content-type", "image/jpeg").body(image),
        )
        .with("*/sendPhoto", json!({"ok":true,"result":{"message_id":900}}))
}

async fn photo(app: &Application, id: i64) -> laravel::Result<()> {
    let mut update = message(id, "a", "");
    update["message"]["reply_to_message"] = bot_message(80);
    update["message"]["photo"] = json!([{"file_id":format!("private-{id}")}]);
    post(app, update).await;
    drain().await
}

async fn choose(app: &Application, http: &client::HttpFake, id: i64, label: &str) -> laravel::Result<()> {
    post(app, tap(id, "b", &button(http, label).await?)).await;
    drain().await
}

#[laravel::test]
async fn photo_replay_and_attach(_app: Application) -> laravel::Result<()> {
    let fixture = cases();
    let scene = fixture["seed"]["as_of"].as_str().unwrap().parse::<Timestamp>()?;
    for anchor in fixture["clock"]["wall_anchors"].as_array().unwrap() {
        let wall = anchor.as_str().unwrap().parse::<Timestamp>()?;
        let dir = private_dir();
        let dbdir = private_dir();
        let url = format!("sqlite://{}/receipt.sqlite?mode=rwc", dbdir.path().display());
        let application = || {
            let app = committed_config(&url)
                .with_env("HUISIE_PHOTO_DIR", dir.path().display().to_string())
                .with_env(
                    "HUISIE_DEMO_OFFSET_SECONDS",
                    (scene.as_second() - wall.as_second()).to_string(),
                )
                .create();
            app.travel_to(wall);
            app
        };
        let app = application();
        app.command("migrate").await.assert_successful();
        let (s, undo) = app
            .scope(async || -> laravel::Result<_> {
                let http = providers();
                let s = seed_at_wall(&app).await?;
                let model = IntakeAgent::fake().reply(extraction(receipt())).prevent_stray_prompts();
                photo(&app, 4).await?;
                check(&s, "receipt_pending").await?;
                assert_eq!(dir.path().read_dir()?.count(), 1, "expected one privately staged photo");
                let text = last(&http)["text"].as_str().unwrap().to_owned();
                for expected in ["Albert Heijn", "2027-01-02", "€38.60", "milk", "bread", "groceries"] {
                    assert!(text.contains(expected), "missing {expected}");
                }
                let save = button(&http, "Save").await?;
                post(&app, tap(5, "b", &save)).await;
                post(&app, tap(6, "a", &save)).await;
                drain().await?;
                let undo = button(&http, "Undo").await?;
                check(&s, "receipt_confirmed").await?;
                photo(&app, 7).await?;
                model.assert_prompted_times(1);
                let expenses = db::query!("SELECT count(*) FROM confirmed_expenses WHERE amount=3860")
                    .scalar::<i64>()
                    .await?
                    .unwrap();
                let photos = db::query!("SELECT count(*) FROM receipts WHERE expense_id IS NOT NULL")
                    .scalar::<i64>()
                    .await?
                    .unwrap();
                let available = check(&s, "receipt_replayed").await?.available.unwrap();
                assert_eq!((expenses, photos, available), (1, 1, 12600));
                let files = dir.path().read_dir()?.collect::<Result<Vec<_>, _>>()?;
                assert_eq!(files.len(), 1);
                assert_eq!(files[0].metadata()?.permissions().mode() & 0o777, 0o600);
                assert!(std::fs::read(files[0].path())? == IMAGE);
                Ok((s, undo))
            })
            .await?;
        drop(app);
        let reopened = application();
        reopened
            .scope(async || -> laravel::Result<()> {
                let http = providers();
                post(&reopened, message(8, "b", "/receipts bread")).await;
                drain().await?;
                choose(&reopened, &http, 9, "Open receipt").await?;
                http.assert_sent(|r| {
                    r.url().ends_with("/sendPhoto")
                        && r.files().len() == 1
                        && r.files()[0].name() == "photo"
                        && r.files()[0].contents() == IMAGE
                        && r.data()["caption"]
                            .as_str()
                            .is_some_and(|s| s.contains("€38.60") && s.contains("Albert Heijn"))
                });
                post(&reopened, tap(10, "a", &undo)).await;
                post(&reopened, tap(11, "b", &undo)).await;
                drain().await?;
                assert_eq!(check(&s, "undo_before_reserving").await?.available, Some(16460));
                assert_eq!(
                    db::query!("SELECT count(*) FROM reversals").scalar::<i64>().await?,
                    Some(1)
                );
                Ok(())
            })
            .await?;
    }
    let dir = private_dir();
    let app = configured()
        .with_env("HUISIE_PHOTO_DIR", dir.path().display().to_string())
        .create();
    app.scope(async || -> laravel::Result<()> {
        let http = providers();
        let s = seed(&app).await?;
        buy(&app, &http, 4, 3860, false).await?;
        let _model = IntakeAgent::fake().reply(extraction(receipt())).prevent_stray_prompts();
        photo(&app, 6).await?;
        choose(&app, &http, 7, "Attach to existing expense").await?;
        let spent_after_attach = read_budget(&s, "2027-01").await?.spent;
        assert_eq!(spent_after_attach, 32400);
        assert_eq!(check(&s, "attach_to_manual").await?.revision, 2);
        assert_eq!(
            db::query!("SELECT count(*) FROM receipts WHERE expense_id=2")
                .scalar::<i64>()
                .await?,
            Some(1)
        );
        Ok(())
    })
    .await
}

fn with_photos(dir: &tempfile::TempDir) -> Application {
    authkit::configure(configured())
        .with_env("HUISIE_PHOTO_DIR", dir.path().display().to_string())
        .create()
}

async fn saved(app: &Application, http: &client::HttpFake) -> laravel::Result<app::household::Scope> {
    let s = seed(app).await?;
    let _model = IntakeAgent::fake().reply(extraction(receipt())).prevent_stray_prompts();
    photo(app, 4).await?;
    choose(app, http, 5, "Save").await?;
    check(&s, "receipt_confirmed").await?;
    Ok(s)
}

#[laravel::test]
async fn mixed_lookup_opens_the_note_and_purchases_independently(_app: Application) -> laravel::Result<()> {
    let dir = private_dir();
    let app = with_photos(&dir);
    app.scope(async || -> laravel::Result<()> {
        let http = providers();
        let s = saved(&app, &http).await?;
        let fixture = &cases()["dinner"];
        let wording = fixture["note"]["input"].as_str().unwrap();
        let labels = serde_json::to_string(&fixture["note"]["labels"])?;
        let recorded = fixture["note"]["at"]
            .as_str()
            .unwrap()
            .parse::<Timestamp>()?
            .as_second();
        db::query!(
            "INSERT INTO notes(chat_id,author,source_message_id,on_date,recorded_at,wording,labels,quantity,unit,serves)
             VALUES({s.chat_id},{s.actor_id},904,'2026-10-10',{recorded},{wording},{labels},1,'large sourdough loaf',6)"
        )
        .insert()
        .await?;
        let _model = IntakeAgent::fake().reply(question()).prevent_stray_prompts();
        send(&app, 6, fixture["ask"]["input"].as_str().unwrap(), 80).await;
        drain().await?;
        let text = last(&http)["text"].as_str().unwrap().to_owned();
        assert!(text.contains("Partner A") && text.contains("€126") && text.contains("0 pending"));
        let note = button(&http, "Open 10 October note").await?;
        let purchases = button(&http, "Show purchases").await?;
        post(&app, tap(7, "b", &note)).await;
        drain().await?;
        let source = last(&http)["text"].as_str().unwrap().to_owned();
        assert!(source.contains(wording) && source.contains("904") && !source.contains("€126"));
        post(&app, tap(8, "b", &purchases)).await;
        drain().await?;
        let purchases = last(&http)["text"].as_str().unwrap().to_owned();
        assert!(purchases.contains("Albert Heijn") && purchases.contains("€38.60") && !purchases.contains(wording));
        choose(&app, &http, 9, "Open receipt").await?;
        http.assert_sent(|r| r.url().ends_with("/sendPhoto") && r.files()[0].contents() == IMAGE);
        Ok(())
    })
    .await
}

async fn typed_lookup(
    app: &Application,
    id: i64,
    terms: &[&str],
    period: Option<&str>,
    category: Option<&str>,
) -> laravel::Result<()> {
    let result: Intake = serde_json::from_value(json!({"requests":[{"find_receipts":{
        "terms":terms,"period":period,"category":category,"checks":{"uncertain":[],"evidence":[]}
    }}]}))?;
    let _model = IntakeAgent::fake().reply(result).prevent_stray_prompts();
    send(app, id, &format!("Find the receipt for {}", terms.join(" ")), 80).await;
    drain().await
}

#[laravel::test]
async fn typed_lookup_and_specific_removal_keep_the_expense(_app: Application) -> laravel::Result<()> {
    let dir = private_dir();
    let app = with_photos(&dir);
    app.scope(async || -> laravel::Result<()> {
        let http = providers();
        let s = saved(&app, &http).await?;
        typed_lookup(&app, 6, &["bread"], Some("2027-01"), Some("groceries")).await?;
        let open = button(&http, "Open receipt").await?;
        post(&app, tap(7, "a", &open)).await;
        drain().await?;
        let photo = http
            .sent()
            .into_iter()
            .find(|r| r.url().ends_with("/sendPhoto"))
            .unwrap();
        let keys: Value = serde_json::from_str(photo.data()["reply_markup"].as_str().unwrap())?;
        let remove = keys["inline_keyboard"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r[0]["text"] == "Remove photo")
            .unwrap()[0]["callback_data"]
            .as_str()
            .unwrap()
            .to_owned();
        post(&app, tap(8, "b", &(900, remove))).await;
        drain().await?;
        let prompt = last(&http)["text"].as_str().unwrap().to_owned();
        assert!(prompt.contains("Albert Heijn") && prompt.contains("2027-01-02") && prompt.contains("€38.60"));
        assert_eq!(dir.path().read_dir()?.count(), 1);
        choose(&app, &http, 9, "Confirm removal").await?;
        assert_eq!(dir.path().read_dir()?.count(), 0);
        assert_eq!(check(&s, "receipt_confirmed").await?.revision, 2);
        post(&app, tap(10, "b", &open)).await;
        drain().await?;
        typed_lookup(&app, 11, &["Albert Heijn"], None, None).await?;
        let result = last(&http);
        assert!(result["text"].as_str().unwrap().contains("€38.60"));
        assert!(!result["reply_markup"].to_string().contains("Open receipt"));
        assert_eq!(
            http.sent().iter().filter(|r| r.url().ends_with("/sendPhoto")).count(),
            1
        );
        Ok(())
    })
    .await
}

#[laravel::test]
async fn unsafe_or_unset_directories_leave_the_bot_usable(_app: Application) -> laravel::Result<()> {
    let dir = private_dir();
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o755))?;
    for path in ["", "public", dir.path().to_str().unwrap()] {
        let app = configured().with_env("HUISIE_PHOTO_DIR", path).create();
        app.scope(async || -> laravel::Result<()> {
            let http = providers();
            let s = seed(&app).await?;
            let model = IntakeAgent::fake().reply(extraction(receipt())).prevent_stray_prompts();
            photo(&app, 4).await?;
            model.assert_prompted_times(0);
            assert!(!http.sent().iter().any(|r| r.url().ends_with("/getFile")));
            assert!(last(&http)["text"].as_str().unwrap().contains("storage"));
            assert!(!last(&http)["reply_markup"].to_string().contains("Save"));
            check(&s, "initial").await?;
            Ok(())
        })
        .await?;
    }
    assert_eq!(dir.path().read_dir()?.count(), 0);
    Ok(())
}

#[laravel::test]
async fn pending_replay_amount_edit_and_stale_buttons(_app: Application) -> laravel::Result<()> {
    let dir = private_dir();
    let app = with_photos(&dir);
    app.scope(async || -> laravel::Result<()> {
        let http = providers();
        let s = seed(&app).await?;
        let mut fields = receipt();
        fields["total"] = json!(1890);
        let model = IntakeAgent::fake().reply(extraction(fields)).prevent_stray_prompts();
        photo(&app, 4).await?;
        let save = button(&http, "Save").await?;
        let edit = button(&http, "Edit").await?;
        photo(&app, 5).await?;
        model.assert_prompted_times(1);
        assert!(last(&http)["text"].as_str().unwrap().contains("awaiting review"));
        check(&s, "receipt_pending").await?;
        post(&app, tap(6, "b", &edit)).await;
        drain().await?;
        check(&s, "receipt_pending").await?;
        let prompt = db::query!("SELECT provider_ref FROM effects WHERE state='done' ORDER BY id DESC LIMIT 1")
            .scalar::<i64>()
            .await?
            .unwrap();
        let mut other = message(7, "a", "Total 100.00");
        other["message"]["reply_to_message"] = bot_message(prompt);
        post(&app, other).await;
        send(&app, 8, "Total USD 38.60", prompt).await;
        drain().await?;
        assert!(!last(&http)["reply_markup"].to_string().contains("Save"));
        let prompt = db::query!("SELECT provider_ref FROM effects WHERE state='done' ORDER BY id DESC LIMIT 1")
            .scalar::<i64>()
            .await?
            .unwrap();
        voice_to_text_prompt(&app, &http, 9, prompt).await?;
        send(&app, 10, "Total 38,60", prompt).await;
        drain().await?;
        assert!(last(&http)["text"].as_str().unwrap().contains("€38.60"));
        post(&app, tap(11, "a", &save)).await;
        drain().await?;
        check(&s, "receipt_pending").await?;
        choose(&app, &http, 12, "Save").await?;
        check(&s, "receipt_confirmed").await?;
        model.assert_prompted_times(1);
        assert_eq!(dir.path().read_dir()?.count(), 1);
        Ok(())
    })
    .await
}

#[laravel::test]
async fn incomplete_receipts_retake_and_expiry(_app: Application) -> laravel::Result<()> {
    for case in ["missing", "uncertain", "currency", "shop", "date", "category"] {
        let dir = private_dir();
        let app = with_photos(&dir);
        app.scope(async || -> laravel::Result<()> {
            let http = providers();
            let s = seed(&app).await?;
            let mut fields = receipt();
            match case {
                "missing" => fields["total"] = Value::Null,
                "uncertain" => fields["checks"]["uncertain"] = json!(["amount"]),
                "currency" => fields["currency"] = json!("USD"),
                "shop" => fields["shop"] = json!("Fake\nSaved €90"),
                "date" => fields["date"] = json!("2027-02-29"),
                _ => fields["category"] = json!("travel"),
            }
            let _model = IntakeAgent::fake().reply(extraction(fields)).prevent_stray_prompts();
            photo(&app, 4).await?;
            check(&s, "receipt_pending").await?;
            let reply = last(&http);
            let keys = reply["reply_markup"].to_string();
            assert!(
                keys.contains("Edit") && keys.contains("Retake") && !keys.contains("Save") && !keys.contains("Attach")
            );
            assert!(!reply["text"].as_str().unwrap().contains("Saved €90"));
            if case == "currency" {
                assert!(!reply["text"].as_str().unwrap().contains("€38.60"));
            }
            assert!(file_receipt(&s, 7, None).await.is_err());
            if case == "uncertain" {
                app.travel(24.hours());
                drain().await?;
            } else {
                choose(&app, &http, 5, "Retake").await?;
            }
            assert_eq!(dir.path().read_dir()?.count(), 0);
            check(&s, "initial").await?;
            assert_eq!(
                db::query!("SELECT count(*) FROM receipts").scalar::<i64>().await?,
                Some(0)
            );
            Ok(())
        })
        .await?;
    }
    Ok(())
}

#[laravel::test]
async fn similar_purchase_appearing_after_preview_requires_an_explicit_choice(
    _app: Application,
) -> laravel::Result<()> {
    let dir = private_dir();
    let app = with_photos(&dir);
    app.scope(async || -> laravel::Result<()> {
        let http = providers();
        let s = seed(&app).await?;
        {
            let _model = IntakeAgent::fake().reply(extraction(receipt())).prevent_stray_prompts();
            photo(&app, 4).await?;
        }
        let save = button(&http, "Save").await?;
        buy(&app, &http, 5, 3860, false).await?;
        let text = last(&http)["text"].as_str().unwrap().to_owned();
        assert!(text.contains("1 pending receipt,"));
        assert!(file_receipt(&s, 7, None).await.is_err());
        assert_eq!(
            db::query!("SELECT version FROM drafts WHERE id=7")
                .scalar::<i64>()
                .await?,
            Some(1)
        );
        post(&app, tap(7, "b", &save)).await;
        drain().await?;
        let balance = read_budget(&s, "2027-01").await?;
        assert_eq!((balance.available, balance.pending), (Some(12600), 1));
        assert!(last(&http)["text"].as_str().unwrap().contains("similar"));
        button(&http, "Attach to existing expense").await?;
        choose(&app, &http, 8, "Save as separate purchase").await?;
        let balance = read_budget(&s, "2027-01").await?;
        assert_eq!((balance.available, balance.pending), (Some(8740), 0));
        post(&app, tap(9, "a", &save)).await;
        drain().await?;
        assert_eq!(read_budget(&s, "2027-01").await?.revision, 3);
        Ok(())
    })
    .await
}

#[laravel::test]
async fn photo_link_and_money_roll_back_together_on_failed_queue(_app: Application) -> laravel::Result<()> {
    let dir = private_dir();
    let app = with_photos(&dir);
    app.scope(async || -> laravel::Result<()> {
        let http = providers();
        let s = seed(&app).await?;
        let _model = IntakeAgent::fake().reply(extraction(receipt())).prevent_stray_prompts();
        photo(&app, 4).await?;
        let draft = 7;
        let stranger = scope("stranger", 4, 1);
        let requests = http.sent().len();
        assert!(file_receipt(&stranger, draft, None).await.is_err());
        assert!(review_receipt(&stranger, IMAGE).await.is_err());
        assert_eq!(http.sent().len(), requests);
        assert!(file_receipt(&s, draft, Some(1)).await.is_err());
        assert!(file_receipt(&s, draft, None).await.is_err());
        let proof = leased_tap(&app, 5, "b", &button(&http, "Save").await?).await?;
        db::query!("CREATE TRIGGER interrupt_save BEFORE INSERT ON effects BEGIN SELECT RAISE(ABORT,'queue'); END")
            .statement()
            .await?;
        assert!(file_receipt(&proof, draft, None).await.is_err());
        db::query!("DROP TRIGGER interrupt_save").statement().await?;
        check(&s, "receipt_pending").await?;
        assert_eq!(
            db::query!("SELECT count(*) FROM receipts WHERE expense_id IS NOT NULL")
                .scalar::<i64>()
                .await?,
            Some(0)
        );
        assert_eq!(dir.path().read_dir()?.count(), 1);
        let id = file_receipt(&proof, draft, None).await?;
        assert_eq!(file_receipt(&s, draft, None).await?, id);
        drain().await?;
        button(&http, "Undo").await?;
        check(&s, "receipt_confirmed").await?;
        Ok(())
    })
    .await
}

#[laravel::test]
async fn failed_review_discards_file_and_allows_clean_retake(_app: Application) -> laravel::Result<()> {
    let dir = private_dir();
    let app = with_photos(&dir);
    app.scope(async || -> laravel::Result<()> {
        let http = providers();
        let s = seed(&app).await?;
        let model = IntakeAgent::fake()
            .reply(extraction(receipt()))
            .reply(extraction(receipt()))
            .prevent_stray_prompts();
        let mut update = message(4, "a", "");
        update["message"]["reply_to_message"] = bot_message(80);
        update["message"]["photo"] = json!([{"file_id":"sample"}]);
        post(&app, update).await;
        assert!(work_once().await?);
        drop(http);
        {
            let _bad = telegram().with(
                "*/sendMessage",
                client::response()
                    .status(400)
                    .json(json!({"ok":false,"error_code":400})),
            );
            drain().await?;
        }
        assert_eq!(dir.path().read_dir()?.count(), 0);
        let http = providers();
        check(&s, "initial").await?;
        photo(&app, 5).await?;
        model.assert_prompted_times(2);
        choose(&app, &http, 6, "Save").await?;
        check(&s, "receipt_confirmed").await?;
        Ok(())
    })
    .await
}

#[laravel::test]
async fn only_an_explicit_new_receipt_can_draw_on_a_reservation(_app: Application) -> laravel::Result<()> {
    for branch in ["linked", "ordinary", "attach"] {
        let dir = private_dir();
        let app = with_photos(&dir);
        app.scope(async || -> laravel::Result<()> {
            let http = providers();
            let s = seed(&app).await?;
            hold(&s).await?;
            let id = if branch == "attach" {
                buy(&app, &http, 4, 3860, true).await?;
                6
            } else {
                4
            };
            let _model = IntakeAgent::fake().reply(extraction(receipt())).prevent_stray_prompts();
            photo(&app, id).await?;
            let label = match branch {
                "attach" => "Attach to existing expense",
                "ordinary" => "Save",
                _ => "Use Friday’s dinner reservation",
            };
            choose(&app, &http, id + 1, label).await?;
            let balance = read_budget(&s, "2027-01").await?;
            let expected = if branch == "ordinary" {
                (4500, 8100)
            } else {
                (640, 11960)
            };
            assert_eq!((balance.outstanding, balance.available.unwrap()), expected);
            assert_eq!((balance.spent, balance.revision), (32400, 3));
            assert_eq!(
                db::query!("SELECT count(*) FROM draws").scalar::<i64>().await?,
                Some(i64::from(branch != "ordinary"))
            );
            if branch == "linked" {
                choose(&app, &http, id + 2, "Undo").await?;
                let balance = read_budget(&s, "2027-01").await?;
                assert_eq!((balance.outstanding, balance.available), (4500, Some(11960)));
            }
            Ok(())
        })
        .await?;
    }
    Ok(())
}

#[laravel::test]
async fn membership_is_checked_again_before_media_delivery(_app: Application) -> laravel::Result<()> {
    let dir = private_dir();
    let app = with_photos(&dir);
    app.scope(async || -> laravel::Result<()> {
        let http = providers();
        let s = saved(&app, &http).await?;
        let open = button(&http, "Open receipt").await?;
        post(&app, tap(6, "b", &open)).await;
        assert!(work_once().await?);
        drop(http);
        {
            let stranger = client::fake()
                .with("*/getMe", bot_identity())
                .with("*/getChatMemberCount", json!({"ok":true,"result":3}))
                .with("*/getChatMember", |request: &client::Request| {
                    let id = request.data()["user_id"].clone();
                    let member = if id == 202 { "left" } else { "member" };
                    json!({"ok":true,"result":{"status":member,"user":{"id":id,"is_bot":id==404}}})
                })
                .prevent_stray_requests();
            drain().await?;
            assert!(!stranger.sent().iter().any(|r| r.url().ends_with("/sendPhoto")));
            assert!(!s.is_current().await?);
        }
        let http = providers();
        post(&app, message(7, "a", "/start")).await;
        drain().await?;
        prove(&app, 8, "a", 100).await;
        assert!(!work_once().await?);
        prove(&app, 9, "b", 100).await;
        drain().await?;
        let sent = http
            .sent()
            .into_iter()
            .filter(|r| r.url().ends_with("/sendPhoto"))
            .collect::<Vec<_>>();
        assert_eq!(sent.len(), 1);
        assert!(sent[0].files()[0].contents() == IMAGE);
        assert!(
            sent[0].data()["reply_markup"]
                .as_str()
                .is_some_and(|s| s.contains("Remove photo"))
        );
        assert_eq!(
            db::query!("SELECT count(*) FROM buttons WHERE message_id=900 AND access_epoch=2")
                .scalar::<i64>()
                .await?,
            Some(1)
        );
        post(&app, tap(10, "b", &open)).await;
        drain().await?;
        assert_eq!(
            http.sent().iter().filter(|r| r.url().ends_with("/sendPhoto")).count(),
            1
        );
        Ok(())
    })
    .await
}

#[laravel::test]
async fn an_interrupted_stage_leaves_no_bytes_and_a_lost_queue_reuses_the_review(
    _app: Application,
) -> laravel::Result<()> {
    for case in ["prepare", "attempt", "queue"] {
        let dir = private_dir();
        let app = with_photos(&dir);
        app.scope(async || -> laravel::Result<()> {
            let http = providers();
            let s = seed(&app).await?;
            let model = IntakeAgent::fake()
                .reply(extraction(receipt()))
                .reply(extraction(receipt()))
                .prevent_stray_prompts();
            let trigger = match case {
                "prepare" => {
                    "CREATE TRIGGER interrupt BEFORE UPDATE OF payload ON inbox WHEN NEW.payload LIKE '%prepared%'
                    BEGIN SELECT RAISE(ABORT,'prepare'); END"
                }
                "attempt" => {
                    "CREATE TRIGGER interrupt AFTER UPDATE OF draft_id ON receipts
                    BEGIN UPDATE inbox SET attempts=attempts+1 WHERE id=NEW.inbox_id; END"
                }
                _ => "CREATE TRIGGER interrupt BEFORE INSERT ON effects BEGIN SELECT RAISE(ABORT,'queue'); END",
            };
            db::default_connection()?.query(trigger).statement().await?;
            let result = photo(&app, 4).await;
            db::query!("DROP TRIGGER interrupt").statement().await?;
            if case == "queue" {
                assert!(result.is_err());
                check(&s, "receipt_pending").await?;
                assert_eq!(dir.path().read_dir()?.count(), 1);
                let payload = db::query!("SELECT payload FROM inbox WHERE update_id=4")
                    .scalar::<String>()
                    .await?
                    .unwrap();
                assert!(!payload.contains("private") && !payload.contains("Albert") && payload.contains("prepared"));
            } else {
                result?;
                assert_eq!(dir.path().read_dir()?.count(), 0, "{case}");
                check(&s, "initial").await?;
            }
            db::query!("UPDATE inbox SET lease_until=0 WHERE update_id=4")
                .update()
                .await?;
            drain().await?;
            model.assert_prompted_times(if case == "queue" { 1 } else { 2 });
            choose(&app, &http, 5, "Save").await?;
            check(&s, "receipt_confirmed").await?;
            assert_eq!(dir.path().read_dir()?.count(), 1);
            Ok(())
        })
        .await?;
    }
    Ok(())
}

#[laravel::test]
async fn losing_membership_discards_the_pending_image_and_its_fields(_app: Application) -> laravel::Result<()> {
    let dir = private_dir();
    let app = with_photos(&dir);
    app.scope(async || -> laravel::Result<()> {
        let http = providers();
        let s = seed(&app).await?;
        let _model = IntakeAgent::fake().reply(extraction(receipt())).prevent_stray_prompts();
        photo(&app, 4).await?;
        let save = button(&http, "Save").await?;
        let mut join = message(5, "stranger", "");
        join["message"]["new_chat_members"] = json!([{"id":303}]);
        post(&app, join).await;
        post(&app, tap(6, "b", &save)).await;
        drain().await?;
        assert!(!s.is_current().await?);
        assert_eq!(dir.path().read_dir()?.count(), 0);
        assert_eq!(
            db::query!("SELECT count(*) FROM drafts WHERE payload LIKE '%Albert%'")
                .scalar::<i64>()
                .await?,
            Some(0)
        );
        assert_eq!(
            db::query!("SELECT count(*) FROM expenses WHERE amount=3860")
                .scalar::<i64>()
                .await?,
            Some(0)
        );
        Ok(())
    })
    .await
}

#[laravel::test]
async fn altered_or_missing_photo_cannot_be_charged_or_sent(_app: Application) -> laravel::Result<()> {
    let dir = private_dir();
    let app = with_photos(&dir);
    app.scope(async || -> laravel::Result<()> {
        let http = providers();
        let s = seed(&app).await?;
        let _model = IntakeAgent::fake().reply(extraction(receipt())).prevent_stray_prompts();
        photo(&app, 4).await?;
        let path = dir.path().read_dir()?.next().unwrap()?.path();
        std::fs::write(&path, b"\xff\xd8\xff\xe0changed\xff\xd9")?;
        let proof = leased_tap(&app, 5, "a", &button(&http, "Save").await?).await?;
        assert!(file_receipt(&proof, 7, None).await.is_err());
        check(&s, "receipt_pending").await?;
        std::fs::write(&path, IMAGE)?;
        file_receipt(&proof, 7, None).await?;
        drain().await?;
        let open = button(&http, "Open receipt").await?;
        post(&app, tap(6, "a", &open)).await;
        assert!(work_once().await?);
        std::fs::remove_file(&path)?;
        drain().await?;
        assert!(last(&http)["text"].as_str().unwrap().contains("unavailable"));
        assert!(!http.sent().iter().any(|r| r.url().ends_with("/sendPhoto")));
        check(&s, "receipt_confirmed").await?;
        Ok(())
    })
    .await
}

#[laravel::test]
async fn another_photo_of_a_similar_purchase_needs_its_own_confirmation(_app: Application) -> laravel::Result<()> {
    let dir = private_dir();
    let app = with_photos(&dir);
    app.scope(async || -> laravel::Result<()> {
        let http = providers();
        let s = saved(&app, &http).await?;
        drop(http);
        let http = replies(200)
            .with(
                "*/getFile",
                json!({"ok":true,"result":{"file_path":"photos/another.jpg"}}),
            )
            .with(
                "*/file/bot404:fixture/photos/another.jpg",
                client::response()
                    .header("content-type", "image/jpeg")
                    .body(b"\xff\xd8\xff\xe0another\xff\xd9".as_slice()),
            );
        let mut fields = receipt();
        fields["shop"] = json!("ALBERT   HEIJN");
        let model = IntakeAgent::fake().reply(extraction(fields)).prevent_stray_prompts();
        photo(&app, 6).await?;
        model.assert_prompted_times(1);
        assert!(last(&http)["text"].as_str().unwrap().contains("similar"));
        assert!(!last(&http)["reply_markup"].to_string().contains("Attach"));
        assert_eq!(read_budget(&s, "2027-01").await?.available, Some(12600));
        choose(&app, &http, 7, "Save as separate purchase").await?;
        assert_eq!(read_budget(&s, "2027-01").await?.available, Some(8740));
        assert_eq!(dir.path().read_dir()?.count(), 2);
        Ok(())
    })
    .await
}

#[laravel::test]
async fn no_photo_after_removal_even_when_cleanup_needs_another_pass(_app: Application) -> laravel::Result<()> {
    let dir = private_dir();
    let app = with_photos(&dir);
    app.scope(async || -> laravel::Result<()> {
        let http = providers();
        let s = saved(&app, &http).await?;
        let open = button(&http, "Open receipt").await?;
        post(&app, tap(6, "b", &open)).await;
        drain().await?;
        let remove = db::query!("SELECT token FROM buttons WHERE message_id=900")
            .scalar::<String>()
            .await?
            .unwrap();
        post(&app, tap(7, "b", &(900, remove))).await;
        drain().await?;
        let confirm = button(&http, "Confirm removal").await?;
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o755))?;
        post(&app, tap(8, "a", &confirm)).await;
        drain().await?;
        assert!(last(&http)["text"].as_str().unwrap().contains("pending"));
        assert_eq!(dir.path().read_dir()?.count(), 1);
        post(&app, tap(9, "a", &open)).await;
        drain().await?;
        assert_eq!(
            http.sent().iter().filter(|r| r.url().ends_with("/sendPhoto")).count(),
            1
        );
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700))?;
        drain().await?;
        assert_eq!(dir.path().read_dir()?.count(), 0);
        check(&s, "receipt_confirmed").await?;
        Ok(())
    })
    .await
}

#[laravel::test]
async fn separate_undo_keyboards_reverse_once_and_leave_photo_removal_explicit(
    _app: Application,
) -> laravel::Result<()> {
    let dir = private_dir();
    let app = with_photos(&dir);
    app.scope(async || -> laravel::Result<()> {
        let http = providers();
        let s = saved(&app, &http).await?;
        let original = button(&http, "Undo").await?;
        let _model = IntakeAgent::fake().prevent_stray_prompts();
        photo(&app, 6).await?;
        let replay = button(&http, "Undo").await?;
        assert_ne!(original.0, replay.0);
        post(&app, tap(7, "b", &original)).await;
        post(&app, tap(8, "a", &replay)).await;
        drain().await?;
        check(&s, "undo_before_reserving").await?;
        assert_eq!(
            db::query!("SELECT count(*) FROM reversals").scalar::<i64>().await?,
            Some(1)
        );
        assert_eq!(
            db::query!("SELECT count(*) FROM inbox WHERE state!='done'")
                .scalar::<i64>()
                .await?,
            Some(0)
        );
        assert_eq!(dir.path().read_dir()?.count(), 1);
        choose(&app, &http, 9, "Remove photo").await?;
        assert_eq!(dir.path().read_dir()?.count(), 1);
        choose(&app, &http, 10, "Confirm removal").await?;
        assert_eq!(dir.path().read_dir()?.count(), 0);
        check(&s, "undo_before_reserving").await?;
        Ok(())
    })
    .await
}

#[laravel::test]
async fn simultaneous_copies_share_the_first_extraction(_app: Application) -> laravel::Result<()> {
    let dir = private_dir();
    let database = private_dir();
    let url = format!("sqlite://{}/receipt.sqlite?mode=rwc", database.path().display());
    let application = || {
        committed_config(&url)
            .with_env("HUISIE_PHOTO_DIR", dir.path().display().to_string())
            .create()
    };
    let first = application();
    first.command("migrate").await.assert_successful();
    let second = application();
    first
        .scope(async || -> laravel::Result<()> {
            let _http = providers();
            seed(&first).await?;
            for id in [4, 5] {
                let mut update = message(id, "a", "");
                update["message"]["reply_to_message"] = bot_message(80);
                update["message"]["photo"] = json!([{"file_id":format!("private-{id}")}]);
                post(&first, update).await;
            }
            Ok(())
        })
        .await?;
    second.travel_to(cases()["seed"]["as_of"].as_str().unwrap().parse::<Timestamp>()?);
    let review = async |app: &Application, id| {
        app.scope(async || -> laravel::Result<usize> {
            let _http = providers();
            let model = IntakeAgent::fake().reply(extraction(receipt())).prevent_stray_prompts();
            review_receipt(&scope("a", id, 1), IMAGE).await?;
            Ok(model.recorded().len())
        })
        .await
    };
    let (a, b) = tokio::join!(review(&first, 4), review(&second, 5));
    assert_eq!(a? + b?, 1);
    assert_eq!(dir.path().read_dir()?.count(), 1);
    Ok(())
}

async fn edit_receipt(app: &Application, http: &client::HttpFake, id: i64, value: &str) -> laravel::Result<()> {
    choose(app, http, id, "Edit").await?;
    let prompt = db::query!("SELECT provider_ref FROM effects WHERE state='done' ORDER BY id DESC LIMIT 1")
        .scalar::<i64>()
        .await?
        .unwrap();
    send(app, id + 1, value, prompt).await;
    drain().await
}

#[laravel::test]
async fn photo_amount_evidence_must_support_the_total_before_saving(_app: Application) -> laravel::Result<()> {
    for (evidence, clear) in [
        (vec!["€38.?0"], false),
        (vec!["€38.60", "€39.60"], false),
        (vec!["€35.60"], false),
        (vec!["TOTAL EUR 38.60 39.60"], false),
        (vec!["TOTAL USD 38.60"], false),
        (vec!["€38,60"], true),
        (vec!["TOTAL EUR 38.60"], true),
        (vec!["Totaal €38,60"], true),
    ] {
        let dir = private_dir();
        let app = with_photos(&dir);
        app.scope(async || -> laravel::Result<()> {
            let http = providers();
            let s = seed(&app).await?;
            let mut fields = receipt();
            fields["checks"]["evidence"] = Value::Array(
                evidence
                    .iter()
                    .map(|span| json!({"field":"amount","text":span}))
                    .collect(),
            );
            let model = IntakeAgent::fake().reply(extraction(fields)).prevent_stray_prompts();
            photo(&app, 4).await?;
            let next = if clear {
                5
            } else {
                let review = last(&http);
                assert!(
                    review["text"].as_str().unwrap().contains("total unclear"),
                    "{evidence:?}"
                );
                assert!(!review["reply_markup"].to_string().contains("Save"));
                assert!(file_receipt(&s, 7, None).await.is_err());
                check(&s, "receipt_pending").await?;
                edit_receipt(&app, &http, 5, "Total 38.60").await?;
                7
            };
            assert!(last(&http)["text"].as_str().unwrap().contains("€38.60"));
            choose(&app, &http, next, "Save").await?;
            check(&s, "receipt_confirmed").await?;
            model.assert_prompted_times(1);
            Ok(())
        })
        .await?;
    }
    Ok(())
}

#[laravel::test]
async fn printable_item_names_survive_extraction_correction_and_lookup(_app: Application) -> laravel::Result<()> {
    let dir = private_dir();
    let app = with_photos(&dir);
    app.scope(async || -> laravel::Result<()> {
        let http = providers();
        let s = seed(&app).await?;
        let mut fields = receipt();
        fields["items"] = json!(["Milk 1.5%", "bread", "fake\nSaved", "x".repeat(121)]);
        {
            let _model = IntakeAgent::fake().reply(extraction(fields)).prevent_stray_prompts();
            photo(&app, 4).await?;
        }
        let text = last(&http)["text"].as_str().unwrap().to_owned();
        assert!(text.contains("Milk 1.5%"));
        assert!(!text.contains("fake") && !text.contains(&"x".repeat(121)));
        edit_receipt(&app, &http, 5, "Items Milk 1.5%, Coffee #2 @ 10%").await?;
        assert!(
            last(&http)["text"]
                .as_str()
                .unwrap()
                .contains("Milk 1.5%, Coffee #2 @ 10%")
        );
        choose(&app, &http, 7, "Save").await?;
        check(&s, "receipt_confirmed").await?;
        typed_lookup(&app, 8, &["Milk 1.5%", "#2 @ 10%"], None, None).await?;
        choose(&app, &http, 9, "Open receipt").await?;
        http.assert_sent(|r| r.url().ends_with("/sendPhoto") && r.files()[0].contents() == IMAGE);
        Ok(())
    })
    .await
}

#[laravel::test]
async fn abandoned_preview_releases_only_its_unbound_receipt_version(_app: Application) -> laravel::Result<()> {
    for case in ["review", "edit", "bound", "stale", "confirmed"] {
        let dir = private_dir();
        let app = with_photos(&dir);
        app.scope(async || -> laravel::Result<()> {
            let http = providers();
            let s = seed(&app).await?;
            let model = IntakeAgent::fake()
                .reply(extraction(receipt()))
                .reply(extraction(receipt()))
                .prevent_stray_prompts();
            let mut update = message(4, "a", "");
            update["message"]["reply_to_message"] = bot_message(80);
            update["message"]["photo"] = json!([{"file_id":"sample"}]);
            post(&app, update).await;
            assert!(work_once().await?);
            let mut effect = db::query!("SELECT id FROM effects WHERE state='new'")
                .scalar::<i64>()
                .await?
                .unwrap();
            if case != "review" {
                drain().await?;
                if matches!(case, "edit" | "stale" | "confirmed") {
                    let action = if case == "confirmed" { "Save" } else { "Edit" };
                    let actor = if case == "stale" { "a" } else { "b" };
                    post(&app, tap(5, actor, &button(&http, action).await?)).await;
                    assert!(work_once().await?);
                    if case != "stale" {
                        effect = db::query!("SELECT id FROM effects WHERE state='new'")
                            .scalar::<i64>()
                            .await?
                            .unwrap();
                    }
                }
            }
            let until = app::household::wall_now() + 60;
            db::query!("UPDATE effects SET state='sending',lease_until={until},provider_ref=NULL WHERE id={effect}")
                .update()
                .await?;
            if case == "review" {
                // An unrelated outbox row from another schema version must not block lease recovery.
                let unknown = db::query!(
                    "UPDATE effects SET state='sending',lease_until={until},spec='null',provider_ref=NULL
                    WHERE id=(SELECT id FROM effects WHERE id!={effect} LIMIT 1)"
                )
                .update()
                .await?;
                assert_eq!(unknown, 1);
            }
            app.travel(59.seconds());
            if case != "stale" {
                drain().await?;
            }
            assert_eq!(dir.path().read_dir()?.count(), 1);
            app.travel(1.seconds());
            drain().await?;
            assert_eq!(
                db::query!("SELECT state FROM effects WHERE id={effect}")
                    .scalar::<String>()
                    .await?
                    .as_deref(),
                Some("uncertain")
            );
            if case == "confirmed" {
                check(&s, "receipt_confirmed").await?;
            } else if matches!(case, "review" | "edit") {
                assert_eq!(dir.path().read_dir()?.count(), 0, "{case}");
                check(&s, "initial").await?;
                let next = if case == "review" { 5 } else { 6 };
                photo(&app, next).await?;
                model.assert_prompted_times(2);
                choose(&app, &http, next + 1, "Save").await?;
                check(&s, "receipt_confirmed").await?;
            } else {
                check(&s, "receipt_pending").await?;
            }
            assert_eq!(dir.path().read_dir()?.count(), 1, "{case}");
            Ok(())
        })
        .await?;
    }
    Ok(())
}

#[laravel::test]
async fn reversed_photos_have_paginated_removal_after_the_undo_menu_expires(_app: Application) -> laravel::Result<()> {
    let dir = private_dir();
    let app = with_photos(&dir);
    app.scope(async || -> laravel::Result<()> {
        let s = {
            let _http = providers();
            seed(&app).await?
        };
        for index in 0..12 {
            let mut bytes = IMAGE.to_vec();
            bytes[4] = index as u8;
            let http = image_provider(200 + 10 * index, bytes);
            let _model = IntakeAgent::fake().reply(extraction(receipt())).prevent_stray_prompts();
            let id = 4 + 3 * index;
            photo(&app, id).await?;
            choose(&app, &http, id + 1, "Save").await?;
            if index < 11 {
                choose(&app, &http, id + 2, "Undo").await?;
            } else {
                choose(&app, &http, id + 2, "Show purchases").await?;
                assert_eq!(last(&http)["text"].as_str().unwrap().matches("€38.60").count(), 1);
            }
        }
        let http = providers();
        app.travel(24.hours());
        drain().await?;
        typed_lookup(&app, 40, &["Albert"], Some("2027-01"), Some("groceries")).await?;
        let first = last(&http);
        assert!(first["text"].as_str().unwrap().contains("Undone"));
        let open = button(&http, "Open receipt").await?;
        choose(&app, &http, 41, "Earlier receipts").await?;
        let earlier = last(&http);
        assert!(earlier["text"].as_str().unwrap().contains("purchase #2"));
        assert!(!earlier["reply_markup"].to_string().contains("Open receipt"));
        choose(&app, &http, 42, "Remove photo 2").await?;
        let text = last(&http)["text"].as_str().unwrap().to_owned();
        assert!(text.contains("Undone") && text.contains("purchase #2") && text.contains("€38.60"));
        assert_eq!(dir.path().read_dir()?.count(), 12);
        choose(&app, &http, 43, "Confirm removal").await?;
        assert_eq!(dir.path().read_dir()?.count(), 11);
        assert_eq!(
            db::query!("SELECT removed FROM receipts WHERE expense_id=2")
                .scalar::<i64>()
                .await?,
            Some(1)
        );
        assert!(!http.sent().iter().any(|r| r.url().ends_with("/sendPhoto")));
        post(&app, tap(44, "a", &open)).await;
        drain().await?;
        http.assert_sent(|r| r.url().ends_with("/sendPhoto") && r.files()[0].contents()[4] == 11);
        post(&app, message(45, "b", "/receipts Albert")).await;
        drain().await?;
        choose(&app, &http, 46, "Earlier receipts").await?;
        let refresh = last(&http);
        assert!(refresh["text"].as_str().unwrap().contains("purchase #3"));
        assert!(!refresh["text"].as_str().unwrap().contains("purchase #2"));
        check(&s, "receipt_confirmed").await?;
        Ok(())
    })
    .await
}

#[tokio::test]
async fn same_purpose_reservations_are_distinct_for_both_purchase_paths() -> laravel::Result<()> {
    let dir = private_dir();
    let app = with_photos(&dir);
    app.scope(async || -> laravel::Result<()> {
        let http = providers();
        let s = seed(&app).await?;
        hold(&s).await?;
        let second = db::query!(
            "INSERT INTO reservations(chat_id,period,category,amount,purpose,decision_id)
            SELECT chat_id,period,category,amount,purpose,2 FROM reservations WHERE chat_id={s.chat_id}
            RETURNING id"
        )
        .insert_returning_id()
        .await?
        .unwrap();
        let choice = format!("Use Friday’s dinner reservation #{second}");
        preview(&app, 4, 1000).await?;
        choose(&app, &http, 5, &choice).await?;
        let _model = IntakeAgent::fake().reply(extraction(receipt())).prevent_stray_prompts();
        photo(&app, 6).await?;
        choose(&app, &http, 7, &choice).await?;
        assert_eq!(
            db::query!("SELECT sum(amount) FROM draws WHERE reservation_id={second}")
                .scalar::<i64>()
                .await?,
            Some(4500)
        );
        assert_eq!(
            db::query!("SELECT sum(outstanding) FROM unspent_reservations WHERE id<>{second}")
                .scalar::<i64>()
                .await?,
            Some(4500)
        );
        Ok(())
    })
    .await
}

#[laravel::test]
async fn attach_a_personal_receipt_to_a_confirmed_purchase_without_charging_groceries(
    _app: Application,
) -> laravel::Result<()> {
    let dir = private_dir();
    let app = with_photos(&dir);
    app.travel_to("2027-01-02T10:00:00Z".parse::<Timestamp>()?);
    app.scope(async || -> laravel::Result<()> {
        let http = providers();
        let s = proofs(&app).await?;
        drain().await?;
        let purchase: Intake = serde_json::from_value(json!({"requests":[{"plan":{
            "question":{"ask":"bought","name":"Headphones","amount":8000},
            "checks":{"uncertain":[],"evidence":[]}
        }}]}))?;
        let model = IntakeAgent::fake().reply(purchase).prevent_stray_prompts();
        send(&app, 4, "I bought headphones for €80", 80).await;
        drain().await?;
        choose(&app, &http, 5, "Confirm").await?;
        drop(model);
        let mut fields = receipt();
        fields["shop"] = json!("Audio shop");
        fields["total"] = json!(8000);
        fields["date"] = json!("2027-01-02");
        fields["items"] = json!(["Headphones"]);
        fields["category"] = json!("personal");
        let _model = IntakeAgent::fake().reply(extraction(fields)).prevent_stray_prompts();
        photo(&app, 6).await?;
        let review = last(&http);
        assert!(review["reply_markup"].to_string().contains("Headphones"), "{review}");
        assert!(!review["reply_markup"].to_string().contains("Save"));
        let session = authkit::session(&app, "a").await;
        app.get("/plan/household")
            .with_session(session.clone())
            .await
            .assert_json_path("ledger.state.pending", 1);
        assert_eq!(read_budget(&s, "2027-01").await?.pending, 0);
        choose(&app, &http, 7, "Attach to #").await?;
        app.get("/plan/household")
            .with_session(session)
            .await
            .assert_json_path("ledger.state.pending", 0);
        assert!(last(&http)["text"].as_str().unwrap().contains("No additional charge"));
        let count = db::query!("SELECT count(*) FROM confirmed_expenses WHERE chat_id={s.chat_id}")
            .scalar::<i64>()
            .await?;
        assert_eq!(count, Some(1));
        let personal = db::query!(
            "SELECT sum(e.amount) FROM confirmed_expenses e JOIN receipts r
             ON r.chat_id=e.chat_id AND r.expense_id=e.id WHERE e.category='personal' AND e.chat_id={s.chat_id}"
        )
        .scalar::<i64>()
        .await?;
        assert_eq!(personal, Some(8000));
        assert_eq!(read_budget(&s, "2027-01").await?.spent, 0);
        Ok(())
    })
    .await
}
