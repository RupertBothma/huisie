pub mod support;

use app::household::{
    goals::{read_goals, simulate},
    intake::{Intake, IntakeAgent},
};
use laravel::{Result, ai::Agent, db, http::client, testing::prelude::*};
use serde_json::{Value, json};
use support::{ledger::*, *};

type Key = (i64, String);

use support::ledger::seed_goals as setup;

async fn ask(app: &Application, id: i64, actor: &str, to: i64, text: &str, mut request: Value) -> Result<()> {
    request.as_object_mut().unwrap().values_mut().next().unwrap()["checks"] = json!({"uncertain":[],"evidence":[]});
    let intake: Intake = serde_json::from_value(json!({"requests":[request]}))?;
    let _model = IntakeAgent::fake().reply(intake).prevent_stray_prompts();
    let mut update = message(id, actor, text);
    update["message"]["reply_to_message"] = bot_message(to);
    post(app, update).await;
    drain().await
}

async fn start(app: &Application, id: i64) -> Result<()> {
    ask(
        app,
        id,
        "a",
        80,
        cases()["goals"]["a"].as_str().unwrap(),
        json!({"scenario":{"purpose":"Efteling","amount":45000,"date":"2027-02-28"}}),
    )
    .await
}

async fn press(app: &Application, id: i64, actor: &str, key: &Key) -> Result<()> {
    post(app, tap(id, actor, key)).await;
    drain().await
}

fn contains(http: &client::HttpFake, values: &[&str]) {
    let reply = last(http);
    let text = reply["text"].as_str().unwrap();
    for phrase in values {
        assert!(text.contains(phrase), "missing {phrase} in {text}");
    }
}

#[laravel::test(app = household)]
async fn march_or_april(app: Application) -> Result<()> {
    let _http = replies(100);
    let s = setup(&app).await?;
    let goals = read_goals(&s, "2027-01").await?;
    let actual = goals[0].actual;
    let march = simulate(&goals, 45000, 2, goals[0].capacity)?;
    let april = simulate(&goals, 45000, 3, goals[0].capacity)?;
    assert_eq!(march.monthly, [15000, 5000, 10000]);
    assert_eq!(april.monthly, [10000, 10000, 10000]);
    assert_eq!((march.cape_town_gap, actual), (10000, 15000));
    for (plan, choice) in [(march, "march"), (april, "april")] {
        assert_eq!(json!(plan.funded_by), cases()["goals"][choice]["funded_by"]);
        assert_eq!(plan.projected, 45000);
        for rates in plan.allocations {
            assert_eq!(rates.iter().sum::<i64>(), 30000);
            assert_eq!(rates[2], 10000);
        }
    }
    let odd = simulate(&goals, 45001, 3, 30000)?;
    assert_eq!(
        odd.allocations.iter().map(|m| m[0]).collect::<Vec<_>>(),
        [10001, 10000, 10000]
    );
    assert_eq!(odd.projected, 45001);
    let short = simulate(&goals, 65000, 2, 30000)?;
    assert_eq!(
        (short.shortfall, short.projected, short.funded_by),
        (10000, 55000, None)
    );
    assert!(simulate(&goals, 45000, 0, 30000).is_err());
    Ok(())
}

#[laravel::test(app = household)]
async fn revert_after_february(app: Application) -> Result<()> {
    let http = replies(100);
    let s = setup(&app).await?;
    start(&app, 4).await?;
    contains(&http, &["€450", "Efteling"]);
    press(&app, 5, "a", &button(&http, "Choose March").await?).await?;
    contains(
        &http,
        &["Awaiting approval", "January", "February", "€50", "€150", "€100"],
    );
    let approve = button(&http, "Approve").await?;
    press(&app, 6, "a", &approve).await?;
    press(&app, 7, "a", &approve).await?;
    contains(&http, &["1 of 2 approved"]);
    assert_eq!(read_goals(&s, "2027-01").await?[1].monthly, 10000);
    press(&app, 8, "b", &approve).await?;
    contains(&http, &["Applied", "March", "Cape Town"]);
    for month in ["2027-01", "2027-02"] {
        let goals = read_goals(&s, month).await?;
        assert_eq!(
            goals.iter().map(|g| g.monthly).collect::<Vec<_>>(),
            [15000, 5000, 10000]
        );
        assert_eq!(goals[0].actual, 15000);
    }
    let cape_town_march = read_goals(&s, "2027-03").await?[1].monthly;
    assert_eq!(cape_town_march, 10000);
    assert_eq!(
        db::query!("SELECT source_message_id FROM notes WHERE approved_decision_id IS NOT NULL")
            .scalar::<Option<i64>>()
            .await?,
        Some(Some(4))
    );
    assert_eq!(check(&s, "initial").await?.revision, 1);
    Ok(())
}

fn calendar_app() -> Application {
    configured().with_env("GOOGLE_CALENDAR_ID", "family").create()
}

const CALENDAR: &str = "http://127.0.0.1:1/calendar/v3/calendars/family/events*";
const LINK: &str = "https://calendar.google.com/calendar/event?eid=talk";

async fn meeting(app: &Application, http: &client::HttpFake) -> Result<()> {
    start(app, 4).await?;
    let first = button(http, "Choose March").await?;
    ask(
        app,
        5,
        "b",
        first.0,
        cases()["goals"]["b"].as_str().unwrap(),
        json!({
            "event":{"title":"Discuss savings","date":"2027-01-03","local_time":"10:00","end_time":"10:20"}
        }),
    )
    .await
}

#[laravel::test(app = calendar_app)]
async fn linked_meeting_is_independent(app: Application) -> Result<()> {
    let busy = cases()["seed"]["busy"][0].clone();
    let http = replies(100).with(CALENDAR, move |request: &client::Request| {
        if request.method() == "POST" {
            let mut event = request.data().clone();
            event["htmlLink"] = json!(LINK);
            event["etag"] = json!("\"v1\"");
            event["status"] = json!("confirmed");
            return event;
        }
        json!({"accessRole":"writer","items":[{"id":"other","status":"confirmed",
            "start":{"dateTime":busy[0]},"end":{"dateTime":busy[1]}}],"nextSyncToken":"fixture"})
    });
    let s = setup(&app).await?;
    meeting(&app, &http).await?;
    let add = button(&http, "Add 11:30").await?;
    button(&http, "Find another time").await?;
    button(&http, "Review savings").await?;
    contains(&http, &["busy", "11:30–11:50", "Cape Town", "€100", "Emergency"]);
    ask(
        &app,
        6,
        "a",
        add.0,
        cases()["goals"]["follow_up"].as_str().unwrap(),
        json!({"scenario":{"purpose":"Efteling","date":"2027-03-31"}}),
    )
    .await?;
    assert_eq!(
        db::query!("SELECT count(*) FROM event_operations")
            .scalar::<i64>()
            .await?,
        Some(0)
    );
    let add = button(&http, "Add 11:30").await?;
    press(&app, 7, "a", &add).await?;
    press(&app, 8, "b", &add).await?;
    contains(
        &http,
        &[
            LINK,
            "Sunday 3 January",
            "28 February",
            "31 March",
            "€300",
            "€150",
            "€50",
            "€100",
            "deposits",
        ],
    );
    button(&http, "Choose March").await?;
    button(&http, "Choose April").await?;
    let discuss = button(&http, "Keep discussing").await?;
    press(&app, 9, "a", &discuss).await?;
    assert_eq!(
        db::query!("SELECT count(*) FROM events").scalar::<i64>().await?,
        Some(1)
    );
    assert_eq!(
        db::query!("SELECT count(*) FROM proposals").scalar::<i64>().await?,
        Some(0)
    );
    assert_eq!(read_goals(&s, "2027-01").await?[0].monthly, 10000);
    Ok(())
}

#[laravel::test(app = calendar_app)]
async fn outage_keeps_savings(app: Application) -> Result<()> {
    let http = replies(100).with(CALENDAR, 503);
    setup(&app).await?;
    meeting(&app, &http).await?;
    contains(&http, &["Calendar", "unknown", "Cape Town", "€100"]);
    assert!(!last(&http).to_string().contains("Add 11:30"));
    press(&app, 6, "b", &button(&http, "Review savings").await?).await?;
    contains(&http, &["28 February", "31 March"]);
    button(&http, "Choose April").await?;
    Ok(())
}

async fn deposit(app: &Application, http: &client::HttpFake, id: i64, euros: i64) -> Result<Key> {
    ask(
        app,
        id,
        "b",
        80,
        &format!("I deposited €{euros} for Efteling."),
        json!({
            "deposit":{"name":"Efteling","amount":euros*100}
        }),
    )
    .await?;
    button(http, "Confirm deposit").await
}

#[laravel::test(app = household)]
async fn one_deposit_one_new_version_and_edit(app: Application) -> Result<()> {
    let http = replies(100);
    let s = setup(&app).await?;
    start(&app, 4).await?;
    press(&app, 5, "a", &button(&http, "Choose March").await?).await?;
    let old = button(&http, "Approve").await?;
    press(&app, 6, "a", &old).await?;
    buy(&app, &http, 7, 1000, false).await?;
    assert_eq!(
        db::query!("SELECT count(*) FROM proposals").scalar::<i64>().await?,
        Some(1)
    );
    let key = deposit(&app, &http, 9, 10).await?;
    press(&app, 10, "a", &key).await?;
    press(&app, 11, "b", &key).await?;
    contains(&http, &["Both partners must approve again", "€160", "€145"]);
    let edit = button(&http, "Edit amount").await?;
    let fresh = button(&http, "Approve").await?;
    assert_eq!(
        db::query!("SELECT count(*) FROM proposals").scalar::<i64>().await?,
        Some(2)
    );
    assert_eq!(read_goals(&s, "2027-01").await?[0].actual, 16000);
    press(&app, 12, "b", &old).await?;
    press(&app, 13, "a", &fresh).await?;
    press(&app, 14, "b", &edit).await?;
    let prompt = db::query!("SELECT max(provider_ref) FROM effects")
        .scalar::<i64>()
        .await?
        .unwrap();
    send(&app, 15, "€460", prompt).await;
    drain().await?;
    contains(&http, &["Both partners must approve again", "€460", "€150"]);
    let final_vote = button(&http, "Approve").await?;
    press(&app, 16, "a", &fresh).await?;
    press(&app, 17, "b", &final_vote).await?;
    assert_eq!(read_goals(&s, "2027-01").await?[0].monthly, 10000);
    press(&app, 18, "a", &final_vote).await?;
    assert_eq!(read_goals(&s, "2027-01").await?[0].monthly, 15000);
    assert_eq!(
        db::query!("SELECT version FROM decisions").scalar::<i64>().await?,
        Some(3)
    );
    Ok(())
}

#[laravel::test(app = household)]
async fn answer_why_and_actuals_then_propose_next_deposit(app: Application) -> Result<()> {
    let http = replies(100);
    let s = setup(&app).await?;
    start(&app, 4).await?;
    press(&app, 5, "a", &button(&http, "Choose March").await?).await?;
    let approve = button(&http, "Approve").await?;
    press(&app, 6, "a", &approve).await?;
    press(&app, 7, "b", &approve).await?;
    ask(
        &app,
        8,
        "b",
        80,
        cases()["goals"]["why"].as_str().unwrap(),
        json!({"why":{"terms":["Cape Town"]}}),
    )
    .await?;
    contains(
        &http,
        &[
            "Partner A",
            "Partner B",
            "2 January 2027",
            "Efteling",
            "January",
            "February",
            "March",
            "€50",
            "€100",
            "Emergency",
        ],
    );
    let decision = button(&http, "Open shared decision").await?;
    let actual = button(&http, "Check actual deposits").await?;
    press(&app, 9, "b", &actual).await?;
    contains(&http, &["€150", "Efteling"]);
    assert!(!last(&http).to_string().contains("next €100"));
    let key = deposit(&app, &http, 10, 300).await?;
    press(&app, 11, "a", &key).await?;
    contains(&http, &["€450", "next €100"]);
    let direct = button(&http, "Direct to Cape Town").await?;
    press(&app, 12, "b", &decision).await?;
    contains(
        &http,
        &[
            "Shared decision",
            "2 January 2027",
            "Partner A",
            "Partner B",
            "January",
            "February",
            "€50",
            "€100",
        ],
    );
    press(&app, 13, "a", &actual).await?;
    contains(&http, &["€450", "next €100"]);
    press(&app, 14, "a", &direct).await?;
    contains(&http, &["Awaiting approval", "€100", "Cape Town"]);
    let approve = button(&http, "Approve").await?;
    press(&app, 15, "b", &approve).await?;
    assert_eq!(read_goals(&s, "2027-03").await?[1].monthly, 10000);
    press(&app, 16, "a", &approve).await?;
    assert_eq!(read_goals(&s, "2027-03").await?[1].monthly, 20000);
    assert_eq!(read_goals(&s, "2027-02").await?[0].monthly, 15000);
    press(&app, 17, "a", &actual).await?;
    contains(&http, &["€450"]);
    assert!(!last(&http).to_string().contains("next €100"));
    Ok(())
}

#[laravel::test(app = household)]
async fn ideas_and_funded_changes(app: Application) -> Result<()> {
    let http = replies(100);
    let s = setup(&app).await?;
    ask(
        &app,
        4,
        "a",
        80,
        "Save a bike idea for €200.",
        json!({"goal":{
            "operation":"save","name":"Bike","amount":20000,"priority":4,"owner":"partner",
            "date":"2027-06-30","next_task":"Compare bikes","review_date":"2027-03-01"
        }}),
    )
    .await?;
    contains(
        &http,
        &["Bike", "€200", "Compare bikes", "2027-06-30", "2027-03-01", "Partner B"],
    );
    assert_eq!(read_goals(&s, "2027-01").await?.len(), 3);
    press(&app, 5, "b", &button(&http, "Save idea").await?).await?;
    let goals = read_goals(&s, "2027-01").await?;
    assert_eq!(
        (goals.len(), goals[3].monthly, goals[3].status.as_str()),
        (4, 0, "idea")
    );
    ask(
        &app,
        6,
        "a",
        80,
        "Pause Emergency fund",
        json!({"goal":{"operation":"pause","name":"Emergency fund"}}),
    )
    .await?;
    contains(&http, &["protected"]);
    assert!(!last(&http).to_string().contains("Approve"));
    for (id, operation, name, amount, priority) in [
        (7, "pause", "Cape Town", None, None),
        (10, "resume", "Cape Town", None, None),
        (13, "reprioritise", "Cape Town", None, Some(5)),
        (16, "pause", "Cape Town", None, None),
        (19, "add", "Bike", Some(5000), None),
    ] {
        ask(
            &app,
            id,
            "a",
            80,
            &format!("{operation} {name} {}", if amount.is_some() { "€50" } else { "" }),
            json!({"goal":{"operation":operation,"name":name,"amount":amount,"priority":priority}}),
        )
        .await?;
        contains(&http, &["Awaiting approval", "Cape Town", "Emergency", "Efteling"]);
        contains(
            &http,
            &[match operation {
                "pause" => "active → paused",
                "resume" => "paused → active",
                "reprioritise" => "priority 2 → 5",
                "add" => "idea → active",
                _ => unreachable!(),
            }],
        );
        let key = button(&http, "Approve").await?;
        press(&app, id + 1, "a", &key).await?;
        contains(&http, &["1 of 2 approved"]);
        press(&app, id + 2, "b", &key).await?;
        contains(&http, &["Applied"]);
    }
    let goals = read_goals(&s, "2027-01").await?;
    assert_eq!(goals.iter().find(|g| g.name == "Bike").unwrap().monthly, 5000);
    assert_eq!(goals.iter().find(|g| g.name == "Cape Town").unwrap().priority, 5);
    assert_eq!(
        goals.iter().find(|g| g.name == "Emergency fund").unwrap().monthly,
        10000
    );
    Ok(())
}

#[laravel::test(app = household)]
async fn cross_month_rebases_only_remaining_periods(app: Application) -> Result<()> {
    let http = replies(100);
    let s = setup(&app).await?;
    app.travel_to("2027-01-31T23:59:45+01:00".parse::<laravel::time::Timestamp>()?);
    start(&app, 4).await?;
    press(&app, 5, "a", &button(&http, "Choose April").await?).await?;
    let old = button(&http, "Approve").await?;
    press(&app, 6, "a", &old).await?;
    app.travel_to("2027-02-01T00:00:15+01:00".parse::<laravel::time::Timestamp>()?);
    press(&app, 7, "b", &old).await?;
    contains(
        &http,
        &["Both partners must approve again", "February–March", "€150", "April"],
    );
    assert_eq!(
        db::query!("SELECT period FROM proposals WHERE status='open'")
            .scalar::<String>()
            .await?
            .as_deref(),
        Some("2027-02")
    );
    let fresh = button(&http, "Approve").await?;
    press(&app, 8, "a", &fresh).await?;
    press(&app, 9, "b", &fresh).await?;
    assert_eq!(read_goals(&s, "2027-01").await?[1].monthly, 10000);
    assert_eq!(read_goals(&s, "2027-02").await?[1].monthly, 5000);
    assert_eq!(read_goals(&s, "2027-04").await?[1].monthly, 10000);
    Ok(())
}

#[laravel::test(app = calendar_app)]
async fn another_time_preserves_the_discussion(app: Application) -> Result<()> {
    let busy = cases()["seed"]["busy"][0].clone();
    let http = replies(100).with(CALENDAR, move |request: &client::Request| {
        assert_eq!(request.method(), "GET");
        json!({"accessRole":"writer","items":[{"id":"other","status":"confirmed",
            "start":{"dateTime":busy[0]},"end":{"dateTime":busy[1]}}],"nextSyncToken":"fixture"})
    });
    setup(&app).await?;
    meeting(&app, &http).await?;
    let old = button(&http, "Add 11:30").await?;
    press(&app, 6, "a", &button(&http, "Find another time").await?).await?;
    contains(&http, &["11:50–12:10", "Efteling", "Cape Town"]);
    button(&http, "Add 11:50").await?;
    button(&http, "Review savings").await?;
    press(&app, 7, "b", &old).await?;
    assert_eq!(
        db::query!("SELECT count(*) FROM events").scalar::<i64>().await?,
        Some(0)
    );
    Ok(())
}

fn available_calendar() -> client::HttpFake {
    replies(100).with(CALENDAR, |request: &client::Request| {
        if request.method() == "POST" {
            let mut event = request.data().clone();
            event["htmlLink"] = json!(LINK);
            event["etag"] = json!("\"v1\"");
            event["status"] = json!("confirmed");
            return event;
        }
        json!({"accessRole":"writer","items":[],"nextSyncToken":"fixture"})
    })
}

#[laravel::test(app = calendar_app)]
async fn replies_use_the_selected_inquiry_and_original_price(app: Application) -> Result<()> {
    let http = available_calendar();
    setup(&app).await?;
    start(&app, 4).await?;
    let original = button(&http, "Choose March").await?;
    ask(
        &app,
        5,
        "a",
        80,
        "Can we save €470 for Efteling by February?",
        json!({
        "scenario":{"purpose":"Efteling","amount":47000,"date":"2027-02-28"}}),
    )
    .await?;
    contains(&http, &["€470"]);
    ask(
        &app,
        6,
        "b",
        original.0,
        cases()["goals"]["b"].as_str().unwrap(),
        json!({
            "event":{"title":"Discuss savings","date":"2027-01-03","local_time":"10:00","end_time":"10:20"}
        }),
    )
    .await?;
    contains(&http, &["€450"]);
    let add = button(&http, "Add 10:00").await?;
    ask(
        &app,
        7,
        "a",
        add.0,
        "What about €460 in April?",
        json!({
        "scenario":{"purpose":"Efteling","amount":46000,"date":"2027-03-31"}}),
    )
    .await?;
    contains(&http, &["€460"]);
    press(&app, 8, "b", &button(&http, "Add 10:00").await?).await?;
    contains(&http, &["€460", LINK]);
    press(&app, 9, "b", &button(&http, "Choose March").await?).await?;
    let approve = button(&http, "Approve").await?;
    press(&app, 10, "a", &approve).await?;
    press(&app, 11, "b", &approve).await?;
    assert_eq!(
        db::query!("SELECT source_message_id FROM notes WHERE approved_decision_id IS NOT NULL")
            .scalar::<Option<i64>>()
            .await?,
        Some(Some(7))
    );
    Ok(())
}

#[laravel::test(app = household)]
async fn direct_funding_waits_for_capacity_and_both_votes(app: Application) -> Result<()> {
    let http = replies(100);
    let s = setup(&app).await?;
    ask(
        &app,
        4,
        "a",
        80,
        "Add a bike fund at €50 a month",
        json!({
            "goal":{"name":"Bike","operation":"add","amount":5000,"priority":4,"owner":"partner",
            "date":"2027-06-30","next_task":"Compare bikes","review_date":"2027-03-01"}
        }),
    )
    .await?;
    contains(
        &http,
        &["€50 monthly shortfall", "Bike", "Partner B", "€300", "Compare bikes"],
    );
    assert!(!last(&http).to_string().contains("Approve"));
    assert_eq!(read_goals(&s, "2027-01").await?.len(), 3);
    ask(
        &app,
        5,
        "a",
        80,
        "Pause Cape Town",
        json!({"goal":{"operation":"pause","name":"Cape Town"}}),
    )
    .await?;
    let pause = button(&http, "Approve").await?;
    press(&app, 6, "a", &pause).await?;
    press(&app, 7, "b", &pause).await?;
    contains(&http, &["Bike", "€50", "Both partners must approve again"]);
    let add = button(&http, "Approve").await?;
    press(&app, 8, "b", &add).await?;
    assert_eq!(read_goals(&s, "2027-01").await?.len(), 3);
    press(&app, 9, "a", &add).await?;
    let goals = read_goals(&s, "2027-01").await?;
    let bike = goals.iter().find(|g| g.name == "Bike").unwrap();
    assert_eq!(
        (bike.status.as_str(), bike.monthly, bike.owner.as_deref()),
        ("active", 5000, Some("Partner B"))
    );
    Ok(())
}

#[laravel::test(app = household)]
async fn choosing_after_a_pause_reports_the_missing_plan(app: Application) -> Result<()> {
    let http = replies(100);
    setup(&app).await?;
    start(&app, 4).await?;
    let march = button(&http, "Choose March").await?;
    ask(
        &app,
        5,
        "a",
        80,
        "Pause Cape Town",
        json!({"goal":{"operation":"pause","name":"Cape Town"}}),
    )
    .await?;
    let pause = button(&http, "Approve").await?;
    press(&app, 6, "a", &pause).await?;
    press(&app, 7, "b", &pause).await?;
    press(&app, 8, "a", &march).await?;
    contains(&http, &["need the current", "savings plan"]);
    app.assert_database_count("proposals", 1).await;
    app.assert_database_count("votes", 2).await;
    assert_eq!(
        db::query!("SELECT failures FROM inbox WHERE update_id=8 AND state='done'")
            .scalar::<i64>()
            .await?,
        Some(0)
    );
    Ok(())
}

#[laravel::test(app = household)]
async fn future_base_change_preserves_approved_override(app: Application) -> Result<()> {
    let http = replies(100);
    let s = setup(&app).await?;
    start(&app, 4).await?;
    press(&app, 5, "a", &button(&http, "Choose March").await?).await?;
    let march = button(&http, "Approve").await?;
    press(&app, 6, "a", &march).await?;
    press(&app, 7, "b", &march).await?;
    ask(
        &app,
        8,
        "a",
        80,
        "Pause Cape Town after the trip savings",
        json!({"goal":{"operation":"pause","name":"Cape Town"}}),
    )
    .await?;
    contains(&http, &["From March 2027", "active → paused"]);
    let pause = button(&http, "Approve").await?;
    press(&app, 9, "a", &pause).await?;
    press(&app, 10, "b", &pause).await?;
    assert_eq!(read_goals(&s, "2027-02").await?[1].monthly, 5000);
    assert_eq!(read_goals(&s, "2027-03").await?[1].monthly, 0);
    Ok(())
}

#[laravel::test(app = household)]
async fn grocery_hypothetical_cannot_become_a_trip_target(app: Application) -> Result<()> {
    let http = replies(100);
    setup(&app).await?;
    start(&app, 4).await?;
    let inquiry = button(&http, "Choose March").await?;
    ask(
        &app,
        5,
        "b",
        inquiry.0,
        "What if we reserve €30 for groceries?",
        json!({
            "scenario":{"purpose":"groceries","amount":3000}
        }),
    )
    .await?;
    contains(&http, &["groceries", "€30"]);
    assert!(!last(&http).to_string().contains("Efteling"));
    assert_eq!(
        db::query!("SELECT count(*) FROM proposals").scalar::<i64>().await?,
        Some(0)
    );
    Ok(())
}

async fn revised_meeting(app: &Application, http: &client::HttpFake) -> Result<()> {
    meeting(app, http).await?;
    let add = button(http, "Add 10:00").await?;
    ask(
        app,
        6,
        "a",
        add.0,
        "What about €460 in April?",
        json!({
            "scenario":{"purpose":"Efteling","amount":46000,"date":"2027-03-31"}
        }),
    )
    .await
}

#[laravel::test(app = calendar_app)]
async fn another_time_after_selection_keeps_the_calendar_controls(app: Application) -> Result<()> {
    let http = available_calendar();
    setup(&app).await?;
    revised_meeting(&app, &http).await?;
    let next = button(&http, "Find another time").await?;
    press(&app, 7, "b", &button(&http, "Choose March").await?).await?;
    press(&app, 8, "a", &next).await?;
    contains(&http, &["10:20–10:40"]);
    assert!(!last(&http).to_string().contains("€450"));
    press(&app, 9, "a", &button(&http, "Add 10:20").await?).await?;
    contains(&http, &[LINK]);
    Ok(())
}

#[laravel::test(app = calendar_app)]
async fn booking_after_selection_never_revives_the_original_target(app: Application) -> Result<()> {
    let http = available_calendar();
    let s = setup(&app).await?;
    revised_meeting(&app, &http).await?;
    let add = button(&http, "Add 10:00").await?;
    press(&app, 7, "b", &button(&http, "Choose March").await?).await?;
    contains(&http, &["€460", "Awaiting approval"]);
    let approve = button(&http, "Approve").await?;
    press(&app, 8, "a", &add).await?;
    contains(&http, &[LINK]);
    assert!(!last(&http).to_string().contains("€450"));
    assert!(!last(&http).to_string().contains("Choose March"));
    assert_eq!(db::query!("SELECT count(*) FROM votes").scalar::<i64>().await?, Some(0));
    press(&app, 9, "a", &approve).await?;
    press(&app, 10, "b", &approve).await?;
    assert_eq!(read_goals(&s, "2027-01").await?[0].target, Some(46000));
    Ok(())
}

#[laravel::test(app = household)]
async fn dated_grocery_scenario_does_not_inherit_the_trip(app: Application) -> Result<()> {
    let http = replies(100);
    setup(&app).await?;
    start(&app, 4).await?;
    let original = button(&http, "Choose March").await?;
    ask(
        &app,
        5,
        "b",
        original.0,
        "What about groceries by the end of January?",
        json!({
            "scenario":{"purpose":"groceries","date":"2027-01-31"}
        }),
    )
    .await?;
    contains(&http, &["groceries", "2027-01-31"]);
    assert!(!last(&http).to_string().contains("Efteling"));
    ask(
        &app,
        6,
        "b",
        original.0,
        cases()["goals"]["follow_up"].as_str().unwrap(),
        json!({
            "scenario":{"purpose":"","date":"2027-03-31"}
        }),
    )
    .await?;
    contains(&http, &["€450", "Efteling", "31 March"]);
    button(&http, "Choose April").await?;
    Ok(())
}

#[laravel::test(app = calendar_app)]
async fn event_does_not_swallow_an_unrelated_scenario(app: Application) -> Result<()> {
    let http = available_calendar();
    setup(&app).await?;
    start(&app, 4).await?;
    let original = button(&http, "Choose March").await?;
    let checks = json!({"uncertain":[],"evidence":[]});
    let intake: Intake = serde_json::from_value(json!({"requests":[
        {"event":{"title":"Discuss groceries","date":"2027-01-03","local_time":"10:00","end_time":"10:20","checks":checks}},
        {"scenario":{"purpose":"groceries","date":"2027-01-31","checks":checks}}
    ]}))?;
    let _model = IntakeAgent::fake().reply(intake).prevent_stray_prompts();
    send(
        &app,
        5,
        "Can we meet on Sunday at ten? What if we keep the grocery plan until January 31?",
        original.0,
    )
    .await;
    drain().await?;
    contains(&http, &["groceries", "2027-01-31"]);
    let sent = http.sent();
    let cards = sent
        .iter()
        .filter(|r| r.url().ends_with("/sendMessage"))
        .rev()
        .take(2)
        .map(|r| r.data().to_string())
        .collect::<Vec<_>>();
    assert!(cards.iter().any(|c| c.contains("Add 10:00")));
    assert!(!cards.iter().any(|c| c.contains("Efteling")));
    Ok(())
}
