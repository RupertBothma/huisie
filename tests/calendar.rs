pub mod support;

use app::household::intake::{Intake, IntakeAgent};
use laravel::{Result, ai::Agent, db, http::client, testing::prelude::*, time::Timestamp};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use support::{
    ledger::{button, drain, last, replies, seed, send, tap},
    *,
};

const EVENTS: &str = "http://127.0.0.1:1/calendar/v3/calendars/family/events";
const CALENDAR: &str = "http://127.0.0.1:1/calendar/v3/calendars/family/events*";
const LINK: &str = "https://calendar.google.com/calendar/event?eid=fixture";

fn calendar_app() -> Application {
    authkit::configure(configured())
        .with_env("GOOGLE_CALENDAR_ID", "family")
        .create()
}

fn page(items: Value) -> Value {
    json!({"accessRole":"writer","items":items,"nextSyncToken":"fixture"})
}

fn list_fields(request: &client::Request) -> String {
    let url = client::reqwest::Url::parse(request.url()).unwrap();
    assert!(!url.query_pairs().any(|(key, _)| key == "timeZone"));
    url.query_pairs()
        .find(|(key, _)| key == "fields")
        .unwrap()
        .1
        .into_owned()
}

#[laravel::test(app = calendar_app)]
async fn next_event_is_a_read_only_telegram_preview(app: Application) -> Result<()> {
    let http = replies(100).with(CALENDAR, |r: &client::Request| {
        assert_eq!(r.method(), "GET");
        assert!(!db::in_transaction().unwrap());
        let fields = list_fields(r);
        for field in ["description", "attendees", "location", "conferenceData"] {
            assert!(!fields.contains(field));
        }
        let mut next = json!({"id":"series_20270108T173000Z","status":"confirmed",
            "start":{"dateTime":"2027-01-08T17:30:00Z"},"end":{"dateTime":"2027-01-08T20:00:00Z"}});
        if r.url().contains("events?") {
            assert!(r.url().contains("singleEvents=true") && r.url().contains("orderBy=startTime"));
            assert!(r.url().contains("timeMin=") && !fields.contains("summary"));
            if r.url().contains("pageToken=second") {
                return page(json!([next,{"id":"later","status":"confirmed",
                    "start":{"dateTime":"2027-01-09T12:00:00Z"},"end":{"dateTime":"2027-01-09T13:00:00Z"}}]));
            }
            return json!({"accessRole":"writer","items":[{"id":"gone","status":"cancelled"},
                {"id":"ongoing","status":"confirmed","start":{"dateTime":"2027-01-02T10:00:00Z"},
                "end":{"dateTime":"2027-01-02T14:00:00Z"}}],"nextPageToken":"second"});
        }
        assert!(r.url().starts_with(&format!("{EVENTS}/series_20270108T173000Z?")));
        assert!(fields.contains("summary") && fields.contains("visibility"));
        next["summary"] = json!("Dinner <friends> & family");
        next["htmlLink"] = json!(LINK);
        next
    });
    seed(&app).await?;
    for (id, actor) in [(4, "a"), (5, "b")] {
        if id == 4 {
            post(&app, message(id, actor, "/next@HuisieBot")).await;
            drain().await?;
        } else {
            ask(
                &app,
                id,
                "What’s next on our calendar?",
                json!([{"next_event":{"checks":{"uncertain":[],"evidence":[]}}}]),
            )
            .await?;
        }
        let card = last(&http);
        let text = card["text"].as_str().unwrap();
        for phrase in [
            "Up next",
            "<blockquote>",
            "<b>Dinner &lt;friends&gt; &amp; family</b>",
            "Friday 8 January 2027",
            "18:30–21:00",
            "Amsterdam",
            "format=\"r\"",
        ] {
            assert!(text.contains(phrase), "missing {phrase}");
        }
        assert_eq!(card["parse_mode"], "HTML");
        assert_eq!(card["protect_content"], true);
        assert_eq!(card["link_preview_options"]["is_disabled"], true);
        assert_eq!(
            card["reply_markup"]["inline_keyboard"],
            json!([[{"text":"Open in Google Calendar","url":LINK,"style":"primary"}]])
        );
    }
    assert_eq!(
        db::query!("SELECT count(*) FROM effects WHERE spec LIKE '%next_event%'")
            .scalar::<i64>()
            .await?,
        Some(2)
    );
    assert_eq!(db::query!("SELECT (SELECT count(*) FROM effects WHERE spec LIKE '%friends%' OR spec LIKE '%series_%' OR spec LIKE '%eid=%') +
        (SELECT count(*) FROM events) + (SELECT count(*) FROM event_operations) + (SELECT count(*) FROM drafts WHERE status='pending')
        + (SELECT count(payload) FROM inbox WHERE state='done')").scalar::<i64>().await?,Some(0));
    Ok(())
}

#[laravel::test(app = calendar_app)]
async fn next_event_hides_private_titles_and_preserves_all_day_dates(app: Application) -> Result<()> {
    let http = replies(100).with(CALENDAR, |r: &client::Request| {
        assert!(r.url().contains("events?") && !list_fields(r).contains("summary"));
        json!({"timeZone":"Africa/Johannesburg","accessRole":"writer","nextSyncToken":"end",
             "items":[{"id":"holiday","visibility":"private","status":"confirmed",
             "summary":"Sensitive name","htmlLink":"https://example.org/private",
             "start":{"date":"2027-01-08"},"end":{"date":"2027-01-10"}}]})
    });
    seed(&app).await?;
    post(&app, message(4, "a", "/next")).await;
    drain().await?;
    let card = last(&http);
    let text = card["text"].as_str().unwrap();
    assert!(text.contains("Private event") && text.contains("All day") && text.contains("8–9 January 2027"));
    assert!(!text.contains("10 January") && !text.contains("23:00"));
    assert!(!card.to_string().contains("Sensitive") && !card.to_string().contains("example.org"));
    Ok(())
}

#[laravel::test(app = calendar_app)]
async fn next_event_rechecks_visibility_before_showing_a_title(app: Application) -> Result<()> {
    let http = replies(100).with(CALENDAR, |r: &client::Request| {
        let mut item = json!({"id":"train","status":"confirmed","start":{"dateTime":"2027-01-08T22:40:00Z"},
            "end":{"dateTime":"2027-01-09T01:10:00Z"}});
        if r.url().contains("events?") {
            return page(json!([item]));
        }
        item["visibility"] = json!("confidential");
        item["htmlLink"] = json!(LINK);
        item["summary"] = json!("Unpublished title");
        item
    });
    seed(&app).await?;
    post(&app, message(4, "b", "/next")).await;
    drain().await?;
    let card = last(&http);
    let text = card["text"].as_str().unwrap();
    assert!(text.contains("Private event") && text.contains("23:40") && text.contains("02:10"));
    assert!(!card.to_string().contains("Unpublished") && !card.to_string().contains("eid="));
    Ok(())
}

#[laravel::test(app = calendar_app)]
async fn next_event_bounds_titles_and_keeps_untrusted_links_out_of_the_button(app: Application) -> Result<()> {
    let http = replies(100).with(CALENDAR, |r: &client::Request| {
        let mut item = json!({"id":"event","status":"tentative","start":{"dateTime":"2027-01-08T12:00:00Z"},
            "end":{"dateTime":"2027-01-08T14:00:00Z"}});
        if r.url().contains("events?") {
            return page(json!([item]));
        }
        item["htmlLink"] = json!("https://calendar.google.com@elsewhere.example/calendar/event?eid=notgoogle");
        item["summary"] = json!(format!("Party\n<new> {}", "🎉".repeat(220)));
        item
    });
    seed(&app).await?;
    post(&app, message(4, "b", "/next")).await;
    drain().await?;
    let card = last(&http);
    let text = card["text"].as_str().unwrap();
    assert!(text.contains("Tentative") && text.contains("Party &lt;new&gt; ") && text.contains("…</b>"));
    assert!(text.chars().count() < 260);
    assert_eq!(
        card["reply_markup"]["inline_keyboard"][0][0]["url"],
        "https://calendar.google.com/calendar/r/day/2027/1/8"
    );
    Ok(())
}

#[laravel::test(app = calendar_app)]
async fn next_event_distinguishes_empty_from_unavailable(app: Application) -> Result<()> {
    for (id, response, phrase) in [
        (
            4,
            json!({"accessRole":"writer","timeZone":"Africa/Johannesburg","items":[]}),
            "No upcoming events",
        ),
        (5, json!({"error":"denied"}), "couldn’t check"),
        (
            6,
            json!({"accessRole":"writer","timeZone":"Africa/Johannesburg"}),
            "couldn’t check",
        ),
    ] {
        let http = replies(100).with(CALENDAR, response);
        if id == 4 {
            seed(&app).await?;
        }
        post(&app, message(id, "a", "/next")).await;
        drain().await?;
        let card = last(&http);
        assert!(card["text"].as_str().unwrap().contains(phrase));
        assert!(card.get("reply_markup").is_none());
    }
    Ok(())
}

fn saved(request: &client::Request) -> Value {
    let mut event = request.data().clone();
    assert!(
        event["id"]
            .as_str()
            .is_some_and(|id| id.len() == 32 && id.bytes().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()))
    );
    assert!(event["extendedProperties"]["private"]["huisieOperation"].is_string());
    event["htmlLink"] = json!(LINK);
    event["etag"] = json!("\"v1\"");
    event["status"] = json!("confirmed");
    event
}

async fn ask(app: &Application, id: i64, text: &str, requests: Value) -> Result<()> {
    let intake: Intake = serde_json::from_value(json!({"requests":requests}))?;
    let _model = IntakeAgent::fake().reply(intake).prevent_stray_prompts();
    send(app, id, text, 80).await;
    drain().await
}

async fn choose(app: &Application, http: &client::HttpFake, id: i64, label: &str) -> Result<()> {
    post(app, tap(id, "a", &button(http, label).await?)).await;
    drain().await
}

async fn dinner(app: &Application) -> Result<()> {
    ask(app, 4, cases()["dinner"]["event"]["input"].as_str().unwrap(), json!([
        {"event":{"title":"Dinner with friends","change":"add","date":"2027-01-08","local_time":"18:30",
            "end_time":"21:00","place":"home","guests":6,"checks":{"uncertain":[],"evidence":[]}}},
        {"reminder":{"purpose":"shop","for_event":"Dinner with friends","date":"2027-01-07","recipients":"both","checks":{"uncertain":[],"evidence":[]}}}
    ])).await
}

async fn move_dinner(app: &Application, id: i64) -> Result<()> {
    ask(
        app,
        id,
        "Move dinner to seven",
        json!([
            {"event":{"title":"Dinner","change":"move","local_time":"19:00","checks":{"uncertain":[],"evidence":[]}}}
        ]),
    )
    .await
}

#[laravel::test]
async fn timeout_after_insert(_app: Application) -> Result<()> {
    let dir = tempfile::tempdir()?;
    let database = format!("sqlite://{}/work.sqlite?mode=rwc", dir.path().display());
    let app = committed_config(&database)
        .with_env("GOOGLE_CALENDAR_ID", "family")
        .create();
    app.command("migrate").await.assert_successful();
    app.scope(async || -> Result<()> {
        let remote = Mutex::new(Value::Null);
        let busy = cases()["seed"]["busy"][0].clone();
        let http = replies(100).with(CALENDAR, move |request: &client::Request| -> client::FakeHandler {
            assert!(!db::in_transaction().unwrap());
            let mut event = remote.lock().unwrap();
            if request.method() == "POST" {
                assert!(event.is_null(), "second insert");
                *event = saved(request);
                return client::failed_connection();
            }
            assert_eq!(request.method(), "GET");
            if request.url().contains("events?") {
                assert!(request.url().contains("singleEvents=true") && request.url().contains("timeMin="));
                return page(json!([{"id":"other","status":"confirmed",
                    "start":{"dateTime":busy[0]},"end":{"dateTime":busy[1]}}]))
                .into();
            }
            assert_eq!(request.url(), format!("{EVENTS}/{}", event["id"].as_str().unwrap()));
            event.clone().into()
        });
        seed(&app).await?;
        ask(
            &app,
            4,
            cases()["goals"]["b"].as_str().unwrap(),
            json!([
                {"event":{"title":"Talk about savings","date":"2027-01-03","local_time":"10:00","end_time":"10:20",
                    "checks":{"uncertain":[],"evidence":[]}}}
            ]),
        )
        .await?;
        let add = button(&http, "Add 11:30").await?;
        assert!(last(&http)["text"].as_str().unwrap().contains("11:30–11:50"));
        post(&app, tap(5, "a", &add)).await;
        drain().await?;
        post(&app, tap(6, "b", &add)).await;
        drain().await?;
        let event_count: i64 = db::query!("SELECT count(*) FROM events").scalar().await?.unwrap();
        let end: i64 = db::query!("SELECT end_at FROM events").scalar().await?.unwrap();
        let end_local = Timestamp::from_second(end)?
            .in_tz("Europe/Amsterdam")?
            .strftime("%H:%M")
            .to_string();
        let plan_writes: i64 = db::query!("SELECT revision - 1 FROM budgets").scalar().await?.unwrap();
        assert_eq!((event_count, end_local.as_str(), plan_writes), (1, "11:50", 0));
        assert!(last(&http)["text"].as_str().unwrap().contains(LINK));
        assert_eq!(
            db::query!("SELECT count(*) FROM event_operations WHERE state='saved'")
                .scalar::<i64>()
                .await?,
            Some(1)
        );
        assert_eq!(
            http.sent()
                .iter()
                .filter(|r| r.url().starts_with(EVENTS) && r.method() == "POST")
                .count(),
            1
        );
        Ok(())
    })
    .await
}

#[laravel::test(app = calendar_app)]
async fn stale_edit(app: Application) -> Result<()> {
    let remote = Arc::new(Mutex::new(Value::Null));
    let google = remote.clone();
    let http = replies(100).with(CALENDAR, move |request: &client::Request| -> client::FakeHandler {
        let mut event = google.lock().unwrap();
        if request.method() == "POST" {
            *event = saved(request);
        } else if request.method() == "PATCH" {
            assert!(request.has_header("If-Match", "\"v1\""));
            event["etag"] = json!("\"v2\"");
            event["start"]["dateTime"] = json!("2027-01-08T17:00:00+01:00");
            event["end"]["dateTime"] = json!("2027-01-08T19:30:00+01:00");
            return 412.into();
        } else if request.url().contains("events?") {
            return page(if event.is_null() { json!([]) } else { json!([*event]) }).into();
        }
        event.clone().into()
    });
    seed(&app).await?;
    dinner(&app).await?;
    let preview = last(&http);
    for phrase in ["18:30–21:00", "home", "6 guests", "Thursday", "17:00"] {
        assert!(preview["text"].as_str().unwrap().contains(phrase), "missing {phrase}");
    }
    let add_both = button(&http, "Add both").await?;
    button(&http, "Change details").await?;
    choose(&app, &http, 5, "Event only").await?;
    post(&app, tap(6, "b", &add_both)).await;
    drain().await?;
    assert_eq!(
        db::query!("SELECT count(*) FROM events WHERE reminder_request IS NOT NULL")
            .scalar::<i64>()
            .await?,
        Some(0)
    );
    move_dinner(&app, 7).await?;
    assert!(last(&http)["text"].as_str().unwrap().contains("19:00–21:30"));
    choose(&app, &http, 8, "Move").await?;
    let overwrites = http
        .sent()
        .iter()
        .filter(|r| r.method() == "PATCH")
        .count()
        .saturating_sub(1);
    assert_eq!(overwrites, 0);
    assert_eq!(remote.lock().unwrap()["etag"], "\"v2\"");
    let reply = last(&http);
    assert!(reply["text"].as_str().unwrap().contains("17:00"));
    button(&http, "Move").await?;
    Ok(())
}

#[laravel::test(app = calendar_app)]
async fn shared_calendar_all_day_boundaries_use_the_calendar_zone(app: Application) -> Result<()> {
    let mut busy = page(json!([{"id":"other","status":"confirmed",
        "start":{"date":"2027-01-08"},"end":{"date":"2027-01-09"}}]));
    busy["timeZone"] = json!("Africa/Johannesburg");
    let http = replies(100).with(CALENDAR, busy);
    seed(&app).await?;
    ask(
        &app,
        4,
        "Tea on 8 January from 22:30 to 22:50",
        json!([
            {"event":{"title":"Tea","change":"add","date":"2027-01-08","local_time":"22:30",
                "end_time":"22:50","checks":{"uncertain":[],"evidence":[]}}}
        ]),
    )
    .await?;
    // Midnight in Johannesburg is 23:00 in Amsterdam in January.
    button(&http, "Add 23:00").await?;
    let requests = http.sent();
    let query = requests
        .iter()
        .find(|request| request.url().starts_with(EVENTS))
        .unwrap();
    assert_eq!(
        list_fields(query),
        "accessRole,timeZone,nextPageToken,nextSyncToken,items(id,status,transparency,start,end)"
    );
    http.assert_not_sent(|request| request.url().starts_with(EVENTS) && request.method() != "GET");
    Ok(())
}

#[laravel::test(app = calendar_app)]
async fn incomplete_or_unreadable_calendar_is_unknown(app: Application) -> Result<()> {
    let http = replies(100).with(
        CALENDAR,
        client::sequence()
            .push(json!({"accessRole":"writer","items":[],"nextPageToken":"more"}))
            .push(403)
            .push(json!({"accessRole":"writer","items":[]}))
            .push(page(json!([{"id":"other","status":"confirmed",
                "start":{"date":"2027-01-08"},"end":{"date":"2027-01-09"}}])))
            .push(json!({"accessRole":"writer","timeZone":"Etc/UTC","items":[],"nextPageToken":"changed"}))
            .push(json!({"accessRole":"writer","timeZone":"Europe/Amsterdam","items":[],"nextSyncToken":"fixture"}))
            .push(page(json!([{"id":"other","status":"confirmed"}]))),
    );
    seed(&app).await?;
    dinner(&app).await?;
    for id in 5..=9 {
        let reply = last(&http);
        assert!(reply["text"].as_str().unwrap().contains("unknown"));
        assert!(!reply["reply_markup"].to_string().contains("Event only"));
        if id < 9 {
            choose(&app, &http, id, "Check again").await?;
        }
    }
    http.assert_sent(|r| r.url().contains("pageToken=more"));
    http.assert_not_sent(|r| r.method() == "POST" && r.url().starts_with(EVENTS));
    Ok(())
}

#[laravel::test(app = calendar_app)]
async fn conflict_on_confirmation_requires_a_new_choice(app: Application) -> Result<()> {
    let http = replies(100).with(
        CALENDAR,
        client::sequence()
            .push(page(json!([])))
            .push(json!({"accessRole":"writer","items":[],"nextPageToken":"more"}))
            .push(page(
                json!([{"id":"busy","status":"confirmed","start":{"dateTime":"2027-01-08T18:00:00+01:00"},
                         "end":{"dateTime":"2027-01-08T19:00:00+01:00"}}]),
            )),
    );
    seed(&app).await?;
    dinner(&app).await?;
    let old = button(&http, "Event only").await?;
    post(&app, tap(5, "a", &old)).await;
    drain().await?;
    let preview = last(&http);
    assert!(preview["text"].as_str().unwrap().contains("19:00–21:30"));
    post(&app, tap(6, "b", &old)).await;
    drain().await?;
    http.assert_not_sent(|r| r.method() == "POST" && r.url().starts_with(EVENTS));
    assert_eq!(
        db::query!("SELECT count(*) FROM events").scalar::<i64>().await?,
        Some(0)
    );
    Ok(())
}

#[laravel::test(app = calendar_app)]
async fn add_both_hands_off_only_a_confirmed_reminder(app: Application) -> Result<()> {
    let http = replies(100).with(
        CALENDAR,
        |r: &client::Request| {
            if r.method() == "GET" { page(json!([])) } else { saved(r) }
        },
    );
    let s = seed(&app).await?;
    dinner(&app).await?;
    choose(&app, &http, 5, "Add both").await?;
    let request = db::query!(
        "SELECT r.* FROM reminders r JOIN events e ON e.chat_id=r.chat_id AND e.id=r.event_id
        WHERE r.chat_id={s.chat_id} AND e.reminder_request IS NULL AND e.etag=r.etag"
    )
    .select_one()
    .await?
    .unwrap();
    assert_eq!(request.try_get::<String>("purpose")?, "shop");
    assert_eq!(request.try_get::<Option<i64>>("recipient_id")?, None);
    assert_eq!(
        request.try_get::<i64>("due_at")?,
        "2027-01-07T17:00:00+01:00".parse::<Timestamp>()?.as_second()
    );
    assert!(last(&http)["text"].as_str().unwrap().contains(LINK));
    http.assert_sent(|r| {
        r.method() == "POST"
            && r.url() == EVENTS
            && r.data()["reminders"]["useDefault"] == false
            && r.data().get("attendees").is_none()
    });
    Ok(())
}

#[laravel::test(app = calendar_app)]
async fn failed_write_never_reports_success(app: Application) -> Result<()> {
    let http = replies(100).with(
        CALENDAR,
        client::sequence().push(page(json!([]))).push(page(json!([]))).push(403),
    );
    seed(&app).await?;
    dinner(&app).await?;
    choose(&app, &http, 5, "Event only").await?;
    assert_eq!(
        db::query!("SELECT count(*) FROM events").scalar::<i64>().await?,
        Some(0)
    );
    let reply = last(&http);
    assert!(reply["text"].as_str().unwrap().contains("couldn’t"));
    assert!(!reply["text"].as_str().unwrap().contains(LINK));
    Ok(())
}

#[laravel::test(app = calendar_app)]
async fn lost_access_after_insert_can_recover_after_expiry_without_resubmitting(app: Application) -> Result<()> {
    use laravel::time::ToSpan;
    let remote = Arc::new(Mutex::new(Value::Null));
    let google = remote.clone();
    let http = replies(100).with(CALENDAR, move |r: &client::Request| -> client::FakeHandler {
        let mut event = google.lock().unwrap();
        if r.method() == "POST" {
            assert!(event.is_null());
            *event = saved(r);
            return client::failed_connection();
        }
        if event.is_null() {
            return page(json!([])).into();
        }
        if r.url().contains("events?") {
            if r.url().contains("pageToken=") {
                return 403.into();
            }
            return json!({"accessRole":"writer","items":[],"nextPageToken":"incomplete"}).into();
        }
        404.into()
    });
    seed(&app).await?;
    dinner(&app).await?;
    choose(&app, &http, 5, "Event only").await?;
    for seconds in [1, 2, 4] {
        app.travel(seconds.seconds());
        drain().await?;
    }
    assert!(last(&http)["text"].as_str().unwrap().contains("unknown"));
    let old = button(&http, "Check booking").await?;
    assert_eq!(
        db::query!("SELECT count(*) FROM event_operations WHERE state='uncertain'")
            .scalar::<i64>()
            .await?,
        Some(1)
    );
    assert_eq!(
        db::query!("SELECT count(*) FROM events").scalar::<i64>().await?,
        Some(0)
    );
    assert_eq!(
        http.sent()
            .iter()
            .filter(|r| r.url().contains("pageToken=incomplete"))
            .count(),
        4
    );
    drop(http);
    app.travel(25.hours());
    let saved = remote.lock().unwrap().clone();
    let http = replies(200).with(CALENDAR, move |r: &client::Request| {
        assert_eq!(r.method(), "GET");
        assert!(r.url().ends_with(saved["id"].as_str().unwrap()));
        saved.clone()
    });
    post(&app, tap(6, "b", &old)).await;
    drain().await?;
    http.assert_not_sent(|r| r.url().starts_with(EVENTS));
    post(&app, message(7, "b", "/calendar")).await;
    drain().await?;
    choose(&app, &http, 8, "Check booking").await?;
    assert!(last(&http)["text"].as_str().unwrap().contains(LINK));
    assert_eq!(
        db::query!("SELECT count(*) FROM events").scalar::<i64>().await?,
        Some(1)
    );
    assert_eq!(
        db::query!("SELECT count(*) FROM event_operations WHERE proposal IS NULL AND state='saved'")
            .scalar::<i64>()
            .await?,
        Some(1)
    );
    Ok(())
}

#[laravel::test(app = calendar_app)]
async fn confirmed_absence_retries_only_the_same_id(app: Application) -> Result<()> {
    use laravel::time::ToSpan;
    let attempts = Mutex::new(Vec::new());
    let http = replies(100).with(CALENDAR, move |r: &client::Request| -> client::FakeHandler {
        if r.method() == "POST" {
            let mut ids = attempts.lock().unwrap();
            ids.push(r.data()["id"].clone());
            if ids.len() == 1 {
                return client::failed_connection();
            }
            assert_eq!(ids[0], ids[1]);
            assert_eq!(ids.len(), 2);
            return saved(r).into();
        }
        if r.url().contains("events?") {
            return page(json!([])).into();
        }
        404.into()
    });
    seed(&app).await?;
    dinner(&app).await?;
    choose(&app, &http, 5, "Event only").await?;
    app.travel(1.seconds());
    drain().await?;
    http.assert_sent(|r| {
        r.url().contains("showDeleted=true")
            && list_fields(r)
                == "accessRole,timeZone,nextPageToken,nextSyncToken,items(id,status,extendedProperties/private/huisieOperation)"
    });
    assert!(last(&http)["text"].as_str().unwrap().contains(LINK));
    assert_eq!(
        db::query!("SELECT count(*) FROM events").scalar::<i64>().await?,
        Some(1)
    );
    Ok(())
}

#[laravel::test(app = calendar_app)]
async fn recovery_reads_details_only_for_the_original_booking(app: Application) -> Result<()> {
    let remote = Mutex::new((Value::Null, 0));
    let http = replies(100).with(CALENDAR, move |r: &client::Request| -> client::FakeHandler {
        let mut state = remote.lock().unwrap();
        if r.method() == "POST" {
            assert!(state.0.is_null());
            state.0 = saved(r);
            return client::failed_connection();
        }
        assert_eq!(r.method(), "GET");
        if r.url().contains("events?") {
            if !r.url().contains("showDeleted=true") {
                return page(json!([])).into();
            }
            assert!(!list_fields(r).contains("summary"));
            return page(json!([{"id":"another","status":"confirmed"},{"id":state.0["id"],"status":"confirmed"}]))
                .into();
        }
        assert_eq!(r.url(), format!("{EVENTS}/{}", state.0["id"].as_str().unwrap()));
        state.1 += 1;
        if state.1 == 1 {
            return 404.into();
        }
        state.0.clone().into()
    });
    seed(&app).await?;
    dinner(&app).await?;
    choose(&app, &http, 5, "Event only").await?;
    assert!(last(&http)["text"].as_str().unwrap().contains(LINK));
    assert_eq!(
        db::query!("SELECT count(*) FROM events").scalar::<i64>().await?,
        Some(1)
    );
    Ok(())
}

#[laravel::test(app = calendar_app)]
async fn a_duplicate_with_a_foreign_operation_is_not_ours(app: Application) -> Result<()> {
    let remote = Mutex::new(Value::Null);
    let http = replies(100).with(CALENDAR, move |r: &client::Request| -> client::FakeHandler {
        if r.method() == "POST" {
            let mut event = remote.lock().unwrap();
            *event = saved(r);
            event["extendedProperties"]["private"]["huisieOperation"] = json!("foreign");
            return 409.into();
        }
        if r.url().contains("events?") {
            return page(json!([])).into();
        }
        remote.lock().unwrap().clone().into()
    });
    seed(&app).await?;
    dinner(&app).await?;
    choose(&app, &http, 5, "Add both").await?;
    assert_eq!(
        db::query!("SELECT count(*) FROM events").scalar::<i64>().await?,
        Some(0)
    );
    assert_eq!(
        db::query!("SELECT count(*) FROM event_operations WHERE state='failed' AND proposal IS NULL")
            .scalar::<i64>()
            .await?,
        Some(1)
    );
    assert!(!last(&http)["text"].as_str().unwrap().contains(LINK));
    Ok(())
}

#[laravel::test(app=calendar_app)]
async fn correction_and_review_preserve_the_original_reminder_recipient(app: Application) -> Result<()> {
    let http = replies(100).with(
        CALENDAR,
        |r: &client::Request| {
            if r.method() == "GET" { page(json!([])) } else { saved(r) }
        },
    );
    seed(&app).await?;
    ask(
        &app,
        4,
        "Dinner Friday 18:30 until 21:00. Remind me to shop Thursday at five or six.",
        json!([
            {"event":{"title":"Dinner","date":"2027-01-08","local_time":"18:30","end_time":"21:00",
                "checks":{"uncertain":[],"evidence":[]}}},
            {"reminder":{"purpose":"shop","for_event":"Dinner","date":"2027-01-07","local_time":"17:00","recipients":"me",
                "checks":{"uncertain":["time"],"evidence":[]}}}
        ]),
    )
    .await?;
    assert!(last(&http)["text"].as_str().unwrap().contains("reminder time"));
    http.assert_not_sent(|r| r.url().starts_with(EVENTS));
    ledger::voice_to_text_prompt(&app, &http, 5, 101).await?;
    send(&app, 6, "18:00", 101).await;
    drain().await?;
    assert!(last(&http)["text"].as_str().unwrap().contains("18:00"));
    choose(&app, &http, 7, "Change details").await?;
    let mut correction = message(8, "a", "place home");
    correction["message"]["reply_to_message"] = bot_message(104);
    post(&app, correction).await;
    drain().await?;
    choose(&app, &http, 9, "Add both").await?;
    let request = db::query!("SELECT requester_id,recipient_id,due_at FROM reminders")
        .select_one()
        .await?
        .unwrap();
    let requester = cases()["actors"]["b"].as_i64().unwrap();
    assert_eq!(request.try_get::<i64>("requester_id")?, requester);
    assert_eq!(request.try_get::<i64>("recipient_id")?, requester);
    assert_eq!(
        request.try_get::<i64>("due_at")?,
        "2027-01-07T18:00:00+01:00".parse::<Timestamp>()?.as_second()
    );
    Ok(())
}

#[laravel::test(app=calendar_app)]
async fn lost_move_and_delete_responses_preserve_purchases_and_release_only_pending_reminders(
    app: Application,
) -> Result<()> {
    let remote = Mutex::new(Value::Null);
    let http = replies(100).with(CALENDAR, move |r: &client::Request| -> client::FakeHandler {
        let mut event = remote.lock().unwrap();
        if r.method() == "POST" {
            *event = saved(r);
            return event.clone().into();
        }
        if r.url().contains("events?") {
            if event.is_null() || r.url().contains("showDeleted=true") {
                return page(json!([])).into();
            }
            return page(json!([*event])).into();
        }
        assert_eq!(r.url(), format!("{EVENTS}/{}", event["id"].as_str().unwrap()));
        if r.method() == "PATCH" {
            assert!(r.has_header("If-Match", "\"v1\""));
            assert!(r.data().get("summary").is_none());
            event["start"] = r.data()["start"].clone();
            event["end"] = r.data()["end"].clone();
            event["etag"] = json!("\"v2\"");
            event["extendedProperties"]["private"]["huisieOperation"] =
                r.data()["extendedProperties"]["private"]["huisieOperation"].clone();
            return client::failed_connection();
        }
        if r.method() == "DELETE" {
            assert!(r.has_header("If-Match", "\"v2\""));
            event["status"] = json!("cancelled");
            return client::failed_connection();
        }
        if event["status"] == "cancelled" {
            return 404.into();
        }
        event.clone().into()
    });
    let scope = seed(&app).await?;
    ledger::hold(&scope).await?;
    dinner(&app).await?;
    choose(&app, &http, 5, "Add both").await?;
    move_dinner(&app, 6).await?;
    choose(&app, &http, 7, "Move").await?;
    assert!(last(&http)["text"].as_str().unwrap().contains("19:00–21:30"));
    ask(
        &app,
        8,
        "Cancel dinner",
        json!([
            {"event":{"title":"Dinner","change":"cancel","checks":{"uncertain":[],"evidence":[]}}}
        ]),
    )
    .await?;
    let cancel = button(&http, "Cancel event").await?;
    post(&app, tap(9, "a", &cancel)).await;
    drain().await?;
    post(&app, tap(10, "b", &cancel)).await;
    drain().await?;
    assert_eq!(
        db::query!("SELECT count(*) FROM events WHERE status='cancelled' AND reminder_request IS NULL")
            .scalar::<i64>()
            .await?,
        Some(1)
    );
    assert_eq!(
        db::query!("SELECT count(*) FROM reminders WHERE status='cancelled'")
            .scalar::<i64>()
            .await?,
        Some(1)
    );
    assert_eq!(http.sent().iter().filter(|r| r.method() == "DELETE").count(), 1);
    assert_eq!(
        db::query!("SELECT sum(amount) FROM reservations")
            .scalar::<i64>()
            .await?,
        Some(4500)
    );
    assert_eq!(
        db::query!("SELECT sum(amount) FROM expenses").scalar::<i64>().await?,
        Some(28540)
    );
    Ok(())
}

#[laravel::test(app=calendar_app)]
async fn unknown_insert_reconciles_even_after_the_reminder_becomes_obsolete(app: Application) -> Result<()> {
    use laravel::time::ToSpan;
    let remote = Mutex::new(Value::Null);
    let http = replies(100).with(CALENDAR, move |r: &client::Request| -> client::FakeHandler {
        let mut event = remote.lock().unwrap();
        if r.method() == "POST" {
            assert!(event.is_null());
            *event = saved(r);
            return client::failed_connection();
        }
        if event.is_null() {
            return page(json!([])).into();
        }
        if event["hidden"].is_null() {
            event["hidden"] = json!(true);
            return 503.into();
        }
        event.clone().into()
    });
    seed(&app).await?;
    dinner(&app).await?;
    choose(&app, &http, 5, "Add both").await?;
    app.travel(6.days());
    drain().await?;
    post(&app, message(6, "a", "/calendar")).await;
    drain().await?;
    choose(&app, &http, 7, "Check booking").await?;
    assert_eq!(
        db::query!("SELECT count(*) FROM events").scalar::<i64>().await?,
        Some(1)
    );
    assert_eq!(
        http.sent()
            .iter()
            .filter(|r| r.url().starts_with(EVENTS) && r.method() == "POST")
            .count(),
        1
    );
    assert!(last(&http)["text"].as_str().unwrap().contains(LINK));
    Ok(())
}

#[laravel::test(app=calendar_app)]
async fn dst_gaps_folds_and_repeating_events_require_a_correction(app: Application) -> Result<()> {
    let http = replies(100).with(CALENDAR, page(json!([])));
    seed(&app).await?;
    for (id, day, repeat, expected) in [
        (4, "2027-03-28", None, "start time"),
        (5, "2027-10-31", None, "start time"),
        (6, "2027-02-01", Some("weekly"), "one occurrence"),
    ] {
        ask(
            &app,
            id,
            "Schedule a call",
            json!([
                {"event":{"title":"Call","date":day,"local_time":"02:30","end_time":"03:30",
                    "repeat":repeat,"checks":{"uncertain":[],"evidence":[]}}}
            ]),
        )
        .await?;
        assert!(last(&http)["text"].as_str().unwrap().contains(expected));
        assert!(last(&http)["reply_markup"].is_null());
    }
    http.assert_not_sent(|r| r.url().starts_with(EVENTS));
    Ok(())
}

#[laravel::test(app=calendar_app)]
async fn direct_api_requires_a_bound_choice_and_current_membership(app: Application) -> Result<()> {
    use app::household::calendar::{Availability, Window, find_slots, save_event};
    let http = replies(100).with(
        CALENDAR,
        |r: &client::Request| {
            if r.method() == "GET" { page(json!([])) } else { saved(r) }
        },
    );
    let mut s = seed(&app).await?;
    let start = "2027-01-08T18:30:00+01:00".parse::<Timestamp>()?.as_second();
    let window = Window {
        start,
        end: start + 9000,
    };
    assert_eq!(find_slots(&s, window).await?, Availability::Free);
    dinner(&app).await?;
    let draft_id: i64 = db::query!("SELECT id FROM drafts WHERE purpose='event'")
        .scalar()
        .await?
        .unwrap();
    let mut foreign = s;
    foreign.chat_id = -23;
    assert!(find_slots(&foreign, window).await.is_err());
    assert!(save_event(&foreign, draft_id).await.is_err());
    assert!(save_event(&s, draft_id + 1).await.is_err());
    s.update_id = db::query!("SELECT id FROM inbox WHERE actor_id={s.actor_id} ORDER BY id DESC LIMIT 1")
        .scalar()
        .await?
        .unwrap();
    assert!(
        save_event(&s, draft_id).await.is_err(),
        "a displayed button is not a tap"
    );
    let choice = button(&http, "Event only").await?;
    let both = button(&http, "Add both").await?;
    ask(
        &app,
        5,
        "Add lunch Friday 12:00 to 13:00.",
        json!([{"event":{"title":"Lunch","date":"2027-01-08","local_time":"12:00",
            "end_time":"13:00","checks":{"uncertain":[],"evidence":[]}}}]),
    )
    .await?;
    let other = button(&http, "Add 12:00").await?;
    post(&app, tap(6, "a", &both)).await;
    post(&app, tap(7, "a", &(other.0, choice.1.clone()))).await;
    post(&app, message(8, "a", "/help")).await;
    post(&app, tap(9, "a", &other)).await;
    post(&app, tap(10, "a", &choice)).await;
    let until = app::household::wall_now() + 60;
    for update in 6..=10 {
        let row = db::query!(
            "UPDATE inbox SET state='leased', attempts=1, lease_until={until}
             WHERE update_id={update} AND state='new' RETURNING id"
        )
        .update_returning()
        .await?
        .unwrap();
        s = scope("a", row.try_get("id")?, 1);
        s.inbox_attempt = Some(1);
        if update != 10 {
            assert!(
                save_event(&s, draft_id).await.is_err(),
                "unexpected confirmation from update {update}"
            );
        }
    }
    let mut stale = s;
    stale.actor_id = scope("b", s.update_id, 1).actor_id;
    assert!(save_event(&stale, draft_id).await.is_err());
    stale = s;
    stale.inbox_attempt = Some(2);
    assert!(save_event(&stale, draft_id).await.is_err());
    stale = s;
    stale.access_epoch += 1;
    assert!(save_event(&stale, draft_id).await.is_err());
    assert!(save_event(&s, draft_id + 1).await.is_err());
    assert_eq!(
        db::query!("SELECT count(*) FROM event_operations")
            .scalar::<i64>()
            .await?,
        Some(0)
    );
    http.assert_not_sent(|r| r.url().starts_with(EVENTS) && r.method() == "POST");
    let event = save_event(&s, draft_id).await?;
    assert_eq!((event.start_at, event.end_at), (window.start, window.end));
    assert_eq!(event.etag, "\"v1\"");
    assert_eq!(event.html_link, LINK);
    db::query!("UPDATE inbox SET state='done',payload=NULL,lease_until=NULL WHERE id={s.update_id}")
        .update()
        .await?;
    s.inbox_attempt = None;
    assert_eq!(save_event(&s, draft_id).await?.google_id, event.google_id);
    assert_eq!(
        http.sent()
            .iter()
            .filter(|r| r.url().starts_with(EVENTS) && r.method() == "POST")
            .count(),
        1
    );
    Ok(())
}

#[laravel::test(app=calendar_app)]
async fn checking_an_expired_cancellation_never_writes_until_confirmed_again(app: Application) -> Result<()> {
    use laravel::time::ToSpan;
    use std::sync::atomic::{AtomicUsize, Ordering};
    let deletes = Arc::new(AtomicUsize::new(0));
    let observed = deletes.clone();
    let remote = Mutex::new(Value::Null);
    let unavailable = AtomicUsize::new(0);
    let http = replies(100).with(CALENDAR, move |r: &client::Request| -> client::FakeHandler {
        let mut event = remote.lock().unwrap();
        if r.method() == "POST" {
            *event = saved(r);
        }
        if r.method() == "DELETE" {
            if observed.fetch_add(1, Ordering::Relaxed) == 0 {
                return client::failed_connection();
            }
            return 204.into();
        }
        if observed.load(Ordering::Relaxed) > 0 && unavailable.fetch_add(1, Ordering::Relaxed) < 4 {
            return 403.into();
        }
        if r.url().contains("events?") {
            return page(json!([])).into();
        }
        event.clone().into()
    });
    seed(&app).await?;
    dinner(&app).await?;
    choose(&app, &http, 5, "Event only").await?;
    ask(
        &app,
        6,
        "Cancel dinner",
        json!([
            {"event":{"title":"Dinner","change":"cancel","checks":{"uncertain":[],"evidence":[]}}}
        ]),
    )
    .await?;
    choose(&app, &http, 7, "Cancel event").await?;
    for seconds in [1, 2, 4] {
        app.travel(seconds.seconds());
        drain().await?;
    }
    button(&http, "Check booking").await?;
    app.travel(25.hours());
    post(&app, message(8, "b", "/calendar")).await;
    drain().await?;
    post(&app, tap(9, "b", &button(&http, "Check booking").await?)).await;
    drain().await?;
    assert_eq!(deletes.load(Ordering::Relaxed), 1);
    assert!(last(&http)["text"].as_str().unwrap().contains("18:30–21:00"));
    choose(&app, &http, 10, "Cancel event").await?;
    assert_eq!(deletes.load(Ordering::Relaxed), 2);
    assert_eq!(
        db::query!("SELECT count(*) FROM events WHERE status='cancelled'")
            .scalar::<i64>()
            .await?,
        Some(1)
    );
    Ok(())
}

#[laravel::test(app=calendar_app)]
async fn uncertain_date_and_end_on_a_move_must_both_be_resolved(app: Application) -> Result<()> {
    let remote = Mutex::new(Value::Null);
    let http = replies(100).with(CALENDAR, move |r: &client::Request| {
        if r.url().contains("events?") {
            return page(json!([]));
        }
        let mut event = remote.lock().unwrap();
        if r.method() == "POST" {
            *event = saved(r);
        }
        event.clone()
    });
    seed(&app).await?;
    dinner(&app).await?;
    choose(&app, &http, 5, "Event only").await?;
    ask(
        &app,
        6,
        "Move dinner to seven on Friday or Saturday, ending at nine or ten",
        json!([
            {"event":{"title":"Dinner","change":"move","date":"2027-01-08","local_time":"19:00","end_time":"21:00",
                "checks":{"uncertain":["date","end_time"],"evidence":[]}}}
        ]),
    )
    .await?;
    assert!(last(&http)["text"].as_str().unwrap().contains("date"));
    send(&app, 7, "2027-01-09", 103).await;
    drain().await?;
    assert!(last(&http)["text"].as_str().unwrap().contains("end?"));
    assert!(last(&http)["reply_markup"].is_null());
    send(&app, 8, "22:00", 104).await;
    drain().await?;
    let preview = last(&http);
    assert!(preview["text"].as_str().unwrap().contains("9 January 2027 19:00–22:00"));
    button(&http, "Move event").await?;
    http.assert_not_sent(|r| r.method() == "PATCH");
    Ok(())
}

#[laravel::test(app=calendar_app)]
async fn cancellation_tombstone_cannot_claim_a_different_operation(app: Application) -> Result<()> {
    let remote = Mutex::new(Value::Null);
    let http = replies(100).with(CALENDAR, move |r: &client::Request| {
        let mut event = remote.lock().unwrap();
        if r.method() == "POST" {
            *event = saved(r);
        }
        if r.method() == "DELETE" {
            event["status"] = json!("cancelled");
            event["extendedProperties"]["private"]["huisieOperation"] = json!("unrelated");
        }
        if r.url().contains("events?") {
            return page(json!([]));
        }
        event.clone()
    });
    seed(&app).await?;
    dinner(&app).await?;
    choose(&app, &http, 5, "Add both").await?;
    ask(
        &app,
        6,
        "Cancel dinner",
        json!([
            {"event":{"title":"Dinner","change":"cancel","checks":{"uncertain":[],"evidence":[]}}}
        ]),
    )
    .await?;
    choose(&app, &http, 7, "Cancel event").await?;
    assert_eq!(
        db::query!(
            "SELECT count(*) FROM events e JOIN reminders r ON e.chat_id=r.chat_id AND e.id=r.event_id
            WHERE e.status='active' AND r.status='pending' AND e.reminder_request IS NULL"
        )
        .scalar::<i64>()
        .await?,
        Some(1)
    );
    assert!(!last(&http)["text"].as_str().unwrap().contains("Event cancelled"));
    Ok(())
}

#[laravel::test(app=calendar_app)]
async fn duplicate_after_insert_accepts_only_the_returned_google_times(app: Application) -> Result<()> {
    let remote = Mutex::new(Value::Null);
    let http = replies(100).with(CALENDAR, move |r: &client::Request| -> client::FakeHandler {
        if r.method() == "POST" {
            let mut event = remote.lock().unwrap();
            *event = saved(r);
            event["end"]["dateTime"] = json!("2027-01-08T20:45:00+01:00");
            return 409.into();
        }
        if r.url().contains("events?") {
            return page(json!([])).into();
        }
        remote.lock().unwrap().clone().into()
    });
    seed(&app).await?;
    dinner(&app).await?;
    choose(&app, &http, 5, "Event only").await?;
    let expected = "2027-01-08T20:45:00+01:00".parse::<Timestamp>()?.as_second();
    assert_eq!(
        db::query!("SELECT end_at FROM events").scalar::<i64>().await?,
        Some(expected)
    );
    assert!(last(&http)["text"].as_str().unwrap().contains("18:30–20:45"));
    Ok(())
}

#[laravel::test(app=calendar_app)]
async fn confirmed_absence_after_recovery_requires_a_new_tap_but_keeps_the_google_id(app: Application) -> Result<()> {
    use laravel::time::ToSpan;
    use std::sync::atomic::{AtomicUsize, Ordering};
    let hidden = AtomicUsize::new(0);
    let http = replies(100).with(CALENDAR, move |r: &client::Request| -> client::FakeHandler {
        if r.method() == "POST" {
            if hidden.load(Ordering::Relaxed) == 0 {
                return client::failed_connection();
            }
            return saved(r).into();
        }
        if r.url().contains("events?") {
            return page(json!([])).into();
        }
        if hidden.fetch_add(1, Ordering::Relaxed) < 4 {
            return 503.into();
        }
        404.into()
    });
    seed(&app).await?;
    dinner(&app).await?;
    choose(&app, &http, 5, "Event only").await?;
    for seconds in [1, 2, 4] {
        app.travel(seconds.seconds());
        drain().await?;
    }
    choose(&app, &http, 6, "Check booking").await?;
    let ids = || {
        http.sent()
            .into_iter()
            .filter(|r| r.url() == EVENTS && r.method() == "POST")
            .map(|r| r.data()["id"].clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(ids().len(), 1);
    choose(&app, &http, 7, "Add 18:30").await?;
    let ids = ids();
    assert_eq!(ids.len(), 2);
    assert_eq!(ids[0], ids[1]);
    assert!(last(&http)["text"].as_str().unwrap().contains(LINK));
    Ok(())
}

#[laravel::test(app=calendar_app)]
async fn unrelated_reminders_keep_their_own_preview(app: Application) -> Result<()> {
    let http = replies(100).with(
        CALENDAR,
        |r: &client::Request| {
            if r.method() == "GET" { page(json!([])) } else { saved(r) }
        },
    );
    seed(&app).await?;
    for (id, day, link) in [
        (4, "2027-01-09", None),
        (5, "2027-01-07", None),
        (6, "2027-01-07", Some("Lunch")),
    ] {
        ask(
            &app,
            id,
            "Remind me to call Mum. Also add dinner Friday 18:30 to 21:00.",
            json!([
                {"reminder":{"purpose":"call Mum","for_event":link,"date":day,"local_time":"17:00","recipients":"me",
                             "checks":{"uncertain":[],"evidence":[]}}},
                {"event":{"title":"Dinner","date":"2027-01-08","local_time":"18:30","end_time":"21:00",
                          "checks":{"uncertain":[],"evidence":[]}}}
            ]),
        )
        .await?;
        button(&http, "Add 18:30").await?;
        assert!(!last(&http).to_string().contains("Add both"));
    }
    choose(&app, &http, 7, "Add 18:30").await?;
    assert_eq!(
        db::query!(
            "SELECT count(*) FROM drafts WHERE purpose IN ('intake','reminder') AND status='pending' AND payload LIKE '%call Mum%'"
        )
        .scalar::<i64>()
        .await?,
        Some(3)
    );
    assert_eq!(
        db::query!("SELECT count(*) FROM events WHERE reminder_request IS NULL")
            .scalar::<i64>()
            .await?,
        Some(1)
    );
    Ok(())
}

#[laravel::test(app=calendar_app)]
async fn invalid_calendar_details_leave_the_expense_preview_intact(app: Application) -> Result<()> {
    let http = replies(100);
    seed(&app).await?;
    ask(
        &app,
        4,
        "Dinner Friday 18:30 to 21:00. I paid €10.00 for groceries.",
        json!([
            {"event":{"title":"Dinner","notes":"private\nnotes","date":"2027-01-08","local_time":"18:30",
                      "end_time":"21:00","checks":{"uncertain":[],"evidence":[]}}},
            {"expense":{"amount":1000,"category":"groceries","checks":{"uncertain":[],"evidence":[]}}}
        ]),
    )
    .await?;
    button(&http, "Confirm purchase").await?;
    http.assert_sent(|r| r.data()["text"].as_str().is_some_and(|s| s.contains("single line")));
    http.assert_not_sent(|r| r.url().starts_with(EVENTS) || r.data().to_string().contains("private"));
    assert_eq!(
        db::query!("SELECT count(*) FROM event_operations")
            .scalar::<i64>()
            .await?,
        Some(0)
    );
    assert_eq!(
        db::query!("SELECT count(*) FROM expenses").scalar::<i64>().await?,
        Some(1)
    );
    Ok(())
}

#[laravel::test(app=calendar_app)]
async fn malformed_linked_reminder_does_not_remove_the_event(app: Application) -> Result<()> {
    let http = replies(100).with(CALENDAR, page(json!([])));
    seed(&app).await?;
    ask(
        &app,
        4,
        "Remind me to shop before dinner. Dinner Friday 18:30 to 21:00.",
        json!([
            {"reminder":{"purpose":"private\nnotes","for_event":"Dinner","date":"2027-01-07","recipients":"me",
                         "checks":{"uncertain":[],"evidence":[]}}},
            {"event":{"title":"Dinner","date":"2027-01-08","local_time":"18:30","end_time":"21:00",
                      "checks":{"uncertain":[],"evidence":[]}}}
        ]),
    )
    .await?;
    button(&http, "Add 18:30").await?;
    http.assert_sent(|r| r.data()["text"].as_str().is_some_and(|s| s.contains("single line")));
    http.assert_not_sent(|r| r.data().to_string().contains("private"));
    Ok(())
}

#[laravel::test(app=calendar_app)]
async fn a_full_holiday_window_checks_private_busy_time_and_does_not_guess_on_failure(app: Application) -> Result<()> {
    let protected = "Private appointment";
    let count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let _http = replies(100).with(CALENDAR, move |r: &client::Request| {
        assert_eq!(r.method(), "GET");
        assert!(!db::in_transaction().unwrap());
        let fields = list_fields(r);
        assert!(fields.contains("transparency") && !fields.contains("summary"));
        match count.fetch_add(1, std::sync::atomic::Ordering::SeqCst) {
            0 => page(json!([
                {"id":"private","status":"confirmed","visibility":"private","summary":protected,
                    "start":{"dateTime":"2027-05-10T12:00:00+02:00"},"end":{"dateTime":"2027-05-10T13:00:00+02:00"}},
                {"id":"optional","status":"confirmed","transparency":"transparent",
                    "start":{"date":"2027-05-16"},"end":{"date":"2027-05-19"}}
            ])),
            1 => page(json!([])),
            _ => json!({"error":"access denied"}),
        }
    });
    proofs(&app).await?;
    drain().await?;
    let session = authkit::session(&app, "a").await;
    for expected in [
        "2027-05-10. 2027-05-15 to 2027-05-22",
        "No clash found",
        "Dates unknown",
    ] {
        let res = app
            .post("/plan/previews")
            .with_session(session.clone())
            .json(json!({"request":{"action":"dates","start":"2027-05-08","end":"2027-05-15"}}))
            .await;
        res.assert_ok();
        let reply = res.json()["availability"].as_str().unwrap().to_string();
        assert!(reply.contains(expected) && !reply.contains(protected), "{reply}");
    }
    Ok(())
}
