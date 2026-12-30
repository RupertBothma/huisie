pub mod support;

use app::household::{
    intake::{Intake, IntakeAgent},
    memory::{Reply, Source, Topic, confirm_note, find_notes, forget},
    turn::{Part, ReplySpec, render},
    wall_now,
    worker::{deliver, queue, work_once},
};
use laravel::{ai::Agent, db, http::client, testing::prelude::*, time::Timestamp};
use serde_json::{Value, json};
use std::sync::atomic::{AtomicI64, Ordering};
use support::*;

fn replies() -> client::HttpFake {
    let next = AtomicI64::new(80);
    telegram()
        .with(
            "*/sendMessage",
            move |_: &client::Request| json!({"ok":true,"result":{"message_id":next.fetch_add(1,Ordering::Relaxed)}}),
        )
        .with("*/answerCallbackQuery", json!({"ok":true,"result":true}))
}

async fn drain() -> laravel::Result<()> {
    for _ in 0..24 {
        if !work_once().await? {
            return Ok(());
        }
    }
    panic!("worker did not become idle")
}

fn last(http: &client::HttpFake) -> (i64, Value) {
    let (index, request) = http
        .sent()
        .into_iter()
        .filter(|r| r.url().ends_with("/sendMessage"))
        .enumerate()
        .last()
        .unwrap();
    (80 + index as i64, request.data().clone())
}

fn button(http: &client::HttpFake, label: &str) -> (i64, String) {
    let (id, reply) = last(http);
    let buttons = reply["reply_markup"]["inline_keyboard"]
        .as_array()
        .expect("expected action buttons");
    let action = buttons
        .iter()
        .flat_map(|row| row.as_array().unwrap())
        .find(|b| b["text"] == label)
        .unwrap_or_else(|| panic!("missing {label}"));
    (id, action["callback_data"].as_str().unwrap().into())
}

async fn tap(app: &Application, id: i64, actor: &str, action: &(i64, String)) -> laravel::Result<()> {
    post(
        app,
        json!({"update_id":id,"callback_query":{
            "id":format!("tap-{id}"),"message":bot_message(action.0),"data":action.1,
            "from":{"id":cases()["actors"][actor],"is_bot":false}
        }}),
    )
    .await;
    drain().await
}

async fn reply(app: &Application, id: i64, actor: &str, to: i64, text: &str) -> laravel::Result<()> {
    let mut update = message(id, actor, text);
    update["message"]["message_id"] = json!(900 + id);
    update["message"]["reply_to_message"] = bot_message(to);
    post(app, update).await;
    drain().await
}

fn note(wording: &str, quantity: i64) -> Intake {
    serde_json::from_value(json!({"requests":[{"note":{
        "wording":wording, "labels":["hosting"],"quantity":quantity,"unit":"large sourdough loaf",
        "serves":6,"checks":{"uncertain":[],"evidence":[]}
    }}]}))
    .unwrap()
}

fn search(terms: &[&str]) -> Intake {
    serde_json::from_value(json!({"requests":[{"search":{
        "terms":terms,"checks":{"uncertain":[],"evidence":[]}
    }}]}))
    .unwrap()
}

async fn propose_bread(app: &Application) -> laravel::Result<()> {
    let fixture = &cases()["dinner"]["note"];
    app.travel_to(fixture["at"].as_str().unwrap().parse::<Timestamp>()?);
    proofs(app).await?;
    let wording = fixture["input"].as_str().unwrap();
    let _model = IntakeAgent::fake().reply(note(wording, 1)).prevent_stray_prompts();
    reply(app, 4, "a", 80, wording).await
}

#[laravel::test(app = household)]
async fn a_saves_b_finds(app: Application) -> laravel::Result<()> {
    let http = replies();
    propose_bread(&app).await?;
    let fixture = &cases()["dinner"]["note"];
    let (_, preview) = last(&http);
    let text = preview["text"].as_str().unwrap();
    assert!(text.contains(fixture["input"].as_str().unwrap()) && text.contains("both"));
    button(&http, "Edit");
    button(&http, "Skip");
    let b = scope("b", 3, 1);
    let before = find_notes(&b, &["bread".into()]).await?;
    assert!(before.is_empty());
    let accept = button(&http, fixture["confirm"].as_str().unwrap());
    tap(&app, 5, "a", &accept).await?;
    for term in ["bread", "brood", "suurdeegbrood", "zuurdesembrood"] {
        let hits = find_notes(&b, &[term.into()]).await?;
        assert_eq!(hits.len(), 1);
        let hit = &hits[0];
        assert_eq!((hit.author, hit.quantity), (101, Some(1)));
        assert_eq!(
            (hit.unit.as_deref(), hit.serves),
            (Some("large sourdough loaf"), Some(6))
        );
        assert_eq!(hit.source_message_id, Some(904));
        assert_eq!(hit.on_date, "2026-10-10");
        assert_eq!(
            hit.recorded_at,
            fixture["at"].as_str().unwrap().parse::<Timestamp>()?.as_second()
        );
    }
    let _model = IntakeAgent::fake().reply(search(&["bread"])).prevent_stray_prompts();
    reply(&app, 6, "b", 80, "How much bread for six?").await?;
    let (_, answer) = last(&http);
    let text = answer["text"].as_str().unwrap();
    for part in [
        "1 large sourdough loaf",
        "6",
        "Partner A",
        "10 October",
        "904",
        "guest",
        "menu",
    ] {
        assert!(text.contains(part), "missing {part}");
    }
    assert_eq!(db::query!("SELECT count(*) FROM notes").scalar::<i64>().await?, Some(1));
    Ok(())
}

#[laravel::test(app = household)]
async fn forget_uses_the_selected_confirmation_for_the_same_note(app: Application) -> laravel::Result<()> {
    let http = replies();
    propose_bread(&app).await?;
    tap(&app, 5, "a", &button(&http, "Remember for both of us")).await?;
    let reader = scope("b", 3, 1);
    let saved = find_notes(&reader, &["bread".into()]).await?.remove(0);
    let _model = IntakeAgent::fake()
        .reply(search(&["bread"]))
        .reply(search(&["bread"]))
        .prevent_stray_prompts();
    reply(&app, 6, "a", 80, "How much bread?").await?;
    let first = button(&http, "Forget");
    reply(&app, 7, "b", 80, "How much bread?").await?;
    let second = button(&http, "Forget");
    tap(&app, 8, "b", &first).await?;
    let earlier = button(&http, "Forget");
    tap(&app, 9, "a", &second).await?;
    let later = button(&http, "Forget");
    assert_ne!(earlier, later);
    let proof = ledger::leased_tap(&app, 10, "a", &earlier).await?;
    assert!(forget(&proof, saved.id, saved.version + 1).await.is_err());
    assert!(forget(&proof, saved.id + 1, saved.version).await.is_err());
    assert!(forget(&reader, saved.id, saved.version).await.is_err());
    app.assert_database_count("notes", 1).await;
    forget(&proof, saved.id, saved.version).await?;
    forget(&reader, saved.id, saved.version).await?;
    app.assert_database_count("notes", 0).await;
    let recorded = db::query!("SELECT reply_message_id FROM drafts WHERE purpose='forget_note' AND status='consumed'")
        .scalar::<i64>()
        .await?;
    assert_eq!(recorded, Some(earlier.0));
    tap(&app, 11, "b", &later).await?;
    assert_eq!(
        db::query!("SELECT count(*) FROM confirmations WHERE action='\"forget\"'")
            .scalar::<i64>()
            .await?,
        Some(1)
    );
    Ok(())
}

#[laravel::test(app = household)]
async fn correction_then_forget(app: Application) -> laravel::Result<()> {
    let http = replies();
    propose_bread(&app).await?;
    let accept = button(&http, "Remember for both of us");
    tap(&app, 5, "a", &accept).await?;
    let b = scope("b", 3, 1);
    let terms = ["bread".into()];
    let original = find_notes(&b, &terms).await?.remove(0);
    assert!(forget(&b, original.id, original.version).await.is_err());
    let old_forget = button(&http, "Forget");
    tap(&app, 6, "b", &button(&http, "Correct")).await?;
    let replacement = "Two large sourdough loaves for six.";
    let _model = IntakeAgent::fake().reply(note(replacement, 2)).prevent_stray_prompts();
    reply(&app, 7, "b", last(&http).0, replacement).await?;
    assert_eq!(find_notes(&b, &terms).await?[0].quantity, Some(1));
    assert!(last(&http).1["text"].as_str().unwrap().contains("Replace"));
    tap(&app, 8, "a", &button(&http, "Remember for both of us")).await?;
    let corrected = find_notes(&b, &terms).await?.remove(0);
    assert_eq!(corrected.quantity, Some(2));
    assert_eq!(
        (corrected.author, corrected.editor, corrected.source_message_id),
        (101, Some(202), Some(907))
    );
    assert_eq!((corrected.id, corrected.version), (original.id, 2));
    assert!(find_notes(&b, &["asseblief".into()]).await?.is_empty());
    let preview = button(&http, "Forget");
    tap(&app, 9, "b", &old_forget).await?;
    assert_eq!(button(&http, "Forget"), preview);
    tap(&app, 10, "b", &preview).await?;
    assert!(last(&http).1["text"].as_str().unwrap().contains(replacement));
    assert_eq!(find_notes(&b, &terms).await?.len(), 1);
    let confirm = button(&http, "Forget");
    tap(&app, 11, "b", &confirm).await?;
    tap(&app, 12, "a", &accept).await?;
    tap(&app, 13, "a", &confirm).await?;
    assert!(last(&http).1["text"].as_str().unwrap().contains("Telegram"));
    let results = find_notes(&b, &terms).await?;
    let pending = db::query!("SELECT id FROM drafts WHERE status='pending'")
        .select()
        .await?;
    assert!(results.is_empty() && pending.is_empty());
    assert_eq!(db::query!("SELECT count(*) FROM notes").scalar::<i64>().await?, Some(0));
    assert_eq!(
        db::query!("SELECT count(*) FROM drafts WHERE payload IS NOT NULL")
            .scalar::<i64>()
            .await?,
        Some(0)
    );
    assert_eq!(
        db::query!("SELECT count(*) FROM inbox WHERE payload IS NOT NULL")
            .scalar::<i64>()
            .await?,
        Some(0)
    );
    assert_eq!(
        db::query!("SELECT count(*) FROM effects WHERE spec LIKE '%suurdeeg%' OR spec LIKE '%loaves%'")
            .scalar::<i64>()
            .await?,
        Some(0)
    );
    Ok(())
}

#[laravel::test(app = household)]
async fn evidence_is_scoped(app: Application) -> laravel::Result<()> {
    let http = replies();
    propose_bread(&app).await?;
    let scope = scope("b", 3, 1);
    let draft_id: i64 = db::query!("SELECT id FROM drafts").scalar().await?.unwrap();
    assert!(confirm_note(&scope, draft_id).await.is_err());
    let proof = ledger::leased_tap(&app, 5, "b", &button(&http, "Remember for both of us")).await?;
    let id = confirm_note(&proof, draft_id).await?;
    assert_eq!(confirm_note(&scope, draft_id).await?, id);
    drain().await?;
    let other = &cases()["actors"]["other_chat"].as_i64().unwrap();
    db::query!("INSERT INTO household(chat_id,partner_a,partner_b,bot_id) VALUES ({other},111,222,444)")
        .insert()
        .await?;
    db::query!(
        "INSERT INTO notes(chat_id,author,on_date,recorded_at,wording,labels)
        VALUES ({other},111,'2026-10-12',10,'OTHER_CHAT_CANARY bread','[]')"
    )
    .insert()
    .await?;
    db::query!(
        "INSERT INTO notes(chat_id,author,on_date,recorded_at,wording,labels,quantity,unit,serves)
        VALUES ({scope.chat_id},202,'2026-10-11',9,'Sam''s bread','[]',2,'large sourdough loaf',6)"
    )
    .insert()
    .await?;
    let hits = find_notes(&scope, &["bread".into()]).await?;
    assert_eq!(hits.len(), 2);
    assert!(hits.iter().all(|h| h.chat_id == scope.chat_id));
    assert_eq!(find_notes(&scope, &["Sam's".into()]).await?.len(), 1);
    assert!(find_notes(&scope, &["no-match\" OR bread*".into()]).await?.is_empty());
    let _model = IntakeAgent::fake().reply(search(&["bread"])).prevent_stray_prompts();
    reply(&app, 6, "b", 80, "How much bread for six?").await?;
    let (_, card) = last(&http);
    let answer = card["text"].as_str().unwrap();
    for phrase in ["Sam's bread", "suurdeegbrood", "source unavailable", "current"] {
        assert!(answer.contains(phrase), "missing {phrase}");
    }
    assert!(!answer.contains("OTHER_CHAT_CANARY"));
    db::query!(
        "INSERT INTO notes(chat_id,author,on_date,recorded_at,wording,labels)
        SELECT {scope.chat_id},101,'2026-10-12',10,'bread','[]' FROM json_each('[1,2,3,4,5,6]')"
    )
    .insert()
    .await?;
    assert_eq!(find_notes(&scope, &["bread".into()]).await?.len(), 5);
    Ok(())
}

#[laravel::test(app = household)]
async fn edit_then_skip_removes_both_previews(app: Application) -> laravel::Result<()> {
    let http = replies();
    propose_bread(&app).await?;
    let old = button(&http, "Remember for both of us");
    let stored: String = db::query!("SELECT spec FROM effects WHERE provider_ref={old.0}")
        .scalar()
        .await?
        .unwrap();
    let mut mixed: ReplySpec = serde_json::from_str(&stored)?;
    mixed.parts.push(Part::Preferences { revision: 1 });
    let a = scope("a", 1, 1);
    let initial = render(&a, &mixed).await?.unwrap();
    assert_eq!(initial.sources.parts.len(), 2);
    tap(&app, 5, "b", &button(&http, "Edit")).await?;
    let refreshed = render(&a, &initial.sources).await?.unwrap();
    assert!(matches!(refreshed.sources.parts.as_slice(), [Part::Preferences { .. }]));
    assert!(refreshed.buttons.is_empty() && !refreshed.text.contains("suurdeegbrood"));
    let prompt = last(&http).0;
    let replacement = "Two loaves of bread.";
    let model = IntakeAgent::fake().reply(note(replacement, 2)).prevent_stray_prompts();
    reply(&app, 6, "a", prompt, "An unrelated reply").await?;
    reply(&app, 7, "b", prompt, replacement).await?;
    let revised = button(&http, "Remember for both of us");
    assert!(last(&http).1["text"].as_str().unwrap().contains(replacement));
    tap(&app, 8, "a", &old).await?;
    tap(&app, 9, "a", &button(&http, "Skip")).await?;
    tap(&app, 10, "b", &revised).await?;
    reply(&app, 11, "b", prompt, replacement).await?;
    model.assert_prompted_times(1);
    assert_eq!(db::query!("SELECT count(*) FROM notes").scalar::<i64>().await?, Some(0));
    assert_eq!(
        db::query!("SELECT count(*) FROM drafts WHERE payload IS NOT NULL")
            .scalar::<i64>()
            .await?,
        Some(0)
    );
    Ok(())
}

#[laravel::test(app = household)]
async fn lost_outbox_keeps_both_requests_without_reconstructing_forgotten_text(
    app: Application,
) -> laravel::Result<()> {
    let http = replies();
    propose_bread(&app).await?;
    tap(&app, 5, "a", &button(&http, "Remember for both of us")).await?;
    tap(&app, 6, "b", &button(&http, "Forget")).await?;
    let b = scope("b", 3, 1);
    let note = find_notes(&b, &["bread".into()]).await?.remove(0);
    let mut batch = search(&["bread"]);
    batch.requests.push(serde_json::from_value(json!({"expense":{
        "category":"groceries","amount":1500,"checks":{"uncertain":[],"evidence":[]}
    }}))?);
    let model = IntakeAgent::fake().reply(batch).prevent_stray_prompts();
    let mut update = message(7, "b", "How much bread for six? I paid €15 for groceries.");
    update["message"]["reply_to_message"] = bot_message(80);
    post(&app, update).await;
    db::query!("CREATE TRIGGER fail_queue BEFORE INSERT ON effects BEGIN SELECT RAISE(ABORT,'interrupt queue'); END")
        .statement()
        .await?;
    assert!(work_once().await.is_err());
    db::query!("DROP TRIGGER fail_queue").statement().await?;
    let prepared: String = db::query!("SELECT payload FROM inbox WHERE update_id=7")
        .scalar()
        .await?
        .unwrap();
    for excerpt in ["suurdeegbrood", "for six", "€15", "groceries"] {
        assert!(!prepared.contains(excerpt));
    }
    assert!(forget(&b, note.id, note.version).await.is_err());
    let proof = ledger::leased_tap(&app, 8, "b", &button(&http, "Forget")).await?;
    forget(&proof, note.id, note.version).await?;
    db::query!("UPDATE inbox SET lease_until=0 WHERE state='leased'")
        .update()
        .await?;
    let delivered = last(&http).0;
    drain().await?;
    model.assert_prompted_times(1);
    assert_eq!(last(&http).0, delivered + 3);
    let answers = http
        .sent()
        .into_iter()
        .filter(|r| r.url().ends_with("/sendMessage"))
        .rev()
        .take(2)
        .map(|r| r.data()["text"].as_str().unwrap().to_owned())
        .collect::<Vec<_>>();
    assert!(answers[0].contains("€15") && answers[0].contains("groceries"));
    assert!(answers[1].contains("How much bread") && !answers[1].contains("suurdeegbrood"));
    assert_eq!(
        db::query!("SELECT count(*) FROM drafts WHERE status='pending'")
            .scalar::<i64>()
            .await?,
        Some(1)
    );
    Ok(())
}

#[laravel::test(app = household)]
async fn leased_answers_refresh_and_keep_independent_parts(app: Application) -> laravel::Result<()> {
    let http = replies();
    propose_bread(&app).await?;
    tap(&app, 5, "a", &button(&http, "Remember for both of us")).await?;
    let b = scope("b", 3, 1);
    let note_id = find_notes(&b, &["bread".into()]).await?[0].id;
    let mixed = ReplySpec::new(vec![
        Part::Memory(Reply::Found {
            topic: Topic::Bread,
            sources: vec![Source {
                id: note_id,
                version: 1,
                target: None,
            }],
        }),
        Part::Preferences { revision: 1 },
    ])?;
    let first = render(&b, &mixed).await?.unwrap();
    assert!(first.text.contains("suurdeegbrood"));
    queue(&b, "mixed", &[mixed]).await?;
    let lease = wall_now() + 120;
    let effect: i64 = db::query!(
        "UPDATE effects SET state='leased',lease_until={lease}
        WHERE operation_key='mixed:0' RETURNING id"
    )
    .update_returning_as()
    .await?
    .unwrap();
    tap(&app, 6, "b", &button(&http, "Correct")).await?;
    let replacement = "Two sourdough loaves for six.";
    let _model = IntakeAgent::fake().reply(note(replacement, 2)).prevent_stray_prompts();
    reply(&app, 7, "b", last(&http).0, replacement).await?;
    tap(&app, 8, "b", &button(&http, "Remember for both of us")).await?;
    http.assert_sent(|r| {
        r.data()["text"]
            .as_str()
            .is_some_and(|s| s.contains("2 large") && s.contains("opted out") && !s.contains("suurdeegbrood"))
    });
    tap(&app, 9, "a", &button(&http, "Forget")).await?;
    db::query!("UPDATE effects SET state='leased',provider_ref=NULL,lease_until={lease} WHERE id={effect}")
        .update()
        .await?;
    db::query!(
        "INSERT INTO notes(chat_id,author,on_date,recorded_at,wording,labels,approved_decision_id)
        VALUES ({b.chat_id},101,'2026-10-12',10,'Approved dinner reservation','[]',{note_id})"
    )
    .insert()
    .await?;
    db::query!(
        "CREATE TRIGGER abort_refresh BEFORE UPDATE ON effects WHEN OLD.state='leased'
        BEGIN SELECT RAISE(ABORT,'interrupted'); END"
    )
    .statement()
    .await?;
    let proof = ledger::leased_tap(&app, 10, "b", &button(&http, "Forget")).await?;
    assert!(forget(&proof, note_id, 2).await.is_err());
    assert_eq!(find_notes(&b, &["bread".into()]).await?[0].quantity, Some(2));
    db::query!("DROP TRIGGER abort_refresh").statement().await?;
    forget(&proof, note_id, 2).await?;
    let spec: String = db::query!("SELECT spec FROM effects WHERE id={effect} AND state='new' AND lease_until IS NULL")
        .scalar()
        .await?
        .unwrap();
    let spec: ReplySpec = serde_json::from_str(&spec)?;
    assert!(matches!(&spec.parts[0],Part::Memory(Reply::Found{sources,..}) if sources.is_empty()));
    deliver(effect).await?;
    let (_, card) = last(&http);
    let text = card["text"].as_str().unwrap();
    assert!(text.contains("How much bread") && text.contains("opted out") && !text.contains("sourdough"));
    assert!(card["reply_markup"].is_null());
    let retained = find_notes(&b, &["reservation".into()]).await?;
    assert_ne!(retained[0].id, note_id);
    assert_eq!(retained[0].approved_decision_id, Some(note_id));
    Ok(())
}

#[laravel::test(app = household)]
async fn evidence_does_not_infer_fitting_expiry_or_preference(app: Application) -> laravel::Result<()> {
    let http = replies();
    let a = proofs(&app).await?;
    db::query!(
        "INSERT INTO notes(chat_id,author,on_date,recorded_at,wording,labels,receipt_id)
        VALUES ({a.chat_id},101,'2026-10-10',10,'Bought a filter, not fitted yet','[]',25),
        ({a.chat_id},101,'2026-10-10',11,'Kettle warranty bought on 2026-10-10, expiry unknown','[]',26),
        ({a.chat_id},101,'2026-10-10',12,'The café is not a favourite','[]',27),
        ({a.chat_id},101,'2026-10-10',13,'The garden is a favourite','[]',NULL)"
    )
    .insert()
    .await?;
    let _model = IntakeAgent::fake()
        .reply(search(&["filter"]))
        .reply(search(&["warranty"]))
        .prevent_stray_prompts();
    reply(&app, 4, "a", 80, "When did we change the filter?").await?;
    assert!(
        last(&http).1["text"]
            .as_str()
            .unwrap()
            .contains("When was the filter fitted?")
    );
    reply(&app, 5, "b", 80, "Where is the kettle warranty?").await?;
    assert!(last(&http).1["text"].as_str().unwrap().contains("explicit expiry"));
    let hits = find_notes(&a, &["favourite".into()]).await?;
    assert_eq!(hits.len(), 1);
    assert!(hits[0].wording.contains("garden"));
    Ok(())
}

#[laravel::test(app = household)]
async fn malformed_facts_do_not_create_unconfirmable_notes(app: Application) -> laravel::Result<()> {
    let http = replies();
    proofs(&app).await?;
    let text = "One loaf of bread.";
    let _model = IntakeAgent::fake().reply(note(text, -1)).prevent_stray_prompts();
    reply(&app, 4, "a", 80, text).await?;
    assert!(last(&http).1["reply_markup"].is_null());
    assert_eq!(
        db::query!("SELECT count(*) FROM drafts").scalar::<i64>().await?,
        Some(0)
    );
    Ok(())
}

#[laravel::test(app = household)]
async fn forget_invalidates_another_pending_correction(app: Application) -> laravel::Result<()> {
    let http = replies();
    propose_bread(&app).await?;
    tap(&app, 5, "a", &button(&http, "Remember for both of us")).await?;
    let original = button(&http, "Forget");
    let replacement = "Two loaves ROTATED-CANARY.";
    let model = IntakeAgent::fake()
        .reply(search(&["bread"]))
        .reply(note(replacement, 2))
        .prevent_stray_prompts();
    reply(&app, 6, "b", 80, "How much bread?").await?;
    tap(&app, 7, "b", &button(&http, "Correct")).await?;
    let prompt = last(&http).0;
    reply(&app, 8, "b", prompt, replacement).await?;
    let stale = button(&http, "Remember for both of us");
    tap(&app, 9, "a", &original).await?;
    tap(&app, 10, "b", &button(&http, "Forget")).await?;
    tap(&app, 11, "a", &stale).await?;
    reply(&app, 12, "b", prompt, replacement).await?;
    model.assert_prompted_times(2);
    assert_eq!(db::query!("SELECT count(*) FROM notes").scalar::<i64>().await?, Some(0));
    assert_eq!(
        db::query!("SELECT count(*) FROM drafts WHERE payload IS NOT NULL OR status='pending'")
            .scalar::<i64>()
            .await?,
        Some(0)
    );
    Ok(())
}

#[laravel::test]
async fn english_lookup_survives_restart(_app: Application) -> laravel::Result<()> {
    let _disk = laravel::storage::fake("local")?;
    let path = laravel::storage::disk("local")?.path("test.sqlite")?.unwrap();
    let database = format!("sqlite://{}?mode=rwc", path.display());
    let first = committed(&database);
    first.command("migrate").await.assert_successful();
    first
        .scope(async || -> laravel::Result<()> {
            let http = replies();
            propose_bread(&first).await?;
            tap(&first, 5, "a", &button(&http, "Remember for both of us")).await
        })
        .await?;
    drop(first);
    let reopened = committed(&database);
    reopened
        .scope(async || -> laravel::Result<()> {
            let http = replies();
            reopened.travel_to(cases()["seed"]["as_of"].as_str().unwrap().parse::<Timestamp>()?);
            let _model = IntakeAgent::fake().reply(search(&["bread"])).prevent_stray_prompts();
            reply(&reopened, 6, "b", 80, "How much bread did we need last time?").await?;
            let (_, reply) = last(&http);
            let answer = reply["text"].as_str().unwrap();
            assert!(
                answer.contains("10 October 2026") && answer.contains("Partner A") && answer.contains("suurdeegbrood")
            );
            Ok(())
        })
        .await
}

#[laravel::test(app = household)]
async fn copied_note_responses_cannot_rebind_a_delivered_keyboard(app: Application) -> laravel::Result<()> {
    let http = replies();
    propose_bread(&app).await?;
    tap(&app, 5, "a", &button(&http, "Remember for both of us")).await?;
    let original = button(&http, "Correct");
    let row = db::query!("SELECT update_id,spec FROM effects WHERE provider_ref={original.0}")
        .select_one()
        .await?
        .unwrap();
    let s = scope("a", row.try_get("update_id")?, 1);
    let reply: ReplySpec = serde_json::from_str(&row.try_get::<String>("spec")?)?;
    for key in ["copy", "formerly-bound"] {
        if key == "formerly-bound" {
            db::query!("UPDATE drafts SET reply_message_id=NULL WHERE purpose='note_menu'")
                .update()
                .await?;
        }
        queue(&s, key, std::slice::from_ref(&reply)).await?;
        drain().await?;
        assert!(last(&http).1["reply_markup"].is_null());
    }
    Ok(())
}

#[laravel::test(app = household)]
async fn a_missing_approval_cannot_supply_a_decision_source(app: Application) -> laravel::Result<()> {
    let _http = replies();
    let s = proofs(&app).await?;
    let id = db::query!(
        "INSERT INTO notes(chat_id,author,on_date,recorded_at,wording,labels,approved_decision_id)
        VALUES ({s.chat_id},101,'2026-10-12',10,'Unapproved lunch','[]',77) RETURNING id"
    )
    .insert_returning_id()
    .await?
    .unwrap();
    let spec = ReplySpec::new(vec![Part::Memory(Reply::Found {
        topic: Topic::Decision,
        sources: vec![Source {
            id,
            version: 1,
            target: None,
        }],
    })])?;
    let card = render(&s, &spec).await?.unwrap();
    assert!(card.buttons.is_empty() && !card.text.contains("Unapproved lunch"));
    Ok(())
}

#[laravel::test(app = household)]
async fn correction_fences_an_unbound_keyboard(app: Application) -> laravel::Result<()> {
    let http = replies();
    propose_bread(&app).await?;
    tap(&app, 5, "a", &button(&http, "Remember for both of us")).await?;
    tap(&app, 6, "b", &button(&http, "Correct")).await?;
    let replacement = "Two sourdough loaves for six.";
    let _model = IntakeAgent::fake()
        .reply(note(replacement, 2))
        .reply(search(&["bread"]))
        .prevent_stray_prompts();
    reply(&app, 7, "b", last(&http).0, replacement).await?;
    let accept = button(&http, "Remember for both of us");
    let mut lookup = message(8, "a", "How much bread?");
    lookup["message"]["reply_to_message"] = bot_message(80);
    post(&app, lookup).await;
    assert!(work_once().await?);
    let lease = wall_now() + 120;
    let spec: String = db::query!(
        "UPDATE effects SET state='leased',lease_until={lease}
        WHERE state='new' RETURNING spec"
    )
    .update_returning_as()
    .await?
    .unwrap();
    let spec: ReplySpec = serde_json::from_str(&spec)?;
    let a = scope("a", 1, 1);
    let old = render(&a, &spec).await?.unwrap();
    assert_eq!(old.buttons.len(), 2);
    // Commit the correction before the worker binds the refreshed answer.
    post(&app, ledger::tap(9, "a", &accept)).await;
    assert!(work_once().await?);
    let current = render(&a, &spec).await?.unwrap();
    assert!(current.text.contains(replacement));
    assert_eq!(current.buttons.len(), 2);
    assert_ne!(old.buttons[0].target, current.buttons[0].target);
    drain().await?;
    assert!(render(&a, &spec).await?.unwrap().buttons.is_empty());
    Ok(())
}

#[laravel::test(app = household)]
async fn direct_lookup_rejects_an_invalid_scope_before_network(app: Application) -> laravel::Result<()> {
    proofs(&app).await?;
    let http = replies();
    assert!(
        find_notes(&scope("stranger", 3, 1), &["bread".into()])
            .await?
            .is_empty()
    );
    http.assert_nothing_sent();
    Ok(())
}

#[laravel::test(app = household)]
async fn date_clarification_still_needs_confirmation(app: Application) -> laravel::Result<()> {
    let http = replies();
    let a = proofs(&app).await?;
    let text = "One large sourdough loaf was enough for six last time.";
    let mut intake = note(text, 1);
    let app::household::intake::Intent::Note { checks, .. } = &mut intake.requests[0] else {
        unreachable!()
    };
    checks.uncertain.push(app::household::intake::Field::Date);
    let _model = IntakeAgent::fake().reply(intake).prevent_stray_prompts();
    reply(&app, 4, "a", 80, text).await?;
    let (prompt, question) = last(&http);
    assert!(question["reply_markup"].is_null());
    reply(&app, 5, "a", prompt, "2026-10-10").await?;
    assert!(find_notes(&a, &["bread".into()]).await?.is_empty());
    tap(&app, 6, "b", &button(&http, "Remember for both of us")).await?;
    let hit = find_notes(&a, &["bread".into()]).await?.remove(0);
    assert_eq!(
        (hit.on_date.as_str(), hit.author, hit.source_message_id),
        ("2026-10-10", 101, Some(904))
    );
    Ok(())
}

#[laravel::test(app = household)]
async fn future_installation_and_unrelated_date_are_not_evidence(app: Application) -> laravel::Result<()> {
    let http = replies();
    let a = proofs(&app).await?;
    db::query!(
        "INSERT INTO notes(chat_id,author,on_date,recorded_at,wording,labels)
         VALUES ({a.chat_id},101,'2026-10-10',10,'initial','[]')"
    )
    .insert()
    .await?;
    for (index, (keyword, wording, needs_evidence)) in [
        ("filter", "We are not sure the filter was fitted on Tuesday", true),
        (
            "filter",
            "Het merk is onbekend. Het filter werd geplaatst op dinsdag.",
            false,
        ),
        ("filter", "Die filter is vervang, dalk op Dinsdag.", true),
        ("filter", "Bought a filter, it will be installed next week", true),
        ("filter", "I bought a filter and the tap was fitted last week", true),
        ("filter", "We will have the filter installed next week", true),
        ("filter", "We fitted a tap and bought a filter", true),
        ("filter", "We installed a heater filter on Tuesday", false),
        ("filter", "The heater filter was fitted on Tuesday", false),
        (
            "warranty",
            "Kettle warranty expiry unknown. Keep receipt until 2027-01-31",
            true,
        ),
        (
            "warranty",
            "Kettle warranty unclear and discount valid until 2027-01-31",
            true,
        ),
        ("warranty", "We are not sure the warranty expires on 2027-01-31", true),
        (
            "garantie",
            "Ik weet de prijs niet. De garantie vervalt op 2027-01-31.",
            false,
        ),
        ("garantie", "De garantie vervalt op 2027-01-31 misschien.", true),
        ("warranty", "The kettle warranty expires on 2027-01-31", false),
    ]
    .into_iter()
    .enumerate()
    {
        let (question, gap) = if keyword == "filter" {
            ("When did we change the filter?", "When was the filter fitted?")
        } else {
            ("Where is the kettle warranty?", "explicit expiry")
        };
        db::query!("UPDATE notes SET wording={wording},version=version+1 WHERE chat_id={a.chat_id}")
            .update()
            .await?;
        let _model = IntakeAgent::fake().reply(search(&[keyword])).prevent_stray_prompts();
        reply(&app, 4 + index as i64, "a", 80, question).await?;
        let answer = last(&http).1;
        let text = answer["text"].as_str().unwrap();
        assert!(text.contains(wording));
        assert_eq!(text.contains(gap), needs_evidence, "{wording}");
    }
    Ok(())
}

#[laravel::test(app = household)]
async fn questions_are_not_preferences(app: Application) -> laravel::Result<()> {
    let _http = replies();
    let a = proofs(&app).await?;
    db::query!(
        "INSERT INTO notes(chat_id,author,on_date,recorded_at,wording,labels)
        VALUES ({a.chat_id},101,'2026-10-10',10,'Is this café our favourite?','[]'),
        ({a.chat_id},101,'2026-10-10',11,'Maybe the museum will become our favourite','[]'),
        ({a.chat_id},101,'2026-10-10',12,'We are not sure the café is our favourite','[]'),
        ({a.chat_id},101,'2026-10-10',13,'Het café is onze favoriet, maar dat weet ik niet zeker.','[]'),
        ({a.chat_id},101,'2026-10-10',14,'“Die park is ons gunsteling” is nie waar nie.','[]'),
        ({a.chat_id},101,'2026-10-10',15,'Maybe the museum is our favourite.','[]'),
        ({a.chat_id},101,'2026-10-10',16,'Not sure about the museum. The park is our favourite.','[]')"
    )
    .insert()
    .await?;
    let hits = find_notes(&a, &["favourite".into(), "favoriet".into(), "gunsteling".into()]).await?;
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].wording, "Not sure about the museum. The park is our favourite.");
    Ok(())
}

#[laravel::test(app = household)]
async fn rank_only_explicit_preferences_toward_the_five_hit_limit(app: Application) -> laravel::Result<()> {
    let _http = replies();
    let a = proofs(&app).await?;
    db::query!(
        "INSERT INTO notes(chat_id,author,on_date,recorded_at,wording,labels)
        SELECT {a.chat_id},101,'2026-10-10',10,'Our canal garden is a favourite for family outings','[]'
        FROM json_each('[1,2,3,4,5,6]')"
    )
    .insert()
    .await?;
    db::query!(
        "INSERT INTO notes(chat_id,author,on_date,recorded_at,wording,labels)
        SELECT {a.chat_id},101,'2026-10-11',11,'Not a favourite','[]' FROM json_each('[1,2,3,4,5,6]')"
    )
    .insert()
    .await?;
    let hits = find_notes(&a, &["favourite".into()]).await?;
    assert_eq!(hits.len(), 5);
    assert!(hits.iter().all(|h| h.wording.contains("garden")));
    Ok(())
}

#[laravel::test(app = household)]
async fn queued_bread_search_cannot_follow_a_note_to_a_different_topic(app: Application) -> laravel::Result<()> {
    let http = replies();
    propose_bread(&app).await?;
    tap(&app, 5, "a", &button(&http, "Remember for both of us")).await?;
    tap(&app, 6, "b", &button(&http, "Correct")).await?;
    let replacement = "The heater filter was fitted on Tuesday";
    let revised: Intake = serde_json::from_value(json!({"requests":[{"note":{
        "wording":replacement,"labels":["filter"],"checks":{"uncertain":[],"evidence":[]}
    }}]}))?;
    let _model = IntakeAgent::fake()
        .reply(revised)
        .reply(search(&["bread", "unsaved-query-term"]))
        .prevent_stray_prompts();
    reply(&app, 7, "b", last(&http).0, replacement).await?;
    let accept = button(&http, "Remember for both of us");
    let mut lookup = message(8, "a", "How much bread for six?");
    lookup["message"]["reply_to_message"] = bot_message(80);
    post(&app, lookup).await;
    assert!(work_once().await?);
    let queued: String = db::query!("SELECT spec FROM effects WHERE state='new'")
        .scalar()
        .await?
        .unwrap();
    assert!(!queued.contains("unsaved-query-term") && !queued.contains("suurdeegbrood"));
    let mut mixed: ReplySpec = serde_json::from_str(&queued)?;
    mixed.parts.push(Part::Preferences { revision: 1 });
    let spec = serde_json::to_string(&mixed)?;
    let lease = wall_now() + 120;
    db::query!("UPDATE effects SET state='leased',lease_until={lease},spec={spec} WHERE state='new'")
        .update()
        .await?;
    tap(&app, 9, "a", &accept).await?;
    http.assert_sent(|r| {
        r.data()["text"].as_str().is_some_and(|s| {
            s.contains("opted out")
                && s.contains("How much bread")
                && !s.contains("heater")
                && !s.contains("menu")
                && r.data()["reply_markup"].is_null()
        })
    });
    let stale = render(&scope("a", 1, 1), &mixed).await?.unwrap();
    assert!(stale.buttons.is_empty() && !stale.text.contains("heater") && stale.text.contains("How much bread"));
    assert_eq!(
        db::query!(
            "SELECT count(*) FROM drafts WHERE purpose='note_menu' AND status='pending'
        AND reply_message_id IS NULL"
        )
        .scalar::<i64>()
        .await?,
        Some(0)
    );
    Ok(())
}
