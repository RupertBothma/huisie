pub mod support;

use app::household::{
    intake::{Intake, IntakeAgent},
    reminders::tick,
};
use laravel::{Result, ai::Agent, db, http::client, testing::prelude::*, time::Timestamp};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use support::{ledger::*, *};

const EVENTS: &str = "http://127.0.0.1:1/calendar/v3/calendars/family/events*";
const LINK: &str = "https://calendar.google.com/calendar/event?eid=fixture";

fn calendar_app() -> Application {
    configured().with_env("GOOGLE_CALENDAR_ID", "family").create()
}

#[derive(Default, Clone)]
struct Calendar(Arc<Mutex<Value>>);

impl Calendar {
    fn with(&self, http: client::HttpFake) -> client::HttpFake {
        self.with_slot(http, || {})
    }

    fn with_slot(&self, http: client::HttpFake, on_slot: impl Fn() + Send + Sync + 'static) -> client::HttpFake {
        let calendar = self.clone();
        http.with(EVENTS, move |r: &client::Request| -> client::FakeHandler {
            let mut state = calendar.0.lock().unwrap();
            if state["slot_offline"] == true && r.url().contains("events?") {
                return client::failed_connection();
            }
            let event = &mut state["event"];
            match r.method().as_str() {
                "POST" => {
                    assert!(event.is_null(), "duplicate dinner");
                    *event = r.data().clone();
                    event["status"] = json!("confirmed");
                    event["htmlLink"] = json!(LINK);
                    event["etag"] = json!("\"v1\"");
                }
                "PATCH" => {
                    assert!(r.has_header("If-Match", event["etag"].as_str().unwrap()));
                    for field in ["start", "end"] {
                        event[field] = r.data()[field].clone();
                    }
                    event["extendedProperties"]["private"]["huisieOperation"] =
                        r.data()["extendedProperties"]["private"]["huisieOperation"].clone();
                    event["etag"] = json!("\"v2\"");
                }
                "DELETE" => {
                    assert!(r.has_header("If-Match", event["etag"].as_str().unwrap()));
                    event["status"] = json!("cancelled");
                    return client::response().status(204).into();
                }
                "GET" if r.url().contains("events?") => {
                    let mut items = vec![];
                    if !event.is_null() {
                        on_slot();
                        items.push(event.clone());
                    }
                    if !state["busy"].is_null() {
                        items.push(state["busy"].clone());
                    }
                    return json!({"accessRole":"writer","items":items,"nextSyncToken":"fixture"}).into();
                }
                "GET" => assert!(r.url().ends_with(event["id"].as_str().unwrap())),
                _ => panic!("unexpected calendar method"),
            }
            if state["offline"] == true {
                return client::failed_connection();
            }
            state["event"].clone().into()
        })
    }
}

async fn ask(app: &Application, id: i64, text: &str, requests: Value) -> Result<()> {
    let intake: Intake = serde_json::from_value(json!({"requests":requests}))?;
    let _model = IntakeAgent::fake().reply(intake).prevent_stray_prompts();
    send(app, id, text, 80).await;
    drain().await
}

async fn choose(app: &Application, http: &client::HttpFake, id: i64, actor: &str, label: &str) -> Result<()> {
    post(app, tap(id, actor, &button(http, label).await?)).await;
    drain().await
}

async fn dinner(app: &Application, http: &client::HttpFake, recipients: &str, choice: &str) -> Result<()> {
    ask(
        app,
        4,
        cases()["dinner"]["event"]["input"].as_str().unwrap(),
        json!([
            {"event":{"title":"Dinner with friends","change":"add","date":"2027-01-08","local_time":"18:30",
                "end_time":"21:00","place":"home","guests":6,"checks":{"uncertain":[],"evidence":[]}}},
            {"reminder":{"purpose":"shop","for_event":"Dinner with friends","date":"2027-01-07","recipients":recipients,
                "checks":{"uncertain":[],"evidence":[]}}}
        ]),
    )
    .await?;
    choose(app, http, 5, "a", choice).await
}

fn utc(value: &str) -> i64 {
    value.parse::<Timestamp>().unwrap().as_second()
}

fn thursday() -> i64 {
    utc(cases()["dinner"]["reminder"]["fixed_at"].as_str().unwrap())
}

async fn relative(app: &Application, http: &client::HttpFake) -> Result<()> {
    choose(app, http, 6, "b", "Change plan").await?;
    choose(app, http, 7, "a", "1 hour before").await?;
    choose(app, http, 8, "b", "Save changes").await
}

#[laravel::test]
async fn restart_move_twice(_app: Application) -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut times = Vec::new();
    for change in [true, false] {
        let database = format!("sqlite://{}/work-{change}.sqlite?mode=rwc", dir.path().display());
        let application = || {
            committed_config(&database)
                .with_env("GOOGLE_CALENDAR_ID", "family")
                .create()
        };
        let app = application();
        app.command("migrate").await.assert_successful();
        let google = Calendar::default();
        app.scope(async || -> Result<()> {
            let http = google.with(replies(100));
            seed(&app).await?;
            dinner(&app,&http,"both","Add both").await?;
            if change {
                relative(&app,&http).await?;
            }
            let next=if change {9} else {6};
            ask(&app,next,"Move dinner to seven",json!([
                {"event":{"title":"Dinner","change":"move","local_time":"19:00","checks":{"uncertain":[],"evidence":[]}}}
            ])).await?;
            assert!(last(&http)["text"].as_str().unwrap().contains("19:00–21:30"),"{}",last(&http)["text"]);
            choose(&app,&http,next+1,"a","Move event").await?;
            Ok(())
        }).await?;
        drop(app);
        let reopened = application();
        reopened
            .scope(async || -> Result<()> {
                let http = google.with(replies(200));
                let row = db::query!(
                    "SELECT due_at,end_at-start_at AS duration FROM reminders r JOIN events e
                ON e.chat_id=r.chat_id AND e.id=r.event_id"
                )
                .select_one()
                .await?
                .unwrap();
                assert_eq!(row.try_get::<i64>("duration")?, 9000);
                let due = Timestamp::from_second(row.try_get("due_at")?)?;
                times.push(due.in_tz("Europe/Amsterdam")?.strftime("%F %H:%M").to_string());
                reopened.travel_to(due);
                for _ in 0..2 {
                    reopened.command("huisie:tick").await.assert_successful();
                }
                assert_eq!(
                    http.sent().iter().filter(|r| r.url().ends_with("/sendMessage")).count(),
                    1
                );
                Ok(())
            })
            .await?;
    }
    let (relative, fixed) = (times[0].as_str(), times[1].as_str());
    assert_eq!((relative, fixed), ("2027-01-08 18:00", "2027-01-07 17:00"));
    Ok(())
}

fn sprite_calendar() -> Application {
    configured()
        .with_env("GOOGLE_CALENDAR_ID", "family")
        .with_env("HUISIE_SPRITE", "true")
        .create()
}

#[laravel::test(app=sprite_calendar)]
async fn double_tick(app: Application) -> Result<()> {
    let hold = "sprite-env keep-awake --for 5m";
    let jobs = laravel::process::fake().with(hold, "").prevent_stray_processes();
    let google = Calendar::default();
    let http = google.with(replies(100));
    seed(&app).await?;
    dinner(&app, &http, "both", "Add both").await?;
    app.travel_to(Timestamp::from_second(thursday())?);
    let sends = || http.sent().iter().filter(|r| r.url().ends_with("/sendMessage")).count();
    let before = sends();
    let prior = jobs.ran().len();
    app.command("huisie:tick").await.assert_successful();
    let first = sends() - before;
    app.command("huisie:tick").await.assert_successful();
    let second = sends() - before - first;
    assert_eq!((first, second), (1, 0));
    jobs.assert_ran_times(hold, prior + 1);
    assert!(last(&http)["text"].as_str().unwrap().contains("shop"));
    for label in ["Done", "Snooze", "I’ll take it", "Change plan"] {
        button(&http, label).await?;
    }
    Ok(())
}

#[laravel::test(app=calendar_app)]
async fn external_move_before_due(app: Application) -> Result<()> {
    let google = Calendar::default();
    let http = google.with(replies(100));
    seed(&app).await?;
    dinner(&app, &http, "both", "Add both").await?;
    relative(&app, &http).await?;
    let fixture = &cases()["calendar_refresh"];
    assert_eq!(
        db::query!("SELECT due_at FROM reminders").scalar::<i64>().await?,
        Some(utc("2027-01-08T17:30:00+01:00"))
    );
    app.travel_to(Timestamp::from_second(utc(fixture["changed_at"].as_str().unwrap()))?);
    {
        let mut state = google.0.lock().unwrap();
        state["event"]["start"]["dateTime"] = fixture["new_start"].clone();
        state["event"]["end"]["dateTime"] = fixture["new_end"].clone();
        state["event"]["etag"] = json!("\"external\"");
    }
    let mut sends = vec![];
    for time in fixture["checks"].as_array().unwrap() {
        let before = http.sent().len();
        app.travel_to(Timestamp::from_second(utc(time.as_str().unwrap()))?);
        app.command("huisie:tick").await.assert_successful();
        sends.push(
            http.sent()[before..]
                .iter()
                .filter(|r| r.url().ends_with("/sendMessage"))
                .count(),
        );
    }
    assert_eq!(sends, [1, 0]);
    assert_eq!(
        db::query!("SELECT count(*) FROM reminders WHERE etag='\"external\"' AND status='sent'")
            .scalar::<i64>()
            .await?,
        Some(1)
    );
    Ok(())
}

#[laravel::test(app=calendar_app)]
async fn retry_reminder_keeps_the_requester_and_never_rebooks(app: Application) -> Result<()> {
    let google = Calendar::default();
    let http = google.with(replies(100));
    seed(&app).await?;
    db::query!("CREATE TRIGGER reject_reminder BEFORE INSERT ON reminders BEGIN SELECT RAISE(ABORT,'offline'); END")
        .statement()
        .await?;
    dinner(&app, &http, "me", "Add both").await?;
    let reply = last(&http);
    assert!(reply["text"].as_str().unwrap().contains(LINK));
    assert_eq!(reply["reply_markup"]["inline_keyboard"].as_array().unwrap().len(), 1);
    let retry = button(&http, "Retry reminder").await?;
    db::query!("DROP TRIGGER reject_reminder").statement().await?;
    for (id, who) in [(6, "a"), (7, "b")] {
        post(&app, tap(id, who, &retry)).await;
        drain().await?;
    }
    let insert_calls = http
        .sent()
        .iter()
        .filter(|r| r.method() == "POST" && r.url().contains("calendar/v3"))
        .count();
    let reminder_count = db::query!("SELECT count(*) FROM reminders WHERE requester_id=202 AND recipient_id=202")
        .scalar::<i64>()
        .await?
        .unwrap();
    assert_eq!((insert_calls, reminder_count), (1, 1));
    assert_eq!(
        db::query!("SELECT count(*) FROM events WHERE reminder_request IS NOT NULL")
            .scalar::<i64>()
            .await?,
        Some(0)
    );
    Ok(())
}

#[laravel::test(app=calendar_app)]
async fn choice_waits_for_a_free_time(app: Application) -> Result<()> {
    let google = Calendar::default();
    let http = google.with(replies(100));
    seed(&app).await?;
    google.0.lock().unwrap()["busy"] = json!({"id":"other","status":"confirmed",
        "start":{"dateTime":"2027-01-07T16:30:00+01:00"},"end":{"dateTime":"2027-01-07T18:00:00+01:00"}});
    dinner(&app, &http, "both", "Add both").await?;
    assert!(last(&http)["text"].as_str().unwrap().contains("18:00"));
    assert_eq!(
        db::query!("SELECT count(*) FROM reminders").scalar::<i64>().await?,
        Some(0)
    );
    choose(&app, &http, 6, "b", "Accept reminder").await?;
    assert_eq!(
        db::query!("SELECT due_at FROM reminders").scalar::<i64>().await?,
        Some(thursday() + 3600)
    );
    Ok(())
}

async fn bread(people: i64, consents: i64) -> Result<()> {
    let c = &cases()["dinner"]["note"];
    let wording = c["input"].as_str().unwrap();
    let labels = c["labels"].to_string();
    let consent = i64::from(consents == 2);
    db::query!("UPDATE household SET opt_in_a=1,opt_in_b={consent}")
        .update()
        .await?;
    db::query!(
        "INSERT INTO notes(chat_id,author,source_message_id,on_date,recorded_at,wording,labels,quantity,unit,serves)
         SELECT chat_id,partner_a,901,'2026-10-10',1791626400,{wording},{labels},1,'large sourdough loaf',{people}
         FROM household"
    )
    .insert()
    .await?;
    Ok(())
}

#[laravel::test(app=calendar_app)]
async fn bread_suggestion_needs_a_matching_note_and_both_consents(app: Application) -> Result<()> {
    let google = Calendar::default();
    let http = google.with(replies(100));
    seed(&app).await?;
    bread(6, 2).await?;
    dinner(&app, &http, "both", "Event only").await?;
    let reply = last(&http);
    for phrase in [LINK, "start the dough", "17:00", "10 October", "both partners"] {
        assert!(reply["text"].as_str().unwrap().contains(phrase), "missing {phrase}");
    }
    let save = button(&http, "Accept reminder").await?;
    let id = db::query!("SELECT draft_id FROM buttons WHERE token={save.1}")
        .scalar::<i64>()
        .await?
        .unwrap();
    assert!(
        app::household::reminders::accept_reminder(&scope("a", 1, 1), id)
            .await
            .is_err()
    );
    assert_eq!(
        db::query!("SELECT count(*) FROM reminders").scalar::<i64>().await?,
        Some(0)
    );
    post(&app, tap(6, "b", &save)).await;
    drain().await?;
    db::query!("DELETE FROM notes").delete().await?;
    assert_eq!(
        db::query!("SELECT count(*) FROM reminders WHERE purpose='start the dough' AND recipient_id IS NULL")
            .scalar::<i64>()
            .await?,
        Some(1)
    );
    assert_eq!(app::household::reminders::tick(thursday()).await?, 1);
    Ok(())
}

#[tokio::test]
async fn stale_or_unrelated_sources_never_authorize_dough() -> Result<()> {
    for (people, consents, change) in [
        (5, 2, ""),
        (6, 1, ""),
        (6, 2, "forget"),
        (6, 2, "revoke"),
        (6, 2, "correct"),
    ] {
        let app = calendar_app();
        app.scope(async || -> Result<()> {
            let google = Calendar::default();
            let http = google.with(replies(100));
            seed(&app).await?;
            bread(people, consents).await?;
            dinner(&app, &http, "both", "Event only").await?;
            if change.is_empty() {
                assert!(!last(&http).to_string().contains("dough"));
            } else {
                let save = button(&http, "Accept reminder").await?;
                match change {
                    "forget" => {
                        db::query!("DELETE FROM notes").delete().await?;
                    }
                    "correct" => {
                        db::query!("UPDATE notes SET version=version+1,serves=3")
                            .update()
                            .await?;
                    }
                    _ => {
                        db::query!("UPDATE household SET opt_in_b=0").update().await?;
                    }
                }
                post(&app, tap(6, "a", &save)).await;
                drain().await?;
            }
            assert_eq!(
                db::query!("SELECT count(*) FROM reminders").scalar::<i64>().await?,
                Some(0)
            );
            Ok(())
        })
        .await?;
    }
    Ok(())
}

async fn correct_bread(app: &Application, http: &client::HttpFake, id: i64) -> Result<()> {
    let checks = json!({"uncertain":[],"evidence":[]});
    let search = json!([{"search":{"terms":["bread"],"checks":checks}}]);
    ask(app, id, "How much bread?", search).await?;
    choose(app, http, id + 1, "b", "Correct").await?;
    let prompt = db::query!("SELECT max(provider_ref) FROM effects")
        .scalar()
        .await?
        .unwrap();
    let text = "Two large sourdough loaves for six.";
    let replacement = serde_json::from_value::<Intake>(json!({"requests":[{"note":{
        "wording":text,"labels":["bread"],"quantity":2,"unit":"large sourdough loaves","serves":6,"checks":checks
    }}]}))?;
    let _model = IntakeAgent::fake().reply(replacement).prevent_stray_prompts();
    send(app, id + 2, text, prompt).await;
    drain().await?;
    choose(app, http, id + 3, "b", "Remember for both of us").await?;
    assert!(last(http)["text"].as_str().unwrap().contains(text));
    Ok(())
}

async fn unavailable_dough_slot(app: &Application, http: &client::HttpFake, google: &Calendar) -> Result<()> {
    seed(app).await?;
    bread(6, 2).await?;
    dinner(app, http, "both", "Event only").await?;
    google.0.lock().unwrap()["slot_offline"] = json!(true);
    choose(app, http, 6, "b", "Accept reminder").await?;
    button(http, "Retry reminder").await?;
    assert_eq!(
        db::query!("SELECT count(*) FROM reminders").scalar::<i64>().await?,
        Some(0)
    );
    Ok(())
}

#[laravel::test(app=calendar_app)]
async fn correction_follows_the_successful_reminder_retry(app: Application) -> Result<()> {
    let google = Calendar::default();
    let http = google.with(replies(100));
    unavailable_dough_slot(&app, &http, &google).await?;
    google.0.lock().unwrap()["slot_offline"] = json!(false);
    choose(&app, &http, 7, "a", "Retry reminder").await?;
    assert!(
        last(&http)["text"]
            .as_str()
            .unwrap()
            .contains("Reminder set for both partners")
    );
    correct_bread(&app, &http, 8).await?;
    choose(&app, &http, 12, "a", "Change plan").await?;
    assert!(last(&http)["text"].as_str().unwrap().contains("start the dough"));
    assert_eq!(tick(thursday()).await?, 1);
    Ok(())
}

#[tokio::test]
async fn correction_ignores_a_failed_callback_with_an_unrelated_reminder_id() -> Result<()> {
    for retry in [false, true] {
        let app = calendar_app();
        app.scope(async || -> Result<()> {
            let google = Calendar::default();
            let http = google.with(replies(100));
            unavailable_dough_slot(&app, &http, &google).await?;
            let mut id = 7;
            if retry {
                choose(&app, &http, id, "b", "Retry reminder").await?;
                button(&http, "Retry reminder").await?;
                id += 1;
            }
            let failed_draft = db::query!(
                "SELECT c.result_id FROM confirmations c JOIN drafts d ON d.id=c.draft_id
                 WHERE d.purpose='reminder' AND d.note_id IS NOT NULL AND c.result_id=d.id
                 ORDER BY d.id DESC LIMIT 1"
            )
            .scalar::<i64>()
            .await?
            .unwrap();

            let checks = json!({"uncertain":[],"evidence":[]});
            // Advance the independent reminder IDs until the next booking collides with the failed draft.
            for _ in 1..failed_draft {
                let request = json!([{"reminder":{"purpose":"call Mum","date":"2027-01-03",
                    "local_time":"09:00","recipients":"me","checks":checks}}]);
                ask(&app, id, "Remind me to call Mum.", request).await?;
                choose(&app, &http, id + 1, "b", "Accept reminder").await?;
                id += 2;
            }
            *google.0.lock().unwrap() = Value::Null;
            let requests = json!([
                {"event":{"title":"Another dinner","change":"add","date":"2027-01-15","local_time":"18:30",
                    "end_time":"21:00","place":"home","guests":6,"checks":checks}},
                {"reminder":{"purpose":"start the dough","for_event":"Another dinner","date":"2027-01-14",
                    "recipients":"both","checks":checks}}
            ]);
            ask(
                &app,
                id,
                "Another dinner for six on 15 January. Remind us on Thursday to start the dough.",
                requests,
            )
            .await?;
            choose(&app, &http, id + 1, "b", "Add both").await?;
            assert_eq!(
                db::query!("SELECT id FROM reminders WHERE purpose='start the dough'")
                    .scalar::<i64>()
                    .await?,
                Some(failed_draft)
            );
            correct_bread(&app, &http, id + 2).await?;
            assert!(!last(&http).to_string().contains("Change plan"), "retry={retry}");
            Ok(())
        })
        .await?;
    }
    Ok(())
}

#[tokio::test]
async fn corrected_quantity_only_prompts_for_a_consented_sourced_task() -> Result<()> {
    for mode in ["shopping", "no source", "opted out", "revoked after correction"] {
        let app = calendar_app();
        app.scope(async || -> Result<()> {
            let http = Calendar::default().with(replies(100));
            seed(&app).await?;
            bread(6, 2).await?;
            let mut id = 6;
            if mode == "shopping" {
                dinner(&app, &http, "both", "Add both").await?;
            } else {
                dinner(&app, &http, "both", "Event only").await?;
                choose(&app, &http, id, "b", "Accept reminder").await?;
                id += 1;
            }
            if mode == "no source" {
                db::query!("UPDATE drafts SET note_id=NULL,note_version=NULL WHERE purpose='reminder'")
                    .update()
                    .await?;
            }
            if mode == "opted out" {
                db::query!("UPDATE household SET opt_in_b=0").update().await?;
            }
            correct_bread(&app, &http, id).await?;
            if mode == "revoked after correction" {
                let change = button(&http, "Change plan").await?;
                db::query!("UPDATE household SET opt_in_b=0").update().await?;
                let sent = last(&http);
                post(&app, tap(id + 4, "b", &change)).await;
                drain().await?;
                assert!(last(&http) == sent);
            } else {
                assert!(!last(&http).to_string().contains("Change plan"), "{mode}");
            }
            assert_eq!(tick(thursday()).await?, 1);
            Ok(())
        })
        .await?;
    }
    Ok(())
}

#[tokio::test]
async fn cancellation_or_failure_blocks_the_send_and_recovery_catches_up_once() -> Result<()> {
    for outcome in ["cancelled", "offline", "tentative", "foreign"] {
        let app = calendar_app();
        app.scope(async || -> Result<()> {
            let google = Calendar::default();
            let http = google.with(replies(100));
            seed(&app).await?;
            dinner(&app, &http, "both", "Add both").await?;
            let saved = google.0.lock().unwrap()["event"].clone();
            {
                let mut state = google.0.lock().unwrap();
                match outcome {
                    "offline" => state["offline"] = json!(true),
                    "foreign" => state["event"]["extendedProperties"]["private"]["huisieOperation"] = json!("foreign"),
                    _ => state["event"]["status"] = json!(outcome),
                }
            }
            assert_eq!(app::household::reminders::tick(thursday()).await?, 0);
            *google.0.lock().unwrap() = json!({"event":saved});
            let expected = usize::from(outcome != "cancelled");
            assert_eq!(app::household::reminders::tick(thursday() + 60).await?, expected);
            assert_eq!(app::household::reminders::tick(thursday() + 120).await?, 0);
            Ok(())
        })
        .await?;
    }
    Ok(())
}

#[laravel::test(app=calendar_app)]
async fn lost_ack_is_uncertain_without_automatic_resend(app: Application) -> Result<()> {
    let google = Calendar::default();
    let http = google.with(replies(100));
    seed(&app).await?;
    dinner(&app, &http, "both", "Add both").await?;
    drop(http);
    let http = google.with(telegram().with("*/sendMessage", client::failed_connection()));
    for delta in [0, 60, 120] {
        assert_eq!(app::household::reminders::tick(thursday() + delta).await?, 0);
        drain().await?;
    }
    assert_eq!(
        http.sent().iter().filter(|r| r.url().ends_with("/sendMessage")).count(),
        1
    );
    assert_eq!(
        db::query!("SELECT count(*) FROM effects WHERE state='uncertain' AND operation_key LIKE 'reminder:%'")
            .scalar::<i64>()
            .await?,
        Some(1)
    );
    Ok(())
}

async fn standalone(app: &Application, day: &str, time: &str) -> Result<()> {
    ask(
        app,
        4,
        "Remind me to call Mum.",
        json!([
            {"reminder":{"purpose":"call Mum","date":day,"local_time":time,"recipients":"me",
                "checks":{"uncertain":[],"evidence":[]}}}
        ]),
    )
    .await
}

#[laravel::test(app=household)]
async fn shopping_without_a_time_proposes_a_time_only_when_omitted(app: Application) -> Result<()> {
    let http = replies(100);
    seed(&app).await?;
    let trial = &cases()["voice_trials"][9];
    let day = &trial["expect"]["day"];
    let text = trial["script"].as_str().unwrap();
    let request = json!({"reminder":{
        "purpose":"shop","date":day,"local_time":null,"recipients":"both","for_event":null,
        "checks":{"uncertain":[],"evidence":[{"field":"date","text":"Thursday"}]}
    }});
    ask(&app, 4, text, json!([request])).await?;
    let card = last(&http);
    let preview = card["text"].as_str().unwrap();
    assert!(preview.contains(trial["expect"]["proposed_local_time"].as_str().unwrap()));
    assert!(preview.contains("both partners"));
    let _accept = button(&http, "Accept reminder").await?;
    for (index, (purpose, time, uncertain, span)) in [
        ("shop", None, true, false),
        ("shop", Some("26:00"), false, false),
        ("shop", None, false, true),
        ("call Mum", None, false, false),
    ]
    .into_iter()
    .enumerate()
    {
        let mut input = request.clone();
        input["reminder"]["purpose"] = json!(purpose);
        input["reminder"]["local_time"] = json!(time);
        if uncertain {
            input["reminder"]["checks"]["uncertain"] = json!(["time"]);
        }
        if span {
            input["reminder"]["checks"]["evidence"]
                .as_array_mut()
                .unwrap()
                .push(json!({"field":"time","text":"Thursday"}));
        }
        ask(&app, 5 + index as i64, text, json!([input])).await?;
        assert!(last(&http)["text"].as_str().unwrap().contains("What time"));
        assert!(last(&http)["reply_markup"].is_null());
    }
    app.assert_database_count("reminders", 0).await;
    Ok(())
}

#[laravel::test(app=household)]
async fn standalone_needs_no_calendar_and_defers_across_midnight(app: Application) -> Result<()> {
    let http = replies(100);
    seed(&app).await?;
    db::query!("UPDATE household SET name_a='Rae'").update().await?;
    standalone(&app, "2027-01-09", "23:00").await?;
    choose(&app, &http, 5, "a", "Change plan").await?;
    choose(&app, &http, 6, "a", "Quiet 22:00").await?;
    choose(&app, &http, 7, "b", "For Rae").await?;
    db::query!("UPDATE household SET name_a='Ray'").update().await?;
    choose(&app, &http, 8, "a", "Accept reminder").await?;
    assert_eq!(
        db::query!(
            "SELECT count(*) FROM reminders WHERE event_id IS NULL AND etag IS NULL
        AND requester_id=202 AND recipient_id=101 AND quiet_start=1320 AND quiet_end=420"
        )
        .scalar::<i64>()
        .await?,
        Some(1)
    );
    for (time, expected) in [
        ("2027-01-09T23:00:00+01:00", 0),
        ("2027-01-10T06:59:00+01:00", 0),
        ("2027-01-10T07:00:00+01:00", 1),
    ] {
        assert_eq!(app::household::reminders::tick(utc(time)).await?, expected);
    }
    assert!(last(&http)["text"].as_str().unwrap().contains("Reminder for Ray"));
    assert_eq!(
        db::query!("SELECT count(*) FROM events").scalar::<i64>().await?,
        Some(0)
    );
    Ok(())
}

#[tokio::test]
async fn skipped_and_duplicated_amsterdam_hours_require_a_valid_instant() -> Result<()> {
    for day in ["2027-03-28", "2027-10-31"] {
        let app = household();
        app.scope(async || -> Result<()> {
            let http = replies(100);
            seed(&app).await?;
            standalone(&app, day, "02:30").await?;
            assert!(last(&http)["text"].as_str().unwrap().contains("unambiguous"));
            assert!(last(&http)["reply_markup"].is_null());
            send(&app, 5, "03:30", 101).await;
            drain().await?;
            choose(&app, &http, 6, "a", "Accept reminder").await?;
            assert_eq!(
                db::query!("SELECT fixed_local FROM reminders")
                    .scalar::<String>()
                    .await?,
                Some(format!("{day} 03:30"))
            );
            Ok(())
        })
        .await?;
    }
    Ok(())
}

#[laravel::test(app=household)]
async fn obsolete_one_off_is_dropped(app: Application) -> Result<()> {
    let http = replies(100);
    seed(&app).await?;
    standalone(&app, "2027-01-07", "17:00").await?;
    choose(&app, &http, 5, "a", "Accept reminder").await?;
    assert_eq!(app::household::reminders::tick(thursday() + 86400).await?, 0);
    assert_eq!(
        db::query!("SELECT status FROM reminders").scalar::<String>().await?,
        Some("expired".into())
    );
    Ok(())
}

#[laravel::test]
async fn overlapping_ticks_and_simultaneous_claims(_app: Application) -> Result<()> {
    use app::household::{reminders::tick, worker::work_once};
    let dir = tempfile::tempdir()?;
    let database = format!("sqlite://{}/work.sqlite?mode=rwc", dir.path().display());
    let application = || {
        committed_config(&database)
            .with_env("GOOGLE_CALENDAR_ID", "family")
            .create()
    };
    let first = application();
    first.command("migrate").await.assert_successful();
    let google = Calendar::default();
    first
        .scope(async || -> Result<()> {
            let http = google.with(replies(100));
            seed(&first).await?;
            dinner(&first, &http, "both", "Add both").await?;
            Ok(())
        })
        .await?;
    let second = application();
    for app in [&first, &second] {
        app.travel_to(Timestamp::from_second(thursday())?);
    }
    let run = async || -> Result<usize> {
        let http = google.with(telegram().with("*/sendMessage", |_: &client::Request| {
            assert!(!db::in_transaction().unwrap());
            json!({"ok":true,"result":{"message_id":900}})
        }));
        let sent = tick(thursday()).await?;
        assert_eq!(
            sent,
            http.sent().iter().filter(|r| r.url().ends_with("/sendMessage")).count()
        );
        Ok(sent)
    };
    let (a, b) = tokio::join!(first.scope(run), second.scope(run));
    assert_eq!(a? + b?, 1);
    first
        .scope(async || -> Result<()> {
            let token = db::query!("SELECT token FROM buttons WHERE message_id=900 AND action LIKE '%take%'")
                .scalar::<String>()
                .await?
                .unwrap();
            let take = (900, token);
            post(&first, tap(6, "a", &take)).await;
            post(&first, tap(7, "b", &take)).await;
            Ok(())
        })
        .await?;
    let claim = async || -> Result<()> {
        let _http = google.with(replies(901));
        assert!(work_once().await?);
        Ok(())
    };
    let (a, b) = tokio::join!(first.scope(claim), second.scope(claim));
    a?;
    b?;
    first
        .scope(async || -> Result<()> {
            let _http = google.with(replies(902));
            drain().await?;
            let owners = db::query!(
                "SELECT count(*) FROM reminders r JOIN confirmations c ON c.chat_id=r.chat_id
            AND c.actor_id=r.owner_id AND c.action LIKE '%take%' AND c.result_id=r.id"
            )
            .scalar::<i64>()
            .await?;
            assert_eq!(owners, Some(1));
            assert_eq!(
                db::query!(
                    "SELECT count(*) FROM effects WHERE reminder_id IS NOT NULL AND provider_ref=900
            AND state='done'"
                )
                .scalar::<i64>()
                .await?,
                Some(1)
            );
            Ok(())
        })
        .await
}

#[laravel::test(app=calendar_app)]
async fn claimed_reminders_honor_the_edited_recipient_without_reassigning_the_task(_app: Application) -> Result<()> {
    for (choice, who) in [
        ("For Partner A", "Partner A"),
        ("For both", "both partners"),
        ("Quiet 22:00", "Partner B"),
    ] {
        let app = calendar_app();
        app.scope(async || -> Result<()> {
            let google = Calendar::default();
            let http = google.with(replies(100));
            seed(&app).await?;
            dinner(&app, &http, "both", "Add both").await?;
            choose(&app, &http, 6, "b", "I’ll take it").await?;
            choose(&app, &http, 7, "a", "Change plan").await?;
            choose(&app, &http, 8, "a", choice).await?;
            assert!(
                last(&http)["text"]
                    .as_str()
                    .unwrap()
                    .contains(&format!("Remind {who} to"))
            );
            choose(&app, &http, 9, "a", "Save changes").await?;
            let saved = last(&http);
            assert!(
                saved["text"]
                    .as_str()
                    .unwrap()
                    .contains(&format!("Reminder set for {who}"))
            );
            assert!(saved["text"].as_str().unwrap().contains("Partner B took this task"));
            app.travel_to(Timestamp::from_second(thursday())?);
            assert_eq!(tick(thursday()).await?, 1);
            let due = last(&http);
            assert!(due["text"].as_str().unwrap().contains(&format!("Reminder for {who}")));
            assert!(due["text"].as_str().unwrap().contains("Partner B took this task"));
            Ok(())
        })
        .await?;
    }
    Ok(())
}

#[tokio::test]
async fn upgrading_a_claim_preserves_its_address_until_an_explicit_edit() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let database = format!("sqlite://{}/claimed.sqlite?mode=rwc", dir.path().display());
    let app = committed_config(&database)
        .with_env("GOOGLE_CALENDAR_ID", "family")
        .create();
    app.command("migrate").await.assert_successful();
    app.scope(async || -> Result<()> {
        let google = Calendar::default();
        let http = google.with(replies(100));
        seed(&app).await?;
        dinner(&app, &http, "both", "Add both").await?;
        choose(&app, &http, 6, "b", "I’ll take it").await?;
        // Earlier releases kept the original recipient in both the row and its delivered menu.
        db::query!("UPDATE reminders SET recipient_id=NULL WHERE owner_id=202")
            .update()
            .await?;
        db::query!(
            "UPDATE drafts SET payload=json_set(payload,'$.recipient_id',NULL)
            WHERE purpose='reminder' AND status='pending'"
        )
        .update()
        .await?;
        db::query!("DELETE FROM migrations WHERE migration='2026_12_31_000004_preserve_claimed_recipients'")
            .delete()
            .await?;
        app.command("migrate").await.assert_successful();
        assert_eq!(
            db::query!("SELECT recipient_id FROM reminders WHERE owner_id=202")
                .scalar::<Option<i64>>()
                .await?,
            Some(Some(202))
        );
        choose(&app, &http, 7, "a", "Change plan").await?;
        choose(&app, &http, 8, "a", "1 hour before").await?;
        assert!(last(&http)["text"].as_str().unwrap().contains("Remind Partner B to"));
        choose(&app, &http, 9, "a", "Save changes").await?;
        choose(&app, &http, 10, "a", "Change plan").await?;
        choose(&app, &http, 11, "a", "For Partner A").await?;
        choose(&app, &http, 12, "a", "Save changes").await?;
        app.command("migrate").await.assert_successful();
        let due = utc("2027-01-08T17:30:00+01:00");
        app.travel_to(Timestamp::from_second(due)?);
        assert_eq!(tick(due).await?, 1);
        let card = last(&http);
        assert!(card["text"].as_str().unwrap().contains("Reminder for Partner A"));
        assert!(card["text"].as_str().unwrap().contains("Partner B took this task"));
        Ok(())
    })
    .await
}

#[laravel::test(app=calendar_app)]
async fn claimed_task_snoozes_once_and_done_closes(app: Application) -> Result<()> {
    use app::household::reminders::tick;
    let google = Calendar::default();
    let http = google.with(replies(100));
    seed(&app).await?;
    dinner(&app, &http, "both", "Add both").await?;
    app.travel_to(Timestamp::from_second(thursday())?);
    assert_eq!(tick(thursday()).await?, 1);
    let stale = button(&http, "Done").await?;
    choose(&app, &http, 6, "b", "I’ll take it").await?;
    assert!(last(&http)["text"].as_str().unwrap().contains("Task for Partner B"));
    let snooze = button(&http, "Snooze").await?;
    for (id, control) in [(7, &snooze), (8, &snooze), (9, &stale)] {
        post(&app, tap(id, "a", control)).await;
        drain().await?;
    }
    assert_eq!(
        db::query!("SELECT count(*) FROM reminders WHERE status='pending' AND owner_id=202 AND occurrence=2")
            .scalar::<i64>()
            .await?,
        Some(1)
    );
    assert_eq!(tick(thursday() + 899).await?, 0);
    app.travel_to(Timestamp::from_second(thursday() + 900)?);
    assert_eq!(tick(thursday() + 900).await?, 1);
    assert!(last(&http)["text"].as_str().unwrap().contains("Reminder for Partner B"));
    choose(&app, &http, 10, "b", "Done").await?;
    assert_eq!(tick(thursday() + 960).await?, 0);
    assert_eq!(
        db::query!("SELECT status FROM reminders").scalar::<String>().await?,
        Some("done".into())
    );
    Ok(())
}

#[laravel::test(app=calendar_app)]
async fn done_before_due_prevents_any_send(app: Application) -> Result<()> {
    let google = Calendar::default();
    let http = google.with(replies(100));
    seed(&app).await?;
    dinner(&app, &http, "both", "Add both").await?;
    choose(&app, &http, 6, "b", "Done").await?;
    assert_eq!(app::household::reminders::tick(thursday()).await?, 0);
    assert_eq!(
        db::query!("SELECT count(*) FROM effects WHERE reminder_id IS NOT NULL")
            .scalar::<i64>()
            .await?,
        Some(0)
    );
    Ok(())
}

#[laravel::test(app=calendar_app)]
async fn deferred_effect_cannot_escape_a_failed_refresh_or_external_cancellation(app: Application) -> Result<()> {
    use app::household::{reminders::tick, worker::deliver};
    use laravel::time::ToSpan;
    let google = Calendar::default();
    let http = google.with(replies(100));
    seed(&app).await?;
    dinner(&app, &http, "both", "Add both").await?;
    drop(http);
    {
        let _http = google.with(
            telegram().with(
                "*/sendMessage",
                client::response()
                    .status(429)
                    .json(json!({"ok":false,"error_code":429,"parameters":{"retry_after":1}})),
            ),
        );
        assert_eq!(tick(thursday()).await?, 0);
    }
    let id = db::query!("SELECT id FROM effects WHERE reminder_id IS NOT NULL AND state='new'")
        .scalar::<i64>()
        .await?
        .unwrap();
    let http = google.with(replies(200));
    app.travel(5.seconds());
    google.0.lock().unwrap()["offline"] = json!(true);
    deliver(id).await?;
    drain().await?;
    assert_eq!(tick(thursday() + 60).await?, 0);
    {
        let mut state = google.0.lock().unwrap();
        state["offline"] = json!(false);
        state["event"]["status"] = json!("cancelled");
    }
    assert_eq!(tick(thursday() + 120).await?, 0);
    drain().await?;
    assert_eq!(
        db::query!("SELECT state FROM effects WHERE id={id}")
            .scalar::<String>()
            .await?,
        Some("superseded".into())
    );
    http.assert_not_sent(|r| r.url().ends_with("/sendMessage"));
    Ok(())
}

#[laravel::test(app=calendar_app)]
async fn invalid_fixed_time_reopens_instead_of_moving_silently(app: Application) -> Result<()> {
    let google = Calendar::default();
    let http = google.with(replies(100));
    seed(&app).await?;
    dinner(&app, &http, "both", "Add both").await?;
    {
        let mut state = google.0.lock().unwrap();
        state["event"]["start"]["dateTime"] = json!("2027-01-07T16:00:00+01:00");
        state["event"]["end"]["dateTime"] = json!("2027-01-07T18:30:00+01:00");
        state["event"]["etag"] = json!("\"earlier\"");
    }
    app::household::reminders::refresh_events(thursday() - 7200).await?;
    drain().await?;
    assert_eq!(
        db::query!("SELECT due_at FROM reminders WHERE status='review'")
            .scalar::<i64>()
            .await?,
        Some(thursday())
    );
    assert!(last(&http)["text"].as_str().unwrap().contains("another time"));
    choose(&app, &http, 6, "b", "1 hour before").await?;
    assert_eq!(
        db::query!("SELECT due_at FROM reminders").scalar::<i64>().await?,
        Some(thursday())
    );
    choose(&app, &http, 7, "a", "Save changes").await?;
    assert_eq!(
        db::query!("SELECT due_at FROM reminders WHERE status='pending'")
            .scalar::<i64>()
            .await?,
        Some(thursday() - 7200)
    );
    Ok(())
}

#[laravel::test(app=calendar_app)]
async fn changed_calendar_blocks_old_controls_and_cancels_only_its_reminder(app: Application) -> Result<()> {
    let google = Calendar::default();
    let http = google.with(replies(100));
    seed(&app).await?;
    dinner(&app, &http, "both", "Add both").await?;
    let old = button(&http, "Change plan").await?;
    ask(
        &app,
        6,
        "Remind me to call Mum on Thursday at five.",
        json!([
            {"reminder":{"purpose":"call Mum","date":"2027-01-07","local_time":"17:00","recipients":"me",
                "checks":{"uncertain":[],"evidence":[]}}}
        ]),
    )
    .await?;
    choose(&app, &http, 7, "a", "Accept reminder").await?;
    google.0.lock().unwrap()["offline"] = json!(true);
    assert_eq!(app::household::reminders::tick(thursday()).await?, 1);
    let text = last(&http);
    assert!(text["text"].as_str().unwrap().contains("call Mum"));
    button(&http, "Snooze").await?;
    {
        let mut state = google.0.lock().unwrap();
        state["offline"] = json!(false);
        state["event"]["status"] = json!("cancelled");
    }
    assert_eq!(app::household::reminders::tick(thursday() + 60).await?, 0);
    post(&app, tap(8, "b", &old)).await;
    drain().await?;
    assert_eq!(last(&http), text);
    assert_eq!(
        db::query!(
            "SELECT count(*) FROM reminders WHERE purpose='shop' AND status='cancelled'
        OR purpose='call Mum' AND status='sent'"
        )
        .scalar::<i64>()
        .await?,
        Some(2)
    );
    Ok(())
}

#[laravel::test(app=calendar_app)]
async fn quiet_hours_do_not_push_work_past_its_event(app: Application) -> Result<()> {
    let google = Calendar::default();
    let http = google.with(replies(100));
    seed(&app).await?;
    dinner(&app, &http, "both", "Add both").await?;
    relative(&app, &http).await?;
    choose(&app, &http, 9, "a", "Change plan").await?;
    choose(&app, &http, 10, "a", "Quiet 22:00").await?;
    choose(&app, &http, 11, "b", "Save changes").await?;
    {
        let mut state = google.0.lock().unwrap();
        state["event"]["etag"] = json!("\"early\"");
        state["event"]["start"]["dateTime"] = json!("2027-01-08T06:30:00+01:00");
        state["event"]["end"]["dateTime"] = json!("2027-01-08T09:00:00+01:00");
    }
    assert_eq!(
        app::household::reminders::tick(utc("2027-01-08T05:30:00+01:00")).await?,
        0
    );
    assert_eq!(
        db::query!("SELECT status FROM reminders").scalar::<String>().await?,
        Some("expired".to_string())
    );
    Ok(())
}

#[tokio::test]
async fn forget_removes_only_unaccepted_suggestions() -> Result<()> {
    for accepted in [false, true] {
        let app = calendar_app();
        app.scope(async || -> Result<()> {
            let google = Calendar::default();
            let http = google.with(replies(100));
            seed(&app).await?;
            bread(6, 2).await?;
            dinner(&app, &http, "both", "Event only").await?;
            let old = button(&http, "Accept reminder").await?;
            if accepted {
                choose(&app, &http, 6, "a", "Accept reminder").await?;
            }
            let n = if accepted { 7 } else { 6 };
            ask(
                &app,
                n,
                "How much bread?",
                json!([
                    {"search":{"terms":["bread"],"checks":{"uncertain":[],"evidence":[]}}}
                ]),
            )
            .await?;
            choose(&app, &http, n + 1, "a", "Forget").await?;
            choose(&app, &http, n + 2, "b", "Forget").await?;
            post(&app, tap(n + 3, "a", &old)).await;
            drain().await?;
            assert_eq!(db::query!("SELECT count(*) FROM notes").scalar::<i64>().await?, Some(0));
            let remaining = db::query!(
                "SELECT count(*) FROM drafts WHERE purpose='reminder'
                 AND note_id IS NOT NULL AND payload IS NOT NULL"
            )
            .scalar::<i64>()
            .await?;
            assert_eq!(remaining, Some(0));
            assert_eq!(
                app::household::reminders::tick(thursday()).await?,
                usize::from(accepted)
            );
            Ok(())
        })
        .await?;
    }
    Ok(())
}

#[laravel::test(app=calendar_app)]
async fn abandoned_sending_lease_is_uncertain_even_after_a_move(app: Application) -> Result<()> {
    let google = Calendar::default();
    let http = google.with(replies(100));
    seed(&app).await?;
    dinner(&app, &http, "both", "Add both").await?;
    drop(http);
    {
        let _http = google.with(
            telegram().with(
                "*/sendMessage",
                client::response()
                    .status(429)
                    .json(json!({"ok":false,"error_code":429,"parameters":{"retry_after":1}})),
            ),
        );
        assert_eq!(app::household::reminders::tick(thursday()).await?, 0);
    }
    db::query!("UPDATE effects SET state='sending',lease_until=0 WHERE reminder_id IS NOT NULL")
        .update()
        .await?;
    db::query!("UPDATE reminders SET status='sending'").update().await?;
    google.0.lock().unwrap()["event"]["etag"] = json!("\"external\"");
    let http = google.with(replies(300));
    assert_eq!(app::household::reminders::tick(thursday() + 60).await?, 0);
    drain().await?;
    http.assert_not_sent(|r| r.url().ends_with("/sendMessage"));
    assert_eq!(
        db::query!(
            "SELECT count(*) FROM reminders r JOIN effects e ON e.chat_id=r.chat_id AND e.reminder_id=r.id
        WHERE e.state='uncertain' AND e.provider_ref IS NULL AND r.status='uncertain'"
        )
        .scalar::<i64>()
        .await?,
        Some(1)
    );
    Ok(())
}

#[tokio::test]
async fn claimed_work_can_finish_after_a_move_without_a_repeat() -> Result<()> {
    for delivered in [true, false] {
        let app = calendar_app();
        app.scope(async || -> Result<()> {
            let google=Calendar::default();
            let http=google.with(replies(100));
            seed(&app).await?;
            dinner(&app,&http,"both","Add both").await?;
            if delivered {
                app.travel_to(Timestamp::from_second(thursday())?);
                assert_eq!(app::household::reminders::tick(thursday()).await?,1);
            }
            choose(&app,&http,6,"b","I’ll take it").await?;
            let done=button(&http,"Done").await?;
            ask(&app,7,"Move dinner to seven",json!([
                {"event":{"title":"Dinner","change":"move","local_time":"19:00","checks":{"uncertain":[],"evidence":[]}}}
            ])).await?;
            choose(&app,&http,8,"a","Move event").await?;
            assert!(last(&http)["text"].as_str().unwrap().contains("19:00–21:30"));
            let expected=if delivered {"sent"} else {"pending"};
            let owned = db::query!(
                "SELECT count(*) FROM reminders WHERE status={expected} AND owner_id=202"
            ).scalar::<i64>().await?;
            assert_eq!(owned,Some(1));
            post(&app,tap(9,"b",&done)).await;
            drain().await?;
            let status = db::query!("SELECT status FROM reminders WHERE owner_id=202").scalar::<String>().await?;
            assert_eq!(status,Some("done".into()));
            assert_eq!(app::household::reminders::tick(thursday()+60).await?,0);
            let sends=db::query!(
                "SELECT count(*) FROM effects WHERE reminder_id IS NOT NULL AND provider_ref IS NOT NULL"
            ).scalar::<i64>().await?;
            assert_eq!(sends,Some(i64::from(delivered)));
            Ok(())
        }).await?;
    }
    Ok(())
}

#[laravel::test(app=calendar_app)]
async fn claimed_work_handles_external_etag_change_without_losing_the_owner(app: Application) -> Result<()> {
    let google = Calendar::default();
    let http = google.with(replies(100));
    seed(&app).await?;
    dinner(&app, &http, "both", "Add both").await?;
    let unclaimed = button(&http, "Done").await?;
    choose(&app, &http, 6, "b", "I’ll take it").await?;
    let done = button(&http, "Done").await?;
    google.0.lock().unwrap()["event"]["etag"] = json!("\"revised\"");
    app::household::reminders::refresh_events(thursday() - 3600).await?;
    post(&app, tap(7, "a", &unclaimed)).await;
    drain().await?;
    assert_eq!(
        db::query!("SELECT count(*) FROM reminders WHERE owner_id=202 AND status='pending' AND etag='\"revised\"'")
            .scalar::<i64>()
            .await?,
        Some(1)
    );
    post(&app, tap(8, "b", &done)).await;
    drain().await?;
    assert_eq!(
        db::query!("SELECT count(*) FROM reminders WHERE owner_id=202 AND status='done'")
            .scalar::<i64>()
            .await?,
        Some(1)
    );
    Ok(())
}

#[laravel::test(app=calendar_app)]
async fn one_minute_before(app: Application) -> Result<()> {
    let google = Calendar::default();
    let http = google.with(replies(100));
    seed(&app).await?;
    dinner(&app, &http, "both", "Add both").await?;
    choose(&app, &http, 6, "b", "Change plan").await?;
    choose(&app, &http, 7, "b", "Other time").await?;
    let prompt = db::query!("SELECT max(provider_ref) FROM effects")
        .scalar::<i64>()
        .await?
        .unwrap();
    voice_to_text_prompt(&app, &http, 8, prompt).await?;
    send(&app, 9, "before 1", prompt).await;
    drain().await?;
    assert!(last(&http)["text"].as_str().unwrap().contains("1 minute before"));
    Ok(())
}

#[laravel::test(app=calendar_app)]
async fn options_require_the_editing_partner_and_a_new_confirmation(app: Application) -> Result<()> {
    let google = Calendar::default();
    let http = google.with(replies(100));
    seed(&app).await?;
    dinner(&app, &http, "both", "Add both").await?;
    choose(&app, &http, 6, "b", "Change plan").await?;
    choose(&app, &http, 7, "b", "Other time").await?;
    let message_id = db::query!("SELECT max(provider_ref) FROM effects")
        .scalar::<i64>()
        .await?
        .unwrap();
    let mut wrong = message(8, "a", "before 5");
    wrong["message"]["reply_to_message"] = bot_message(message_id);
    post(&app, wrong).await;
    drain().await?;
    send(&app, 9, "before 90", message_id).await;
    drain().await?;
    assert!(last(&http)["text"].as_str().unwrap().contains("90 minutes"));
    choose(&app, &http, 10, "b", "Other time").await?;
    let message_id = db::query!("SELECT max(provider_ref) FROM effects")
        .scalar::<i64>()
        .await?
        .unwrap();
    send(&app, 11, "quiet 21:15-06:45", message_id).await;
    drain().await?;
    assert!(last(&http)["text"].as_str().unwrap().contains("21:15–06:45"));
    assert_eq!(
        db::query!("SELECT due_at FROM reminders WHERE quiet_start IS NULL")
            .scalar::<i64>()
            .await?,
        Some(thursday())
    );
    choose(&app, &http, 12, "a", "Save changes").await?;
    assert_eq!(
        db::query!("SELECT due_at FROM reminders WHERE quiet_start=1275 AND quiet_end=405 AND lead_minutes=90")
            .scalar::<i64>()
            .await?,
        Some(utc("2027-01-08T17:00:00+01:00"))
    );
    Ok(())
}

#[laravel::test(app=household)]
async fn standalone_changes_reject_a_clock_gap_before_a_new_fixed_time(app: Application) -> Result<()> {
    let http = replies(100);
    seed(&app).await?;
    standalone(&app, "2027-01-07", "17:00").await?;
    choose(&app, &http, 5, "b", "Accept reminder").await?;
    choose(&app, &http, 6, "b", "Change plan").await?;
    choose(&app, &http, 7, "b", "Other time").await?;
    for (n, value) in [(8, "at 2027-03-28 02:30"), (9, "at 2027-03-28 03:30")] {
        let prompt = db::query!("SELECT max(provider_ref) FROM effects")
            .scalar::<i64>()
            .await?
            .unwrap();
        send(&app, n, value, prompt).await;
        drain().await?;
        if n == 8 {
            assert!(last(&http)["text"].as_str().unwrap().contains("unambiguous"));
            assert!(last(&http)["reply_markup"].is_null());
        }
    }
    choose(&app, &http, 10, "a", "Save changes").await?;
    assert_eq!(
        db::query!("SELECT fixed_local FROM reminders")
            .scalar::<String>()
            .await?,
        Some("2027-03-28 03:30".into())
    );
    Ok(())
}

#[tokio::test]
async fn stale_or_unattributed_sources_do_not_offer_baking() -> Result<()> {
    for invalid in ["author", "review", "missing"] {
        let app = calendar_app();
        app.scope(async || -> Result<()> {
            let google = Calendar::default();
            let http = google.with(replies(100));
            seed(&app).await?;
            bread(6, 2).await?;
            match invalid {
                "author" => {
                    db::query!("UPDATE notes SET author=303").update().await?;
                }
                "review" => {
                    db::query!("UPDATE notes SET review_on='2027-01-01'").update().await?;
                }
                _ => {
                    db::query!("UPDATE notes SET source_message_id=NULL").update().await?;
                }
            }
            dinner(&app, &http, "both", "Event only").await?;
            assert!(!last(&http).to_string().contains("dough"));
            Ok(())
        })
        .await?;
    }
    Ok(())
}

#[laravel::test(app=calendar_app)]
async fn expired_rate_limit_leaves_no_retry_work(app: Application) -> Result<()> {
    let google = Calendar::default();
    let http = google.with(replies(100));
    seed(&app).await?;
    dinner(&app, &http, "both", "Add both").await?;
    drop(http);
    let _http = google.with(
        telegram().with(
            "*/sendMessage",
            client::response()
                .status(429)
                .json(json!({"ok":false,"error_code":429,"parameters":{"retry_after":1}})),
        ),
    );
    assert_eq!(app::household::reminders::tick(thursday()).await?, 0);
    assert_eq!(
        app::household::reminders::tick(utc("2027-01-08T18:30:00+01:00")).await?,
        0
    );
    assert_eq!(
        db::query!("SELECT count(*) FROM effects WHERE reminder_id IS NOT NULL AND state='superseded'")
            .scalar::<i64>()
            .await?,
        Some(1)
    );
    Ok(())
}

#[laravel::test(app=calendar_app)]
async fn public_accept_requires_the_leased_choice_and_reports_only_an_actual_save(app: Application) -> Result<()> {
    use app::household::{reminders::accept_reminder, wall_now};
    let google = Calendar::default();
    let http = google.with(replies(100));
    seed(&app).await?;
    bread(6, 2).await?;
    dinner(&app, &http, "both", "Event only").await?;
    let accept = button(&http, "Accept reminder").await?;
    let id = db::query!("SELECT draft_id FROM buttons WHERE token={accept.1}")
        .scalar::<i64>()
        .await?
        .unwrap();
    for (n, control) in [(6, button(&http, "Change plan").await?), (7, accept)] {
        post(&app, tap(n, "a", &control)).await;
        let lease = wall_now() + 60;
        let inbox = db::query!(
            "UPDATE inbox SET state='leased',attempts=1,lease_until={lease}
            WHERE update_id={n} RETURNING id"
        )
        .update_returning()
        .await?
        .unwrap()
        .try_get("id")?;
        let mut actor = scope("a", inbox, 1);
        actor.inbox_attempt = Some(1);
        if n == 7 {
            google.0.lock().unwrap()["busy"] = json!({"id":"other","status":"confirmed",
                "start":{"dateTime":"2027-01-07T16:30:00+01:00"},"end":{"dateTime":"2027-01-07T18:00:00+01:00"}});
        }
        assert!(accept_reminder(&actor, id).await.is_err());
    }
    assert_eq!(
        db::query!("SELECT count(*) FROM reminders").scalar::<i64>().await?,
        Some(0)
    );
    drain().await?;
    assert!(last(&http)["text"].as_str().unwrap().contains("alternative"));
    Ok(())
}

#[laravel::test(app = household)]
async fn overnight_quiet_hours_cover_the_second_amsterdam_fold(app: Application) -> Result<()> {
    let http = replies(100);
    seed(&app).await?;
    standalone(&app, "2027-10-30", "23:00").await?;
    choose(&app, &http, 5, "b", "Change plan").await?;
    choose(&app, &http, 6, "b", "Other time").await?;
    let prompt = db::query!("SELECT max(provider_ref) FROM effects")
        .scalar::<i64>()
        .await?
        .unwrap();
    send(&app, 7, "quiet 22:00-02:30", prompt).await;
    drain().await?;
    choose(&app, &http, 8, "a", "Accept reminder").await?;
    for (time, expected) in [
        ("2027-10-31T02:15:00+02:00", 0),
        ("2027-10-31T02:15:00+01:00", 0),
        ("2027-10-31T02:30:00+01:00", 1),
    ] {
        assert_eq!(app::household::reminders::tick(utc(time)).await?, expected);
    }
    Ok(())
}

// Pause a fake provider response while another real worker commits through signed callbacks.
fn concurrent_worker(database: String, run: impl AsyncFnOnce(&Application) -> Result<()> + Send + 'static) {
    std::thread::spawn(move || {
        let other = committed_config(&database)
            .with_env("GOOGLE_CALENDAR_ID", "family")
            .create();
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(other.scope(async || -> Result<()> {
            other.travel_to(cases()["seed"]["as_of"].as_str().unwrap().parse::<Timestamp>()?);
            run(&other).await
        }))
        .unwrap();
    })
    .join()
    .unwrap();
}

fn slow_down() -> client::FakeHandler {
    client::response()
        .status(429)
        .json(json!({"ok":false,"error_code":429,"parameters":{"retry_after":300}}))
        .into()
}

async fn calendar_change_during_send(cancel: bool, retry: bool) -> Result<()> {
    use laravel::time::ToSpan;
    let dir = tempfile::tempdir()?;
    let database = format!("sqlite://{}/work.sqlite?mode=rwc", dir.path().display());
    let app = committed_config(&database)
        .with_env("GOOGLE_CALENDAR_ID", "family")
        .create();
    app.command("migrate").await.assert_successful();
    app.scope(async || -> Result<()> {
        let google = Calendar::default();
        let http = google.with(replies(100));
        seed(&app).await?;
        dinner(&app, &http, "both", "Add both").await?;
        drop(http);
        let remote = google.clone();
        let reply = move |_: &client::Request| -> client::FakeHandler {
            let shared = remote.clone();
            concurrent_worker(database.clone(), async move |other| {
                let http = shared.with(replies(200));
                assert_eq!(
                    db::query!("SELECT status FROM reminders").scalar::<String>().await?,
                    Some("sending".into())
                );
                let (text, mut event, label) = if cancel {
                    (
                        "Cancel dinner",
                        json!({"title":"Dinner","change":"cancel"}),
                        "Cancel event",
                    )
                } else {
                    (
                        "Move dinner to seven",
                        json!({"title":"Dinner","change":"move","local_time":"19:00"}),
                        "Move event",
                    )
                };
                event["checks"] = json!({"uncertain":[],"evidence":[]});
                ask(other, 6, text, json!([{"event":event}])).await?;
                choose(other, &http, 7, "b", label).await?;
                assert_eq!(
                    db::query!("SELECT revision FROM events").scalar::<i64>().await?,
                    Some(2)
                );
                Ok(())
            });
            if retry {
                slow_down()
            } else {
                json!({"ok":true,"result":{"message_id":300}}).into()
            }
        };
        let http = google.with(telegram().with("*/sendMessage", reply));
        assert_eq!(tick(thursday()).await?, usize::from(!retry));
        let done = if retry {
            None
        } else {
            Some(button(&http, "Done").await?)
        };
        drop(http);
        let http = google.with(replies(400));
        app.travel(300.seconds());
        assert_eq!(tick(thursday() + 300).await?, usize::from(retry && !cancel));
        if let Some(done) = done {
            post(&app, tap(8, "a", &done)).await;
            drain().await?;
        }
        let expected = match (cancel, retry) {
            (true, _) => "cancelled",
            (false, true) => "sent",
            (false, false) => "done",
        };
        assert_eq!(
            db::query!("SELECT status FROM reminders").scalar::<String>().await?,
            Some(expected.into())
        );
        assert_eq!(tick(thursday() + 360).await?, 0);
        http.assert_not_sent(|r| r.method() == "POST" && r.url().contains("calendar/v3"));
        Ok(())
    })
    .await
}

#[tokio::test]
async fn move_during_rate_limited_send_retries_the_current_reminder() -> Result<()> {
    calendar_change_during_send(false, true).await
}

#[tokio::test]
async fn move_during_successful_send_preserves_done() -> Result<()> {
    calendar_change_during_send(false, false).await
}

#[tokio::test]
async fn cancellation_during_send_keeps_the_reminder_cancelled() -> Result<()> {
    for retry in [true, false] {
        calendar_change_during_send(true, retry).await?;
    }
    Ok(())
}

#[laravel::test(app=household)]
async fn group_check_crossing_into_quiet_hours_defers_the_send(app: Application) -> Result<()> {
    use laravel::time::ToSpan;
    let app = Arc::new(app);
    let http = replies(100);
    seed(&app).await?;
    standalone(&app, "2027-01-09", "21:59").await?;
    choose(&app, &http, 5, "a", "Change plan").await?;
    choose(&app, &http, 6, "a", "Quiet 22:00").await?;
    choose(&app, &http, 7, "b", "Accept reminder").await?;
    drop(http);
    let clock = app.clone();
    let http = client::fake()
        .with("*/getMe", move |_: &client::Request| {
            clock.travel(2.seconds());
            bot_identity()
        })
        .with("*/getChatMemberCount", json!({"ok":true,"result":3}))
        .with("*/getChatMember", |req: &client::Request| {
            let id = req.data()["user_id"].clone();
            json!({"ok":true,"result":{"user":{"id":id,"is_bot":id==404},"status":"member"}})
        })
        .with("*/sendMessage", json!({"ok":true,"result":{"message_id":300}}))
        .prevent_stray_requests();
    assert_eq!(tick(utc("2027-01-09T21:59:59+01:00")).await?, 0);
    http.assert_not_sent(|r| r.url().ends_with("/sendMessage"));
    assert_eq!(tick(utc("2027-01-10T07:00:00+01:00")).await?, 1);
    Ok(())
}

#[laravel::test(app=calendar_app)]
async fn retry_after_google_revision_needs_a_current_reminder_only_choice(app: Application) -> Result<()> {
    let google = Calendar::default();
    let http = google.with(replies(100));
    seed(&app).await?;
    db::query!("CREATE TRIGGER reject_reminder BEFORE INSERT ON reminders BEGIN SELECT RAISE(ABORT,'offline'); END")
        .statement()
        .await?;
    dinner(&app, &http, "me", "Add both").await?;
    db::query!("DROP TRIGGER reject_reminder").statement().await?;
    let old = button(&http, "Retry reminder").await?;
    google.0.lock().unwrap()["event"]["etag"] = json!("\"edited\"");
    post(&app, tap(6, "a", &old)).await;
    drain().await?;
    assert_eq!(
        db::query!("SELECT count(*) FROM reminders").scalar::<i64>().await?,
        Some(0)
    );
    let current = button(&http, "Retry reminder").await?;
    assert_ne!(old, current);
    assert_eq!(
        last(&http)["reply_markup"]["inline_keyboard"].as_array().unwrap().len(),
        1
    );
    post(&app, tap(7, "b", &old)).await;
    drain().await?;
    assert_eq!(
        db::query!("SELECT count(*) FROM reminders").scalar::<i64>().await?,
        Some(0)
    );
    {
        let mut state = google.0.lock().unwrap();
        state["event"]["etag"] = json!("\"moved\"");
        state["event"]["start"]["dateTime"] = json!("2027-01-08T19:00:00+01:00");
        state["event"]["end"]["dateTime"] = json!("2027-01-08T21:30:00+01:00");
    }
    post(&app, tap(8, "a", &current)).await;
    drain().await?;
    assert!(last(&http)["text"].as_str().unwrap().contains("19:00"));
    choose(&app, &http, 9, "a", "Retry reminder").await?;
    assert_eq!(
        db::query!("SELECT count(*) FROM reminders WHERE requester_id=202 AND recipient_id=202 AND etag='\"moved\"'")
            .scalar::<i64>()
            .await?,
        Some(1)
    );
    assert_eq!(
        http.sent()
            .iter()
            .filter(|r| r.method() == "POST" && r.url().contains("calendar/v3"))
            .count(),
        1
    );
    Ok(())
}

async fn deliver_at_boundary(app: &Application, edit: &str, when: &str) -> Result<()> {
    let google = Calendar::default();
    let http = google.with(replies(100));
    seed(app).await?;
    dinner(app, &http, "both", "Add both").await?;
    choose(app, &http, 6, "b", "Change plan").await?;
    choose(app, &http, 7, "b", "Other time").await?;
    let prompt = db::query!("SELECT max(provider_ref) FROM effects")
        .scalar::<i64>()
        .await?
        .unwrap();
    send(app, 8, edit, prompt).await;
    drain().await?;
    choose(app, &http, 9, "a", "Save changes").await?;
    assert_eq!(tick(utc(when)).await?, 1);
    button(&http, "Done").await?;
    Ok(())
}

#[laravel::test(app=calendar_app)]
async fn reminder_does_not_clash_with_its_own_event(app: Application) -> Result<()> {
    deliver_at_boundary(&app, "before 1", "2027-01-08T18:29:01+01:00").await
}

#[laravel::test(app=calendar_app)]
async fn reminder_in_last_minute_of_day_checks_through_midnight(app: Application) -> Result<()> {
    deliver_at_boundary(&app, "at 2027-01-07 23:59", "2027-01-07T23:59:01+01:00").await
}

#[laravel::test(app=calendar_app)]
async fn google_revision_preserves_telegram_retry_deadline(app: Application) -> Result<()> {
    use laravel::time::ToSpan;
    let google = Calendar::default();
    let http = google.with(replies(100));
    seed(&app).await?;
    dinner(&app, &http, "both", "Add both").await?;
    drop(http);
    let http = google.with(telegram().with("*/sendMessage", |_: &client::Request| slow_down()));
    assert_eq!(tick(thursday()).await?, 0);
    drop(http);
    let http = google.with(replies(200));
    google.0.lock().unwrap()["event"]["etag"] = json!("\"edited\"");
    app.travel(60.seconds());
    assert_eq!(tick(thursday() + 60).await?, 0);
    app.travel(239.seconds());
    assert_eq!(tick(thursday() + 299).await?, 0);
    http.assert_not_sent(|r| r.url().ends_with("/sendMessage"));
    app.travel(1.seconds());
    assert_eq!(tick(thursday() + 300).await?, 1);
    assert_eq!(tick(thursday() + 360).await?, 0);
    Ok(())
}

#[tokio::test]
async fn forget_during_slot_lookup_prevents_a_new_dependent_draft() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let database = format!("sqlite://{}/work.sqlite?mode=rwc", dir.path().display());
    let app = committed_config(&database)
        .with_env("GOOGLE_CALENDAR_ID", "family")
        .create();
    app.command("migrate").await.assert_successful();
    app.scope(async || -> Result<()> {
        let google = Calendar::default();
        let http = google.with_slot(replies(100), move || {
            concurrent_worker(database.clone(), async |other| {
                let http = replies(200);
                let search = json!([{"search":{"terms":["bread"],"checks":{"uncertain":[],"evidence":[]}}}]);
                ask(other, 6, "How much bread?", search).await?;
                choose(other, &http, 7, "a", "Forget").await?;
                choose(other, &http, 8, "b", "Forget").await?;
                assert_eq!(db::query!("SELECT count(*) FROM notes").scalar::<i64>().await?, Some(0));
                Ok(())
            });
        });
        seed(&app).await?;
        bread(6, 2).await?;
        dinner(&app, &http, "both", "Event only").await?;
        assert!(last(&http)["text"].as_str().unwrap().contains(LINK));
        assert!(!last(&http).to_string().contains("dough"));
        assert_eq!(db::query!("SELECT count(*) FROM notes").scalar::<i64>().await?, Some(0));
        assert_eq!(
            db::query!(
                "SELECT count(*) FROM drafts WHERE purpose='reminder'
                 AND (note_id IS NOT NULL OR payload LIKE '%dough%')"
            )
            .scalar::<i64>()
            .await?,
            Some(0)
        );
        Ok(())
    })
    .await
}

#[laravel::test(app=calendar_app)]
async fn changed_etags_cannot_restart_the_retry_budget(app: Application) -> Result<()> {
    use laravel::time::ToSpan;
    let google = Calendar::default();
    let http = google.with(replies(100));
    seed(&app).await?;
    dinner(&app, &http, "both", "Add both").await?;
    drop(http);
    let http = google.with(telegram().with("*/sendMessage", |_: &client::Request| slow_down()));
    for index in 0..5 {
        google.0.lock().unwrap()["event"]["etag"] = json!(format!("\"change-{index}\""));
        assert_eq!(tick(thursday() + index * 300).await?, 0);
        app.travel(300.seconds());
    }
    assert_eq!(
        http.sent().iter().filter(|r| r.url().ends_with("/sendMessage")).count(),
        4
    );
    assert_eq!(
        db::query!("SELECT status FROM reminders").scalar::<String>().await?,
        Some("failed".into())
    );
    Ok(())
}
