pub mod support;

use app::household::{
    intake::{Intake, IntakeAgent},
    planning::{Edit, Profile, Rule, Stage},
    wall_now,
};
use laravel::{Result, ai::Agent, db, testing::prelude::*, time::Timestamp};
use serde_json::{Value, json};
use support::{ledger::*, *};

fn board_household() -> Application {
    authkit::configure(configured()).create()
}

async fn setup(app: &Application) -> Result<()> {
    app.travel_to("2027-01-02T10:00:00Z".parse::<Timestamp>()?);
    proofs(app).await?;
    drain().await?;
    Ok(())
}

async fn view(app: &Application) -> Value {
    let res = app
        .get("/plan/household")
        .with_session(authkit::session(app, "a").await)
        .await;
    res.assert_ok();
    res.json().clone()
}

async fn write(app: &Application, actor: &str, request: Value) -> Value {
    let revision = view(app).await["ledger"]["revision"].clone();
    let data = json!({"request_id":laravel::str::random(24),"revision":revision,"request":request});
    let res = app
        .post("/plan/actions")
        .with_session(authkit::session(app, actor).await)
        .json(data)
        .await;
    res.assert_ok();
    let value = res.json().clone();
    assert!(value["error"].is_null(), "{value}");
    value
}

fn start() -> Edit {
    Edit::Setup {
        profile: Profile {
            as_of: "2027-01-02".into(),
            balance: Some(50000),
            income: 200000,
            essentials: 110000,
            next_pay: Some("2027-01-25".into()),
            floor: 40000,
            cushion: 10000,
            limit: Some(14000),
            ..Profile::default()
        },
    }
}

async fn submit(app: &Application, edit: &Edit) -> Value {
    write(app, "a", json!({"action":"submit","edit":edit})).await;
    let review = view(app).await["reviews"][0].clone();
    assert_eq!(review["allowed"], true, "{review}");
    json!({"action":"vote","approve":true,"target":{"id":review["id"],"version":review["version"]}})
}

async fn agree(app: &Application, edit: &Edit) {
    let vote = submit(app, edit).await;
    write(app, "a", vote.clone()).await;
    let result = write(app, "b", vote).await;
    assert!(
        result["message"].as_str().unwrap().contains("Both approved"),
        "{result}"
    );
}

#[laravel::test(app=board_household)]
async fn telegram_cannot_grant_browser_access_and_stale_households_are_blocked(app: Application) -> Result<()> {
    let _http = replies(500);
    setup(&app).await?;
    app.get("/plan/household").await.assert_status(401);
    app.post("/plan/previews")
        .json(json!({"request":{"action":"check","amount":8000}}))
        .await
        .assert_status(401);
    app.post("/plan/devices").json(json!({})).await.assert_not_found();
    post(&app, message(4, "a", "/board retired")).await;
    drain().await?;
    app.post("/plan/session")
        .with_session(json!({"device":"retired"}))
        .json(json!({}))
        .await
        .assert_status(405);
    let a = authkit::session(&app, "a").await;
    let mut expired = a.clone();
    expired["workos"]["until"] = json!(wall_now());
    app.get("/plan/household")
        .with_session(expired)
        .await
        .assert_status(401);
    app.get("/plan/household").with_session(a.clone()).await.assert_ok();
    db::query!("UPDATE household SET access_epoch=access_epoch+1")
        .update()
        .await?;
    app.get("/plan/household").with_session(a).await.assert_status(403);
    Ok(())
}

#[laravel::test(app=board_household)]
async fn partner_names_are_private_and_follow_verified_accounts_across_devices(app: Application) -> Result<()> {
    let http = replies(100);
    setup(&app).await?;
    let sent = || http.sent().iter().filter(|r| r.url().ends_with("/sendMessage")).count();
    let welcome = sent();
    let names = json!({"a":"João","b":"Anne-Marie","version":0});
    let path = "/plan/household";
    app.put(path).json(names.clone()).await.assert_status(401);
    let initial = view(&app).await;
    assert_eq!(initial["partner"], "Partner A");
    for bad in [
        "",
        "  ",
        "aNNe-Marie",
        "Partner B",
        "<tag>",
        "Bad\nname",
        "a\u{202e}b",
        &"x".repeat(33),
    ] {
        app.put(path)
            .with_session(authkit::session(&app, "a").await)
            .json(json!({"a":bad,"b":"Anne-Marie","version":0}))
            .await
            .assert_status(422);
    }
    app.put(path)
        .with_session(authkit::session(&app, "b").await)
        .json(names.clone())
        .await
        .assert_ok()
        .assert_json_path("partner", "Anne-Marie")
        .assert_json_path("slot", "b");
    app.put(path)
        .with_session(authkit::session(&app, "a").await)
        .json(names)
        .await
        .assert_status(409);
    let board = view(&app).await;
    assert_eq!(board["names"], json!({"a":"João","b":"Anne-Marie","version":1}));
    assert_eq!(board["partner"], "João");
    assert_eq!(board["slot"], "a");
    assert_eq!(initial["ledger"]["revision"], board["ledger"]["revision"]);
    assert_eq!(sent(), welcome);
    app.get(path).await.assert_status(401);
    db::query!("UPDATE household SET partner_b=98765").update().await?;
    post(&app, message(4, "a", "/start")).await;
    assert_eq!(
        db::query!(
            "SELECT count(*) FROM household WHERE name_a='João' AND name_b='Partner B'
                    AND names_version=2 AND proof_a=0 AND proof_b=0"
        )
        .scalar::<i64>()
        .await?,
        Some(1)
    );
    app.put(path)
        .with_session(authkit::session(&app, "b").await)
        .json(json!({"a":"New","b":"Names","version":1}))
        .await
        .assert_forbidden();
    assert_eq!(
        db::query!("SELECT name_a FROM household")
            .scalar::<String>()
            .await?
            .as_deref(),
        Some("João")
    );
    Ok(())
}

#[laravel::test(app=board_household)]
async fn changing_names_leaves_ideas_cash_and_pending_approvals_intact(app: Application) -> Result<()> {
    let http = replies(100);
    setup(&app).await?;
    agree(&app, &start()).await;
    write(
        &app,
        "b",
        json!({"action":"save","entry":{"kind":"idea","name":"Partner A's bike","task":null}}),
    )
    .await;
    let vote = submit(
        &app,
        &Edit::Hold {
            name: "Books".into(),
            amount: 1200,
        },
    )
    .await;
    write(&app, "a", vote.clone()).await;
    let before = view(&app).await;
    let after = app
        .put("/plan/household")
        .with_session(authkit::session(&app, "a").await)
        .json(json!({"a":"Jo","b":"Sam","version":0}))
        .await;
    after.assert_ok();
    let renamed = after.json();
    assert_eq!(before["ledger"]["revision"], renamed["ledger"]["revision"]);
    assert_eq!(renamed["ledger"]["state"]["cards"][0]["owner"], "Sam");
    assert_eq!(
        renamed["ledger"]["state"]["cards"][0]["rule"]["name"],
        "Partner A's bike"
    );
    assert_eq!(renamed["ledger"]["checked_by"], "Jo");
    assert!(
        renamed["reviews"][0]["message"]
            .as_str()
            .unwrap()
            .contains("Last check · Jo ·")
    );
    assert_eq!(renamed["reviews"][0]["votes"], 1);
    write(&app, "b", vote).await;
    let board = view(&app).await;
    assert_eq!(board["available"], 12800);
    assert!(
        board["history"][0]["text"]
            .as_str()
            .unwrap()
            .contains("Approved by Jo and Sam")
    );
    drain().await?;
    post(&app, message(4, "a", "/board")).await;
    drain().await?;
    let reply = last(&http);
    let text = reply["text"].as_str().unwrap();
    assert!(
        text.contains("Jo") && text.contains("Sam") && text.contains("/plan"),
        "{text}"
    );
    Ok(())
}

#[laravel::test(app=board_household)]
async fn setup_and_votes_cross_telegram_and_board_and_keep_an_audit_trail(app: Application) -> Result<()> {
    let http = replies(100);
    setup(&app).await?;
    let vote = submit(&app, &start()).await;
    drain().await?;
    let link = format!("/plan#review-{}-{}", vote["target"]["id"], vote["target"]["version"]);
    assert!(last(&http)["text"].as_str().unwrap().contains(&link));
    let button = button(&http, "Approve").await?;
    post(&app, tap(4, "a", &button)).await;
    drain().await?;
    write(&app, "a", vote.clone()).await;
    let pending = view(&app).await;
    assert_eq!(pending["reviews"][0]["votes"], 1);
    assert!(pending["ledger"]["state"]["profile"].is_null());
    write(&app, "b", vote.clone()).await;
    write(&app, "b", vote).await;
    let active = view(&app).await;
    assert_eq!(active["available"], 14000);
    assert_eq!(active["history"].as_array().unwrap().len(), 1);
    assert!(active["reviews"].as_array().unwrap().is_empty());
    assert_eq!(active["ledger"]["state"]["cash"], 50000);
    Ok(())
}

#[laravel::test(app=board_household)]
async fn purchase_questions_stay_hypothetical_then_a_reservation_is_drawn_once(app: Application) -> Result<()> {
    let http = replies(100);
    setup(&app).await?;
    agree(&app, &start()).await;
    drain().await?;
    let request = json!({"plan":{"question":{"ask":"afford","name":"Headphones","amount":8000},"checks":{"uncertain":[],"evidence":[]}}});
    let intake: Intake = serde_json::from_value(json!({"requests":[request]}))?;
    let fake = IntakeAgent::fake().reply(intake).prevent_stray_prompts();
    send(&app, 4, "Could we buy headphones for €80?", 80).await;
    drain().await?;
    assert!(last(&http)["text"].as_str().unwrap().contains("€60"), "{}", last(&http));
    let check = button(&http, "Confirm I bought").await?;
    drop(fake);
    let intake: Intake = serde_json::from_value(
        json!({"requests":[{"scenario":{"purpose":"","amount":12000,"checks":{"uncertain":[],"evidence":[]}}}]}),
    )?;
    let _fake = IntakeAgent::fake().reply(intake).prevent_stray_prompts();
    send(&app, 5, "What about €120?", check.0).await;
    drain().await?;
    assert!(
        last(&http)["text"].as_str().unwrap().contains("€20 below"),
        "{}",
        last(&http)
    );
    assert_eq!(view(&app).await["available"], 14000);
    agree(
        &app,
        &Edit::Hold {
            name: "Headphones".into(),
            amount: 8000,
        },
    )
    .await;
    let hold = view(&app).await["ledger"]["holds"][0]["id"].clone();
    let preview = app
        .post("/plan/previews")
        .with_session(authkit::session(&app, "b").await)
        .json(json!({"request":{"action":"check","amount":5000,"reservation":hold}}))
        .await;
    preview.assert_ok();
    assert_eq!(preview.json()["purchase"]["maximum"], 10000);
    assert_eq!(preview.json()["purchase"]["left"], 6000);
    assert_eq!(preview.json()["purchase"]["low"], 42000);
    write(
        &app,
        "b",
        json!({"action":"save","entry":{"kind":"purchase","name":"Headphones","amount":8000,"reservation":hold}}),
    )
    .await;
    let board = view(&app).await;
    assert_eq!(board["available"], 6000);
    assert_eq!(board["ledger"]["state"]["cash"], 42000);
    assert_eq!(board["ledger"]["state"]["held"], 0);
    write(
        &app,
        "a",
        json!({"action":"save","entry":{"kind":"undo","expense":board["expenses"][0]["id"]}}),
    )
    .await;
    let undone = view(&app).await;
    assert_eq!(undone["available"], 6000);
    assert_eq!(undone["ledger"]["state"]["held"], 8000);
    assert_eq!(undone["ledger"]["state"]["cash"], 50000);
    Ok(())
}

#[laravel::test(app=board_household)]
async fn a_purchase_between_votes_reopens_the_version_and_rejects_stale_approval(app: Application) -> Result<()> {
    let _http = replies(100);
    setup(&app).await?;
    agree(&app, &start()).await;
    let vote = submit(
        &app,
        &Edit::Fund {
            rule: Rule {
                name: "Bike".into(),
                status: Stage::Active,
                target: Some(50000),
                monthly: 25000,
                ..Rule::default()
            },
        },
    )
    .await;
    write(&app, "b", vote.clone()).await;
    write(
        &app,
        "a",
        json!({"action":"save","entry":{"kind":"purchase","name":"Clothes","amount":2500}}),
    )
    .await;
    write(&app, "a", vote.clone()).await;
    let board = view(&app).await;
    assert_eq!(board["reviews"][0]["votes"], 0);
    assert_ne!(board["reviews"][0]["version"], vote["target"]["version"]);
    assert!(board["ledger"]["state"]["cards"].as_array().unwrap().is_empty());
    Ok(())
}

#[laravel::test(app=board_household)]
async fn staged_holiday_can_be_picked_up_on_the_board_and_paid_without_double_spending(app: Application) -> Result<()> {
    let http = replies(200);
    setup(&app).await?;
    let mut profile = start();
    if let Edit::Setup { profile } = &mut profile {
        profile.balance = Some(200_000);
    }
    agree(&app, &profile).await;
    for (name, target, monthly, minimum) in [
        ("Emergency", None, 15000, 15000),
        ("Car", Some(150000), 25000, 5000),
        ("Home", Some(480000), 40000, 20000),
    ] {
        agree(
            &app,
            &Edit::Fund {
                rule: Rule {
                    name: name.into(),
                    target,
                    status: Stage::Active,
                    monthly,
                    minimum,
                    ..Rule::default()
                },
            },
        )
        .await;
    }
    let initial = view(&app).await;
    assert_eq!(initial["ledger"]["state"]["cards"].as_array().unwrap().len(), 3);
    write(
        &app,
        "b",
        json!({"action":"save","entry":{"kind":"idea","name":"May holiday","task":"Check dates"}}),
    )
    .await;
    drain().await?;
    let question = json!({"plan":{"question":{"ask":"holiday","name":"May holiday","amount":120000,
        "deposit":30000,"deposit_by":"2027-02-10","deadline":"2027-04-30","travel_start":"2027-05-08","travel_end":"2027-05-15"},
        "checks":{"uncertain":[],"evidence":[{"field":"amount","text":"€1200"},{"field":"amount","text":"€300"}]}}});
    let intake: Intake = serde_json::from_value(json!({"requests":[question]}))?;
    let _model = IntakeAgent::fake().reply(intake).prevent_stray_prompts();
    send(
        &app,
        4,
        "May holiday €1200 with €300 by 10 February, rest 30 April. May 8–15.",
        80,
    )
    .await;
    drain().await?;
    assert!(
        last(&http)["text"].as_str().unwrap().contains("€200 short"),
        "{}",
        last(&http)
    );
    let save = button(&http, "Save comparison").await?;
    post(&app, tap(5, "a", &save)).await;
    drain().await?;
    let board = view(&app).await;
    assert_eq!(board["options"].as_array().unwrap().len(), 1, "{}", last(&http));
    let option = &board["options"][0];
    let id = option["goal"].as_i64().unwrap();
    let edit: Edit = serde_json::from_value(option["edit"].clone())?;
    agree(&app, &edit).await;
    let board = view(&app).await;
    let cards = board["ledger"]["state"]["cards"].as_array().unwrap();
    let car = cards.iter().find(|c| c["rule"]["name"] == "Car").unwrap()["rule"]["id"].to_string();
    assert_eq!(board["plan"]["schedule"][4]["amounts"][&car], 45000);
    assert_eq!(board["plan"]["schedule"][0]["amounts"][id.to_string()], 30000);
    write(
        &app,
        "a",
        json!({"action":"save","entry":{"kind":"deposit","goal":id,"amount":20000,"opening":false}}),
    )
    .await;
    let partial = view(&app).await;
    let goal = partial["plan"]["goals"]
        .as_array()
        .unwrap()
        .iter()
        .find(|g| g["id"] == id)
        .unwrap();
    assert_eq!(goal["deposit_gap"], 10000);
    assert_eq!(goal["next"], 0);
    assert_eq!(goal["due_gap"], 10000);
    assert_eq!(partial["planned"][id.to_string()], 30000);
    assert_eq!(partial["plan"]["schedule"][0]["amounts"][id.to_string()], 0);
    assert!(partial["plan"]["blocked"].as_str().unwrap().contains("2027-02-10"));
    for entry in [
        json!({"kind":"deposit","goal":id,"amount":10000,"opening":false}),
        json!({"kind":"payment","goal":id,"amount":30000,"refund":false}),
    ] {
        write(&app, "a", json!({"action":"save","entry":entry})).await;
    }
    let board = view(&app).await;
    assert_eq!(board["ledger"]["state"]["cash"], 170000);
    let card = board["ledger"]["state"]["cards"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["rule"]["id"] == id)
        .unwrap();
    assert_eq!(card["actual"], 30000);
    assert_eq!(card["paid"], 30000);
    assert_eq!(card["confirmed"], 30000);
    assert!(board["plan"]["blocked"].is_null());
    assert_eq!(board["plan"]["schedule"][0]["amounts"][id.to_string()], 0);
    assert_eq!(board["plan"]["schedule"][1]["amounts"][id.to_string()], 30000);
    assert_eq!(
        card["rule"]["target"].as_i64().unwrap() - card["actual"].as_i64().unwrap(),
        90000
    );
    Ok(())
}

#[laravel::test(app=board_household)]
async fn duplicate_actions_stale_edits_and_malformed_requests_do_not_change_the_ledger(app: Application) -> Result<()> {
    let _http = replies(100);
    setup(&app).await?;
    agree(&app, &start()).await;
    let before = view(&app).await;
    let data = json!({"request_id":"same-request-identifier","revision":before["ledger"]["revision"],
        "request":{"action":"save","entry":{"kind":"purchase","amount":1000,"name":"Lunch"}}});
    for _ in 0..2 {
        app.post("/plan/actions")
            .with_session(authkit::session(&app, "a").await)
            .json(data.clone())
            .await
            .assert_ok();
    }
    let mut stale = data.clone();
    stale["request_id"] = json!("second-request-identifier");
    let response = app
        .post("/plan/actions")
        .with_session(authkit::session(&app, "b").await)
        .json(stale)
        .await;
    assert!(response.json()["error"].is_string());
    let mut idea = data.clone();
    idea["request_id"] = json!("unrelated-idea-identifier");
    idea["request"] = json!({"action":"save","entry":{"kind":"idea","name":"Travel","task":null}});
    let response = app
        .post("/plan/actions")
        .with_session(authkit::session(&app, "b").await)
        .json(idea)
        .await;
    response.assert_ok();
    assert!(response.json()["error"].is_null());
    let board = view(&app).await;
    assert_eq!(board["ledger"]["state"]["cards"][0]["rule"]["name"], "Travel");
    assert_eq!(board["available"], 13000);
    let mut invalid = data;
    invalid["request"]["actor"] = json!("b");
    app.post("/plan/actions")
        .with_session(authkit::session(&app, "a").await)
        .json(invalid)
        .await
        .assert_status(422);
    app.post("/plan/previews")
        .with_session(authkit::session(&app, "a").await)
        .json(json!({"request":{"action":"check","amount":8000}}))
        .await
        .assert_ok()
        .assert_json_path("purchase.low", 41000);
    Ok(())
}

#[laravel::test(app=board_household)]
async fn revised_terms_require_two_new_votes_and_never_erase_a_later_purchase(app: Application) -> Result<()> {
    let _http = replies(200);
    setup(&app).await?;
    let old = submit(&app, &start()).await;
    write(&app, "a", old.clone()).await;
    let mut revision = start();
    if let Edit::Setup { profile } = &mut revision {
        profile.limit = Some(16000);
    }
    write(
        &app,
        "b",
        json!({"action":"submit","edit":revision,"replaces":old["target"]}),
    )
    .await;
    write(&app, "b", old.clone()).await;
    let review = view(&app).await["reviews"][0].clone();
    assert_eq!(review["id"], old["target"]["id"]);
    assert_eq!(review["version"], 2);
    assert_eq!(review["votes"], 0);
    let approve = json!({"action":"vote","approve":true,"target":{"id":review["id"],"version":2}});
    for who in ["b", "b", "a"] {
        write(&app, who, approve.clone()).await;
    }
    let board = view(&app).await;
    assert_eq!(board["available"], 16000);
    assert_eq!(board["ledger"]["checked_by"], "Partner B");
    let edit = submit(&app, &start()).await;
    write(&app, "a", edit.clone()).await;
    write(
        &app,
        "b",
        json!({"action":"save","entry":{"kind":"purchase","name":"Snacks","amount":2300}}),
    )
    .await;
    write(&app, "b", edit).await;
    let board = view(&app).await;
    assert!(board["reviews"].as_array().unwrap().is_empty());
    assert_eq!(board["available"], 13700);
    assert_eq!(board["ledger"]["state"]["cash"], 47700);
    Ok(())
}

#[laravel::test(app=board_household)]
async fn skip_then_reconcile_a_new_balance_and_recover_with_a_fresh_schedule(app: Application) -> Result<()> {
    let _http = replies(100);
    setup(&app).await?;
    agree(&app, &start()).await;
    agree(
        &app,
        &Edit::Fund {
            rule: Rule {
                name: "Bike".into(),
                status: Stage::Active,
                target: Some(50000),
                monthly: 25000,
                deadline: Some("2027-02-28".into()),
                ..Rule::default()
            },
        },
    )
    .await;
    let id = view(&app).await["ledger"]["state"]["cards"][0]["rule"]["id"].clone();
    write(&app, "a", json!({"action":"save","entry":{"kind":"skip","goal":id}})).await;
    let skipped = view(&app).await;
    assert_eq!(skipped["ledger"]["state"]["cards"][0]["confirmed"], 0);
    assert_eq!(skipped["plan"]["goals"][0]["due_gap"], 25000);
    assert_eq!(skipped["plan"]["goals"][0]["funded"], "2027-03-25");
    let mut profile = skipped["ledger"]["state"]["profile"].clone();
    profile["balance"] = json!(85000);
    profile["next_pay"] = json!("2027-02-25");
    write(
        &app,
        "b",
        json!({"action":"save","entry":{"kind":"check_in","profile":profile}}),
    )
    .await;
    assert_eq!(view(&app).await["ledger"]["state"]["cash"], 85000);
    agree(&app, &Edit::Replan).await;
    let recovered = view(&app).await;
    assert_eq!(recovered["plan"]["goals"][0]["funded"], "2027-02-25");
    assert_eq!(recovered["plan"]["goals"][0]["next"], 50000);
    assert_eq!(recovered["ledger"]["state"]["cards"][0]["actual"], 0);
    Ok(())
}

#[laravel::test(app=board_household)]
async fn telegram_and_drag_order_share_one_schedule_and_only_a_version_can_be_approved(app: Application) -> Result<()> {
    let http = replies(200);
    setup(&app).await?;
    let mut setup = start();
    if let Edit::Setup { profile } = &mut setup {
        profile.income = 150000;
    }
    agree(&app, &setup).await;
    for (name, monthly) in [("Sofa", 25000), ("Bike", 5000)] {
        agree(
            &app,
            &Edit::Fund {
                rule: Rule {
                    name: name.into(),
                    target: Some(50000),
                    monthly,
                    minimum: 5000,
                    status: Stage::Active,
                    ..Rule::default()
                },
            },
        )
        .await;
    }
    let board = view(&app).await;
    let sofa = board["ledger"]["state"]["cards"][0]["rule"]["id"].as_i64().unwrap();
    let bike = board["ledger"]["state"]["cards"][1]["rule"]["id"].as_i64().unwrap();
    agree(&app, &Edit::Order { ids: vec![sofa, bike] }).await;
    drain().await?;
    let trial = json!({"action":"compare","edit":{"kind":"order","ids":[bike,sofa]}});
    let res = app
        .post("/plan/previews")
        .with_session(authkit::session(&app, "b").await)
        .json(json!({"request":trial}))
        .await;
    res.assert_ok();
    assert_eq!(res.json()["comparison"]["after"]["goals"][0]["funded"], "2027-02-25");
    let intake: Intake = serde_json::from_value(
        json!({"requests":[{"plan":{"question":{"ask":"order","name":"Bike","before":"Sofa"},"checks":{"uncertain":[],"evidence":[]}}}]}),
    )?;
    let _model = IntakeAgent::fake().reply(intake).prevent_stray_prompts();
    send(&app, 4, "Put the bike ahead of the sofa.", 80).await;
    drain().await?;
    let text = last(&http);
    for line in [
        "Sofa · €250 → €50 next payday · 2027-02-25 → 2027-04-25",
        "Bike · €50 → €250 next payday · 2027-04-25 → 2027-02-25",
    ] {
        assert!(text["text"].as_str().unwrap().contains(line), "{text}");
    }
    assert!(view(&app).await["reviews"].as_array().unwrap().is_empty());
    let request = button(&http, "Send for joint review").await?;
    post(&app, tap(5, "b", &request)).await;
    drain().await?;
    let board = view(&app).await;
    assert_eq!(board["reviews"][0]["votes"], 0);
    assert_eq!(board["reviews"][0]["edit"]["ids"], json!([bike, sofa]));
    assert_eq!(board["plan"]["goals"][0]["id"], sofa);
    Ok(())
}

#[laravel::test(app=board_household)]
async fn holiday_can_start_without_payment_terms_and_keep_the_original_total(app: Application) -> Result<()> {
    let http = replies(100);
    setup(&app).await?;
    agree(&app, &start()).await;
    drain().await?;
    let intake: Intake = serde_json::from_value(
        json!({"requests":[{"plan":{"question":{"ask":"holiday","name":"May holiday","amount":120000},
        "checks":{"uncertain":[],"evidence":[{"field":"amount","text":"€1,200"}]}}}]}),
    )?;
    let model = IntakeAgent::fake().reply(intake).prevent_stray_prompts();
    send(&app, 4, "Kan ons in Mei weggaan? Say €1,200, including everything.", 80).await;
    drain().await?;
    assert!(
        last(&http)["text"].as_str().unwrap().contains("remaining balance"),
        "{}",
        last(&http)
    );
    let first = button(&http, "Save as an idea").await?;
    post(&app, tap(5, "a", &first)).await;
    drain().await?;
    let idea = view(&app).await;
    assert_eq!(idea["ledger"]["state"]["cards"][0]["rule"]["target"], 120000);
    assert_eq!(idea["ledger"]["state"]["cards"][0]["rule"]["status"], "idea");
    assert!(last(&http)["text"].as_str().unwrap().contains("#goal-"));
    let saved = db::query!("SELECT max(provider_ref) FROM effects WHERE state='done'")
        .scalar::<i64>()
        .await?
        .unwrap();
    drop(model);
    let next: Intake = serde_json::from_value(
        json!({"requests":[{"plan":{"question":{"ask":"follow_up","deposit":30000,"deposit_by":"2027-02-10","deadline":"2027-04-30"},
        "checks":{"uncertain":[],"evidence":[{"field":"amount","text":"€300"}]}}}]}),
    )?;
    let _model = IntakeAgent::fake().reply(next).prevent_stray_prompts();
    send(&app, 6, "€300 by 10 February, balance 30 April.", saved).await;
    drain().await?;
    let trip = last(&http);
    assert!(
        trip["text"].as_str().unwrap().contains("€1200 total due by 2027-04-30"),
        "{trip}"
    );
    let save = button(&http, "Save comparison").await?;
    post(&app, tap(7, "b", &save)).await;
    drain().await?;
    let board = view(&app).await;
    assert_eq!(board["options"][0]["edit"]["rule"]["target"], 120000);
    assert_eq!(board["options"][0]["author"], "Partner B");
    assert_eq!(board["ledger"]["state"]["cards"].as_array().unwrap().len(), 1);
    Ok(())
}

#[laravel::test(app=board_household)]
async fn payday_waits_for_both_preferences_groups_deposits_and_ignores_stale_taps(app: Application) -> Result<()> {
    use app::household::{domain_now, reminders::tick};
    let http = replies(400);
    setup(&app).await?;
    let mut snapshot = start();
    if let Edit::Setup { profile } = &mut snapshot {
        profile.check_time = Some("10:30".into());
        profile.next_pay = Some(profile.as_of.clone());
        profile.balance = Some(200000);
    }
    agree(&app, &snapshot).await;
    for name in ["Bike", "Sofa"] {
        agree(
            &app,
            &Edit::Fund {
                rule: Rule {
                    name: name.into(),
                    monthly: 20000,
                    target: Some(50000),
                    status: Stage::Active,
                    ..Rule::default()
                },
            },
        )
        .await;
    }
    drain().await?;
    db::query!("UPDATE household SET opt_in_a=1,opt_in_b=0")
        .update()
        .await?;
    tick(domain_now()).await?;
    drain().await?;
    let previous = last(&http);
    assert!(!previous["text"].as_str().unwrap().contains("Payday ·"));
    db::query!("UPDATE household SET opt_in_b=1").update().await?;
    tick(domain_now()).await?;
    tick(domain_now()).await?;
    drain().await?;
    let sent = http
        .sent()
        .into_iter()
        .filter(|r| {
            r.url().ends_with("/sendMessage") && r.data()["text"].as_str().is_some_and(|s| s.starts_with("Payday ·"))
        })
        .count();
    assert_eq!(sent, 1);
    let first = button(&http, "1 · Yes").await?;
    let second = button(&http, "2 · Skipped").await?;
    let board = view(&app).await;
    assert_eq!(board["ledger"]["state"]["cards"][0]["actual"], 0);
    let id = board["ledger"]["state"]["cards"][0]["rule"]["id"].clone();
    write(
        &app,
        "a",
        json!({"action":"save","entry":{"kind":"deposit","goal":id,"amount":10000,"opening":false}}),
    )
    .await;
    post(&app, tap(4, "b", &first)).await;
    post(&app, tap(5, "b", &second)).await;
    drain().await?;
    let current = view(&app).await;
    assert_eq!(current["ledger"]["state"]["cards"][0]["actual"], 10000);
    assert_eq!(current["ledger"]["state"]["cards"][1]["confirmed"], 0);
    assert_eq!(current["ledger"]["state"]["cash"], 190000);
    Ok(())
}

#[laravel::test(app=board_household)]
async fn adding_an_unfunded_idea_preserves_the_other_partners_vote(app: Application) -> Result<()> {
    let _http = replies(100);
    setup(&app).await?;
    agree(&app, &start()).await;
    let vote = submit(
        &app,
        &Edit::Hold {
            name: "Books".into(),
            amount: 1200,
        },
    )
    .await;
    write(&app, "a", vote.clone()).await;
    write(
        &app,
        "b",
        json!({"action":"save","entry":{"kind":"idea","name":"Garden"}}),
    )
    .await;
    let pending = view(&app).await;
    assert_eq!(pending["reviews"][0]["votes"], 1);
    assert_eq!(pending["reviews"][0]["stale"], false);
    write(&app, "b", vote).await;
    let after = view(&app).await;
    assert_eq!(after["available"], 12800);
    assert_eq!(after["ledger"]["state"]["cards"][0]["rule"]["name"], "Garden");
    Ok(())
}

#[laravel::test(app=board_household)]
async fn reconciled_spending_must_include_confirmed_purchases(app: Application) -> Result<()> {
    let _http = replies(100);
    setup(&app).await?;
    agree(&app, &start()).await;
    write(
        &app,
        "a",
        json!({"action":"save","entry":{"kind":"purchase","name":"Lunch","amount":1000}}),
    )
    .await;
    let board = view(&app).await;
    let old = &board["ledger"]["state"]["profile"];
    let result = app
        .post("/plan/actions")
        .with_session(authkit::session(&app, "b").await)
        .json(json!({
        "request_id":"understated-spending","revision":board["ledger"]["revision"],
        "request":{"action":"save","entry":{"kind":"check_in","profile":old}}}))
        .await;
    assert!(result.json()["error"].as_str().unwrap().contains("already logged"));
    let preview = app
        .post("/plan/previews")
        .with_session(authkit::session(&app, "a").await)
        .json(json!({"request":{"action":"compare","edit":start()}}))
        .await;
    assert!(preview.json()["error"].as_str().unwrap().contains("already logged"));
    assert_eq!(view(&app).await["available"], 13000);
    Ok(())
}

#[laravel::test(app=board_household)]
async fn idea_shortlist_is_separate_from_funding_and_detects_a_concurrent_move(app: Application) -> Result<()> {
    let _http = replies(100);
    setup(&app).await?;
    agree(&app, &start()).await;
    for name in ["Bicycle", "Camping"] {
        write(&app, "a", json!({"action":"save","entry":{"kind":"idea","name":name}})).await;
    }
    let before = view(&app).await;
    let cards = &before["ledger"]["state"]["cards"];
    let (a, b) = (&cards[0]["rule"]["id"], &cards[1]["rule"]["id"]);
    let change = json!({"action":"save","entry":{"kind":"shortlist","previous":[a,b],"ids":[b,a]}});
    write(&app, "b", change.clone()).await;
    let result = app
        .post("/plan/actions")
        .with_session(authkit::session(&app, "a").await)
        .json(json!({"request_id":"stale-shortlist-change","revision":before["ledger"]["revision"],"request":change}))
        .await;
    assert!(result.json()["error"].is_string());
    let after = view(&app).await;
    assert_eq!(after["ledger"]["state"]["cards"][0]["rule"]["name"], "Camping");
    assert_eq!(before["plan"], after["plan"]);
    assert_eq!(before["ledger"]["revision"], after["ledger"]["revision"]);
    Ok(())
}

#[laravel::test(app=board_household)]
async fn temporary_cushion_exceptions_survive_a_check_in_and_end_after_the_last_tight_payday(
    app: Application,
) -> Result<()> {
    let _http = replies(100);
    setup(&app).await?;
    agree(&app, &start()).await;
    agree(
        &app,
        &Edit::Holiday {
            rule: Rule {
                name: "Spring break".into(),
                status: Stage::Active,
                target: Some(255000),
                deadline: Some("2027-03-31".into()),
                fixed: true,
                ..Rule::default()
            },
            cushion: Some(5000),
        },
    )
    .await;
    let board = view(&app).await;
    let profile = &board["ledger"]["state"]["profile"];
    assert_eq!(profile["cushion"], 10000);
    assert_eq!(
        profile["cushion_exceptions"],
        json!({"2027-01":5000,"2027-02":5000,"2027-03":5000})
    );
    let mut tampered = profile.clone();
    tampered["cushion_exceptions"]["2027-04"] = json!(0);
    let response = app
        .post("/plan/actions")
        .with_session(authkit::session(&app, "a").await)
        .json(json!({
            "request_id":"extra-month-exception","revision":board["ledger"]["revision"],
            "request":{"action":"save","entry":{"kind":"check_in","profile":tampered}}
        }))
        .await;
    assert!(response.json()["error"].is_string());
    write(
        &app,
        "b",
        json!({"action":"save","entry":{"kind":"check_in","profile":profile}}),
    )
    .await;
    let latest = view(&app).await;
    assert!(latest["plan"]["blocked"].is_null());
    assert_eq!(latest["plan"]["schedule"][2]["cushion"], 5000);
    assert_eq!(latest["plan"]["schedule"][3]["cushion"], 10000);
    Ok(())
}

#[laravel::test(app=board_household)]
async fn unapproved_snapshot_expires_at_amsterdam_midnight(app: Application) -> Result<()> {
    let _http = replies(100);
    setup(&app).await?;
    let vote = submit(&app, &start()).await;
    write(&app, "a", vote.clone()).await;
    let midnight = "2027-01-02T23:00:00Z".parse::<Timestamp>()?;
    assert_eq!(view(&app).await["reviews"][0]["expires"], midnight.as_second());
    app.travel_to(midnight);
    let result = write(&app, "b", vote).await;
    assert!(result["message"].as_str().unwrap().contains("no longer available"));
    let after = view(&app).await;
    assert!(after["ledger"]["state"]["profile"].is_null());
    assert_eq!(after["reviews"], json!([]));
    Ok(())
}

#[laravel::test(app=board_household)]
async fn a_goal_waiting_for_another_has_no_amount_due_this_month(app: Application) -> Result<()> {
    let _http = replies(100);
    setup(&app).await?;
    agree(&app, &start()).await;
    let mut prerequisite = None;
    for name in ["Bike", "Helmet"] {
        agree(
            &app,
            &Edit::Fund {
                rule: Rule {
                    name: name.into(),
                    status: Stage::Active,
                    monthly: 10000,
                    target: Some(10000),
                    after: prerequisite,
                    ..Rule::default()
                },
            },
        )
        .await;
        prerequisite = view(&app).await["ledger"]["state"]["cards"][0]["rule"]["id"].as_i64();
    }
    let board = view(&app).await;
    let helmet = board["ledger"]["state"]["cards"][1]["rule"]["id"].to_string();
    assert_eq!(board["planned"][&helmet], 0);
    assert_eq!(board["plan"]["schedule"][0]["amounts"][&helmet], 0);
    assert_eq!(board["plan"]["schedule"][1]["amounts"][&helmet], 10000);
    Ok(())
}
#[laravel::test(app=board_household)]
async fn opening_and_partial_refund(app: Application) -> Result<()> {
    let _http = replies(200);
    setup(&app).await?;
    agree(&app, &start()).await;
    agree(
        &app,
        &Edit::Fund {
            rule: Rule {
                name: "Travel".into(),
                target: Some(100000),
                status: Stage::Active,
                monthly: 5000,
                ..Rule::default()
            },
        },
    )
    .await;
    let id = view(&app).await["ledger"]["state"]["cards"][0]["rule"]["id"]
        .as_i64()
        .unwrap();
    for entry in [
        json!({"kind":"deposit","goal":id,"amount":25000,"opening":true}),
        json!({"kind":"payment","goal":id,"amount":11000,"refund":false}),
        json!({"kind":"payment","goal":id,"amount":4000,"refund":true}),
    ] {
        write(&app, "b", json!({"action":"save","entry":entry})).await;
        assert_eq!(view(&app).await["ledger"]["state"]["cash"], 50000);
    }
    let board = view(&app).await;
    let card = &board["ledger"]["state"]["cards"][0];
    assert_eq!(card["actual"], 25000);
    assert_eq!(card["paid"], 7000);
    assert!(card["confirmed"].is_null());
    Ok(())
}

#[laravel::test(app=board_household)]
async fn unused_personal_hold_at_month_end(app: Application) -> Result<()> {
    let _http = replies(200);
    setup(&app).await?;
    agree(&app, &start()).await;
    agree(
        &app,
        &Edit::Hold {
            name: "Weekend".into(),
            amount: 5000,
        },
    )
    .await;
    let before = view(&app).await;
    assert_eq!(before["available"], 9000);
    assert_eq!(before["ledger"]["state"]["held"], 5000);
    app.travel_to("2027-02-01T10:00:00Z".parse::<Timestamp>()?);
    let after = view(&app).await;
    assert_eq!(after["ledger"]["state"]["held"], 0);
    assert_eq!(after["available"], 14000);
    assert!(after["plan"]["missing"].is_string());
    let response = app
        .post("/plan/previews")
        .with_session(authkit::session(&app, "a").await)
        .json(json!({"request":{"action":"check","amount":1000,"reservation":null}}))
        .await;
    response.assert_ok();
    assert!(response.json()["purchase"]["fits"].is_null());
    Ok(())
}

#[laravel::test(app=board_household)]
async fn spend_then_release_unused_reservation(app: Application) -> Result<()> {
    let _http = replies(200);
    setup(&app).await?;
    agree(&app, &start()).await;
    agree(
        &app,
        &Edit::Hold {
            name: "Weekend".into(),
            amount: 5000,
        },
    )
    .await;
    let id = view(&app).await["ledger"]["holds"][0]["id"].as_i64().unwrap();
    write(
        &app,
        "a",
        json!({"action":"save","entry":{"kind":"purchase","name":"Ticket","amount":2000,"reservation":id}}),
    )
    .await;
    let mid = view(&app).await;
    assert_eq!(mid["available"], 9000);
    assert_eq!(mid["ledger"]["state"]["held"], 3000);
    agree(
        &app,
        &Edit::Release {
            reservation: id,
            amount: 3000,
        },
    )
    .await;
    let after = view(&app).await;
    assert_eq!(after["available"], 12000);
    assert_eq!(after["ledger"]["state"]["held"], 0);
    assert_eq!(after["ledger"]["state"]["cash"], 48000);
    Ok(())
}

#[laravel::test(app=board_household)]
async fn card_refunds_restore_cash_once_and_never_raise_a_later_months_limit(app: Application) -> Result<()> {
    let _http = replies(200);
    setup(&app).await?;
    agree(&app, &start()).await;
    write(
        &app,
        "a",
        json!({"action":"save","entry":{"kind":"purchase","name":"Ticket","amount":4500,"reservation":null}}),
    )
    .await;
    let id = view(&app).await["expenses"][0]["id"].clone();
    let refund = |amount: i64| json!({"action":"save","entry":{"kind":"refund","expense":id,"amount":amount}});
    write(&app, "b", refund(1000)).await;
    let b = view(&app).await;
    assert_eq!(b["expenses"][0]["refunded"], 1000);
    assert_eq!(b["ledger"]["state"]["cash"], 46500);
    assert_eq!(b["available"], 10500);
    for request in [
        refund(3501),
        refund(0),
        json!({"action":"save","entry":{"kind":"undo","expense":id}}),
    ] {
        let res = app
            .post("/plan/actions")
            .with_session(authkit::session(&app, "a").await)
            .json(json!({"request_id":laravel::str::random(24),"revision":b["ledger"]["revision"],"request":request}))
            .await;
        res.assert_ok();
        assert!(res.json()["error"].is_string());
    }
    app.travel_to("2027-02-01T10:00:00Z".parse::<Timestamp>()?);
    let mut profile = b["ledger"]["state"]["profile"].clone();
    profile["as_of"] = json!("2027-02-01");
    profile["next_pay"] = json!("2027-02-25");
    profile["balance"] = json!(85000);
    write(
        &app,
        "b",
        json!({"action":"save","entry":{"kind":"check_in","profile":profile}}),
    )
    .await;
    write(&app, "a", refund(3500)).await;
    let after = view(&app).await;
    assert_eq!(after["ledger"]["state"]["cash"], 88500);
    assert_eq!(after["available"], 14000);
    assert_eq!(after["expenses"][0]["refunded"], 4500);
    Ok(())
}
