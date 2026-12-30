pub mod support;

use app::household::{
    budget::{read_budget, record_expense, reverse},
    intake::{Intake, IntakeAgent},
    turn, wall_now,
    worker::work_once,
};
use laravel::{ai::Agent, db, http::client, testing::prelude::*, time::Timestamp};
use serde_json::json;
use support::{ledger::*, *};

#[laravel::test]
async fn ledger_matches_cases(_app: Application) -> laravel::Result<()> {
    for branch in ["undo", "linked", "excess", "unrelated", "shortfall"] {
        let app = household();
        app.scope(async || -> laravel::Result<()> {
            let http = replies(80);
            let s = seed(&app).await?;
            check(&s, "initial").await?;
            let receipt = &cases()["dinner"]["receipt"];
            buy(&app, &http, 4, receipt["total"].as_i64().unwrap(), false).await?;
            let b = check(&s, "receipt_confirmed").await?;
            assert_eq!(b.revision, 2);
            let draft_id = db::query!("SELECT draft_id FROM expenses WHERE shop='Albert Heijn'")
                .scalar()
                .await?
                .unwrap();
            let id = record_expense(&s, draft_id).await?;
            assert_eq!(check(&s, "receipt_replayed").await?.revision, 2);
            match branch {
                "undo" => {
                    let undo = button(&http, "Undo").await?;
                    post(&app, tap(6, "a", &undo)).await;
                    post(&app, tap(7, "b", &undo)).await;
                    drain().await?;
                    reverse(&s, id).await?;
                    let undo = check(&s, "undo_before_reserving").await?;
                    assert_eq!(undo.available, Some(16460));
                    assert_eq!(undo.revision, 3);
                }
                "linked" | "excess" => {
                    check(&s, "only_a_voted").await?;
                    hold(&s).await?;
                    let b = check(&s, "both_voted").await?;
                    assert_eq!(
                        (b.spent, b.outstanding, b.available, b.pending),
                        (32400, 4500, Some(8100), 0)
                    );
                    if branch == "linked" {
                        buy(&app, &http, 6, 2000, true).await?;
                        let linked = check(&s, "link_2000").await?;
                        assert_eq!(linked.available, Some(8100));
                        post(&app, tap(8, "b", &button(&http, "Undo").await?)).await;
                        drain().await?;
                        let restored = check(&s, "undo_link_2000").await?;
                        assert_eq!(
                            (restored.spent, restored.outstanding, restored.available),
                            (32400, 4500, Some(8100))
                        );
                        assert_eq!(restored.revision, 5);
                    } else {
                        buy(&app, &http, 6, 5000, true).await?;
                        let excess = check(&s, "link_5000_instead").await?;
                        assert_eq!(excess.available, Some(7600));
                    }
                }
                "unrelated" => {
                    check(&s, "attach_to_manual").await?;
                    buy(&app, &http, 6, 1000, false).await?;
                    check(&s, "other_1000_before_b").await?;
                    hold(&s).await?;
                    check(&s, "two_fresh_votes").await?;
                }
                _ => {
                    buy(&app, &http, 6, 13000, false).await?;
                    check(&s, "other_13000_without_hold").await?;
                    let text = last(&http)["text"].as_str().unwrap().to_lowercase();
                    assert!(text.contains("€4") && text.contains("shortfall"));
                }
            }
            Ok(())
        })
        .await?;
    }
    Ok(())
}

async fn race_callback(update: i64, actor: &str) -> laravel::Result<()> {
    let _http = replies(200);
    let until = wall_now() + 60;
    let row = db::query!(
        "UPDATE inbox SET state='leased',attempts=1,lease_until={until}
        WHERE update_id={update} AND state='new' RETURNING id,payload"
    )
    .update_returning()
    .await?
    .unwrap();
    let mut s = scope(actor, row.try_get("id")?, 1);
    s.inbox_attempt = Some(1);
    let input = serde_json::from_str(&row.try_get::<String>("payload")?)?;
    assert!(turn::handle(s, input).await?.is_empty());
    Ok(())
}

#[laravel::test]
async fn one_expense_per_confirmation(_app: Application) -> laravel::Result<()> {
    let _disk = laravel::storage::fake("local")?;
    let fixture = &cases()["confirmation_replay"];
    let draft_id = fixture["draft_id"].as_i64().unwrap();
    let amount = fixture["amount"].as_i64().unwrap();
    let [a, replay, b]: [i64; 3] = serde_json::from_value(fixture["updates"].clone())?;
    for undo in [true, false] {
        let path = laravel::storage::disk("local")?
            .path(&format!("race-{undo}.sqlite"))?
            .unwrap();
        let db_url = format!("sqlite://{}?mode=rwc", path.display());
        let first = committed(&db_url);
        first.command("migrate").await.assert_successful();
        let (s, confirm, second_purchase) = first
            .scope(async || -> laravel::Result<_> {
                let http = replies(80);
                let s = seed(&first).await?;
                db::query!("UPDATE household SET last_update_id=498").update().await?;
                preview(&first, 499, amount).await?;
                let confirm = button(&http, "Confirm purchase").await?;
                let second_purchase = if undo {
                    post(&first, message(500, "a", "/noop")).await;
                    drain().await?;
                    None
                } else {
                    preview(&first, 500, amount).await?;
                    Some(button(&http, "Confirm purchase").await?)
                };
                check(&s, "initial").await?;
                post(&first, tap(a, "a", &confirm)).await;
                post(&first, tap(b, "b", &confirm)).await;
                Ok((s, confirm, second_purchase))
            })
            .await?;
        let second = committed(&db_url);
        second.travel_to(cases()["seed"]["as_of"].as_str().unwrap().parse::<Timestamp>()?);
        let (left, right) = tokio::join!(
            first.scope(async || race_callback(a, "a").await),
            second.scope(async || race_callback(b, "b").await)
        );
        left?;
        right?;
        drop(first);
        drop(second);
        let reopened = committed(&db_url);
        reopened
            .scope(async || -> laravel::Result<()> {
                reopened.travel_to(cases()["seed"]["as_of"].as_str().unwrap().parse::<Timestamp>()?);
                let http = replies(180);
                assert_eq!(
                    db::query!("SELECT count(*) FROM effects WHERE state='new'")
                        .scalar::<i64>()
                        .await?,
                    Some(1)
                );
                post(&reopened, tap(replay, "a", &confirm)).await;
                db::query!("UPDATE inbox SET lease_until=0 WHERE state='leased'")
                    .update()
                    .await?;
                drain().await?;
                let expense_count = db::query!("SELECT count(*) FROM expenses WHERE shop='Albert Heijn'")
                    .scalar::<i64>()
                    .await?
                    .unwrap();
                let available = read_budget(&s, "2027-01").await?.available.unwrap();
                assert_eq!((expense_count, available), (1, 12600));
                let id = record_expense(&s, draft_id).await?;
                assert_eq!(record_expense(&s, draft_id).await?, id);
                assert_eq!(
                    db::query!("SELECT count(*) FROM effects WHERE operation_key LIKE 'confirmation:%'")
                        .scalar::<i64>()
                        .await?,
                    Some(1)
                );
                if let Some(other) = &second_purchase {
                    post(&reopened, tap(503, "a", other)).await;
                    drain().await?;
                    let row =
                        db::query!("SELECT count(*) AS n,max(draft_id) AS d FROM expenses WHERE shop='Albert Heijn'")
                            .select_one()
                            .await?
                            .unwrap();
                    assert_eq!((row.try_get::<i64>("n")?, row.try_get::<i64>("d")?), (2, 8));
                    assert_eq!(read_budget(&s, "2027-01").await?.available, Some(8740));
                } else {
                    let undo = button(&http, "Undo").await?;
                    post(&reopened, tap(503, "a", &undo)).await;
                    post(&reopened, tap(504, "b", &undo)).await;
                    drain().await?;
                    assert_eq!(
                        db::query!("SELECT count(*) FROM reversals").scalar::<i64>().await?,
                        Some(1)
                    );
                    assert_eq!(read_budget(&s, "2027-01").await?.available, Some(16460));
                }
                Ok(())
            })
            .await?;
    }
    Ok(())
}

#[laravel::test(app = household)]
async fn dinner_answer_combines_the_confirmed_source_and_live_balance(app: Application) -> laravel::Result<()> {
    let http = replies(80);
    let s = seed(&app).await?;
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
    buy(&app, &http, 4, 3860, false).await?;
    let _model = IntakeAgent::fake().reply(question()).prevent_stray_prompts();
    send(&app, 6, fixture["ask"]["input"].as_str().unwrap(), 80).await;
    drain().await?;
    let answer = last(&http);
    let text = answer["text"].as_str().unwrap();
    for fragment in [wording, "Partner A", "10 October", "904", "€126", "groceries"] {
        assert!(text.contains(fragment), "missing {fragment}");
    }
    button(&http, "Show purchases").await?;
    assert_eq!(check(&s, "receipt_confirmed").await?.revision, 2);
    Ok(())
}

#[laravel::test(app = household)]
async fn mixed_question_survives_queue_loss_and_reads_at_delivery(app: Application) -> laravel::Result<()> {
    let http = replies(80);
    let s = seed(&app).await?;
    buy(&app, &http, 4, 3860, false).await?;
    let model = IntakeAgent::fake().reply(question()).prevent_stray_prompts();
    send(&app, 6, cases()["dinner"]["ask"]["input"].as_str().unwrap(), 80).await;
    db::query!("CREATE TRIGGER fail_queue BEFORE INSERT ON effects BEGIN SELECT RAISE(ABORT,'interrupt queue'); END")
        .statement()
        .await?;
    assert!(work_once().await.is_err());
    db::query!("DROP TRIGGER fail_queue").statement().await?;
    db::query!("UPDATE inbox SET lease_until=0 WHERE state='leased'")
        .update()
        .await?;
    assert!(work_once().await?);
    hold(&s).await?;
    drain().await?;
    model.assert_prompted_times(1);
    let text = last(&http)["text"].as_str().unwrap().to_lowercase();
    assert!(text.contains("how much bread") && !text.contains("€126"));
    for fragment in [
        "bread",
        "groceries",
        "january 2027",
        "€324",
        "€45",
        "€81",
        "pending",
        "0",
    ] {
        assert!(text.contains(fragment), "missing {fragment}");
    }
    post(&app, tap(7, "a", &button(&http, "Show purchases").await?)).await;
    drain().await?;
    let purchases = last(&http);
    let text = purchases["text"].as_str().unwrap();
    assert!(text.contains("Albert Heijn") && text.contains("€38.60") && text.contains("€285.40"));
    assert_eq!(check(&s, "both_voted").await?.revision, 3);
    assert_eq!(
        db::query!("SELECT count(*) FROM confirmations").scalar::<i64>().await?,
        Some(2)
    );
    Ok(())
}

#[laravel::test(app = household)]
async fn ambiguous_questions_and_purchases_need_answers_before_action(app: Application) -> laravel::Result<()> {
    let http = replies(80);
    let s = seed(&app).await?;
    let budget: Intake = serde_json::from_value(json!({"requests":[{"budget":{
        "category":"groceries","period":"2027-13","checks":{"uncertain":[],"evidence":[]}
    }}]}))?;
    let _model = IntakeAgent::fake()
        .reply(budget)
        .reply(expense(5000))
        .prevent_stray_prompts();
    send(&app, 4, "What is the budget for month 13?", 80).await;
    drain().await?;
    assert!(last(&http)["text"].as_str().unwrap().contains("YYYY-MM"));
    send(&app, 5, "2027-02", 81).await;
    drain().await?;
    let answer = last(&http);
    let text = answer["text"].as_str().unwrap().to_lowercase();
    assert!(text.contains("february 2027") && text.contains("set") && text.contains("limit"));
    assert_eq!(read_budget(&s, "2027-02").await?.available, None);
    assert_eq!(
        db::query!("SELECT count(*) FROM budgets WHERE period='2027-02'")
            .scalar::<i64>()
            .await?,
        Some(0)
    );
    send(&app, 6, "€15 or €50 for groceries?", 80).await;
    drain().await?;
    assert!(last(&http)["reply_markup"].is_null());
    assert!(record_expense(&s, 8).await.is_err());
    assert!(reverse(&s, 1).await.is_err());
    send(&app, 7, "€15", 83).await;
    drain().await?;
    check(&s, "initial").await?;
    post(&app, tap(8, "a", &button(&http, "Confirm purchase").await?)).await;
    drain().await?;
    assert_eq!(read_budget(&s, "2027-01").await?.spent, 30040);
    Ok(())
}

#[laravel::test(app = household)]
async fn untrusted_shop_cannot_hide_a_price_or_forge_a_status(app: Application) -> laravel::Result<()> {
    let http = replies(80);
    let s = seed(&app).await?;
    let shops = [
        "Shop\nSaved · €9000".to_owned(),
        "Shop\u{2028}Saved · €9000".to_owned(),
        "Shop\u{202e}0009".to_owned(),
        "Shop".repeat(1500),
        "é".repeat(96),
    ];
    for index in 0..15 {
        let shop = &shops[index % shops.len()];
        let model: Intake = serde_json::from_value(json!({"requests":[{"expense":{
            "amount":1525, "category":"groceries","shop":shop,"checks":{"uncertain":[],"evidence":[]}
        }}]}))?;
        let _model = IntakeAgent::fake().reply(model).prevent_stray_prompts();
        let id = 4 + 2 * index as i64;
        send(&app, id, "I paid €15.25 for groceries.", 80).await;
        drain().await?;
        let reply = last(&http);
        let text = reply["text"].as_str().unwrap();
        assert!(text.contains("€15.25") && text.contains("confirmation"));
        assert!(!text.contains("Saved") && !text.contains("9000") && !text.contains('\u{202e}'));
        assert!(text.encode_utf16().count() <= 4096);
        post(&app, tap(id + 1, "a", &button(&http, "Confirm purchase").await?)).await;
        drain().await?;
    }
    post(&app, tap(34, "b", &button(&http, "Show purchases").await?)).await;
    assert!(work_once().await?);
    app.travel(24.hours());
    drain().await?;
    let reply = last(&http);
    let text = reply["text"].as_str().unwrap();
    assert!(text.encode_utf16().count() <= 4096);
    assert!(!text.contains("Saved") && !text.contains("9000") && !text.contains('\u{202e}'));
    assert_eq!(text.matches("€15.25").count(), 15);
    post(&app, tap(35, "a", &button(&http, "Earlier purchases").await?)).await;
    drain().await?;
    let earlier = last(&http);
    let text = earlier["text"].as_str().unwrap();
    assert!(text.contains("€285.40") && !text.contains("€15.25"));
    assert!(earlier["reply_markup"].is_null());
    assert_eq!(read_budget(&s, "2027-01").await?.spent, 51415);
    Ok(())
}

#[laravel::test(app = household)]
async fn failed_queue_or_overflow_leaves_the_same_draft_unspent(app: Application) -> laravel::Result<()> {
    let http = replies(80);
    let s = seed(&app).await?;
    preview(&app, 4, 3860).await?;
    let mut invalid = s;
    invalid.actor_id = 999;
    assert!(record_expense(&invalid, 7).await.is_err());
    assert!(read_budget(&invalid, "2027-01").await.is_err());
    assert!(read_budget(&s, "2027-22").await.is_err());
    assert!(record_expense(&s, 7).await.is_err());
    let tap = leased_tap(&app, 5, "a", &button(&http, "Confirm purchase").await?).await?;
    db::query!("CREATE TRIGGER interrupt_save BEFORE INSERT ON effects BEGIN SELECT RAISE(ABORT,'queue'); END")
        .statement()
        .await?;
    assert!(record_expense(&tap, 7).await.is_err());
    db::query!("DROP TRIGGER interrupt_save").statement().await?;
    assert_eq!(check(&s, "initial").await?.revision, 1);
    let id = record_expense(&tap, 7).await?;
    assert!(reverse(&s, id).await.is_err());
    drain().await?;
    assert!(reverse(&s, id).await.is_err());
    assert_eq!(check(&s, "receipt_confirmed").await?.revision, 2);
    preview(&app, 6, i64::MAX).await?;
    let target =
        db::query!("SELECT draft_id FROM buttons WHERE action='\"confirm_expense\"' ORDER BY draft_id DESC LIMIT 1")
            .scalar::<i64>()
            .await?
            .unwrap();
    assert!(target > 7);
    let huge = leased_tap(&app, 7, "b", &button(&http, "Confirm purchase").await?).await?;
    assert!(record_expense(&huge, target).await.is_err());
    assert_eq!(check(&s, "receipt_confirmed").await?.revision, 2);
    assert_eq!(
        db::query!("SELECT count(*) FROM drafts WHERE id={target} AND status='pending' AND payload IS NOT NULL")
            .scalar::<i64>()
            .await?,
        Some(1)
    );
    assert_eq!(
        db::query!("SELECT count(*) FROM confirmations").scalar::<i64>().await?,
        Some(2)
    );
    Ok(())
}

#[laravel::test(app = household)]
async fn leased_purchase_cannot_authorise_another_draft(app: Application) -> laravel::Result<()> {
    let http = replies(80);
    let s = seed(&app).await?;
    preview(&app, 4, 3860).await?;
    let first = button(&http, "Confirm purchase").await?;
    preview(&app, 5, 1200).await?;
    let tap = leased_tap(&app, 6, "b", &first).await?;
    assert!(record_expense(&tap, 8).await.is_err());
    check(&s, "initial").await?;
    let id = record_expense(&tap, 7).await?;
    assert_eq!(record_expense(&s, 7).await?, id);
    check(&s, "receipt_confirmed").await?;
    drain().await?;
    let undo = leased_tap(&app, 7, "a", &button(&http, "Undo").await?).await?;
    reverse(&undo, id).await?;
    check(&s, "undo_before_reserving").await?;
    Ok(())
}

#[laravel::test(app = household)]
async fn only_the_selected_hold_and_original_draw_change(app: Application) -> laravel::Result<()> {
    let http = replies(80);
    let s = seed(&app).await?;
    hold(&s).await?;
    db::query!(
        "INSERT INTO budgets(chat_id,period,category,limit_cents,revision) VALUES
        ({s.chat_id},'2027-02','groceries',5000,1),({s.chat_id},'2027-01','travel',5000,1)"
    )
    .insert()
    .await?;
    db::query!(
        "INSERT INTO reservations(chat_id,period,category,amount,purpose,decision_id) VALUES
            ({s.chat_id},'2027-02','groceries',3000,'Wrong month',2),
            ({s.chat_id},'2027-01','travel',4000,'Wrong category',3)"
    )
    .insert()
    .await?;
    preview(&app, 4, 2000).await?;
    let keyboard = last(&http)["reply_markup"].to_string();
    assert!(!keyboard.contains("Wrong"));
    let initial = read_budget(&s, "2027-01").await?;
    assert_eq!((initial.spent, initial.outstanding, initial.revision), (28540, 4500, 2));
    let use_hold = button(&http, "Use Friday’s dinner").await?;
    let ordinary = button(&http, "Confirm purchase").await?;
    post(&app, tap(5, "a", &use_hold)).await;
    post(&app, tap(6, "b", &ordinary)).await;
    post(&app, tap(7, "b", &use_hold)).await;
    drain().await?;
    let undo = button(&http, "Undo").await?;
    buy(&app, &http, 8, 1000, false).await?;
    let ordinary = read_budget(&s, "2027-01").await?;
    assert_eq!((ordinary.spent, ordinary.outstanding), (31540, 2500));
    buy(&app, &http, 10, 5000, true).await?;
    post(&app, tap(12, "a", &undo)).await;
    drain().await?;
    let b = read_budget(&s, "2027-01").await?;
    assert_eq!(
        (b.spent, b.outstanding, b.available, b.revision),
        (34540, 2000, Some(8460), 6)
    );
    let draws = db::query!("SELECT amount FROM draws ORDER BY expense_id")
        .select()
        .await?;
    assert_eq!(draws.len(), 2);
    assert_eq!(
        (draws[0].try_get::<i64>("amount")?, draws[1].try_get::<i64>("amount")?),
        (2000, 2500)
    );
    assert_eq!(read_budget(&s, "2027-02").await?.outstanding, 3000);
    Ok(())
}

#[laravel::test(app = household)]
async fn exhausted_reservation_requires_a_fresh_purchase_confirmation(app: Application) -> laravel::Result<()> {
    let http = replies(80);
    let s = seed(&app).await?;
    hold(&s).await?;
    preview(&app, 4, 2000).await?;
    let linked = button(&http, "Use Friday’s dinner").await?;
    let plain = button(&http, "Confirm purchase").await?;
    buy(&app, &http, 5, 4500, true).await?;
    post(&app, tap(7, "a", &linked)).await;
    drain().await?;
    let b = read_budget(&s, "2027-01").await?;
    assert_eq!(
        (b.spent, b.outstanding, b.available, b.revision),
        (33040, 0, Some(11960), 3)
    );
    let refreshed = last(&http);
    assert!(refreshed["text"].as_str().unwrap().contains("€20"));
    assert!(refreshed["text"].as_str().unwrap().contains("Albert Heijn"));
    assert!(!refreshed["reply_markup"].to_string().contains("Use Friday’s dinner"));
    let fresh = button(&http, "Confirm purchase").await?;
    assert_ne!(fresh.0, plain.0);
    post(&app, tap(8, "b", &plain)).await;
    post(&app, tap(9, "a", &linked)).await;
    drain().await?;
    assert_eq!(read_budget(&s, "2027-01").await?.revision, 3);
    post(&app, tap(10, "a", &fresh)).await;
    post(&app, tap(11, "b", &fresh)).await;
    drain().await?;
    let b = read_budget(&s, "2027-01").await?;
    assert_eq!((b.spent, b.available, b.revision), (35040, Some(9960), 4));
    Ok(())
}

#[laravel::test(app = household)]
async fn rate_limited_purchase_renews_only_its_unsent_controls(app: Application) -> laravel::Result<()> {
    let http = replies(80);
    let mut s = seed(&app).await?;
    buy(&app, &http, 4, 3860, false).await?;
    let old = button(&http, "Undo").await?;
    preview(&app, 6, 1000).await?;
    let confirm = button(&http, "Confirm purchase").await?;
    post(&app, tap(7, "b", &confirm)).await;
    assert!(work_once().await?);
    drop(http);
    {
        let _limited = telegram().with(
            "*/sendMessage",
            client::response()
                .status(429)
                .json(json!({"ok":false,"error_code":429,"parameters":{"retry_after":20}})),
        );
        assert!(work_once().await?);
    }
    let http = replies(200);
    let mut join = message(8, "stranger", "");
    join["message"]["new_chat_members"] = json!([{"id":303}]);
    post(&app, join).await;
    post(&app, message(9, "a", "/start")).await;
    drain().await?;
    prove(&app, 10, "a", 200).await;
    app.travel(20.seconds());
    assert!(!work_once().await?);
    prove(&app, 11, "b", 200).await;
    drain().await?;
    s.access_epoch = 2;
    let undo = button(&http, "Undo").await?;
    let show = button(&http, "Show purchases").await?;
    assert_eq!((undo.0, show.0), (201, 201));
    assert_eq!(
        db::query!("SELECT count(*) FROM buttons WHERE message_id=201 AND version=2 AND access_epoch=2")
            .scalar::<i64>()
            .await?,
        Some(2)
    );
    post(&app, tap(12, "a", &old)).await;
    post(&app, tap(13, "b", &confirm)).await;
    post(&app, tap(14, "a", &show)).await;
    drain().await?;
    check(&s, "other_1000_before_b").await?;
    assert!(last(&http)["text"].as_str().unwrap().contains("€10"));
    post(&app, tap(15, "a", &undo)).await;
    drain().await?;
    check(&s, "receipt_confirmed").await?;
    Ok(())
}

#[laravel::test(app = household)]
async fn expired_unsent_purchase_renews_undo_and_list_together(app: Application) -> laravel::Result<()> {
    let http = replies(80);
    let s = seed(&app).await?;
    preview(&app, 4, 3860).await?;
    post(&app, tap(5, "a", &button(&http, "Confirm purchase").await?)).await;
    assert!(work_once().await?);
    app.travel(24.hours());
    drain().await?;
    let undo = button(&http, "Undo").await?;
    let show = button(&http, "Show purchases").await?;
    assert_eq!((undo.0, show.0), (82, 82));
    assert_eq!(
        db::query!("SELECT count(*) FROM buttons WHERE message_id=82 AND version=2 AND access_epoch=1")
            .scalar::<i64>()
            .await?,
        Some(2)
    );
    post(&app, tap(6, "b", &show)).await;
    drain().await?;
    assert!(last(&http)["text"].as_str().unwrap().contains("Albert Heijn"));
    post(&app, tap(7, "b", &undo)).await;
    post(&app, tap(8, "a", &undo)).await;
    drain().await?;
    assert_eq!(check(&s, "undo_before_reserving").await?.revision, 3);
    Ok(())
}

#[laravel::test(app = household)]
async fn expired_clarified_period_keeps_its_month_and_an_expired_write_stays_closed(
    app: Application,
) -> laravel::Result<()> {
    let http = replies(80);
    let s = seed(&app).await?;
    let query: Intake = serde_json::from_value(json!({"requests":[{"budget":{
        "category":"groceries","period":null,"checks":{"uncertain":["date"],"evidence":[]}
    }}]}))?;
    let _model = IntakeAgent::fake()
        .reply(query)
        .reply(expense(5000))
        .prevent_stray_prompts();
    send(&app, 4, "What is the budget for that month?", 80).await;
    drain().await?;
    send(&app, 5, "2027-01", 81).await;
    assert!(work_once().await?);
    app.travel(32.days());
    drain().await?;
    let show = button(&http, "Show purchases").await?;
    assert_eq!(show.0, 82);
    assert_eq!(
        db::query!("SELECT version FROM buttons WHERE message_id=82")
            .scalar::<i64>()
            .await?,
        Some(3)
    );
    post(&app, tap(6, "a", &show)).await;
    drain().await?;
    assert!(last(&http)["text"].as_str().unwrap().contains("€285.40"));
    send(&app, 7, "I paid €50 for groceries.", 80).await;
    assert!(work_once().await?);
    app.travel(24.hours());
    drain().await?;
    assert!(last(&http)["text"].as_str().unwrap().contains("€285.40"));
    assert_eq!(
        db::query!("SELECT count(*) FROM drafts WHERE purpose='intake' AND status='expired' AND payload IS NULL")
            .scalar::<i64>()
            .await?,
        Some(1)
    );
    check(&s, "initial").await?;
    Ok(())
}

#[laravel::test(app = household)]
async fn delivery_window_does_not_consume_the_last_seconds_of_undo(app: Application) -> laravel::Result<()> {
    let http = replies(80);
    let s = seed(&app).await?;
    preview(&app, 4, 3860).await?;
    post(&app, tap(5, "a", &button(&http, "Confirm purchase").await?)).await;
    assert!(work_once().await?);
    app.travel(86395.seconds());
    assert!(work_once().await?);
    let undo = button(&http, "Undo").await?;
    app.travel(10.seconds());
    post(&app, tap(6, "b", &undo)).await;
    drain().await?;
    check(&s, "undo_before_reserving").await?;
    Ok(())
}

#[laravel::test(app = household)]
async fn copied_replies_cannot_replace_a_delivered_or_consumed_menu(app: Application) -> laravel::Result<()> {
    let http = replies(80);
    let s = seed(&app).await?;
    buy(&app, &http, 4, 3860, false).await?;
    let undo = button(&http, "Undo").await?;
    let spec = db::query!("SELECT spec FROM effects WHERE provider_ref={undo.0}")
        .scalar::<String>()
        .await?
        .unwrap();
    let reply: turn::ReplySpec = serde_json::from_str(&spec)?;
    for operation in ["another", "consumed"] {
        app::household::worker::queue(&s, operation, std::slice::from_ref(&reply)).await?;
        drain().await?;
        let sent = last(&http);
        assert!(sent["reply_markup"].is_null());
        assert!(sent["text"].as_str().unwrap().contains("Reply"));
        if operation == "another" {
            post(&app, tap(6, "b", &undo)).await;
            drain().await?;
            check(&s, "undo_before_reserving").await?;
            app.travel(24.hours());
        }
    }
    assert_eq!(
        db::query!("SELECT count(*) FROM reversals").scalar::<i64>().await?,
        Some(1)
    );
    Ok(())
}
