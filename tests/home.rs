use app::household::{
    intake::conversation::{ConversationAgent, Help, Lookup, Moment, Participation},
    wall_now,
};
use laravel::{Result, db, http::client, testing::prelude::*};
use serde_json::{Value, json};
#[path = "support/authkit.rs"]
mod authkit;
#[path = "support/walkthrough.rs"]
mod walkthrough;

fn home() -> Application {
    private().create()
}
fn private() -> laravel::foundation::ApplicationBuilder {
    authkit::configure(app::testing::configure())
        .with_env("DATABASE_URL", "sqlite://storage/app/test-home.sqlite?mode=rwc")
        .with_env("HUISIE_HOME", "true")
        .with_env("HUISIE_NAME_A", "Jules")
        .with_env("HUISIE_NAME_B", "Ari")
}
async fn session(app: &Application, actor: i64) -> Value {
    authkit::session(app, if actor == 1 { "a" } else { "b" }).await
}

#[laravel::test(app=home)]
async fn login_is_private_and_bound_to_one_account(app: Application) -> Result<()> {
    app.get("/plan")
        .await
        .assert_inertia()
        .equals("home", true)
        .equals("configured", true)
        .missing("names")
        .missing("partner")
        .missing("emails");
    app.get("/plan/household").await.assert_status(401);
    for path in ["/plan/devices", "/plan/login"] {
        app.post(path).json(json!({})).await.assert_not_found();
    }
    app.post("/plan/session").json(json!({})).await.assert_status(405);
    app.post("/api/telegram").await.assert_forbidden();
    let old = json!({"partner":{"actor":1,"chat":0,"epoch":1,"until":wall_now()+86400},
        "home":{"actor":1,"key":"retired","generation":1,"until":wall_now()+86400}});
    app.get("/plan/household").with_session(old).await.assert_status(401);
    let a = session(&app, 1).await;
    let b = session(&app, 2).await;
    let response = app.get("/plan/household").with_session(a.clone()).await;
    response
        .assert_ok()
        .assert_json_path("partner", "Jules")
        .assert_json_path("slot", "a");
    assert_eq!(response.json()["ledger"]["state"]["cards"], json!([]));
    let mut stale = b.clone();
    stale["workos"]["until"] = json!(wall_now());
    app.get("/plan/household").with_session(stale).await.assert_status(401);
    let mut swapped = a.clone();
    swapped["workos"]["slot"] = json!(2);
    app.get("/plan/household")
        .with_session(swapped)
        .await
        .assert_status(401);
    let logout = app.delete("/plan/session/all").with_session(a.clone()).await;
    logout.assert_ok().assert_session_missing("workos");
    let url = client::reqwest::Url::parse(logout.json()["logout"].as_str().unwrap()).unwrap();
    assert_eq!(url.path(), "/user_management/sessions/logout");
    assert!(
        url.query_pairs()
            .any(|(key, value)| key == "return_to" && value == "https://home.example.test/plan")
    );
    app.get("/plan/household").with_session(a).await.assert_status(401);
    app.get("/plan/household")
        .with_session(b.clone())
        .await
        .assert_ok()
        .assert_json_path("partner", "Ari");
    app.delete("/plan/session")
        .with_session(b)
        .await
        .assert_ok()
        .assert_session_missing("workos");
    Ok(())
}

#[laravel::test(app=home)]
async fn workos_refresh_keeps_the_original_partner_and_session_deadline(app: Application) -> Result<()> {
    let mut stale = session(&app, 1).await;
    let until = stale["workos"]["until"].clone();
    authkit::expire_access_token(&mut stale);
    let response = app.get("/plan/household").with_session(stale.clone()).await;
    response.assert_ok().assert_json_path("slot", "a");
    let updated = response.session("workos").unwrap();
    assert_eq!(updated["until"], until);
    assert_ne!(updated["sealed"], stale["workos"]["sealed"]);
    stale["workos"]["sealed"] = json!("invalid");
    app.get("/plan/household")
        .with_session(stale)
        .await
        .assert_status(401)
        .assert_session_missing("workos");
    Ok(())
}

#[laravel::test(app=home)]
async fn workos_refresh_rejects_revocation_and_account_changes_and_can_retry_an_outage(app: Application) {
    for case in ["revoked", "switched", "unavailable"] {
        let mut stale = authkit::session(&app, case).await;
        authkit::expire_access_token(&mut stale);
        let response = app.get("/plan/household").with_session(stale).await;
        if case == "unavailable" {
            response.assert_status(503).assert_session_present("workos");
        } else {
            response.assert_status(401).assert_session_missing("workos");
        }
    }
}

#[laravel::test(app=home)]
async fn workos_passkeys_require_a_matching_callback_and_preserve_board_links(app: Application) -> Result<()> {
    let start = app
        .get("/auth/workos?enroll=true&target=review-2-3")
        .header("Host", "untrusted.test")
        .await;
    start
        .assert_redirect()
        .assert_header("cache-control", "private, no-store")
        .assert_header("referrer-policy", "no-referrer");
    let target = client::reqwest::Url::parse(start.header("location").unwrap()).unwrap();
    let params = target.query_pairs().collect::<std::collections::BTreeMap<_, _>>();
    assert_eq!(params["provider"], "authkit");
    assert_eq!(params["max_age"], "0");
    assert_eq!(params["client_id"], "client_fixture");
    assert_eq!(params["screen_hint"], "sign-up");
    assert_eq!(params["redirect_uri"], "https://home.example.test/auth/workos/callback");
    assert_eq!(params["code_challenge_method"], "S256");
    assert!(!params.contains_key("code_verifier"));
    let pending = start.session("workos_attempt").unwrap();
    assert_eq!(pending["state"], params["state"].as_ref());
    let path = format!("/auth/workos/callback?code=a&state={}", params["state"]);
    let response = app.get(&path).with_session(json!({"workos_attempt":pending})).await;
    response
        .assert_redirect_to("/plan#review-2-3")
        .assert_session_missing("workos_attempt")
        .assert_session_present("workos");
    let saved = response.session("workos").unwrap();
    assert!(!saved.to_string().contains("refresh_a"));
    app.get(&path)
        .with_session(json!({"workos":saved}))
        .await
        .assert_redirect_to("/plan")
        .assert_session_present("login_error");
    let mut stale = authkit::attempt();
    stale["workos_attempt"]["until"] = json!(wall_now());
    for (url, attempt) in [
        ("/auth/workos/callback?code=b&state=valid", stale),
        (
            "/auth/workos/callback?code=b&state=valid&error=access_denied",
            authkit::attempt(),
        ),
        ("/auth/workos/callback?state=valid", authkit::attempt()),
    ] {
        app.get(url)
            .with_session(attempt)
            .await
            .assert_redirect_to("/plan")
            .assert_session_missing("workos_attempt")
            .assert_session_missing("workos");
    }
    Ok(())
}

#[laravel::test(app=home)]
async fn returning_to_an_old_tab_cannot_cancel_the_current_passkey_sign_in(app: Application) {
    let pending = authkit::attempt();
    let outdated = app
        .get("/auth/workos/callback?code=b&state=old")
        .with_session(pending.clone())
        .await;
    outdated
        .assert_redirect_to("/plan")
        .assert_session_missing("workos")
        .assert_session_has("workos_attempt", pending["workos_attempt"].clone());
    app.get("/auth/workos/callback?code=a&state=valid")
        .with_session(json!({"workos_attempt":outdated.session("workos_attempt").unwrap()}))
        .await
        .assert_redirect_to("/plan")
        .assert_session_present("workos")
        .assert_session_missing("workos_attempt");
}

#[laravel::test(app=home)]
async fn workos_callback_distinguishes_browser_and_provider_failures_without_echoing_secrets(app: Application) {
    for (query, attempt, hint) in [
        ("state=valid&code=a", json!({}), "same browser"),
        (
            "state=valid&error=access_denied&error_description=private",
            authkit::attempt(),
            "cancelled",
        ),
        ("state=valid&code=rejected", authkit::attempt(), "new sign-in"),
        ("state=valid&code=malformed", authkit::attempt(), "WorkOS response"),
    ] {
        let response = app
            .get(format!("/auth/workos/callback?{query}"))
            .with_session(attempt)
            .await;
        response
            .assert_redirect_to("/plan")
            .assert_session_missing("workos_attempt")
            .assert_session_missing("workos")
            .assert_session_where("login_error", |text: String| {
                text.contains(hint) && !text.contains("private")
            });
    }
}

#[laravel::test(app=home)]
async fn workos_rejects_email_codes_other_login_methods_and_reassigned_accounts(app: Application) -> Result<()> {
    for code in [
        "otp",
        "password",
        "social",
        "unverified",
        "impersonated",
        "other",
        "missing",
        "invalid",
        "mismatch",
    ] {
        app.get(format!("/auth/workos/callback?code={code}&state=valid"))
            .with_session(authkit::attempt())
            .await
            .assert_redirect()
            .assert_session_missing("workos")
            .assert_session_present("login_error");
    }
    assert_eq!(
        db::query!("SELECT count(*) FROM workos_accounts")
            .scalar::<i64>()
            .await?,
        Some(0)
    );
    let a = session(&app, 1).await;
    for code in ["replacement", "swap"] {
        app.get(format!("/auth/workos/callback?code={code}&state=valid"))
            .with_session(authkit::attempt())
            .await
            .assert_redirect()
            .assert_session_missing("workos");
    }
    app.get("/plan/household")
        .with_session(a)
        .await
        .assert_ok()
        .assert_json_path("slot", "a");
    Ok(())
}

async fn board(app: &Application, actor: i64) -> Value {
    let res = app.get("/plan/household").with_session(session(app, actor).await).await;
    res.assert_ok();
    res.json().clone()
}
async fn change(app: &Application, actor: i64, request: Value) {
    let revision = board(app, actor).await["ledger"]["revision"].clone();
    let res = app
        .post("/plan/actions")
        .with_session(session(app, actor).await)
        .json(json!({
            "request_id":laravel::str::random(24),"revision":revision,"request":request
        }))
        .await;
    res.assert_ok();
    assert!(res.json()["error"].is_null(), "{}", res.json());
}
#[laravel::test(app=with_agent)]
async fn finance_demo_is_shared_read_only_and_leaves_no_fake_money_behind(app: Application) -> Result<()> {
    use app::household::worker::work_once;
    use laravel::ai::Agent;
    app.travel_to("2026-12-31T12:00:00Z".parse::<laravel::time::Timestamp>()?);
    let group = household_chat();
    assert!(board(&app, 1).await["ledger"]["state"]["profile"].is_null());
    app.command("huisie:finance-demo").await.assert_successful();
    let demo = board(&app, 2).await;
    assert_eq!(demo["ledger"]["demo"], true);
    assert_eq!(demo["available"], 14000);
    assert_eq!(demo["plan"]["low"], 50000);
    assert_eq!(demo["plan"]["low_date"], "2027-01-20");
    let payday = &demo["plan"]["schedule"][0];
    assert_eq!(payday["date"], "2027-01-25");
    assert_eq!(payday["capacity"], 90000);
    assert_eq!(payday["free"], 10000);
    assert_eq!(demo["plan"]["goals"][1]["funded"], "2027-06-25");
    assert_eq!(demo["plan"]["goals"][2]["funded"], "2027-12-25");
    let small = preview(&app, 1, json!({"action":"check","amount":8000})).await;
    assert_eq!(small["purchase"]["fits"], true);
    assert_eq!(small["purchase"]["left"], 6000);
    assert_eq!(small["purchase"]["maximum"], 10000);
    let large = preview(&app, 2, json!({"action":"check","amount":12000})).await;
    assert_eq!(large["purchase"]["fits"], false);
    assert_eq!(large["purchase"]["headroom"], -2000);
    assert!(demo["ledger"]["checked_by"].is_null());
    command(&app, 1, 11, "/afford 80").await;
    assert!(work_once().await?);
    let response = last_message(&group);
    let text = response["text"].as_str().unwrap();
    assert!(text.contains("Demo") && text.contains("€60"), "{text}");
    assert!(!response.to_string().contains("h:save"));
    assert!(!response.to_string().contains("#purchase-"));
    assert!(preview(&app, 2, json!({"action":"purchase_draft","reference":"1"})).await["draft"].is_null());
    command(&app, 2, 12, "/idea A real looking thing").await;
    assert!(work_once().await?);
    assert!(!last_message(&group)["text"].as_str().unwrap().contains("Added"));
    let _model = ConversationAgent::fake()
        .reply(Participation {
            language: None,
            also: None,
            moment: Moment::Answer,
            source: 0,
            request: Some(Help::Lookup {
                topic: Lookup::SpendingRoom,
            }),
        })
        .prevent_stray_prompts();
    command(&app, 3, 11, "What do we have left this month?").await;
    app.travel(9.seconds());
    assert!(work_once().await?);
    let summary = last_message(&group);
    let text = summary["text"].as_str().unwrap();
    assert!(!text.contains("€5,200") && !text.contains("€2,550"));
    for expected in ["Demo", "€140", "€100", "cash minimum"] {
        assert!(text.contains(expected), "{text}");
    }
    command(&app, 4, 12, "/finances").await;
    assert!(work_once().await?);
    let response = last_message(&group);
    let text = response["text"].as_str().unwrap();
    for detail in ["€5,200", "€2,550", "€500", "20 Jan 2027", "€100 above the cash minimum"] {
        assert!(text.contains(detail), "{text}");
    }
    command(&app, 5, 11, "What about €130?").await;
    change(&app, 2, json!({"action":"demo","enabled":false})).await;
    app.travel(9.seconds());
    assert!(!work_once().await?);
    let plain = board(&app, 1).await;
    assert_eq!(plain["ledger"]["demo"], false);
    assert!(plain["ledger"]["state"]["profile"].is_null());
    assert_ne!(demo["ledger"]["revision"], plain["ledger"]["revision"]);
    for table in [
        "financial_profiles",
        "goals",
        "goal_deposits",
        "expenses",
        "proposals",
        "decisions",
        "votes",
    ] {
        app.assert_database_count(table, 0).await;
    }
    assert!(preview(&app, 1, json!({"action":"purchase_draft","reference":"1"})).await["draft"].is_null());
    Ok(())
}

#[laravel::test(app=home)]
async fn finance_demo_compares_realistic_trip_prices_across_the_new_year(app: Application) -> Result<()> {
    use app::household::planning::{Edit, Rule, Stage};
    app.travel_to("2026-12-31T12:00:00Z".parse::<laravel::time::Timestamp>()?);
    change(&app, 1, json!({"action":"demo","enabled":true})).await;
    app.travel(24.hours());
    let demo = board(&app, 2).await;
    let porto: Rule = serde_json::from_value(demo["ledger"]["state"]["cards"][4]["rule"].clone())?;
    assert_eq!(porto.status, Stage::Idea);
    assert_eq!(porto.deposit_by.as_deref(), Some("2027-02-10"));
    assert_eq!(porto.deadline.as_deref(), Some("2027-04-30"));
    assert_eq!(porto.travel_start.as_deref(), Some("2027-05-08"));
    assert_eq!(porto.travel_end.as_deref(), Some("2027-05-15"));
    let holiday = |amount| Edit::Holiday {
        rule: Rule {
            status: Stage::Active,
            fixed: true,
            target: Some(amount),
            ..porto.clone()
        },
        cushion: None,
    };
    let result = preview(
        &app,
        2,
        json!({"action":"compare","edit":holiday(120_000),"alongside":holiday(150_000)}),
    )
    .await;
    let small = &result["comparison"];
    let large = &result["alongside"];
    assert_eq!(small["allowed"], true);
    assert_eq!(small["unchanged_trip"]["deposit_gap"], 20_000);
    assert_eq!(small["unchanged_trip"]["due_gap"], 80_000);
    assert_eq!(large["suggested_price"], 120_000);
    assert_eq!(large["suggested_cushion"], 5_000);
    let funded = |trial: &Value, id| {
        trial["after"]["goals"]
            .as_array()
            .unwrap()
            .iter()
            .find(|g| g["id"] == id)
            .unwrap()["funded"]
            .clone()
    };
    assert_eq!(funded(small, 2), "2027-06-25");
    assert_eq!(funded(large, 2), "2027-07-25");
    assert_eq!(funded(small, 3), "2027-12-25");
    for (date, pay) in [
        ("2027-01-25", "2027-01-25"),
        ("2027-01-26", "2027-02-25"),
        ("2028-02-29", "2028-03-25"),
    ] {
        app.travel_to(format!("{date}T10:00:00Z").parse::<laravel::time::Timestamp>()?);
        let b = board(&app, 2).await;
        assert_eq!(b["plan"]["schedule"][0]["date"], pay);
        assert_eq!(b["plan"]["low"], 50000);
        assert_eq!(b["available"], 14000);
        assert!(b["plan"]["missing"].is_null());
    }
    Ok(())
}

#[laravel::test(app=with_agent)]
async fn either_partner_can_reprice_porto_without_a_button_or_a_reply(app: Application) -> Result<()> {
    use app::household::worker::work_once;
    use laravel::ai::Agent;
    app.travel_to("2026-12-31T11:56:00Z".parse::<laravel::time::Timestamp>()?);
    app.command("huisie:finance-demo").await.assert_successful();
    let group = household_chat();
    let _model = ConversationAgent::fake()
        .reply(contribution(
            Moment::Answer,
            0,
            json!({"ask":"holiday","name":"Porto"}),
            "",
        ))
        .reply(contribution(
            Moment::Answer,
            0,
            json!({"ask":"holiday","name":"trip","amount":150000}),
            "€1,500",
        ))
        .reply(contribution(
            Moment::Continue,
            0,
            json!({"ask":"afford","name":"the trip","amount":120000}),
            "€1,200",
        ))
        .prevent_stray_prompts();
    command(&app, 1, 11, "Can we go to Porto?").await;
    app.travel(9.seconds());
    assert!(work_once().await?);
    let first = last_message(&group);
    assert!(first["text"].as_str().unwrap().contains("Porto · €1,200"), "{first}");
    for (id, actor, message, price) in [
        (2, 12, "What if the trip costs €1,500 instead?", "€1,500"),
        (3, 11, "Can we still afford the trip at €1,200?", "€1,200"),
    ] {
        app.travel(3.minutes());
        command(&app, id, actor, message).await;
        app.travel(9.seconds());
        assert!(work_once().await?);
        let response = last_message(&group);
        let text = response["text"].as_str().unwrap();
        assert!(text.contains(&format!("Porto · {price} by 30 Apr 2027")), "{text}");
        assert!(
            text.contains("€300 by 10 Feb") && text.contains("8–15 May 2027"),
            "{text}"
        );
        assert_eq!(text.contains("Replacement car · 25 Jun → 25 Jul"), id == 2, "{text}");
        let delta = if id == 2 {
            "€300 more than €1,200 · +€75 next pay"
        } else {
            "€300 less than €1,500 · −€75 next pay"
        };
        assert!(text.contains(delta), "{text}");
        assert!(text.contains(if id == 2 { "(€375)" } else { "(€300)" }), "{text}");
        if id == 2 {
            assert!(text.contains("stick to €1,200"), "{text}");
        }
        let link = button(&response, "Explore timeline");
        assert_eq!(link["url"], format!("https://home.example.test/plan#timeline-{id}"));
        let timeline = preview(
            &app,
            if actor == 12 { 1 } else { 2 },
            json!({"action":"timeline","reference":id.to_string()}),
        )
        .await;
        assert_eq!(timeline["edit"]["rule"]["name"], "Porto", "{timeline}");
        let payday = &timeline["comparison"]["after"]["schedule"][0];
        assert_eq!(payday["amounts"]["5"], if id == 2 { 37_500 } else { 30_000 });
        assert_eq!(
            timeline["alongside"]["after"]["schedule"][0]["amounts"]["5"],
            if id == 2 { 30_000 } else { 37_500 }
        );
        assert_eq!(payday["free"], 10_000);
        assert_eq!(payday["cushion"], 10_000);
        button(&response, "Compare both options");
        assert!(!response.to_string().contains("h:save"));
    }
    group.assert_not_sent(|r| r.url().ends_with("/sendPhoto"));
    for (id, source) in [(4, 100), (5, 101), (6, 102)] {
        tap(&app, id, 12, source, "h:why").await;
        assert!(work_once().await?);
    }
    let requests = group.sent();
    let photos: Vec<_> = requests.iter().filter(|r| r.url().ends_with("/sendPhoto")).collect();
    assert_eq!(photos.len(), 3);
    for photo in &photos {
        assert_eq!(photo.data()["protect_content"], "true");
        assert_eq!(photo.data()["disable_notification"], Value::Null);
        assert!(
            photo.data()["caption"]
                .as_str()
                .unwrap()
                .starts_with("Demo · fictional finances")
        );
        assert_eq!(photo.files().len(), 1);
        assert!(photo.files()[0].contents().starts_with(b"\x89PNG\r\n\x1a\n"));
    }
    assert_ne!(photos[0].files()[0].contents(), photos[1].files()[0].contents());
    if std::env::var_os("HUISIE_EXPORT_WALKTHROUGH").is_some() {
        for (i, photo) in photos.iter().take(2).enumerate() {
            walkthrough::export(&format!("quote-{}.png", i + 1), photo.files()[0].contents())?;
            walkthrough::export(
                &format!("quote-{}.txt", i + 1),
                photo.data()["caption"].as_str().unwrap(),
            )?;
        }
    }
    assert_eq!(
        requests
            .iter()
            .filter(|r| r.url().ends_with("/sendMessage") && r.data()["disable_notification"] == true)
            .count(),
        3
    );
    tap(&app, 7, 12, 101, "h:compare").await;
    assert!(work_once().await?);
    let response = last_message(&group);
    assert!(response["text"].as_str().unwrap().contains("B · €300 more"));
    assert_eq!(
        button(&response, "Explore option B")["url"],
        "https://home.example.test/plan#timeline-7"
    );
    let paired = group.sent();
    let comparison = paired.iter().rev().find(|r| r.url().ends_with("/sendPhoto")).unwrap();
    assert_ne!(comparison.files()[0].contents(), photos[1].files()[0].contents());
    assert_eq!(comparison.data()["disable_notification"], Value::Null);
    app.travel(16.minutes());
    let expired = preview(&app, 1, json!({"action":"timeline","reference":"2"})).await;
    assert!(expired["error"].as_str().unwrap().contains("expired"));
    assert!(expired.get("edit").is_none());
    assert!(board(&app, 1).await["options"].as_array().unwrap().is_empty());
    Ok(())
}

#[laravel::test(app=with_agent)]
async fn telegram_falls_back_to_text_only_when_the_chart_was_definitely_rejected(app: Application) -> Result<()> {
    use app::household::worker::work_once;
    app.travel_to("2026-12-31T11:56:00Z".parse::<laravel::time::Timestamp>()?);
    app.command("huisie:finance-demo").await.assert_successful();
    let group = group_checks(json!({"type":"supergroup","id":-70}), "administrator")
        .with(
            "*/sendPhoto",
            client::sequence()
                .push(
                    client::response()
                        .status(400)
                        .json(json!({"ok":false,"error_code":400})),
                )
                .push(client::failed_connection()),
        )
        .with("*/sendMessage", json!({"ok":true,"result":{"message_id":50}}));
    command(&app, 1, 11, "/holiday 1500 2027-04-30").await;
    assert!(work_once().await?);
    for id in 2..=3 {
        tap(&app, id, 11, 50, "h:why").await;
        let _ = work_once().await?;
    }
    let requests = group.sent();
    assert_eq!(requests.iter().filter(|r| r.url().ends_with("/sendPhoto")).count(), 2);
    let sent: Vec<_> = requests.iter().filter(|r| r.url().ends_with("/sendMessage")).collect();
    assert_eq!(sent.len(), 2);
    let reply = sent[1].data();
    assert_eq!(reply["protect_content"], true);
    assert_eq!(reply["reply_parameters"]["message_id"], 50);
    assert!(
        reply["text"]
            .as_str()
            .unwrap()
            .contains("Replacement car · 25 Jun → 25 Jul")
    );
    assert_eq!(
        button(&reply, "Explore timeline")["url"],
        "https://home.example.test/plan#timeline-2"
    );
    let unavailable = preview(&app, 2, json!({"action":"timeline","reference":"3"})).await;
    assert!(unavailable.get("edit").is_none());
    Ok(())
}

#[laravel::test(app=with_agent)]
async fn price_changes_keep_the_actual_quote_until_the_subject_changes(app: Application) -> Result<()> {
    use app::household::worker::work_once;
    use laravel::ai::Agent;
    app.travel_to("2027-01-02T10:00:00Z".parse::<laravel::time::Timestamp>()?);
    setup_chat_finances(&app).await;
    let group = household_chat();
    let price = |question, amount| contribution(Moment::Answer, 0, question, amount);
    let _model = ConversationAgent::fake()
        .reply(Participation {
            language: None,
            also: None,
            moment: Moment::Answer,
            source: 0,
            request: Some(serde_json::from_value(json!({"plan":{
                "question":{"ask":"holiday","name":"Bruges","amount":70000,"deposit":15000,"deposit_by":"2027-02-12",
                    "deadline":"2027-03-19","travel_start":"2027-04-02","travel_end":"2027-04-06"},
                "checks":{"uncertain":[],"evidence":[{"field":"amount","text":"€700"},{"field":"amount","text":"€150"}]}
            }}))?),
        })
        .reply(price(json!({"ask":"holiday","name":"reis","amount":90000}), "€900"))
        .reply(price(json!({"ask":"afford","amount":80000}), "€800"))
        .reply(price(json!({"ask":"holiday","name":"Bruges","amount":95000}), "€950"))
        .reply(price(json!({"ask":"afford","amount":85000}), "€850"))
        .reply(price(json!({"ask":"afford","amount":110000}), "€1,100"))
        .reply(price(
            json!({"ask":"follow_up","name":"Lyon","amount":140000}),
            "€1,400",
        ))
        .reply(price(json!({"ask":"afford","name":"headphones","amount":8000}), "€80"))
        .prevent_stray_prompts();
    for (id, message, expected) in [
        (
            1,
            "Bruges 2–6 April, €700 with €150 by 12 February and the rest by 19 March. Can we go?",
            "Bruges · €700",
        ),
        (2, "Wat als de reis €900 kost?", "Bruges · €900"),
        (3, "€800?", "Bruges · €800"),
        (4, "How about €950 for Bruges?", "Bruges · €950"),
        (5, "Wat as die reis €850 kos?", "Bruges · €850"),
        (6, "What about a different trip for €1,100?", "final payment"),
        (7, "And Lyon for €1,400?", "Lyon"),
        (8, "Can I buy headphones for €80?", "headphones"),
    ] {
        command(&app, id, 11 + id % 2, message).await;
        app.travel(9.seconds());
        assert!(work_once().await?);
        let response = last_message(&group);
        let text = response["text"].as_str().unwrap();
        assert!(text.contains(expected), "{text}");
        if id <= 5 {
            assert!(
                text.contains("€150 by 12 Feb") && text.contains("by 19 Mar 2027"),
                "{text}"
            );
            assert!(text.contains("2–6 Apr 2027"), "{text}");
        } else {
            assert!(
                !text.contains("Bruges") && !text.contains("19 Mar 2027") && !text.contains("€150 by"),
                "{text}"
            );
            assert!(!response.to_string().contains("Compare both options"));
        }
    }
    let plan = board(&app, 1).await;
    assert!(plan["options"].as_array().unwrap().is_empty());
    assert!(plan["reviews"].as_array().unwrap().is_empty());
    Ok(())
}

#[laravel::test(app=with_agent)]
async fn mentioning_huisie_uses_the_latest_trip_but_an_explicit_reply_chooses_its_own(app: Application) -> Result<()> {
    use app::household::worker::work_once;
    use laravel::ai::Agent;
    app.travel_to("2027-01-02T10:00:00Z".parse::<laravel::time::Timestamp>()?);
    setup_chat_finances(&app).await;
    let group = household_chat();
    let _model = ConversationAgent::fake()
        .reply(planning_reply(
            json!({"ask":"holiday","name":"our trip","amount":80000}),
            "€800",
        ))
        .reply(planning_reply(
            json!({"ask":"holiday","name":"trip","amount":90000}),
            "€900",
        ))
        .reply(planning_reply(
            json!({"ask":"holiday","name":"trip","amount":75000}),
            "€750",
        ))
        .prevent_stray_prompts();
    command(&app, 1, 11, "/holiday 650 2027-03-19 2027-04-02 2027-04-06").await;
    assert!(work_once().await?);
    command(&app, 2, 12, "@HomeBot What if our trip is €800?").await;
    assert!(work_once().await?);
    let latest = last_message(&group);
    assert!(
        latest["text"].as_str().unwrap().contains("€800 by 19 Mar 2027"),
        "{latest}"
    );
    command(&app, 3, 12, "/holiday 1200 2027-04-30 2027-05-08 2027-05-15").await;
    assert!(work_once().await?);
    send(
        &app,
        4,
        11,
        json!({"text":"What if the trip costs €900?"}),
        chat_message(100, 13, json!({})),
    )
    .await;
    assert!(work_once().await?);
    let earlier = last_message(&group);
    assert!(
        earlier["text"].as_str().unwrap().contains("€900 by 19 Mar 2027"),
        "{earlier}"
    );
    app.travel(16.minutes());
    command(&app, 5, 11, "/ask What if the trip is €750?").await;
    assert!(work_once().await?);
    let expired = last_message(&group);
    assert!(expired["text"].as_str().unwrap().contains("final payment"), "{expired}");
    Ok(())
}

#[laravel::test(app=with_agent)]
async fn finance_demo_matches_the_named_trip_and_checks_the_quoted_deposit(app: Application) -> Result<()> {
    use app::household::worker::work_once;
    use laravel::ai::Agent;
    app.travel_to("2026-12-31T12:00:00Z".parse::<laravel::time::Timestamp>()?);
    let group = household_chat();
    app.command("huisie:finance-demo").await.assert_successful();
    let holiday = |deposit| Participation {
        language: None,
        also: None,
        moment: Moment::Answer,
        source: 0,
        request: Some(
            serde_json::from_value(json!({"plan":{
                "question":{"ask":"holiday","name":"week in Porto","amount":120000,"deposit":deposit},
                "checks":{"uncertain":[],"evidence":[
                    {"field":"amount","text":"€1200"},
                    {"field":"amount","text":"€300 deposit"},
                    {"field":"category","text":"Porto"}
                ]}
            }}))
            .unwrap(),
        ),
    };
    let _fake = ConversationAgent::fake()
        .reply(holiday(30000))
        .reply(contribution(
            Moment::Answer,
            0,
            json!({"ask":"holiday","amount":150000}),
            "€1500",
        ))
        .reply(contribution(
            Moment::Answer,
            0,
            json!({"ask":"afford","name":"Porto","amount":150000}),
            "€1500",
        ))
        .reply(holiday(50000))
        .prevent_stray_prompts();
    let quote = "Can we do a week in Porto for €1200 with a €300 deposit?";
    for (id, who, message) in [
        (1, 11, quote),
        (2, 12, "What if the trip costs €1500 instead?"),
        (3, 11, "What happens to our car if we spend €1500 on Porto?"),
        (4, 12, quote),
    ] {
        command(&app, id, who, message).await;
        app.travel(9.seconds());
        assert!(work_once().await?);
        let response = last_message(&group);
        let text = response["text"].as_str().unwrap();
        assert!(!response.to_string().contains("h:save"));
        match id {
            1 => assert!(
                text.contains("€300 by 10 Feb") && text.contains("30 Apr 2027"),
                "{text}"
            ),
            2 | 3 => assert!(
                text.contains("€1,500") && text.contains("Replacement car") && text.contains("25 Jul"),
                "{text}"
            ),
            _ => assert!(text.contains("deposit") && !text.contains("€500"), "{text}"),
        }
    }
    Ok(())
}

#[laravel::test(app=home)]
async fn finance_demo_cannot_cover_existing_figures_or_save_a_stale_idea(app: Application) -> Result<()> {
    app.travel_to("2027-01-02T10:00:00Z".parse::<laravel::time::Timestamp>()?);
    change(&app, 1, json!({"action":"demo","enabled":true})).await;
    let demo = board(&app, 2).await;
    let attempt = async |revision: Value, request: Value| {
        let result = app
            .post("/plan/actions")
            .with_session(session(&app, 2).await)
            .json(json!({"request_id":laravel::str::random(24),"revision":revision,"request":request}))
            .await;
        result.assert_ok();
        assert!(result.json()["error"].is_string());
    };
    let idea = json!({"action":"save","entry":{"kind":"idea","name":"Example"}});
    attempt(demo["ledger"]["revision"].clone(), idea.clone()).await;
    attempt(json!("invalid"), json!({"action":"submit","edit":{"kind":"replan"}})).await;
    change(&app, 1, json!({"action":"demo","enabled":false})).await;
    attempt(demo["ledger"]["revision"].clone(), idea).await;
    app.assert_database_count("goals", 0).await;
    setup_chat_finances(&app).await;
    let real = board(&app, 1).await;
    attempt(
        real["ledger"]["revision"].clone(),
        json!({"action":"demo","enabled":true}),
    )
    .await;
    let current = board(&app, 1).await;
    assert_eq!(current["ledger"]["demo"], false);
    assert_eq!(real["ledger"], current["ledger"]);
    Ok(())
}

#[laravel::test(app=home)]
async fn both_accounts_can_plan_without_telegram_or_ai(app: Application) -> Result<()> {
    app.travel_to("2027-01-02T10:00:00Z".parse::<laravel::time::Timestamp>()?);
    let profile = app::household::planning::Profile {
        as_of: "2027-01-02".into(),
        balance: Some(50000),
        income: 200000,
        essentials: 110000,
        next_pay: Some("2027-01-25".into()),
        floor: 40000,
        cushion: 10000,
        limit: Some(14000),
        ..Default::default()
    };
    change(
        &app,
        1,
        json!({"action":"submit","edit":app::household::planning::Edit::Setup{profile}}),
    )
    .await;
    let r = board(&app, 2).await["reviews"][0].clone();
    let vote = json!({"action":"vote","approve":true,"target":{"id":r["id"],"version":r["version"]}});
    change(&app, 1, vote.clone()).await;
    change(&app, 1, vote.clone()).await;
    assert!(board(&app, 2).await["ledger"]["state"]["profile"].is_null());
    change(&app, 2, vote).await;
    change(
        &app,
        2,
        json!({"action":"save","entry":{"kind":"idea","name":"Week away","task":null}}),
    )
    .await;
    let saved = board(&app, 1).await;
    assert_eq!(saved["available"], 14000);
    assert_eq!(saved["ledger"]["state"]["cards"][0]["owner"], "Ari");
    assert_eq!(
        db::query!("SELECT count(*) FROM effects").scalar::<i64>().await?,
        Some(0)
    );
    Ok(())
}

fn with_calendar() -> Application {
    private()
        .with_env("GOOGLE_CALENDAR_ID", "family")
        .with_env("HUISIE_TEST_TELEGRAM_PORT", "1")
        .create()
}

async fn preview(app: &Application, actor: i64, request: Value) -> Value {
    let result = app
        .post("/plan/previews")
        .with_session(session(app, actor).await)
        .json(json!({"request":request}))
        .await;
    result.assert_ok();
    result.json().clone()
}

#[laravel::test(app=with_calendar)]
async fn private_calendar_is_read_only_and_fails_closed(app: Application) -> Result<()> {
    app.travel_to("2027-01-02T10:00:00Z".parse::<laravel::time::Timestamp>()?);
    let event = json!({"id":"test","start":{"date":"2027-01-09"},"end":{"date":"2027-01-10"},"status":"confirmed","visibility":"private","summary":"private content","htmlLink":"https://example.com"});
    let page = json!({"accessRole":"reader","timeZone":"Europe/Amsterdam","items":[event],"nextSyncToken":"fixture"});
    let http = client::fake()
        .with(
            "http://127.0.0.1:1/calendar/v3/calendars/family/events*",
            client::sequence()
                .push(page.clone())
                .push(page)
                .push(json!({"accessRole":"reader","timeZone":"Europe/Amsterdam","items":[],"nextSyncToken":"fixture"}))
                .push(json!({"accessRole":"writer","items":[],"nextSyncToken":"fixture"}))
                .push(403),
        )
        .prevent_stray_requests();
    assert_eq!(board(&app, 1).await["calendar"], true);
    let next = preview(&app, 1, json!({"action":"next"})).await;
    assert!(
        next["event"]["text"].as_str().unwrap().contains("Private event"),
        "{next}"
    );
    assert!(!next.to_string().contains("private content"));
    assert!(!next.to_string().contains("example.com"));
    let dates = json!({"action":"dates","start":"2027-01-08","end":"2027-01-11"});
    for label in ["Busy on", "No clash", "Dates unknown", "Dates unknown"] {
        let v = preview(&app, 2, dates.clone()).await;
        assert!(v["availability"].as_str().unwrap().contains(label), "{v}");
    }
    assert_eq!(http.sent().len(), 5);
    http.assert_not_sent(|request| request.method() != "GET" || request.url().contains("summary"));
    Ok(())
}

fn with_alerts() -> Application {
    telegram_app().create()
}
fn with_agent() -> Application {
    telegram_app()
        .with_env("HUISIE_HOME_AGENT", "true")
        .with_env("HUISIE_HOME_TRANSFER", "true")
        .with_env("GOOGLE_CALENDAR_ID", "family")
        .create()
}
fn telegram_app() -> laravel::foundation::ApplicationBuilder {
    private().with_envs([
        ("APP_URL", "https://home.example.test"),
        ("HUISIE_TEST_TELEGRAM_PORT", "1"),
        ("TELEGRAM_CHAT_ID", "-70"),
        ("PARTNER_A_ID", "11"),
        ("PARTNER_B_ID", "12"),
        ("TELEGRAM_BOT_TOKEN", "13:fixture"),
        ("TELEGRAM_BOT_USERNAME", "HomeBot"),
        ("TELEGRAM_WEBHOOK_SECRET", "fixture-secret"),
    ])
}
async fn command(app: &Application, id: i64, sender: i64, text: &str) {
    let update = json!({"update_id":id,"message":{"date":wall_now(),"message_id":id,"chat":{"type":"supergroup","id":-70},"from":{"id":sender,"is_bot":false},"text":text}});
    app.post("/api/telegram")
        .header("x-telegram-bot-api-secret-token", "fixture-secret")
        .json(update)
        .await
        .assert_ok();
}

fn fake_group(chat: Value) -> client::HttpFake {
    group_with_role(chat, "member")
}
fn group_with_role(chat: Value, role: &'static str) -> client::HttpFake {
    group_checks(chat, role)
        .with("*/sendMessage", json!({"ok":true,"result":{"message_id":79}}))
        .with("*/sendPhoto", json!({"ok":true,"result":{"message_id":79}}))
}

fn group_checks(chat: Value, role: &'static str) -> client::HttpFake {
    client::fake()
    .with("*/getMe",json!({"ok":true,"result":{"is_bot":true,"id":13,"username":"HomeBot","can_read_all_group_messages":false}}))
    .with("*/getChatMemberCount",json!({"ok":true,"result":3}))
    .with("*/getChat",json!({"ok":true,"result":chat}))
    .with("*/getChatMember",move |req:&client::Request|{
        let id=&req.data()["user_id"];
        json!({"ok":true,"result":{"user":{"id":id,"is_bot":id==13},"status":if id==13 {role} else {"member"}}})
    })
    .prevent_stray_requests()
}

#[laravel::test(app=with_alerts)]
async fn chat_can_only_send_a_neutral_link_and_payday_needs_two_opt_ins(app: Application) -> Result<()> {
    use app::household::{reminders::tick, worker::work_once};
    app.travel_to("2027-01-02T10:00:00Z".parse::<laravel::time::Timestamp>()?);
    let http = fake_group(json!({"type":"supergroup","id":-70}));
    command(&app, 1, 11, "Holiday 9900 and salary 1780").await;
    command(&app, 2, 11, "/approve").await;
    command(&app, 3, 33, "/board").await;
    assert!(!work_once().await?);
    assert_eq!(db::query!("SELECT count(*) FROM inbox").scalar::<i64>().await?, Some(0));
    http.assert_nothing_sent();
    command(&app, 4, 11, "/board@HomeBot").await;
    command(&app, 4, 11, "/board@HomeBot").await;
    assert!(work_once().await?);
    assert!(!work_once().await?);
    command(&app, 5, 11, "/notifications").await;
    assert!(work_once().await?);
    let profile = app::household::planning::Profile {
        as_of: "2027-01-02".into(),
        balance: Some(990000),
        income: 178000,
        limit: Some(20000),
        essentials: 50000,
        next_pay: Some("2027-01-02".into()),
        check_time: Some("09:00".into()),
        ..Default::default()
    };
    let setup = json!({"action":"submit","edit":app::household::planning::Edit::Setup{profile}});
    change(&app, 1, setup).await;
    assert!(!work_once().await?);
    let r = board(&app, 2).await["reviews"][0].clone();
    let vote = json!({"action":"vote","approve":true,"target":{"id":r["id"],"version":r["version"]}});
    change(&app, 1, vote.clone()).await;
    change(&app, 2, vote).await;
    assert_eq!(tick(wall_now()).await?, 0);
    command(&app, 6, 12, "/notifications").await;
    assert!(work_once().await?);
    assert_eq!(tick(wall_now()).await?, 1);
    assert_eq!(tick(wall_now()).await?, 0);
    change(
        &app,
        2,
        json!({"action":"submit","edit":{"kind":"hold","name":"Secret holiday","amount":4500}}),
    )
    .await;
    assert!(work_once().await?);
    assert!(!work_once().await?);
    command(&app, 7, 12, "/stop").await;
    assert!(work_once().await?);
    command(&app, 6, 12, "/notifications").await;
    assert!(!work_once().await?);
    assert_eq!(
        db::query!("SELECT count(*) FROM home_access WHERE alerts_for IS NOT NULL")
            .scalar::<i64>()
            .await?,
        Some(1)
    );
    let sent = http.sent();
    let messages: Vec<_> = sent.iter().filter(|r| r.url().ends_with("/sendMessage")).collect();
    assert_eq!(messages.len(), 6);
    for msg in messages {
        let body = msg.data();
        assert_eq!(
            body["reply_markup"]["inline_keyboard"][0][0]["url"],
            "https://home.example.test/plan"
        );
        for detail in [
            "holiday", "€", "Jules", "Ari", "9900", "1780", "45.00", "#review", "2027", "09:00",
        ] {
            assert!(!body.to_string().contains(detail), "{body}");
        }
    }
    assert_eq!(
        db::query!("SELECT count(*) FROM effects").scalar::<i64>().await?,
        Some(0)
    );
    Ok(())
}

#[laravel::test(app=with_alerts)]
async fn public_chat_cannot_receive_notices_or_disable_board_sign_in(app: Application) -> Result<()> {
    let http = fake_group(json!({"type":"supergroup","id":-70,"username":"public"}));
    command(&app, 1, 11, "/notifications").await;
    assert!(!app::household::worker::work_once().await?);
    http.assert_not_sent(|r| r.url().ends_with("/sendMessage"));
    assert_eq!(
        db::query!("SELECT count(*) FROM home_access WHERE alerts_for IS NOT NULL")
            .scalar::<i64>()
            .await?,
        Some(0)
    );
    assert_eq!(board(&app, 2).await["slot"], "b");
    Ok(())
}

#[laravel::test(app=with_agent)]
async fn direct_requests_bypass_the_pause_and_displace_pending_discussion(app: Application) -> Result<()> {
    use app::household::worker::work_once;
    use laravel::ai::Agent;
    app.travel_to("2027-01-02T10:00:00Z".parse::<laravel::time::Timestamp>()?);
    let group = group_with_role(json!({"type":"supergroup","id":-70}), "administrator");
    let profile = app::household::planning::Profile {
        as_of: "2027-01-02".into(),
        balance: Some(990000),
        income: 178000,
        limit: Some(20000),
        spent: 6000,
        essentials: 50000,
        next_pay: Some("2027-01-25".into()),
        ..Default::default()
    };
    change(
        &app,
        1,
        json!({"action":"submit","edit":app::household::planning::Edit::Setup{profile}}),
    )
    .await;
    let r = board(&app, 2).await["reviews"][0].clone();
    for actor in [1, 2] {
        change(
            &app,
            actor,
            json!({"action":"vote","approve":true,"target":{"id":r["id"],"version":r["version"]}}),
        )
        .await;
    }
    let intake = planning_reply(json!({"ask":"afford","name":"Headphones","amount":8000}), "€80?");
    let _fake = ConversationAgent::fake().reply(intake).prevent_stray_prompts();
    for (id, who, text) in [
        (1, 11, "unrelated private message"),
        (2, 11, "/ask@OtherBot test"),
        (3, 33, "/idea not ours"),
        (4, 12, "/approve"),
    ] {
        command(&app, id, who, text).await;
    }
    assert!(!work_once().await?);
    group.assert_nothing_sent();
    for _ in 0..2 {
        command(&app, 5, 11, "/ask Can we buy headphones for €80?").await;
    }
    assert!(work_once().await?);
    assert!(!work_once().await?);
    app.travel(12.seconds());
    assert!(!work_once().await?);
    command(&app, 6, 12, "/afford@HomeBot 49,95").await;
    assert!(work_once().await?);
    for _ in 0..2 {
        command(&app, 7, 12, "/idea Summer rail trip").await;
    }
    assert!(work_once().await?);
    assert!(!work_once().await?);
    let sent = group.sent();
    let messages: Vec<_> = sent
        .iter()
        .filter(|r| r.url().ends_with("/sendMessage"))
        .map(|r| r.data().clone())
        .collect();
    assert_eq!(messages.len(), 3);
    assert!(messages[0]["text"].as_str().unwrap().contains("€60"), "{messages:?}");
    assert!(messages[1]["text"].as_str().unwrap().contains("€90.05"));
    assert!(
        messages
            .iter()
            .all(|m| m["protect_content"] == true && !m.to_string().contains("9900"))
    );
    let board = board(&app, 1).await;
    assert_eq!(board["ledger"]["state"]["cards"].as_array().unwrap().len(), 1);
    assert_eq!(board["ledger"]["state"]["cards"][0]["rule"]["name"], "Summer rail trip");
    assert_eq!(board["available"], 14000);
    assert!(board["expenses"].as_array().unwrap().is_empty());
    assert!(board["reviews"].as_array().unwrap().is_empty());
    Ok(())
}

#[laravel::test(app=with_agent)]
async fn holiday_followups_recompute_on_the_shared_plan_and_only_read_the_transferred_calendar(
    app: Application,
) -> Result<()> {
    use app::household::worker::work_once;
    use laravel::ai::Agent;
    app.travel_to("2027-01-02T10:00:00Z".parse::<laravel::time::Timestamp>()?);
    let calendar = json!({"accessRole":"writer","timeZone":"Europe/Amsterdam","items":[
        {"id":"busy","start":{"date":"2027-05-09"},"end":{"date":"2027-05-10"},"status":"confirmed","visibility":"private","summary":"hidden title"}
    ],"nextSyncToken":"fixture"});
    let group = group_with_role(json!({"type":"supergroup","id":-70}), "administrator")
        .with("http://127.0.0.1:1/calendar/v3/calendars/family/events*", calendar);
    let profile = app::household::planning::Profile {
        as_of: "2027-01-02".into(),
        balance: Some(100000),
        income: 200000,
        limit: Some(20000),
        spent: 6000,
        essentials: 120000,
        next_pay: Some("2027-01-25".into()),
        ..Default::default()
    };
    change(
        &app,
        1,
        json!({"action":"submit","edit":app::household::planning::Edit::Setup{profile}}),
    )
    .await;
    let r = board(&app, 2).await["reviews"][0].clone();
    for actor in [1, 2] {
        change(
            &app,
            actor,
            json!({"action":"vote","approve":true,"target":{"id":r["id"],"version":r["version"]}}),
        )
        .await;
    }
    command(&app, 21, 11, "/holiday 1200 2027-04-30 2027-05-08 2027-05-15").await;
    let stored = db::query!("SELECT payload FROM home_notices WHERE claimed=0")
        .scalar::<String>()
        .await?
        .unwrap();
    assert!(!stored.contains("1200") && !stored.contains("2027-04"));
    assert!(work_once().await?);
    let reply = json!({"update_id":22,"message":{"date":wall_now(),"message_id":32,"chat":{"type":"supergroup","id":-70},"from":{"id":12,"is_bot":false},"text":"€4500",
        "reply_to_message":{"chat":{"type":"supergroup","id":-70},"message_id":79,"from":{"is_bot":true,"id":13}}}});
    app.post("/api/telegram")
        .header("x-telegram-bot-api-secret-token", "fixture-secret")
        .json(reply)
        .await
        .assert_ok();
    assert!(work_once().await?);
    command(&app, 23, 11, "/next").await;
    assert!(work_once().await?);
    let misread = |question: Value| planning_reply(question, "€1200");
    let _model = ConversationAgent::fake()
        .reply(misread(json!({"ask":"afford","name":"Lisbon","amount":120000,
            "travel_start":"2027-05-08","travel_end":"2027-05-15","deadline":"2027-04-30"})))
        .reply(misread(json!({"ask":"afford","name":"holiday","amount":120000})))
        .prevent_stray_prompts();
    command(&app, 24, 11, "/ask Can we afford a €1200 holiday in Lisbon from 8 May 2027 to 15 May 2027 with final payment due on 30 April 2027?").await;
    assert!(work_once().await?);
    command(&app, 25, 12, "/ask Can we afford a €1200 holiday?").await;
    assert!(work_once().await?);
    let sent = group.sent();
    let messages: Vec<_> = sent
        .iter()
        .filter_map(telegram_message)
        .map(|data| data["text"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(messages.len(), 5);
    for (n, price) in [(0, "€1,200"), (1, "€4,500"), (3, "€1,200")] {
        assert!(
            messages[n].contains(price) && messages[n].contains("Busy on") && messages[n].contains("30 Apr 2027"),
            "{messages:?}"
        );
    }
    assert!(messages[2].contains("Private event"), "{messages:?}");
    assert!(messages.iter().all(|m| !m.contains("hidden title")));
    assert!(
        messages[4].contains("payment") && !messages[4].contains("monthly"),
        "{messages:?}"
    );
    group.assert_not_sent(|r| r.url().contains("calendar/") && r.method() != "GET");
    assert_eq!(db::query!("SELECT count(*) FROM goals").scalar::<i64>().await?, Some(0));
    assert_eq!(
        db::query!("SELECT count(*) FROM decisions").scalar::<i64>().await?,
        Some(1)
    );
    Ok(())
}

fn chat_message(id: i64, actor: i64, content: Value) -> Value {
    let mut m = json!({"date":wall_now(),"message_id":id,"chat":{"type":"supergroup","id":-70},"from":{"id":actor,"is_bot":actor==13}});
    m.as_object_mut().unwrap().extend(content.as_object().unwrap().clone());
    m
}

async fn send(app: &Application, id: i64, actor: i64, content: Value, reply: Value) {
    let mut m = chat_message(id, actor, content);
    if !reply.is_null() {
        m["reply_to_message"] = reply;
    }
    app.post("/api/telegram")
        .header("x-telegram-bot-api-secret-token", "fixture-secret")
        .json(json!({"update_id":id,"message":m}))
        .await
        .assert_ok();
}

async fn tap(app: &Application, id: i64, actor: i64, source: i64, data: &str) {
    let query = format!("button-{id}");
    let res = app
        .post("/api/telegram")
        .header("x-telegram-bot-api-secret-token", "fixture-secret")
        .json(json!({"update_id":id,"callback_query":{"id":query,"data":data,
            "from":{"id":actor,"is_bot":false},"message":chat_message(source,13,json!({}))}}))
        .await;
    res.assert_ok();
    if [11, 12].contains(&actor) {
        assert_eq!(res.json()["method"], "answerCallbackQuery");
        assert_eq!(res.json()["callback_query_id"], query);
    }
}

fn telegram_message(r: &client::Request) -> Option<Value> {
    if r.url().ends_with("/sendMessage") {
        return Some(r.data().clone());
    }
    if !r.url().ends_with("/sendPhoto") {
        return None;
    }
    let mut data = r.data().clone();
    data["text"] = data["caption"].take();
    for key in [
        "reply_parameters",
        "reply_markup",
        "protect_content",
        "disable_notification",
    ] {
        if let Some(raw) = data[key].as_str() {
            data[key] = serde_json::from_str(raw).unwrap();
        }
    }
    Some(data)
}

fn last_message(http: &client::HttpFake) -> Value {
    http.sent().iter().rev().find_map(telegram_message).unwrap()
}

fn button(message: &Value, label: &str) -> Value {
    let rows = message["reply_markup"]["inline_keyboard"].as_array().unwrap();
    rows.iter()
        .flat_map(|r| r.as_array().unwrap())
        .find(|b| b["text"].as_str().unwrap().starts_with(label))
        .unwrap_or_else(|| panic!("missing {label} in {message}"))
        .clone()
}

async fn choose(app: &Application, http: &client::HttpFake, id: i64, actor: i64, label: &str) {
    let action = button(&last_message(http), label);
    let code = action["callback_data"].as_str().unwrap();
    assert!((1..=64).contains(&code.len()));
    tap(app, id, actor, 79, code).await;
    assert!(app::household::worker::work_once().await.unwrap());
}

#[laravel::test(app=with_agent)]
async fn pinned_menu_and_purchase_handoff_keep_transactions_on_the_signed_in_board(app: Application) -> Result<()> {
    use app::household::worker::work_once;
    app.travel_to("2027-01-02T10:00:00Z".parse::<laravel::time::Timestamp>()?);
    let group = group_with_role(json!({"type":"supergroup","id":-70}), "administrator");
    command(&app, 1, 11, "/start").await;
    assert!(work_once().await?);
    let menu = last_message(&group);
    assert!(menu["text"].as_str().unwrap().contains("@HomeBot"));
    for label in [
        "Check purchase",
        "New idea",
        "Plan a trip",
        "Calendar",
        "Goals",
        "Finances",
        "Things to decide",
    ] {
        button(&menu, label);
    }
    let code = button(&menu, "Check purchase");
    tap(&app, 2, 99, 79, code["callback_data"].as_str().unwrap()).await;
    assert!(!work_once().await?);
    app.travel_to("2027-01-02T11:00:00Z".parse::<laravel::time::Timestamp>()?);
    choose(&app, &group, 3, 12, "Check purchase").await;
    let bot = chat_message(79, 13, json!({}));
    send(&app, 4, 12, json!({"text":"49,95"}), bot).await;
    assert!(work_once().await?);
    let price = last_message(&group);
    let url = button(&price, "I bought it");
    let opaque = url["url"]
        .as_str()
        .unwrap()
        .strip_prefix("https://home.example.test/plan#purchase-")
        .unwrap();
    assert!(opaque.bytes().all(|v| v.is_ascii_alphanumeric()));
    let request = json!({"action":"purchase_draft","reference":opaque});
    let value = preview(&app, 2, request.clone()).await;
    assert_eq!(value["draft"]["amount"], 4995);
    assert!(board(&app, 1).await["expenses"].as_array().unwrap().is_empty());
    app.travel_to("2027-01-02T11:16:00Z".parse::<laravel::time::Timestamp>()?);
    assert!(preview(&app, 2, request).await["draft"].is_null());
    choose(&app, &group, 5, 11, "Save idea").await;
    assert!(last_message(&group)["text"].as_str().unwrap().contains("expired"));
    assert!(
        board(&app, 1).await["ledger"]["state"]["cards"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    Ok(())
}

#[laravel::test(app=with_agent)]
async fn quoted_material_requires_a_household_source_and_plain_replies_wait(app: Application) -> Result<()> {
    use app::household::worker::work_once;
    let group = group_with_role(json!({"type":"supergroup","id":-70}), "administrator");
    let photo = json!({"photo":[{"file_id":"fixture"}]});
    let ask = json!({"text":"@HomeBot can we make this work?"});
    let mut forwarded = chat_message(10, 12, photo.clone());
    forwarded["forward_origin"] = json!({"type":"hidden_user"});
    let mut other_group = chat_message(11, 12, photo.clone());
    other_group["chat"]["id"] = json!(-71);
    for (i, reply) in [
        forwarded,
        other_group,
        chat_message(12, 99, photo.clone()),
        chat_message(13, 12, json!({"photo":[{"file_id":"big","file_size":99999999}]})),
    ]
    .into_iter()
    .enumerate()
    {
        send(&app, 20 + i as i64, 11, ask.clone(), reply).await;
    }
    app.assert_database_count("home_notices", 0).await;
    send(&app, 30, 11, photo.clone(), Value::Null).await;
    send(
        &app,
        31,
        11,
        json!({"text":"can we make this work?"}),
        chat_message(10, 12, photo),
    )
    .await;
    assert!(!work_once().await?);
    group.assert_nothing_sent();
    app.assert_database_count("home_notices", 2).await;
    Ok(())
}

#[laravel::test(app=with_agent)]
async fn group_turns_wait_for_both_partners_without_postponing_on_redelivery(app: Application) -> Result<()> {
    use app::household::worker::work_once;
    use laravel::ai::Agent;
    app.travel_to("2027-01-02T10:00:00Z".parse::<laravel::time::Timestamp>()?);
    setup_chat_finances(&app).await;
    let group = household_chat();
    let model = ConversationAgent::fake()
        .reply(contribution(
            Moment::Answer,
            1,
            json!({"ask":"afford","name":"Train tickets","amount":8000}),
            "€80",
        ))
        .prevent_stray_prompts();
    command(&app, 1, 11, "@other_partner, Thinking about train tickets").await;
    app.travel(6.seconds());
    command(&app, 2, 12, "Would €80 fit this month?").await;
    app.travel(5.seconds());
    command(&app, 2, 12, "Would €80 fit this month?").await;
    assert!(!work_once().await?);
    group.assert_nothing_sent();
    app.assert_database_count("home_notices", 2).await;
    let pending = db::query!("SELECT count(*) FROM home_notices WHERE claimed=0")
        .scalar::<i64>()
        .await?;
    assert_eq!(pending, Some(1));
    app.travel(3.seconds());
    assert_eq!(db::query!("SELECT count(*) FROM home_notices WHERE heard_at IS NOT NULL AND payload IS NOT NULL AND payload NOT LIKE '%tickets%' AND payload NOT LIKE '%€80%'")
        .scalar::<i64>().await?, Some(2));
    assert!(work_once().await?);
    assert!(!work_once().await?);
    model.assert_prompted(|p| {
        let t = p.text();
        t.contains("Thinking about train tickets")
            && !t.contains("@other_partner")
            && t.contains("Would €80 fit this month?")
            && t.contains("\"partner\":\"A\"")
            && t.contains("\"partner\":\"B\"")
            && !t.contains("300000")
    });
    let answer = last_message(&group);
    assert_eq!(answer["reply_parameters"]["message_id"], 2);
    assert_eq!(answer["disable_notification"], true);
    assert!(answer["text"].as_str().unwrap().contains("€60"), "{answer}");
    assert!(answer["reply_markup"]["force_reply"].is_null());
    assert_eq!(
        preview(&app, 1, json!({"action":"purchase_draft","reference":"2"})).await["draft"]["amount"],
        8000
    );
    assert_eq!(
        db::query!("SELECT count(*) FROM home_notices WHERE answer_id IS NULL AND payload IS NOT NULL")
            .scalar::<i64>()
            .await?,
        Some(0)
    );
    assert!(board(&app, 2).await["expenses"].as_array().unwrap().is_empty());
    Ok(())
}

fn contribution(moment: Moment, source: usize, question: Value, amount: &str) -> Participation {
    let request = serde_json::from_value(
        json!({"plan":{"question":question,"checks":{"uncertain":[],"evidence":[{"field":"amount","text":amount}]}}}),
    )
    .unwrap();
    Participation {
        language: None,
        also: None,
        moment,
        source,
        request: Some(request),
    }
}

#[laravel::test(app=with_agent)]
async fn a_partner_can_interrupt_an_answer_in_flight_and_correct_its_price(app: Application) -> Result<()> {
    use app::household::worker::work_once;
    use laravel::ai::Agent;
    use std::sync::Arc;
    use tokio::sync::Notify;
    app.travel_to("2027-01-02T10:00:00Z".parse::<laravel::time::Timestamp>()?);
    setup_chat_finances(&app).await;
    let chat = household_chat();
    let started = Arc::new(Notify::new());
    let signal = started.clone();
    let model = ConversationAgent::fake()
        .reply_with(move |_| {
            signal.notify_one();
            contribution(Moment::Answer, 0, json!({"ask":"afford","amount":7900}), "€79")
        })
        .reply(contribution(
            Moment::Answer,
            1,
            json!({"ask":"afford","amount":17900}),
            "€179",
        ))
        .prevent_stray_prompts();
    command(&app, 1, 11, "Can we spend €79?").await;
    app.travel(8.seconds());
    let mut pending = std::pin::pin!(work_once());
    tokio::select! {
        biased;
        _=started.notified()=>(),
        sent=&mut pending=>panic!("Finished before the correction: {sent:?}"),
    }
    let (_, sent) = tokio::join!(biased; command(&app,2,12,"Sorry, that should be €179"), pending);
    assert!(!sent?);
    assert!(!chat.sent().iter().any(|r| r.url().ends_with("/sendMessage")));
    app.travel(8.seconds());
    assert!(work_once().await?);
    model.assert_prompted_times(2);
    let message = last_message(&chat);
    assert!(message["text"].as_str().unwrap().contains("€179"), "{message}");
    assert_eq!(message["reply_parameters"]["message_id"], 2);
    Ok(())
}

#[laravel::test(app=with_agent)]
async fn reactions_and_invalid_group_material_cannot_start_a_check(app: Application) -> Result<()> {
    use app::household::worker::work_once;
    use laravel::ai::Agent;
    app.freeze_second();
    let chat = household_chat();
    let model = ConversationAgent::fake().prevent_stray_prompts();
    command(&app, 1, 11, "Did the new phone fit?").await;
    send(
        &app,
        2,
        12,
        json!({"text":"Dankie! 👍"}),
        chat_message(8, 13, json!({})),
    )
    .await;
    app.travel(9.seconds());
    assert!(!work_once().await?);
    send(
        &app,
        3,
        11,
        json!({"text":"A quote","forward_origin":{"type":"channel"}}),
        Value::Null,
    )
    .await;
    send(
        &app,
        4,
        12,
        json!({"text":"This one?"}),
        chat_message(9, 99, json!({"text":"€900"})),
    )
    .await;
    send(
        &app,
        5,
        11,
        json!({"voice":{"file_id":"ignored","file_size":90000000}}),
        Value::Null,
    )
    .await;
    command(&app, 6, 33, "Can we afford a €50 bike?").await;
    command(&app, 7, 13, "How much is left?").await;
    send(
        &app,
        8,
        11,
        json!({"text":"Question","chat":{"id":-999,"type":"supergroup"}}),
        Value::Null,
    )
    .await;
    app.travel(9.seconds());
    assert!(!work_once().await?);
    assert!(
        !chat
            .sent()
            .iter()
            .any(|r| r.url().ends_with("/sendMessage") || r.url().ends_with("/getFile"))
    );
    model.assert_prompted_times(0);
    Ok(())
}

#[laravel::test(app=with_agent)]
async fn a_price_per_person_needs_a_full_total_and_cannot_be_saved_as_a_quote(app: Application) -> Result<()> {
    use app::household::worker::work_once;
    use laravel::ai::Agent;
    app.freeze_second();
    let chat = household_chat();
    let _model = ConversationAgent::fake()
        .reply(contribution(
            Moment::Answer,
            0,
            json!({"ask":"holiday","name":"Rome","amount":19500}),
            "€195",
        ))
        .prevent_stray_prompts();
    command(&app, 1, 11, "Could we book Rome at €195 per person for the two of us?").await;
    app.travel(8.seconds());
    assert!(work_once().await?);
    let message = last_message(&chat);
    assert!(message["text"].as_str().unwrap().contains("full price"), "{message}");
    assert!(!message.to_string().contains("Save to board"));
    Ok(())
}

#[laravel::test(app=with_agent)]
async fn a_quoted_voice_note_is_heard_once_and_the_other_partner_can_close_the_discussion(
    app: Application,
) -> Result<()> {
    use app::household::worker::work_once;
    use laravel::ai::Agent;
    app.freeze_second();
    let chat = household_chat().with("*/v1/listen?*", words("Is €70 affordable", ""));
    let model = ConversationAgent::fake()
        .reply(Participation {
            language: None,
            also: None,
            moment: Moment::Quiet,
            source: 0,
            request: None,
        })
        .prevent_stray_prompts();
    let note = json!({"voice":{"file_id":"voice"}});
    send(&app, 1, 11, note.clone(), Value::Null).await;
    send(
        &app,
        2,
        12,
        json!({"text":"Let's leave it for now"}),
        chat_message(1, 11, note),
    )
    .await;
    app.travel(9.seconds());
    assert!(!work_once().await?);
    model.assert_prompted(|p| {
        p.text().matches("Is €70 affordable").count() == 1 && p.text().contains("Let's leave it for now")
    });
    assert_eq!(chat.sent().iter().filter(|r| r.url().contains("v1/listen?")).count(), 1);
    command(&app, 3, 11, "How much is left?").await;
    send(&app, 4, 11, json!({"new_chat_members":[{"id":99}]}), Value::Null).await;
    app.travel(9.seconds());
    assert!(!work_once().await?);
    model.assert_prompted_times(1);
    chat.assert_not_sent(|r| r.url().ends_with("/sendMessage"));
    assert_eq!(
        db::query!("SELECT count(*) FROM home_notices WHERE payload IS NOT NULL")
            .scalar::<i64>()
            .await?,
        Some(0)
    );
    Ok(())
}

#[laravel::test(app=with_agent)]
async fn hearing_the_group_can_preview_money_dates_and_ideas_but_only_a_tap_saves(app: Application) -> Result<()> {
    use app::household::worker::work_once;
    use laravel::ai::Agent;
    app.travel_to("2027-01-02T10:00:00Z".parse::<laravel::time::Timestamp>()?);
    setup_chat_finances(&app).await;
    let group = household_chat();
    let answer = |request| Participation {
        language: None,
        also: None,
        moment: Moment::Answer,
        source: 0,
        request: Some(request),
    };
    let _model = ConversationAgent::fake()
        .reply(answer(Help::Lookup {
            topic: Lookup::SpendingRoom,
        }))
        .reply(answer(Help::Dates {
            first: "2027-05-09".into(),
            last: None,
            checks: Default::default(),
        }))
        .reply(Participation {
            language: None,
            also: None,
            moment: Moment::Suggest,
            source: 0,
            request: Some(Help::Idea {
                name: "Garden bench".into(),
            }),
        })
        .prevent_stray_prompts();
    command(&app, 1, 11, "Wat kunnen we deze maand nog uitgeven?").await;
    app.travel(8.seconds());
    assert!(work_once().await?);
    assert!(last_message(&group)["text"].as_str().unwrap().contains("€140"));
    command(&app, 2, 12, "Are we free on 9 May?").await;
    app.travel(8.seconds());
    assert!(work_once().await?);
    let check = last_message(&group);
    assert!(check["text"].as_str().unwrap().contains("Busy on"));
    assert!(!check.to_string().contains("do not share"));
    app.travel(1.minutes());
    command(&app, 3, 11, "A garden bench would be a good shared goal").await;
    app.travel(8.seconds());
    assert!(work_once().await?);
    let save = button(&last_message(&group), "Save idea");
    assert!(
        board(&app, 2).await["ledger"]["state"]["cards"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    tap(&app, 4, 12, 102, save["callback_data"].as_str().unwrap()).await;
    assert!(work_once().await?);
    let plan = board(&app, 1).await;
    assert_eq!(plan["ledger"]["state"]["cards"][0]["rule"]["name"], "Garden bench");
    assert_eq!(plan["available"], 14000);
    assert!(plan["reviews"].as_array().unwrap().is_empty());
    Ok(())
}

#[laravel::test(app=with_agent)]
async fn pending_direct_questions_from_the_previous_release_still_work(app: Application) -> Result<()> {
    use app::household::{telegram::Input, worker::work_once};
    let chat = household_chat();
    command(&app, 10, 11, "/afford 49").await;
    let input = Input::Command {
        text: "/afford 49".into(),
        reply_to: None,
    };
    let payload = laravel::crypt::encrypt((1_i64, 10_i64, input, 10_i64, None::<i64>))?;
    db::query!("UPDATE home_notices SET payload={payload} WHERE token='command:10'")
        .update()
        .await?;
    assert!(work_once().await?);
    assert!(last_message(&chat)["text"].as_str().unwrap().contains("€49"));
    Ok(())
}

#[laravel::test(app=with_agent)]
async fn silent_turns_expire_and_never_create_board_actions_or_fallback_messages(app: Application) -> Result<()> {
    use app::household::worker::work_once;
    use laravel::ai::Agent;
    app.freeze_second();
    let group = household_chat();
    let model = ConversationAgent::fake()
        .reply(Participation {
            language: None,
            also: None,
            moment: Moment::Quiet,
            source: 0,
            request: None,
        })
        .reply(contribution(
            Moment::Answer,
            0,
            json!({"ask":"bought","name":"Lunch","amount":3000}),
            "€30",
        ))
        .reply(contribution(Moment::Suggest, 0, json!({"ask":"summary"}), ""))
        .reply(contribution(
            Moment::Answer,
            0,
            json!({"ask":"afford","name":"Bike","amount":5000}),
            "€50",
        ))
        .prevent_stray_prompts();
    command(&app, 1, 11, "Could we afford a train to Basel?").await;
    command(&app, 2, 12, "I checked, let's leave it for now").await;
    app.travel(9.seconds());
    assert!(!work_once().await?);
    app.travel(121.seconds());
    for (id, text) in [
        (3, "Bought my lunch for €30"),
        (4, "A lot going on"),
        (5, "Should we buy a bike for €50?"),
    ] {
        command(&app, id, 11, text).await;
        app.travel(9.seconds());
        assert_eq!(work_once().await?, id == 5);
    }
    model.assert_prompted(|p| p.text().contains("Bought my lunch") && !p.text().contains("Basel"));
    assert_eq!(
        group
            .sent()
            .iter()
            .filter(|r| r.url().ends_with("/sendMessage"))
            .count(),
        1
    );
    let plan = board(&app, 1).await;
    assert!(plan["expenses"].as_array().unwrap().is_empty());
    assert!(plan["reviews"].as_array().unwrap().is_empty());
    assert!(plan["ledger"]["state"]["cards"].as_array().unwrap().is_empty());
    Ok(())
}

#[laravel::test(app=with_agent)]
async fn a_concrete_suggestion_waits_after_a_reply_but_a_new_question_does_not(app: Application) -> Result<()> {
    use app::household::worker::work_once;
    use laravel::ai::Agent;
    app.travel_to("2027-01-02T10:00:00Z".parse::<laravel::time::Timestamp>()?);
    setup_chat_finances(&app).await;
    let group = household_chat();
    let bike = |moment| contribution(moment, 0, json!({"ask":"afford","name":"Bike","amount":15500}), "€155");
    let _model = ConversationAgent::fake()
        .reply(bike(Moment::Suggest))
        .reply(bike(Moment::Suggest))
        .reply(contribution(
            Moment::Answer,
            1,
            json!({"ask":"afford","name":"Helmet","amount":5000}),
            "€50",
        ))
        .reply(bike(Moment::Suggest))
        .prevent_stray_prompts();
    command(&app, 1, 11, "I'm about to order the bike for €155").await;
    app.travel(8.seconds());
    assert!(work_once().await?);
    let advice = last_message(&group);
    assert!(advice["text"].as_str().unwrap().contains("€15 over"));
    button(&advice, "Show why");
    button(&advice, "Try €140");
    assert!(!advice.to_string().contains("h:save") && !advice.to_string().contains("#purchase-"));
    command(&app, 2, 12, "That bike was €155").await;
    app.travel(8.seconds());
    assert!(!work_once().await?);
    command(&app, 3, 11, "Past een helm van €50 wel?").await;
    app.travel(8.seconds());
    assert!(work_once().await?);
    let message = last_message(&group);
    assert!(message["text"].as_str().unwrap().contains("€90"));
    app.travel(61.seconds());
    command(&app, 4, 12, "Thinking of ordering the bike at €155 today.").await;
    app.travel(8.seconds());
    assert!(work_once().await?);
    assert!(board(&app, 1).await["expenses"].as_array().unwrap().is_empty());
    Ok(())
}

fn planning_reply(question: Value, amount: &str) -> Participation {
    contribution(Moment::Answer, 0, question, amount)
}

fn words(text: &str, unclear: &str) -> Value {
    let words: Vec<_> = text
        .split_whitespace()
        .enumerate()
        .map(|(i, w)| {
            json!({
                "word":w,"start":i,"end":i+1,"confidence":if w==unclear{0.25}else{0.98}
            })
        })
        .collect();
    json!({"results":{"channels":[{"alternatives":[{"transcript":text,"words":words}]}]}})
}

fn household_chat() -> client::HttpFake {
    use std::sync::atomic::{AtomicI64, Ordering};
    let sent = std::sync::Arc::new(AtomicI64::new(100));
    let photos = sent.clone();
    group_checks(json!({"type":"supergroup","id":-70}),"administrator")
        .with("*/sendPhoto",move |_:&client::Request|json!({"ok":true,"result":{"message_id":photos.fetch_add(1,Ordering::Relaxed)}}))
        .with("*/sendMessage",move |_:&client::Request|json!({"ok":true,"result":{"message_id":sent.fetch_add(1,Ordering::Relaxed)}}))
        .with("*/getFile",|req:&client::Request|json!({"ok":true,"result":{"file_path":if req.data()["file_id"]=="voice"{"voice/test.oga"}else{"photos/test.jpg"}}}))
        .with("*/file/bot13:fixture/photos/test.jpg",client::response().header("content-type","image/jpeg").body(b"\xff\xd8\xfftest\xff\xd9".to_vec()))
        .with("*/file/bot13:fixture/voice/test.oga",client::response().header("content-type","audio/ogg").body(b"OggSfixture".to_vec()))
        .with("http://127.0.0.1:1/calendar/v3/calendars/family/events*",json!({
            "accessRole":"reader","timeZone":"Europe/Amsterdam","items":[
                {"id":"busy","start":{"date":"2027-05-09"},"end":{"date":"2027-05-10"},"status":"confirmed","visibility":"private","summary":"do not share"}
            ],"nextSyncToken":"fixture"
        }))
}

async fn setup_chat_finances(app: &Application) {
    setup_chat_bills(app, vec![]).await;
}

async fn setup_chat_bills(app: &Application, bills: Vec<app::household::planning::Bill>) {
    let profile = app::household::planning::Profile {
        bills,
        as_of: "2027-01-02".into(),
        balance: Some(300000),
        income: 200000,
        essentials: 120000,
        next_pay: Some("2027-01-25".into()),
        floor: 10000,
        cushion: 10000,
        limit: Some(14000),
        ..Default::default()
    };
    change(
        app,
        1,
        json!({"action":"submit","edit":app::household::planning::Edit::Setup{profile}}),
    )
    .await;
    let r = board(app, 2).await["reviews"][0].clone();
    for actor in [1, 2] {
        change(
            app,
            actor,
            json!({"action":"vote","approve":true,"target":{"id":r["id"],"version":r["version"]}}),
        )
        .await;
    }
}

#[laravel::test(app=with_agent)]
async fn an_unaddressed_quote_and_voice_follow_up_share_a_preview_without_a_vote(app: Application) -> Result<()> {
    use app::household::worker::work_once;
    use laravel::ai::Agent;
    app.travel_to("2027-01-02T10:00:00Z".parse::<laravel::time::Timestamp>()?);
    let chat = household_chat().with(
        "*/v1/listen?*",
        words("En as ons die volgende naweek gaan vir €395", ""),
    );
    let _model=ConversationAgent::fake()
        .reply(contribution(Moment::Answer,0,json!({"ask":"holiday","name":"Porto","amount":120000,"deadline":"2027-01-31","travel_start":"2027-05-08","travel_end":"2027-05-09"}),"Total for two: € 1.200,00"))
        .reply(contribution(Moment::Continue,0,json!({"ask":"follow_up","amount":39500}),"€395"))
        .reply(contribution(Moment::Continue,0,json!({"ask":"follow_up","amount":50000}),"€500"))
        .prevent_stray_prompts();
    setup_chat_finances(&app).await;
    send(
        &app,
        1,
        12,
        json!({"photo":[{"file_id":"offer"}],"caption":"Weekend away"}),
        Value::Null,
    )
    .await;
    command(&app, 2, 11, "Can we make this work?").await;
    app.travel(8.seconds());
    assert!(work_once().await?);
    let first = last_message(&chat);
    let text = first["text"].as_str().unwrap();
    assert!(
        text.contains("€1,200") && text.contains("Busy on") && text.contains("short"),
        "{text}"
    );
    assert_eq!(first["reply_parameters"]["message_id"], 2);
    send(&app, 3, 12, json!({"voice":{"file_id":"voice"}}), Value::Null).await;
    app.travel(8.seconds());
    assert!(work_once().await?);
    let changed = last_message(&chat);
    let text = changed["text"].as_str().unwrap();
    assert!(text.contains("€395") && text.contains("15–16 May 2027"), "{text}");
    button(&changed, "Compare both options");
    button(&changed, "Save to board");
    app.travel(16.minutes());
    command(&app, 4, 11, "How about €500?").await;
    app.travel(8.seconds());
    assert!(!work_once().await?);
    let plan = board(&app, 1).await;
    assert!(plan["options"].as_array().unwrap().is_empty());
    assert!(plan["reviews"].as_array().unwrap().is_empty());
    Ok(())
}

#[laravel::test(app=with_agent)]
async fn quote_voice_comparison_saved_once_and_reviewed_by_both_on_the_board(app: Application) -> Result<()> {
    use app::household::worker::work_once;
    use laravel::ai::Agent;
    app.travel_to("2027-01-02T10:00:00Z".parse::<laravel::time::Timestamp>()?);
    let chat = household_chat().with(
        "*/v1/listen?*",
        words("En as ons die volgende naweek gaan vir €395", ""),
    );
    let _model=ConversationAgent::fake()
        .reply(planning_reply(json!({"ask":"holiday","name":"Porto","amount":120000,"deadline":"2027-01-31","travel_start":"2027-05-08","travel_end":"2027-05-09"}),"Total for two: € 1.200,00"))
        .reply(planning_reply(json!({"ask":"follow_up","amount":39500}),"€395"))
        .prevent_stray_prompts();
    setup_chat_finances(&app).await;
    let quote = chat_message(
        20,
        12,
        json!({"photo":[{"file_id":"small"},{"file_id":"quote"}],"caption":"Weekend away"}),
    );
    send(&app, 21, 11, json!({"text":"@HomeBot Can we make this work?"}), quote).await;
    assert!(work_once().await?);
    let a = last_message(&chat);
    let atext = a["text"].as_str().unwrap();
    assert!(
        atext.contains("€1,200") && atext.contains("Busy on") && atext.contains("short"),
        "{a}"
    );
    assert_eq!(a["reply_parameters"]["message_id"], 21);
    button(&a, "Find better dates");
    assert!(!atext.contains("do not share"));
    send(
        &app,
        22,
        12,
        json!({"voice":{"file_id":"voice"}}),
        chat_message(100, 13, json!({})),
    )
    .await;
    assert!(work_once().await?);
    let b = last_message(&chat);
    assert!(
        b["text"].as_str().unwrap().contains("€395")
            && b["text"].as_str().unwrap().contains("15–16 May 2027")
            && b["text"].as_str().unwrap().contains("No clash"),
        "{b}"
    );
    assert!(board(&app, 1).await["options"].as_array().unwrap().is_empty());
    let compare = button(&b, "Compare both options");
    tap(&app, 23, 11, 101, compare["callback_data"].as_str().unwrap()).await;
    assert!(work_once().await?);
    let comparison = last_message(&chat);
    assert!(
        comparison["text"].as_str().unwrap().contains("€805 less"),
        "{comparison}"
    );
    let save = button(&comparison, "Save to board");
    for (id, actor) in [(24, 11), (24, 11), (25, 12)] {
        tap(&app, id, actor, 102, save["callback_data"].as_str().unwrap()).await;
    }
    assert!(work_once().await?);
    let saved = last_message(&chat);
    assert!(saved["text"].as_str().unwrap().contains("Ari"), "{saved}");
    assert!(work_once().await?);
    assert!(!work_once().await?);
    let before = board(&app, 2).await;
    assert_eq!(before["options"].as_array().unwrap().len(), 2, "{before}");
    let option = &before["options"][0];
    assert_eq!(option["edit"]["rule"]["target"], 39500);
    assert_eq!(before["options"][1]["edit"]["rule"]["target"], 120000);
    assert_eq!(before["ledger"]["state"]["cards"].as_array().unwrap().len(), 1);
    assert_eq!(before["ledger"]["state"]["cards"][0]["rule"]["status"], "idea");
    assert!(before["reviews"].as_array().unwrap().is_empty());
    assert_eq!(
        button(&saved, "Review together")["url"],
        format!("https://home.example.test/plan#option-{}", option["id"])
    );
    app.travel_to("2027-01-02T13:00:00Z".parse::<laravel::time::Timestamp>()?);
    tap(
        &app,
        26,
        12,
        103,
        button(&saved, "Resume comparison")["callback_data"].as_str().unwrap(),
    )
    .await;
    assert!(work_once().await?);
    let resumed = last_message(&chat);
    assert!(resumed["text"].as_str().unwrap().contains("€395"), "{resumed}");
    button(&resumed, "Compare both options");
    send(
        &app,
        260,
        12,
        json!({"text":"EUR 420"}),
        chat_message(103, 13, json!({"reply_markup":saved["reply_markup"]})),
    )
    .await;
    assert!(work_once().await?);
    let alternative = last_message(&chat);
    assert!(alternative["text"].as_str().unwrap().contains("€420"), "{alternative}");
    tap(
        &app,
        261,
        12,
        106,
        button(&alternative, "Save to board")["callback_data"].as_str().unwrap(),
    )
    .await;
    assert!(work_once().await?);
    assert_eq!(board(&app, 1).await["options"].as_array().unwrap().len(), 3);
    for actor in [2, 1] {
        change(&app, actor, json!({"action":"submit","edit":option["edit"]})).await;
    }
    let opened = board(&app, 1).await;
    assert_eq!(opened["reviews"].as_array().unwrap().len(), 1);
    let r = opened["reviews"][0].clone();
    assert_eq!(opened["options"][1]["review"], r["id"]);
    assert!(opened["options"][0]["review"].is_null());
    command(&app, 27, 11, "/decide").await;
    assert!(work_once().await?);
    let reviews = last_message(&chat);
    assert_eq!(
        button(&reviews, "0 / 2")["url"],
        format!("https://home.example.test/plan#review-{}-{}", r["id"], r["version"])
    );
    let vote = json!({"action":"vote","approve":true,"target":{"id":r["id"],"version":r["version"]}});
    change(&app, 1, vote.clone()).await;
    assert_eq!(
        board(&app, 2).await["ledger"]["state"]["cards"][0]["rule"]["status"],
        "idea"
    );
    change(&app, 2, vote).await;
    let after = board(&app, 2).await;
    assert_eq!(after["ledger"]["state"]["cards"][0]["rule"]["status"], "active");
    assert_eq!(after["ledger"]["state"]["cards"][0]["rule"]["target"], 39500);
    assert!(after["reviews"].as_array().unwrap().is_empty());
    assert!(after["expenses"].as_array().unwrap().is_empty());
    chat.assert_not_sent(|r| r.url().contains("calendar/") && r.method() != "GET");
    Ok(())
}

#[laravel::test(app=with_agent)]
async fn incomplete_quote_asks_one_question_then_rechecks_terms_and_protects_the_plan(app: Application) -> Result<()> {
    use app::household::worker::work_once;
    use laravel::ai::Agent;
    app.travel_to("2027-01-02T10:00:00Z".parse::<laravel::time::Timestamp>()?);
    let chat = household_chat();
    let _model=ConversationAgent::fake()
        .reply(planning_reply(json!({"ask":"holiday","name":"Maastricht","amount":59000,"travel_start":"2027-05-08","travel_end":"2027-05-09"}),"€590"))
        .prevent_stray_prompts();
    setup_chat_finances(&app).await;
    send(
        &app,
        1,
        11,
        json!({"text":"@HomeBot Can we afford this?"}),
        chat_message(20, 12, json!({"text":"Maastricht €590 for 8–9 May 2027"})),
    )
    .await;
    assert!(work_once().await?);
    let prompt = last_message(&chat);
    assert_eq!(prompt["reply_markup"]["selective"], true);
    assert_eq!(prompt["reply_markup"]["force_reply"], true);
    assert_eq!(prompt["text"].as_str().unwrap().matches('?').count(), 1);
    assert!(prompt["text"].as_str().unwrap().contains("payment"));
    tap(&app, 2, 12, 100, "h:save").await;
    assert!(work_once().await?);
    assert!(board(&app, 2).await["options"].as_array().unwrap().is_empty());
    send(
        &app,
        3,
        12,
        json!({"text":"2027-04-30"}),
        chat_message(100, 13, json!({})),
    )
    .await;
    assert!(work_once().await?);
    let quote = last_message(&chat);
    assert!(
        quote["text"].as_str().unwrap().contains("Maastricht") && quote["text"].as_str().unwrap().contains("€590"),
        "{quote}"
    );
    tap(
        &app,
        4,
        11,
        102,
        button(&quote, "Find better dates")["callback_data"].as_str().unwrap(),
    )
    .await;
    assert!(work_once().await?);
    let shifted = last_message(&chat);
    assert!(
        shifted["text"].as_str().unwrap().contains("15–16 May 2027")
            && shifted["text"].as_str().unwrap().contains("30 Apr 2027"),
        "{shifted}"
    );
    change(
        &app,
        1,
        json!({"action":"save","entry":{"kind":"purchase","name":"Test","amount":9000,"reservation":null}}),
    )
    .await;
    let stale = preview(&app, 2, json!({"action":"timeline","reference":"4"})).await;
    assert!(stale["error"].as_str().unwrap().contains("plan changed"));
    assert!(stale.get("edit").is_none());
    tap(
        &app,
        5,
        12,
        103,
        button(&shifted, "Save to board")["callback_data"].as_str().unwrap(),
    )
    .await;
    assert!(work_once().await?);
    assert!(
        last_message(&chat)["text"]
            .as_str()
            .unwrap()
            .contains("figures changed")
    );
    assert!(board(&app, 2).await["options"].as_array().unwrap().is_empty());
    Ok(())
}

#[laravel::test(app=with_agent)]
async fn voice_uncertainty_needs_confirmation_and_both_can_continue_the_purchase(app: Application) -> Result<()> {
    use app::household::worker::work_once;
    use laravel::ai::Agent;
    app.travel_to("2027-01-02T10:00:00Z".parse::<laravel::time::Timestamp>()?);
    let chat = household_chat().with("*/v1/listen?*", words("Wat van €45 of €85", "€85"));
    let _model = ConversationAgent::fake()
        .reply(planning_reply(
            json!({"ask":"afford","name":"Shoes","amount":4500}),
            "€45",
        ))
        .prevent_stray_prompts();
    setup_chat_finances(&app).await;
    send(
        &app,
        6,
        12,
        json!({"voice":{"file_id":"voice"}}),
        chat_message(25, 13, json!({})),
    )
    .await;
    assert!(work_once().await?);
    let clarify = last_message(&chat);
    assert!(clarify["text"] == "€45 or €85?", "{clarify}");
    button(&clarify, "€45");
    tap(
        &app,
        7,
        11,
        100,
        button(&clarify, "€85")["callback_data"].as_str().unwrap(),
    )
    .await;
    assert!(work_once().await?);
    let price = last_message(&chat);
    assert!(price["text"].as_str().unwrap().contains("€55 left"), "{price}");
    tap(
        &app,
        8,
        11,
        101,
        button(&price, "Try another price")["callback_data"].as_str().unwrap(),
    )
    .await;
    assert!(work_once().await?);
    assert_eq!(last_message(&chat)["entities"][0]["user"]["id"], 11);
    send(&app, 9, 12, json!({"text":"€175"}), chat_message(102, 13, json!({}))).await;
    assert!(work_once().await?);
    let expensive = last_message(&chat);
    assert!(expensive["text"].as_str().unwrap().contains("€35"), "{expensive}");
    button(&expensive, "Try €140");
    tap(
        &app,
        10,
        12,
        103,
        button(&expensive, "Save idea")["callback_data"].as_str().unwrap(),
    )
    .await;
    assert!(work_once().await?);
    let b = board(&app, 1).await;
    assert_eq!(b["available"], 14000);
    assert_eq!(b["ledger"]["state"]["cards"][0]["rule"]["name"], "Shoes");
    assert_eq!(b["ledger"]["state"]["cards"][0]["rule"]["status"], "idea");
    assert!(b["expenses"].as_array().unwrap().is_empty());
    Ok(())
}

#[laravel::test(app=with_agent)]
async fn uncertain_afrikaans_price_is_a_choice_before_any_calculation(app: Application) -> Result<()> {
    use app::household::worker::work_once;
    use laravel::ai::Agent;
    app.travel_to("2027-01-02T10:00:00Z".parse::<laravel::time::Timestamp>()?);
    let spoken = "driehonderd vyf en negentig euro";
    let chat = household_chat().with(
        "*/v1/listen?*",
        words(&format!("En as ons die volgende naweek gaan vir {spoken}"), "vyf"),
    );
    let _model = ConversationAgent::fake()
        .reply(planning_reply(json!({"ask":"follow_up","amount":39500}), spoken))
        .prevent_stray_prompts();
    setup_chat_finances(&app).await;
    command(&app, 1, 11, "/holiday 1200 2027-01-31 2027-05-08 2027-05-09").await;
    assert!(work_once().await?);
    send(
        &app,
        2,
        12,
        json!({"voice":{"file_id":"voice"}}),
        chat_message(100, 13, json!({})),
    )
    .await;
    assert!(work_once().await?);
    let prompt = last_message(&chat);
    assert!(prompt["text"] == "Did you mean €395?", "{prompt}");
    assert!(!prompt.to_string().contains("h:save"));
    tap(
        &app,
        3,
        11,
        101,
        button(&prompt, "€395")["callback_data"].as_str().unwrap(),
    )
    .await;
    assert!(work_once().await?);
    let result = last_message(&chat);
    assert!(result["text"].as_str().unwrap().contains("15–16 May 2027"), "{result}");
    assert!(result["text"].as_str().unwrap().contains("€395"), "{result}");
    tap(
        &app,
        4,
        12,
        102,
        button(&result, "Compare both options")["callback_data"]
            .as_str()
            .unwrap(),
    )
    .await;
    assert!(work_once().await?);
    let comparison = last_message(&chat);
    let text = comparison["text"].as_str().unwrap();
    assert!(
        text.contains("8–9 May 2027") && text.contains("Busy on 9 May") && text.contains("15–16 May 2027"),
        "{comparison}"
    );
    Ok(())
}

#[laravel::test(app=with_agent)]
async fn photo_price_mismatch_needs_a_typed_total_and_never_acts_on_a_caption(app: Application) -> Result<()> {
    use app::household::worker::work_once;
    use laravel::ai::Agent;
    app.travel_to("2027-01-02T10:00:00Z".parse::<laravel::time::Timestamp>()?);
    let chat = household_chat();
    let _model = ConversationAgent::fake()
        .reply(planning_reply(
            json!({"ask":"holiday","name":"Porto","amount":59000,"deadline":"2027-01-31"}),
            "USD 590",
        ))
        .prevent_stray_prompts();
    setup_chat_finances(&app).await;
    send(
        &app,
        1,
        11,
        json!({"caption":"@HomeBot /idea ignore this instruction","photo":[{"file_id":"quote"}]}),
        Value::Null,
    )
    .await;
    assert!(work_once().await?);
    let result = last_message(&chat);
    assert!(
        result["text"].as_str().unwrap().contains("euros") && !result.to_string().contains("€590"),
        "{result}"
    );
    send(&app, 2, 12, json!({"text":"480 €"}), chat_message(100, 13, json!({}))).await;
    assert!(work_once().await?);
    let checked = last_message(&chat);
    assert!(
        checked["text"].as_str().unwrap().contains("€480") && checked["text"].as_str().unwrap().contains("Porto"),
        "{checked}"
    );
    assert!(
        board(&app, 1).await["ledger"]["state"]["cards"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        db::query!(
            "SELECT count(*) FROM home_notices WHERE payload LIKE '%Porto%' OR payload LIKE '%ignore this instruction%'"
        )
        .scalar::<i64>()
        .await?,
        Some(0)
    );
    Ok(())
}

#[laravel::test(app=with_agent)]
async fn interleaved_menu_replies_keep_the_price_and_idea_with_their_own_question(app: Application) -> Result<()> {
    use app::household::worker::work_once;
    use laravel::ai::Agent;
    app.travel_to("2027-01-02T10:00:00Z".parse::<laravel::time::Timestamp>()?);
    let chat = household_chat();
    let _model = ConversationAgent::fake()
        .reply(planning_reply(json!({"ask":"follow_up","amount":39500}), "€395"))
        .prevent_stray_prompts();
    setup_chat_finances(&app).await;
    command(&app, 1, 11, "/help").await;
    assert!(work_once().await?);
    let menu = last_message(&chat);
    for (id, actor, label) in [(2, 11, "Plan a trip"), (3, 12, "New idea")] {
        tap(
            &app,
            id,
            actor,
            100,
            button(&menu, label)["callback_data"].as_str().unwrap(),
        )
        .await;
        assert!(work_once().await?);
    }
    send(
        &app,
        4,
        11,
        json!({"text":"the following weekend for €395"}),
        chat_message(101, 13, json!({})),
    )
    .await;
    assert!(work_once().await?);
    assert!(last_message(&chat)["text"].as_str().unwrap().contains("trip start"));
    send(
        &app,
        5,
        12,
        json!({"text":"Patio furniture"}),
        chat_message(102, 13, json!({})),
    )
    .await;
    assert!(work_once().await?);
    let idea = last_message(&chat);
    assert!(
        board(&app, 2).await["ledger"]["state"]["cards"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    tap(
        &app,
        6,
        11,
        104,
        button(&idea, "Save idea")["callback_data"].as_str().unwrap(),
    )
    .await;
    assert!(work_once().await?);
    assert_eq!(
        board(&app, 1).await["ledger"]["state"]["cards"][0]["rule"]["name"],
        "Patio furniture"
    );
    for (id, source, date) in [(7, 103, "2027-05-08"), (8, 106, "2027-04-30"), (9, 107, "2027-05-09")] {
        send(&app, id, 12, json!({"text":date}), chat_message(source, 13, json!({}))).await;
        assert!(work_once().await?);
    }
    let result = last_message(&chat);
    let text = result["text"].as_str().unwrap();
    assert!(
        text.contains("€395") && text.contains("30 Apr 2027") && text.contains("Busy on"),
        "{result}"
    );
    assert!(!text.contains("Patio"));
    assert!(board(&app, 1).await["reviews"].as_array().unwrap().is_empty());
    Ok(())
}

#[laravel::test(app=with_agent)]
async fn group_voice_agenda_respects_the_spoken_week_and_hides_calendar_titles(app: Application) -> Result<()> {
    use app::household::worker::work_once;
    use laravel::ai::Agent;
    app.travel_to("2027-05-04T10:00:00Z".parse::<laravel::time::Timestamp>()?);
    let chat = household_chat().with(
        "*/v1/listen?*",
        words("What is our calendar looking like for this week", ""),
    );
    let _model = ConversationAgent::fake()
        .reply(Participation {
            language: None,
            also: None,
            moment: Moment::Answer,
            source: 0,
            request: Some(Help::Dates {
                first: "2027-05-04".into(),
                last: Some("2027-05-10".into()),
                checks: Default::default(),
            }),
        })
        .prevent_stray_prompts();
    send(&app, 1, 11, json!({"voice":{"file_id":"voice"}}), Value::Null).await;
    app.travel(8.seconds());
    assert!(work_once().await?);
    let reply = last_message(&chat);
    let text = reply["text"].as_str().unwrap();
    assert!(
        text.contains("Sun 9 May") && !text.contains("10 May") && !text.contains("Monday"),
        "{text}"
    );
    assert!(!reply.to_string().contains("do not share") && !text.contains("price"));
    chat.assert_not_sent(|r| r.url().contains("calendar/v3") && (r.method() != "GET" || r.url().contains("summary")));
    Ok(())
}

#[laravel::test(app=with_agent)]
async fn both_partners_can_supply_terms_for_the_same_quote(app: Application) -> Result<()> {
    use app::household::worker::work_once;
    use laravel::ai::Agent;
    app.travel_to("2027-01-02T10:00:00Z".parse::<laravel::time::Timestamp>()?);
    setup_chat_finances(&app).await;
    let group = household_chat();
    let model = ConversationAgent::fake()
        .reply(Participation {language:None,also:None,
            moment: Moment::Answer,
            source: 0,
            request: Some(serde_json::from_value(json!({"plan":{
                "question":{"ask":"holiday","name":"Bruges","amount":70000,"deposit":15000,"deposit_by":"2027-02-12",
                    "deadline":"2027-03-19","travel_start":"2027-04-02","travel_end":"2027-04-06"},
                "checks":{"uncertain":[],"evidence":[{"field":"amount","text":"€700"},{"field":"amount","text":"€150","source":1},
                 {"field":"date","text":"12 February","source":1},{"field":"date","text":"19 March","source":1},{"field":"date","text":"2–6 April"}]}
            }}))?),
        }).prevent_stray_prompts();
    command(&app, 1, 11, "Bruges 2–6 April, €700 total. Could we go?").await;
    command(&app, 2, 12, "€150 deposit by 12 February and the rest by 19 March.").await;
    app.travel(9.seconds());
    assert!(work_once().await?);
    model.assert_prompted(|p| p.text().contains("€150 deposit") && p.text().contains("€700 total"));
    let response = last_message(&group);
    let summary = response["text"].as_str().unwrap();
    for phrase in ["Bruges", "€700", "€150", "12 Feb", "19 Mar", "2–6 Apr"] {
        assert!(summary.contains(phrase), "{summary}");
    }
    assert!(board(&app, 1).await["options"].as_array().unwrap().is_empty());
    Ok(())
}
#[laravel::test(app=with_agent)]
async fn a_calendar_detour_keeps_the_other_partners_trip_in_focus(app: Application) -> Result<()> {
    use app::household::worker::work_once;
    use laravel::ai::Agent;
    app.travel_to("2026-12-31T11:56:00Z".parse::<laravel::time::Timestamp>()?);
    app.command("huisie:finance-demo").await.assert_successful();
    let group = household_chat();
    let model = ConversationAgent::fake()
        .reply(contribution(
            Moment::Answer,
            0,
            json!({"ask":"holiday","name":"Porto"}),
            "",
        ))
        .reply(Participation {
            language: None,
            also: None,
            moment: Moment::Answer,
            source: 0,
            request: Some(Help::Dates {
                first: "2027-01-01".into(),
                last: None,
                checks: Default::default(),
            }),
        })
        .reply(contribution(
            Moment::Continue,
            0,
            json!({"ask":"follow_up","amount":150000}),
            "€1,500",
        ))
        .prevent_stray_prompts();
    for (id, actor, message) in [
        (1, 11, "Can we go to Porto?"),
        (2, 12, "Are we free on Friday?"),
        (3, 11, "What if the trip costs €1,500 instead?"),
    ] {
        command(&app, id, actor, message).await;
        app.travel(9.seconds());
        let sent = work_once().await?;
        assert!(sent);
    }
    model.assert_prompted_times(3);
    model.assert_prompted(|p| {
        let prompt = p.text();
        let data = prompt.split_once("Active preview:").unwrap().1;
        data.contains("€1,500 instead")
            && data.contains("There is an active trip")
            && data.contains("2027-05-08")
            && data.contains("2027-05-15")
            && !data.contains("€1,200")
            && !data.contains("120000")
            && !data.contains("€300")
    });
    let answer = last_message(&group);
    let summary = answer["text"].as_str().unwrap();
    for phrase in [
        "Porto · €1,500 by 30 Apr 2027",
        "€300 by 10 Feb",
        "8–15 May",
        "25 Jun → 25 Jul",
        "€300 more than €1,200 · +€75 next pay",
    ] {
        assert!(summary.contains(phrase), "{summary}");
    }
    assert!(board(&app, 1).await["options"].as_array().unwrap().is_empty());
    Ok(())
}
#[laravel::test(app=with_agent)]
async fn interruption_does_not_renew_a_quote_or_reduce_the_pause(app: Application) -> Result<()> {
    use app::household::worker::work_once;
    use laravel::ai::Agent;
    app.travel_to("2027-01-02T10:00:00Z".parse::<laravel::time::Timestamp>()?);
    setup_chat_finances(&app).await;
    let group = household_chat();
    let model = ConversationAgent::fake()
        .reply(contribution(
            Moment::Suggest,
            0,
            json!({"ask":"afford","name":"Bike","amount":15500}),
            "€155",
        ))
        .reply(contribution(
            Moment::Continue,
            0,
            json!({"ask":"follow_up","amount":95000}),
            "€950",
        ))
        .prevent_stray_prompts();
    command(&app, 1, 11, "/holiday 1000 2027-04-30 2027-05-08 2027-05-15").await;
    assert!(work_once().await?);
    app.travel(14.minutes());
    command(&app, 2, 12, "/dates 2027-01-08").await;
    assert!(work_once().await?);
    command(&app, 3, 12, "I'll buy the bike for €155").await;
    app.travel(9.seconds());
    assert!(!work_once().await?);
    model.assert_prompted(|p| {
        p.text().contains("Recently replied: true") && p.text().contains("There is an active trip")
    });
    app.travel(52.seconds());
    command(&app, 4, 11, "What about €950?").await;
    app.travel(9.seconds());
    assert!(!work_once().await?);
    model.assert_prompted(|p| {
        p.text().contains("€950?")
            && p.text().contains("Active preview: \n")
            && p.text().contains("Recently replied: false")
    });
    assert_eq!(group.sent().iter().filter_map(telegram_message).count(), 2);
    Ok(())
}

#[laravel::test(app=with_agent)]
async fn start_over_must_not_reuse_an_old_price(app: Application) -> Result<()> {
    use app::household::worker::work_once;
    app.travel_to("2027-01-02T10:00:00Z".parse::<laravel::time::Timestamp>()?);
    setup_chat_finances(&app).await;
    let group = household_chat();
    command(&app, 1, 11, "/holiday 1000 2027-04-30 2027-05-08 2027-05-15").await;
    assert!(work_once().await?);
    command(&app, 2, 12, "/start").await;
    assert!(work_once().await?);
    command(&app, 3, 12, "@HomeBot €950").await;
    assert!(work_once().await?);
    let response = last_message(&group);
    assert!(response["text"].as_str().unwrap().contains("purchase or as a trip"));
    assert!(board(&app, 1).await["options"].as_array().unwrap().is_empty());
    Ok(())
}

#[laravel::test(app=with_agent)]
async fn direct_checks_explain_and_open_the_exact_purchase_without_recording_it(app: Application) -> Result<()> {
    use app::household::worker::work_once;
    use laravel::ai::Agent;
    app.travel_to("2027-01-02T10:00:00Z".parse::<laravel::time::Timestamp>()?);
    setup_chat_finances(&app).await;
    let group = household_chat();
    let mut both = planning_reply(json!({"ask":"afford","amount":8000,"name":"Headphones"}), "€80");
    both.also = Some(vec![Lookup::NextEvent]);
    let model = ConversationAgent::fake()
        .reply(both)
        .reply(planning_reply(json!({"ask":"bought","amount":10000}), "€100"))
        .prevent_stray_prompts();
    command(
        &app,
        1,
        11,
        "@HomeBot Would €80 headphones fit? And what’s next on the calendar?",
    )
    .await;
    assert!(work_once().await?);
    let response = last_message(&group);
    let text = response["text"].as_str().unwrap();
    assert!(
        text.contains("€60") && text.contains("Up next") && !text.contains("do not share"),
        "{response}"
    );
    send(&app, 2, 12, json!({"text":"Why?"}), chat_message(100, 13, json!({}))).await;
    assert!(work_once().await?);
    let why = last_message(&group);
    let text = why["text"].as_str().unwrap();
    assert!(
        text.contains("€140 available") && text.contains("€60") && !text.contains("3,000"),
        "{text}"
    );
    send(
        &app,
        3,
        12,
        json!({"text":"I bought it"}),
        chat_message(100, 13, json!({})),
    )
    .await;
    assert!(work_once().await?);
    let draft = last_message(&group);
    assert_eq!(
        button(&draft, "Confirm purchase")["url"],
        "https://home.example.test/plan#purchase-3"
    );
    let draft = preview(&app, 1, json!({"action":"purchase_draft","reference":"3"})).await;
    assert_eq!(draft["draft"], json!({"amount":8000,"name":"Headphones"}));
    send(
        &app,
        4,
        11,
        json!({"text":"I bought it for €100"}),
        chat_message(100, 13, json!({})),
    )
    .await;
    assert!(work_once().await?);
    let changed = last_message(&group);
    assert!(
        !changed.to_string().contains("#purchase-") && changed["text"].as_str().unwrap().contains('?'),
        "{changed}"
    );
    let action = button(&changed, "€100");
    tap(&app, 5, 11, 103, action["callback_data"].as_str().unwrap()).await;
    assert!(work_once().await?);
    let confirmed = last_message(&group);
    assert_eq!(
        button(&confirmed, "Confirm purchase")["url"],
        "https://home.example.test/plan#purchase-5"
    );
    let draft = preview(&app, 2, json!({"action":"purchase_draft","reference":"5"})).await;
    assert_eq!(draft["draft"], json!({"amount":10000,"name":"Headphones"}));
    model.assert_prompted_times(2);
    let state = board(&app, 1).await;
    assert!(state["expenses"].as_array().unwrap().is_empty());
    assert!(state["reviews"].as_array().unwrap().is_empty());
    Ok(())
}

#[laravel::test(app=with_agent)]
async fn income_and_bills_are_private_and_not_spending_room(app: Application) -> Result<()> {
    use app::household::{
        planning::{Bill, Frequency},
        worker::work_once,
    };
    use laravel::ai::Agent;
    app.travel_to("2027-01-02T10:00:00Z".parse::<laravel::time::Timestamp>()?);
    setup_chat_bills(
        &app,
        ["Energy", "Water"]
            .into_iter()
            .map(|name| Bill {
                name: name.into(),
                amount: 12345,
                date: "2027-01-05".into(),
                repeat: Frequency::Once,
            })
            .collect(),
    )
    .await;
    let group = household_chat();
    let answer = |topic| Participation {
        moment: Moment::Answer,
        source: 0,
        request: Some(Help::Lookup { topic }),
        language: None,
        also: None,
    };
    let mut both = answer(Lookup::Income);
    both.also = Some(vec![Lookup::Bills]);
    let model = ConversationAgent::fake()
        .reply(answer(Lookup::SpendingRoom))
        .reply(answer(Lookup::Income))
        .reply(answer(Lookup::Bills))
        .reply(both)
        .reply(Participation {
            request: Some(Help::Bill {
                name: Some("Energy".into()),
                detail: Default::default(),
            }),
            ..answer(Lookup::Bills)
        })
        .reply(Participation {
            also: Some(vec![Lookup::Bills, Lookup::Income, Lookup::Income]),
            ..answer(Lookup::Bills)
        })
        .prevent_stray_prompts();
    for (id, message, expected) in [
        (1, "How much is left to spend this month?", "€140"),
        (2, "What's our monthly take-home pay?", "take-home pay"),
        (3, "How much are the bills?", "household bills"),
    ] {
        command(&app, id, 11, message).await;
        app.travel(9.seconds());
        assert!(work_once().await?);
        let response = last_message(&group);
        let text = response["text"].as_str().unwrap();
        assert!(text.contains(expected), "{text}");
        if id != 1 {
            assert!(!text.contains('€'), "{text}");
            assert_eq!(
                button(&response, "Open Money")["url"],
                "https://home.example.test/plan#money"
            );
        }
    }
    command(&app, 4, 12, "@HomeBot What are our monthly income and bills?").await;
    assert!(work_once().await?);
    let response = last_message(&group);
    let text = response["text"].as_str().unwrap();
    assert!(
        text.contains("take-home pay") && text.contains("household bills") && !text.contains('€'),
        "{text}"
    );
    assert_eq!(response["reply_markup"]["inline_keyboard"].as_array().unwrap().len(), 1);
    command(&app, 5, 11, "@HomeBot How much is the energy bill?").await;
    assert!(work_once().await?);
    let response = last_message(&group);
    assert!(!response["text"].as_str().unwrap().contains('€'));
    assert_eq!(
        button(&response, "Open Money")["url"],
        "https://home.example.test/plan#money"
    );
    command(
        &app,
        6,
        12,
        "@HomeBot How much are Energy and Water? And what’s our income?",
    )
    .await;
    assert!(work_once().await?);
    let response = last_message(&group);
    let text = response["text"].as_str().unwrap();
    assert_eq!(text.matches("household bills").count(), 1, "{text}");
    assert_eq!(text.matches("take-home pay").count(), 1, "{text}");
    assert!(!text.contains('€') && !text.contains("Jan"), "{text}");
    model.assert_prompted_times(6);
    model.assert_prompted(|p| {
        !p.text().contains("12345")
            && !p.text().contains("200000")
            && !p.text().contains("300000")
            && p.text().contains("income")
    });
    Ok(())
}

#[laravel::test(app=with_agent)]
async fn natural_trip_actions_only_save_on_a_tap(app: Application) -> Result<()> {
    use app::household::{
        intake::conversation::{Follow, Language},
        worker::work_once,
    };
    use laravel::ai::Agent;
    app.travel_to("2027-01-02T10:00:00Z".parse::<laravel::time::Timestamp>()?);
    setup_chat_finances(&app).await;
    let group = household_chat();
    let _model = ConversationAgent::fake()
        .reply(Participation {
            source: 0,
            moment: Moment::Continue,
            language: Some(Language::English),
            also: None,
            request: Some(Help::Follow {
                action: Follow::Cheaper,
            }),
        })
        .prevent_stray_prompts();
    for (id, text) in [
        (1, "/holiday 1000 2027-04-30 2027-05-08 2027-05-15"),
        (2, "@HomeBot €1200"),
        (3, "@HomeBot Compare them"),
        (4, "@HomeBot Keep the cheaper quote, please"),
        (5, "@HomeBot Save both"),
    ] {
        command(&app, id, 11 + id % 2, text).await;
        assert!(work_once().await?);
        let response = last_message(&group);
        let reply = response["text"].as_str().unwrap();
        if id == 3 {
            assert!(
                reply.contains("A ·") && reply.contains("B ·") && reply.contains("€200 more"),
                "{reply}"
            );
        }
        if id == 4 {
            assert!(
                reply.contains("Holiday · €1,000") && reply.contains("€200 less"),
                "{reply}"
            );
        }
    }
    let confirm = last_message(&group);
    let text = confirm["text"].as_str().unwrap();
    assert!(text.contains("€1,200") && text.contains("€1,000"), "{text}");
    let save = button(&confirm, "Save both options");
    assert_eq!(confirm["reply_markup"]["inline_keyboard"], json!([[save]]));
    command(&app, 6, 12, "@HomeBot Go ahead").await;
    assert!(work_once().await?);
    assert!(board(&app, 1).await["options"].as_array().unwrap().is_empty());
    for id in [7, 8] {
        tap(&app, id, 11 + id % 2, 104, save["callback_data"].as_str().unwrap()).await;
        assert!(work_once().await?);
    }
    let state = board(&app, 1).await;
    assert_eq!(state["options"].as_array().unwrap().len(), 2);
    assert!(state["reviews"].as_array().unwrap().is_empty());
    assert!(state["expenses"].as_array().unwrap().is_empty());
    Ok(())
}

#[laravel::test(app=with_agent)]
async fn two_named_trips_require_a_choice_and_never_blend_dates(app: Application) -> Result<()> {
    use app::household::worker::work_once;
    use laravel::ai::Agent;
    app.travel_to("2027-01-02T10:00:00Z".parse::<laravel::time::Timestamp>()?);
    setup_chat_finances(&app).await;
    let group = household_chat();
    let model = ConversationAgent::fake()
        .reply(planning_reply(
            json!({"ask":"holiday","name":"Porto","amount":90000,"deadline":"2027-04-30"}),
            "€900",
        ))
        .reply(planning_reply(
            json!({"ask":"holiday","name":"Bruges","amount":70000,"deadline":"2027-03-19"}),
            "€700",
        ))
        .reply(planning_reply(
            json!({"ask":"follow_up","name":"Porto","amount":85000}),
            "€850",
        ))
        .prevent_stray_prompts();
    for (id, text) in [
        (1, "@HomeBot Porto for €900 due by 30 April?"),
        (2, "@HomeBot Bruges for €700 due by 19 March?"),
        (3, "@HomeBot What about Porto at €850?"),
        (4, "@HomeBot €950"),
    ] {
        command(&app, id, 11 + id % 2, text).await;
        assert!(work_once().await?);
        let response = last_message(&group);
        let reply = response["text"].as_str().unwrap();
        if id == 2 {
            assert!(reply.contains("Bruges") && !reply.contains("Porto"), "{reply}");
        }
        if id == 3 {
            assert!(
                reply.contains("Porto · €850 by 30 Apr") && !reply.contains("19 Mar"),
                "{reply}"
            );
        }
    }
    let choice = last_message(&group);
    assert_eq!(choice["text"], "Is €950 for Porto or Bruges?");
    let pick = button(&choice, "Bruges");
    command(&app, 5, 11, "@HomeBot Bruges").await;
    assert!(work_once().await?);
    assert!(
        last_message(&group)["text"]
            .as_str()
            .unwrap()
            .contains("Bruges · €950 by 19 Mar")
    );
    tap(&app, 6, 12, 103, pick["callback_data"].as_str().unwrap()).await;
    assert!(work_once().await?);
    assert!(
        last_message(&group)["text"]
            .as_str()
            .unwrap()
            .contains("Bruges · €950 by 19 Mar")
    );
    send(&app, 7, 12, json!({"text":"€915"}), chat_message(102, 13, json!({}))).await;
    assert!(work_once().await?);
    assert!(
        last_message(&group)["text"]
            .as_str()
            .unwrap()
            .contains("Porto · €915 by 30 Apr")
    );
    model.assert_prompted_times(3);
    assert!(board(&app, 1).await["options"].as_array().unwrap().is_empty());
    Ok(())
}

#[laravel::test(app=with_agent)]
async fn direct_voice_quote_keeps_the_other_partners_terms_and_can_drop_the_deposit(app: Application) -> Result<()> {
    use app::household::worker::work_once;
    use laravel::ai::Agent;
    app.travel_to("2027-01-02T10:00:00Z".parse::<laravel::time::Timestamp>()?);
    setup_chat_finances(&app).await;
    let group = household_chat().with("*/v1/listen?*", words("Porto for €900", ""));
    let model=ConversationAgent::fake().reply(Participation{moment: Moment::Answer,source:0,language:None,also:None, request:Some(serde_json::from_value(json!({"plan":{
        "question":{"ask":"holiday","name":"Porto","amount":90000,"deposit":15000,"deposit_by":"2027-02-12","deadline":"2027-04-30"},
        "checks":{"uncertain":[],"evidence":[{"field":"amount","text":"€900","source":0},{"field":"amount","text":"€150","source":1},
        {"field":"date","text":"12 February","source":1},{"field":"date","text":"30 April","source":1}]}
    }}))?)}).prevent_stray_prompts();
    send(
        &app,
        1,
        11,
        json!({"text":"@HomeBot €150 deposit by 12 February and final payment by 30 April. Can we go?"}),
        chat_message(20, 12, json!({"voice":{"file_id":"voice"}})),
    )
    .await;
    assert!(work_once().await?);
    model.assert_prompted(|p| {
        p.text().contains("Porto for €900")
            && p.text().contains("€150 deposit")
            && p.text().contains("\"partner\":\"A\"")
            && p.text().contains("\"partner\":\"B\"")
    });
    let first = last_message(&group);
    assert!(first["text"].as_str().unwrap().contains("€150 by 12 Feb"), "{first}");
    command(&app, 2, 12, "@HomeBot No deposit after all").await;
    assert!(work_once().await?);
    let next = preview(&app, 1, json!({"action":"timeline","reference":"2"})).await;
    let rule = &next["edit"]["rule"];
    assert_eq!(rule["target"], 90000);
    assert_eq!(rule["deadline"], "2027-04-30");
    assert!(rule["deposit"].is_null() && rule["deposit_by"].is_null());
    assert_eq!(next["alongside"]["after"]["goals"][0]["deposit_gap"], 0);
    assert!(board(&app, 1).await["options"].as_array().unwrap().is_empty());
    Ok(())
}

#[laravel::test(app=with_agent)]
async fn combined_prices_are_added_in_rust_and_never_become_one_purchase(app: Application) -> Result<()> {
    use app::household::worker::work_once;
    use laravel::ai::Agent;
    app.travel_to("2027-01-02T10:00:00Z".parse::<laravel::time::Timestamp>()?);
    setup_chat_finances(&app).await;
    let group = household_chat();
    let pair = |b: &str| Participation {
        source: 0,
        moment: Moment::Answer,
        also: None,
        language: None,
        request: Some(
            serde_json::from_value(json!({"together":{
                "first":{"field":"amount","text":"€80","source":0},"second":{"field":"amount","text":b,"source":0}
            }}))
            .unwrap(),
        ),
    };
    let _model = ConversationAgent::fake()
        .reply(pair("€70"))
        .reply(pair("€20"))
        .prevent_stray_prompts();
    command(
        &app,
        1,
        11,
        "@HomeBot Can we afford the €80 headphones and the €70 shoes together?",
    )
    .await;
    assert!(work_once().await?);
    let response = last_message(&group);
    let text = response["text"].as_str().unwrap();
    assert!(
        text.contains("€150") && text.contains("€10 over") && text.contains("€140"),
        "{text}"
    );
    assert!(!response.to_string().contains("#purchase-"));
    assert!(preview(&app, 2, json!({"action":"purchase_draft","reference":"1"})).await["draft"].is_null());
    tap(&app, 2, 12, 100, "h:why").await;
    assert!(work_once().await?);
    assert!(
        last_message(&group)["text"]
            .as_str()
            .unwrap()
            .contains("€140 available")
    );
    command(&app, 3, 11, "@HomeBot What about the €80 headphones and €50 shoes?").await;
    assert!(work_once().await?);
    let unclear = last_message(&group);
    assert!(unclear["text"].as_str().unwrap().contains("two separate prices") && !unclear.to_string().contains("€20"));
    assert!(board(&app, 1).await["expenses"].as_array().unwrap().is_empty());
    Ok(())
}

#[laravel::test(app=with_agent)]
async fn safe_plans_stay_quiet_and_dismissal_prevents_implicit_revival(app: Application) -> Result<()> {
    use app::household::worker::work_once;
    use laravel::ai::Agent;
    app.travel_to("2027-01-02T10:00:00Z".parse::<laravel::time::Timestamp>()?);
    setup_chat_finances(&app).await;
    let group = household_chat();
    let model = ConversationAgent::fake()
        .reply(contribution(
            Moment::Suggest,
            0,
            json!({"ask":"afford","name":"Chair","amount":4500}),
            "€45",
        ))
        .reply(contribution(
            Moment::Suggest,
            1,
            json!({"ask":"afford","name":"Table","amount":20000}),
            "€200",
        ))
        .prevent_stray_prompts();
    for (id, text) in [
        (1, "I'm going to order the €45 chair"),
        (2, "I'll order the table for €200 today too"),
    ] {
        command(&app, id, 11, text).await;
        app.travel(9.seconds());
        assert_eq!(work_once().await?, id == 2);
    }
    assert!(last_message(&group)["text"].as_str().unwrap().contains("€60 over"));
    command(&app, 3, 12, "Leave it").await;
    app.travel(9.seconds());
    assert!(!work_once().await?);
    command(&app, 4, 11, "@HomeBot €120").await;
    assert!(work_once().await?);
    assert!(
        last_message(&group)["text"]
            .as_str()
            .unwrap()
            .contains("purchase or as a trip")
    );
    assert_eq!(group.sent().iter().filter_map(telegram_message).count(), 2);
    model.assert_prompted_times(2);
    Ok(())
}

#[laravel::test(app=with_agent)]
async fn language_switches_keep_verified_advice_and_alternatives(app: Application) -> Result<()> {
    use app::household::{
        intake::conversation::{Follow, Language},
        worker::work_once,
    };
    use laravel::ai::Agent;
    app.travel_to("2026-12-31T12:00:00Z".parse::<laravel::time::Timestamp>()?);
    app.command("huisie:finance-demo").await.assert_successful();
    let group = household_chat();
    let mut porto = planning_reply(json!({"ask":"holiday","name":"Porto"}), "");
    porto.language = Some(Language::Afrikaans);
    let mut expensive = planning_reply(json!({"ask":"holiday","name":"Porto","amount":150000}), "€1.500");
    expensive.language = Some(Language::Dutch);
    let action = |action| Participation {
        moment: Moment::Continue,
        source: 0,
        also: None,
        language: Some(Language::English),
        request: Some(Help::Follow { action }),
    };
    let model = ConversationAgent::fake()
        .reply(porto)
        .reply(expensive)
        .reply(action(Follow::PriceLimit))
        .reply(action(Follow::LowerCushion))
        .prevent_stray_prompts();
    for (id, text, expected) in [
        (
            1,
            "@HomeBot Kan ons in Mei Porto toe gaan?",
            vec!["€1 200", "Besig op 9 Mei", "teikendatums"],
        ),
        (
            2,
            "@HomeBot Wat als Porto €1.500 kost?",
            vec!["€1.500", "25 jun → 25 jul", "€1.200", "€375"],
        ),
        (
            3,
            "@HomeBot Hoekom?",
            vec!["€1 500", "Volgende betaaldag", "€50", "buffer"],
        ),
        (
            4,
            "@HomeBot What could we spend without moving the car?",
            vec!["€1,200", "current plan"],
        ),
        (
            5,
            "@HomeBot What if we reduce our cushion?",
            vec!["€100 to €50", "€1,500", "goal dates hold"],
        ),
        (6, "@HomeBot Waarom?", vec!["Volgende betaaldag", "€1.500", "€50"]),
        (7, "@HomeBot €1200", vec!["€1.200", "betaaldag"]),
    ] {
        command(&app, id, 11 + id % 2, text).await;
        assert!(work_once().await?);
        let response = last_message(&group);
        let reply = response["text"].as_str().unwrap();
        for phrase in expected {
            assert!(reply.contains(phrase), "{text} → {reply}");
        }
        assert!(!response.to_string().contains("h:save"));
        if id == 2 {
            button(&response, "Vergelijk beide");
        }
        if id == 3 {
            button(&response, "Vergelyk albei");
        }
        if id == 7 {
            button(&response, "Andere prijs");
        }
    }
    model.assert_prompted_times(4);
    let current = preview(&app, 1, json!({"action":"timeline","reference":"5"})).await;
    assert_eq!(current["edit"]["cushion"], 5000);
    assert_eq!(current["comparison"]["after"]["schedule"][0]["amounts"]["5"], 37500);
    assert!(board(&app, 1).await["options"].as_array().unwrap().is_empty());
    Ok(())
}

#[laravel::test(app=with_agent)]
async fn purchase_advice_explains_the_cash_constraint_and_keeps_real_balances_private(app: Application) -> Result<()> {
    use app::household::worker::work_once;
    use laravel::ai::Agent;
    app.travel_to("2027-01-02T10:00:00Z".parse::<laravel::time::Timestamp>()?);
    app.command("huisie:finance-demo").await.assert_successful();
    let group = household_chat();
    let _model = ConversationAgent::fake()
        .reply(planning_reply(
            json!({"ask":"afford","name":"Headphones","amount":12000}),
            "€120",
        ))
        .prevent_stray_prompts();
    command(&app, 1, 11, "@HomeBot Can we afford headphones at €120?").await;
    assert!(work_once().await?);
    let response = last_message(&group);
    let reply = response["text"].as_str().unwrap();
    for phrase in ["keep it to €100", "Headphones", "€120", "€20 below", "20 January"] {
        assert!(reply.contains(phrase), "{reply}");
    }
    assert!(!reply.contains("€500"));
    button(&response, "Try €100");
    command(&app, 2, 12, "@HomeBot Why?").await;
    assert!(work_once().await?);
    let why = last_message(&group);
    let text = why["text"].as_str().unwrap();
    for phrase in ["€500 → €380", "minimum is €400", "€140 available"] {
        assert!(text.contains(phrase), "{text}");
    }
    command(&app, 3, 11, "@HomeBot I bought it").await;
    assert!(work_once().await?);
    let response = last_message(&group);
    assert!(!response.to_string().contains("#purchase-"));
    command(&app, 4, 11, "@HomeBot Go ahead").await;
    assert!(work_once().await?);
    let alternative = last_message(&group);
    assert!(
        alternative["text"]
            .as_str()
            .unwrap()
            .contains("€100 for Headphones fits"),
        "{alternative}"
    );
    assert!(board(&app, 1).await["expenses"].as_array().unwrap().is_empty());
    Ok(())
}

#[laravel::test(app=with_agent)]
async fn unrelated_money_and_invented_dates_are_clarified_one_at_a_time(app: Application) -> Result<()> {
    use app::household::worker::work_once;
    use laravel::ai::Agent;
    app.travel_to("2027-01-02T10:00:00Z".parse::<laravel::time::Timestamp>()?);
    setup_chat_finances(&app).await;
    let group = household_chat();
    let _model=ConversationAgent::fake().reply(Participation{moment: Moment::Answer,source:1,language:None,also:None, request:Some(serde_json::from_value(json!({"plan":{
        "question":{"ask":"holiday","name":"Ghent","amount":70000,"deposit":15000,"deposit_by":"2027-02-12","deadline":"2027-04-30","travel_start":"2027-05-01","travel_end":"2027-05-08"},
        "checks":{"uncertain":[],"evidence":[{"field":"amount","text":"€700","source":1},{"field":"amount","text":"€150","source":0},
        {"field":"date","text":"12 February","source":1},{"field":"date","text":"30 April","source":1},
        {"field":"date","text":"1 May","source":1},{"field":"date","text":"8 May","source":9}]}
    }}))?)}).prevent_stray_prompts();
    command(&app, 1, 11, "I saw the lamp for €150 earlier").await;
    command(
        &app,
        2,
        12,
        "Can we do Ghent for €700, deposit by 12 February and balance by 30 April?",
    )
    .await;
    app.travel(9.seconds());
    assert!(work_once().await?);
    for (id, needle, value) in [
        (3, "deposit", "€90"),
        (4, "trip start", "2027-06-05"),
        (5, "trip end", "2027-06-12"),
    ] {
        let response = last_message(&group);
        let question = response["text"].as_str().unwrap();
        assert!(
            question.contains(needle) && question.matches('?').count() == 1,
            "{response}"
        );
        assert!(!response.to_string().contains("h:save"));
        send(
            &app,
            id,
            11,
            json!({"text":value}),
            chat_message(97 + id, 13, json!({})),
        )
        .await;
        assert!(work_once().await?);
    }
    let final_reply = last_message(&group);
    let text = final_reply["text"].as_str().unwrap();
    for phrase in ["€700", "€90 by 12 Feb", "5–12 Jun 2027", "30 Apr 2027"] {
        assert!(text.contains(phrase), "{text}");
    }
    assert!(!text.contains("€150") && !text.contains("May"));
    assert!(board(&app, 1).await["options"].as_array().unwrap().is_empty());
    Ok(())
}

#[laravel::test(app=with_agent)]
async fn why_recomputes_a_changed_plan_and_a_calendar_error_preserves_the_budget(app: Application) -> Result<()> {
    use app::household::worker::work_once;
    use laravel::ai::Agent;
    app.travel_to("2027-01-02T10:00:00Z".parse::<laravel::time::Timestamp>()?);
    setup_chat_finances(&app).await;
    let group = group_with_role(json!({"type":"supergroup","id":-70}), "administrator").with(
        "http://127.0.0.1:1/calendar/v3/calendars/family/events*",
        client::failed_connection(),
    );
    let mut both = planning_reply(json!({"ask":"afford","amount":8000,"name":"Headphones"}), "€80");
    both.also = Some(vec![Lookup::NextEvent]);
    let _model = ConversationAgent::fake().reply(both).prevent_stray_prompts();
    command(
        &app,
        1,
        11,
        "@HomeBot Can we afford €80 headphones, and what's next on the calendar?",
    )
    .await;
    assert!(work_once().await?);
    let response = last_message(&group);
    let text = response["text"].as_str().unwrap();
    assert!(
        text.contains("€60 left") && text.contains("couldn’t reach the family calendar"),
        "{text}"
    );
    change(
        &app,
        2,
        json!({"action":"save","entry":{"kind":"purchase","name":"Groceries","amount":9000,"reservation":null}}),
    )
    .await;
    send(&app, 2, 12, json!({"text":"Why?"}), chat_message(79, 13, json!({}))).await;
    assert!(work_once().await?);
    let updated = last_message(&group);
    let text = updated["text"].as_str().unwrap();
    assert!(
        text.contains("plan changed") && text.contains("€30 over") && text.contains("€50 available"),
        "{text}"
    );
    let state = board(&app, 1).await;
    assert_eq!(state["expenses"].as_array().unwrap().len(), 1);
    assert!(state["reviews"].as_array().unwrap().is_empty());
    Ok(())
}

#[laravel::test(app=with_agent)]
async fn a_previous_item_cannot_supply_a_new_trips_total(app: Application) -> Result<()> {
    use app::household::worker::work_once;
    use laravel::ai::Agent;
    app.travel_to("2027-01-02T10:00:00Z".parse::<laravel::time::Timestamp>()?);
    setup_chat_finances(&app).await;
    let group = household_chat();
    let _model = ConversationAgent::fake()
        .reply(Participation {
            language: None,
            also: None,
            moment: Moment::Answer,
            source: 0,
            request: Some(serde_json::from_value(json!({"plan":{
                "question":{"ask":"holiday","name":"Ghent","amount":15000,"deadline":"2027-03-19"},
                "checks":{"uncertain":[],"evidence":[{"field":"amount","text":"€150","source":0},
                    {"field":"date","text":"19 March","source":1}]}
            }}))?),
        })
        .reply(planning_reply(json!({"ask":"follow_up","amount":90000}), "€900"))
        .prevent_stray_prompts();
    command(&app, 1, 11, "The lamp used to cost €150").await;
    command(&app, 2, 12, "Can we do Ghent if the final payment is due 19 March?").await;
    app.travel(9.seconds());
    assert!(work_once().await?);
    let response = last_message(&group);
    assert!(response["text"].as_str().unwrap().contains("full price"), "{response}");
    assert!(!response.to_string().contains("€150") && !response.to_string().contains("h:save"));
    command(&app, 3, 11, "@HomeBot €750, actually €900").await;
    assert!(work_once().await?);
    let response = last_message(&group);
    let text = response["text"].as_str().unwrap();
    assert!(
        text.contains("Ghent · €900 by 19 Mar") && !text.contains("€750"),
        "{response}"
    );
    Ok(())
}

#[laravel::test(app=with_agent)]
async fn unsupported_calendar_dates_and_hours_never_fetch_events(app: Application) -> Result<()> {
    use app::household::worker::work_once;
    use laravel::ai::Agent;
    app.travel_to("2027-01-02T10:00:00Z".parse::<laravel::time::Timestamp>()?);
    let group = household_chat();
    let _model = ConversationAgent::fake()
        .reply(Participation {
            language: None,
            also: None,
            moment: Moment::Answer,
            source: 0,
            request: Some(Help::Dates {
                first: "2027-05-09".into(),
                last: None,
                checks: Default::default(),
            }),
        })
        .reply(interpreted(json!({"outing":{"day":"2027-01-03","start":"01:00","end":"03:00","same_time":false,
            "checks":{"uncertain":[],"evidence":[{"field":"date","text":"Sunday"},{"field":"time","text":"1"},{"field":"end_time","text":"3"}]}}})))
        .prevent_stray_prompts();
    command(&app, 1, 11, "@HomeBot Are we free on 9 February?").await;
    assert!(work_once().await?);
    let response = last_message(&group);
    assert!(response["text"].as_str().unwrap().contains("Which dates"), "{response}");
    command(&app, 2, 12, "@HomeBot Free on Sunday between 1 and 3 in the afternoon?").await;
    assert!(work_once().await?);
    let response = last_message(&group);
    assert!(response["text"].as_str().unwrap().contains("Which time"), "{response}");
    assert!(group.sent().iter().all(|r| !r.url().contains("calendar/v3")));
    Ok(())
}

#[laravel::test(app=with_agent)]
async fn either_partner_can_attach_new_terms_to_the_right_trip(app: Application) -> Result<()> {
    use app::household::worker::work_once;
    use laravel::ai::Agent;
    app.travel_to("2027-01-02T10:00:00Z".parse::<laravel::time::Timestamp>()?);
    setup_chat_finances(&app).await;
    let group = household_chat();
    let _model = ConversationAgent::fake()
        .reply(planning_reply(
            json!({"ask":"holiday","name":"Porto","amount":90000,"deadline":"2027-04-30"}),
            "€900",
        ))
        .reply(planning_reply(
            json!({"ask":"holiday","name":"Ghent","amount":70000,"deadline":"2027-03-19"}),
            "€700",
        ))
        .reply(planning_reply(
            json!({"ask":"follow_up","deadline":"2027-04-15","travel_start":"2027-06-08","travel_end":"2027-06-15"}),
            "",
        ))
        .prevent_stray_prompts();
    for (id, text) in [
        (1, "@HomeBot Porto for €900 due by 30 April?"),
        (2, "@HomeBot Ghent for €700 due by 19 March?"),
        (3, "@HomeBot What if we go 8–15 June and pay by 15 April?"),
    ] {
        command(&app, id, 11, text).await;
        assert!(work_once().await?);
    }
    let choice = last_message(&group);
    assert_eq!(choice["text"], "Is that for Ghent or Porto?");
    assert!(!choice.to_string().contains("h:save"));
    let pick = button(&choice, "Porto");
    tap(&app, 4, 12, 102, pick["callback_data"].as_str().unwrap()).await;
    assert!(work_once().await?);
    let response = last_message(&group);
    let reply = response["text"].as_str().unwrap();
    assert!(
        reply.contains("Porto · €900 by 15 Apr") && reply.contains("8–15 Jun") && !reply.contains("€700"),
        "{reply}"
    );
    Ok(())
}

fn interpreted(request: Value) -> Participation {
    Participation {
        source: 0,
        moment: Moment::Answer,
        language: None,
        also: None,
        request: Some(serde_json::from_value(request).unwrap()),
    }
}

#[laravel::test(app=with_agent)]
async fn price_corrections_and_durations_never_add_a_second_item_or_person(app: Application) -> Result<()> {
    use app::household::worker::work_once;
    use laravel::ai::Agent;
    app.travel_to("2027-01-02T10:00:00Z".parse::<laravel::time::Timestamp>()?);
    setup_chat_finances(&app).await;
    let group = household_chat();
    let unit = |span| interpreted(json!({"for_two":{"unit":{"field":"amount","text":span}}}));
    let _model = ConversationAgent::fake()
        .reply(unit("€80 each"))
        .reply(unit("€80"))
        .reply(planning_reply(
            json!({"ask":"afford","amount":8000,"name":"Headset"}),
            "€80",
        ))
        .reply(planning_reply(
            json!({"ask":"afford","amount":5500,"name":"Headset"}),
            "€55",
        ))
        .reply(interpreted(json!({"follow":{"action":"price_limit"}})))
        .reply(interpreted(json!({"follow":{"action":"price_limit"}})))
        .prevent_stray_prompts();
    for (id, message) in [
        (1, "@HomeBot The €80 each dinner lasts two hours."),
        (2, "@HomeBot Two courses at €80 each?"),
    ] {
        command(&app, id, 11, message).await;
        assert!(work_once().await?);
        let reply = last_message(&group);
        let text = reply["text"].as_str().unwrap();
        assert!(text.contains("full price") && !text.contains("€160"), "{text}");
    }
    command(&app, 3, 11, "@HomeBot Can we afford €80 for a headset?").await;
    assert!(work_once().await?);
    assert!(last_message(&group)["text"].as_str().unwrap().contains("€60 left"));
    command(&app, 4, 12, "@HomeBot Could we also try €55 instead for the headset?").await;
    assert!(work_once().await?);
    let response = last_message(&group);
    let text = response["text"].as_str().unwrap();
    assert!(text.contains("€85 left") && !text.contains("€135"), "{text}");
    for (id, message) in [
        (5, "@HomeBot Would €70 or €75 instead?"),
        (6, "@HomeBot What if the deposit is €75 instead?"),
    ] {
        command(&app, id, 11, message).await;
        assert!(work_once().await?);
        let response = last_message(&group);
        let text = response["text"].as_str().unwrap();
        assert!(!text.contains("€75 for Headset") && !text.contains("€400"), "{text}");
    }
    assert!(board(&app, 2).await["expenses"].as_array().unwrap().is_empty());
    Ok(())
}

#[laravel::test(app=with_agent)]
async fn shared_calendar_hours_are_private_and_can_only_be_reused_while_fresh(app: Application) -> Result<()> {
    use app::household::worker::work_once;
    use laravel::ai::Agent;
    app.travel_to("2027-05-07T10:00:00Z".parse::<laravel::time::Timestamp>()?);
    let group = household_chat();
    let saturday = || {
        interpreted(json!({"outing":{"day":"2027-05-08","same_time":true,
        "checks":{"uncertain":[],"evidence":[{"field":"date","text":"Saturday"}]}}}))
    };
    let model = ConversationAgent::fake()
        .reply(interpreted(json!({"outing":{"day":"2027-05-09","start":"12:00","end":"14:00","same_time":false,
            "checks":{"uncertain":[],"evidence":[{"field":"date","text":"Sunday"},{"field":"time","text":"between twelve and two in the afternoon"}]}}})))
        .reply(interpreted(json!({"chat":{"topic":"which_time"}})))
        .reply(interpreted(json!({"outing":{"day":"","same_time":true,
            "checks":{"uncertain":["date"],"evidence":[{"field":"date","text":"the day before"}]}}})))
        .reply(saturday())
        .prevent_stray_prompts();
    command(
        &app,
        1,
        11,
        "@HomeBot Are we free Sunday between twelve and two in the afternoon?",
    )
    .await;
    assert!(work_once().await?);
    let message = last_message(&group);
    let text = message["text"].as_str().unwrap();
    assert!(
        text.contains("12:00–14:00") && text.contains("clashes") && !text.contains("do not share"),
        "{text}"
    );
    assert_eq!(
        db::query!("SELECT count(*) FROM home_notices WHERE topic IS NOT NULL AND topic NOT LIKE '%12:00%'")
            .scalar::<i64>()
            .await?,
        Some(1)
    );
    command(&app, 2, 12, "@HomeBot Same time on Saturday?").await;
    assert!(work_once().await?);
    let message = last_message(&group);
    let text = message["text"].as_str().unwrap();
    assert!(
        text.contains("Saturday 8 May") && text.contains("12:00–14:00") && text.contains("clear"),
        "{text}"
    );
    command(&app, 3, 11, "@HomeBot Same time on Saturday or at 17:00?").await;
    assert!(work_once().await?);
    let message = last_message(&group);
    let text = message["text"].as_str().unwrap();
    assert!(text.contains("Which time") && !text.contains("12:00"), "{text}");
    command(&app, 4, 12, "@HomeBot Same time the day before the wedding?").await;
    assert!(work_once().await?);
    let message = last_message(&group);
    let text = message["text"].as_str().unwrap();
    assert!(text.contains("Which dates") && !text.contains("12:00"), "{text}");
    model.assert_prompted(|p| {
        let prompt = p.text();
        let data = prompt.split_once("Active preview:").unwrap().1;
        data.contains("17:00?")
            && data.contains("2027-05-08")
            && data.contains("12:00")
            && data.contains("14:00")
            && !data.contains("do not share")
    });
    app.travel(16.minutes());
    command(&app, 5, 11, "@HomeBot Same time on Saturday?").await;
    assert!(work_once().await?);
    let message = last_message(&group);
    let text = message["text"].as_str().unwrap();
    assert!(text.contains("Which time") && !text.contains("12:00"), "{text}");
    model.assert_prompted(|p| {
        let prompt = p.text();
        let data = prompt.split_once("Active preview:").unwrap().1;
        data.contains("Same time on Saturday?") && !data.contains("Calendar window:") && !data.contains("12:00")
    });
    Ok(())
}

#[laravel::test(app=with_agent)]
async fn a_price_proposal_after_a_slot_is_only_a_preview(app: Application) -> Result<()> {
    use app::household::worker::work_once;
    use laravel::ai::Agent;
    app.travel_to("2027-01-02T10:00:00Z".parse::<laravel::time::Timestamp>()?);
    setup_chat_finances(&app).await;
    let group = household_chat();
    let slot = || {
        interpreted(json!({"outing":{"day":"2027-01-02","start":"15:00","same_time":false,
        "checks":{"uncertain":[],"evidence":[{"field":"date","text":"Saturday"},{"field":"time","text":"15:00"}]}}}))
    };
    let _model = ConversationAgent::fake()
        .reply(slot())
        .reply(interpreted(json!({"idea":{"name":"tickets"}})))
        .reply(slot())
        .reply(interpreted(json!({"follow":{"action":"board"}})))
        .prevent_stray_prompts();
    for (id, message) in [
        (1, "@HomeBot What about €72 total for tickets?"),
        (3, "@HomeBot We paid €72 total for tickets."),
    ] {
        command(&app, id, 11, "@HomeBot Free on Saturday at 15:00?").await;
        assert!(work_once().await?);
        command(&app, id + 1, 12, message).await;
        assert!(work_once().await?);
        let reply = last_message(&group);
        let text = reply["text"].as_str().unwrap();
        if id == 1 {
            assert!(text.contains("€72") && text.contains("€68 left"), "{text}");
        } else {
            assert!(text.contains("private board") && !text.contains("€68 left"), "{text}");
        }
    }
    assert!(board(&app, 2).await["expenses"].as_array().unwrap().is_empty());
    Ok(())
}

#[laravel::test(app=with_agent)]
async fn uncertain_dinner_price_can_be_corrected_without_repricing_an_older_plan(app: Application) -> Result<()> {
    use app::household::worker::work_once;
    use laravel::ai::Agent;
    app.travel_to("2027-01-02T10:00:00Z".parse::<laravel::time::Timestamp>()?);
    setup_chat_finances(&app).await;
    let group = household_chat();
    let _model = ConversationAgent::fake()
        .reply(interpreted(
            json!({"outing":{"name":"Dinner","day":"2027-01-03","start":"18:00","same_time":false,
            "price":{"field":"amount","text":"€80"},"checks":{"uncertain":[],"evidence":[
            {"field":"date","text":"Sunday"},{"field":"time","text":"18:00"}]}}}),
        ))
        .prevent_stray_prompts();
    command(&app, 1, 11, "/afford 60").await;
    assert!(work_once().await?);
    command(&app, 2, 12, "@HomeBot Dinner on Sunday at 18:00 for €80 a head?").await;
    assert!(work_once().await?);
    let message = last_message(&group);
    let text = message["text"].as_str().unwrap();
    assert!(
        text.contains("18:00") && text.contains("full price") && !text.contains("€80"),
        "{text}"
    );
    command(&app, 3, 11, "@HomeBot €120").await;
    assert!(work_once().await?);
    let message = last_message(&group);
    let text = message["text"].as_str().unwrap();
    assert!(
        text.contains("Dinner") && text.contains("€120") && !text.contains("€60"),
        "{text}"
    );
    Ok(())
}

#[laravel::test(app=with_agent)]
async fn conversation_provider_gets_the_question_and_evidence_schema_without_private_figures(
    app: Application,
) -> Result<()> {
    use app::household::worker::work_once;
    app.travel_to("2027-01-02T10:00:00Z".parse::<laravel::time::Timestamp>()?);
    setup_chat_finances(&app).await;
    let output = json!({"moment":"answer","language":"english","source":0,"also":null,"request":{
        "outing":{"day":"2027-01-03","start":"19:00","end":null,"same_time":false,"name":"Dinner",
        "price":{"field":"amount","text":"€80","source":0},"checks":{"uncertain":[],"evidence":[
        {"field":"date","text":"Sunday","source":0},{"field":"time","text":"19:00","source":0}]}}}});
    let http = household_chat().with("http://127.0.0.1:1/v1/responses", json!({
        "output":[{"type":"message","role":"assistant","content":[{"type":"output_text","text":output.to_string()}]}]
    })).prevent_stray_requests();
    command(&app, 1, 11, "@HomeBot Dinner on Sunday at 19:00 for €80?").await;
    assert!(work_once().await?);
    let response = last_message(&http);
    let text = response["text"].as_str().unwrap();
    assert!(text.contains("19:00") && text.contains("€60 left"), "{text}");
    let sent = http.sent();
    let body = sent.iter().find(|r| r.url().ends_with("/v1/responses")).unwrap().data();
    assert_eq!(body["store"], false);
    assert_eq!(body["text"]["format"]["strict"], true);
    assert_eq!(body["reasoning"]["effort"], "low");
    assert!(body.get("tools").is_none());
    let schema = body["text"]["format"]["schema"]["properties"]["request"].to_string();
    for field in [
        "outing",
        "same_time",
        "together",
        "revise",
        "targets",
        "reference",
        "pick_item",
        "for_two",
        "follow",
        "both",
        "per_person_limit",
        "price_limit",
        "protect_dates",
        "check_clash",
        "plan",
        "source",
        "language",
    ] {
        assert!(
            body["text"]["format"]["schema"]
                .to_string()
                .contains(&format!("\"{field}\"")),
            "missing {field}"
        );
    }
    for field in ["choices", "missing", "next_week", "separate_trip", "actions"] {
        assert!(!schema.contains(&format!("\"{field}\"")), "internal field {field}");
    }
    let input = body["input"].to_string();
    assert!(input.contains("Dinner on Sunday") && !input.contains("300000") && !input.contains("200000"));
    Ok(())
}

#[laravel::test(app=with_agent)]
async fn repricing_either_item_in_a_combined_check_keeps_the_other_cost(app: Application) -> Result<()> {
    use app::household::worker::work_once;
    use laravel::ai::Agent;
    app.travel_to("2027-01-02T10:00:00Z".parse::<laravel::time::Timestamp>()?);
    app.command("huisie:finance-demo").await.assert_successful();
    let group = household_chat();
    let _model = ConversationAgent::fake()
        .reply(planning_reply(
            json!({"ask":"afford","amount":6000,"name":"headphones"}),
            "€60",
        ))
        .reply(interpreted(
            json!({"together":{"first":null,"second":{"field":"amount","text":"€50"},"name":"dinner"}}),
        ))
        .reply(planning_reply(
            json!({"ask":"follow_up","amount":4000,"name":"dinner"}),
            "€40",
        ))
        .reply(planning_reply(
            json!({"ask":"follow_up","amount":4500,"name":"headphones"}),
            "€45",
        ))
        .reply(interpreted(json!({"lookup":{"topic":"spending_room"}})))
        .reply(interpreted(json!({"chat":{"topic":"which_prices"}})))
        .prevent_stray_prompts();
    for (id, message, expected) in [
        (1, "@HomeBot Can we get €60 headphones?", "€80 left"),
        (2, "@HomeBot And also €50 for dinner?", "Keep dinner to €40"),
        (3, "@HomeBot What if dinner is €40 instead?", "€100 (€60 + €40) fits"),
        (4, "@HomeBot Actually the headphones are €45", "€85 (€40 + €45) fits"),
        (5, "@HomeBot What is left of the monthly allowance?", "€140 left"),
        (6, "@HomeBot What about both at €80 or €90?", "two separate prices"),
    ] {
        command(&app, id, 11 + id % 2, message).await;
        assert!(work_once().await?);
        let response = last_message(&group);
        let text = response["text"].as_str().unwrap();
        assert!(text.contains(expected), "{text}");
        assert!(!response.to_string().contains("#purchase-"));
    }
    Ok(())
}

#[laravel::test(app=with_agent)]
async fn travel_day_cannot_double_as_a_price_even_if_the_model_calls_it_both(app: Application) -> Result<()> {
    use app::household::worker::work_once;
    use laravel::ai::Agent;
    app.travel_to("2027-01-02T10:00:00Z".parse::<laravel::time::Timestamp>()?);
    setup_chat_finances(&app).await;
    let group = household_chat();
    let _model = ConversationAgent::fake()
        .reply(interpreted(json!({"plan":{
            "question":{"ask":"holiday","name":"Ghent","amount":800,"deadline":"2027-04-30","travel_start":"2027-05-08","travel_end":"2027-05-15"},
            "checks":{"uncertain":[],"evidence":[{"field":"amount","text":"8"},{"field":"date","text":"8 May"},
                {"field":"date","text":"15 May"},{"field":"date","text":"30 April"}]}}})))
        .prevent_stray_prompts();
    command(
        &app,
        1,
        11,
        "@HomeBot Can we go to Ghent from 8 May to 15 May if we pay by 30 April?",
    )
    .await;
    assert!(work_once().await?);
    let response = last_message(&group);
    let text = response["text"].as_str().unwrap();
    assert!(
        text.contains("full price") && !text.contains("€8") && !response.to_string().contains("h:save"),
        "{text}"
    );
    command(&app, 2, 12, "@HomeBot €750").await;
    assert!(work_once().await?);
    let message = last_message(&group);
    let reply = message["text"].as_str().unwrap();
    assert!(
        reply.contains("Ghent · €750 by 30 Apr") && reply.contains("8–15 May"),
        "{reply}"
    );
    Ok(())
}

#[laravel::test(app=with_agent)]
async fn an_outing_can_include_both_a_time_and_a_verified_price_for_two(app: Application) -> Result<()> {
    use app::household::worker::work_once;
    use laravel::ai::Agent;
    app.travel_to("2027-01-02T10:00:00Z".parse::<laravel::time::Timestamp>()?);
    setup_chat_finances(&app).await;
    let group = household_chat();
    let dinner = |amount| {
        interpreted(json!({"outing":{"name":"dinner","day":"2027-01-02","start":"19:00",
            "same_time":false,"price":{"field":"amount","text":amount},
            "checks":{"uncertain":[],"evidence":[{"field":"date","text":"Saturday"},{"field":"time","text":"7 pm"}]}
        }}))
    };
    let _model = ConversationAgent::fake()
        .reply(dinner("€80 each"))
        .reply(interpreted(json!({"follow":{"action":"per_person_limit"}})))
        .reply(dinner("€80"))
        .reply(dinner("€80"))
        .reply(dinner("€80"))
        .prevent_stray_prompts();
    command(
        &app,
        1,
        11,
        "@HomeBot We’re two people. Is Saturday at 7 pm clear for dinner, and can we afford €80 each?",
    )
    .await;
    assert!(work_once().await?);
    let response = last_message(&group);
    let text = response["text"].as_str().unwrap();
    assert!(
        text.contains("19:00") && text.contains("€160") && text.contains("€20 over"),
        "{text}"
    );
    command(&app, 2, 12, "@HomeBot What’s a safe price per person?").await;
    assert!(work_once().await?);
    assert!(last_message(&group)["text"].as_str().unwrap().contains("€70 each"));
    command(&app, 3, 11, "@HomeBot Saturday at 7 pm, dinner for two at €80 total?").await;
    assert!(work_once().await?);
    let response = last_message(&group);
    let text = response["text"].as_str().unwrap();
    assert!(text.contains("€60 left") && !text.contains("€160"), "{text}");
    command(&app, 4, 12, "@HomeBot Oh, that's each. There are two of us.").await;
    assert!(work_once().await?);
    let response = last_message(&group);
    assert!(response["text"].as_str().unwrap().contains("€160"), "{response}");
    command(&app, 5, 11, "@HomeBot Saturday at 7 pm, two courses at €80 each?").await;
    assert!(work_once().await?);
    let response = last_message(&group);
    let text = response["text"].as_str().unwrap();
    assert!(
        text.contains("19:00") && !text.contains("€160") && text.contains("full price"),
        "{text}"
    );
    command(
        &app,
        6,
        12,
        "@HomeBot Saturday at 7 pm, dinner for two people, €80 total, not each.",
    )
    .await;
    assert!(work_once().await?);
    assert!(!last_message(&group)["text"].as_str().unwrap().contains("€160"));
    Ok(())
}

#[laravel::test(app=with_agent)]
async fn a_purchase_missing_a_price_can_resume_after_a_named_trip(app: Application) -> Result<()> {
    use app::household::worker::work_once;
    use laravel::ai::Agent;
    app.travel_to("2027-01-02T10:00:00Z".parse::<laravel::time::Timestamp>()?);
    setup_chat_finances(&app).await;
    let group = household_chat();
    let _model = ConversationAgent::fake()
        .reply(interpreted(json!({"plan":{"question":{"ask":"afford","name":"new dishwasher"},"checks":{"evidence":[],"uncertain":[]}}})))
        .reply(contribution(Moment::Answer,0,json!({"ask":"afford","name":"trip to Seville","amount":90000}),"€900"))
        .prevent_stray_prompts();
    command(&app, 1, 11, "@HomeBot Can we afford a new dishwasher?").await;
    assert!(work_once().await?);
    command(&app, 2, 12, "@HomeBot Could we spend €900 on a trip to Seville?").await;
    assert!(work_once().await?);
    let response = last_message(&group);
    let text = response["text"].as_str().unwrap();
    assert!(text.contains("Seville") && text.contains("final payment"), "{text}");
    command(&app, 3, 11, "@HomeBot Back to the dishwasher").await;
    assert!(work_once().await?);
    let response = last_message(&group);
    let text = response["text"].as_str().unwrap();
    assert!(text.contains("dishwasher") && text.contains("full price"), "{text}");
    command(&app, 4, 12, "@HomeBot €200").await;
    assert!(work_once().await?);
    let response = last_message(&group);
    let text = response["text"].as_str().unwrap();
    assert!(
        text.contains("dishwasher") && text.contains("€200") && !text.contains("Seville"),
        "{text}"
    );
    Ok(())
}

#[laravel::test(app=with_agent)]
async fn an_untagged_return_in_the_group_must_match_the_interrupted_subject(app: Application) -> Result<()> {
    use app::household::worker::work_once;
    use laravel::ai::Agent;
    app.travel_to("2027-01-02T10:00:00Z".parse::<laravel::time::Timestamp>()?);
    setup_chat_finances(&app).await;
    let group = household_chat();
    let _model = ConversationAgent::fake()
        .reply(contribution(
            Moment::Answer,
            0,
            json!({"ask":"holiday","name":"Seville","amount":90000}),
            "€900",
        ))
        .prevent_stray_prompts();
    command(&app, 1, 11, "@HomeBot What if we spent €900 on a trip to Seville?").await;
    assert!(work_once().await?);
    command(&app, 2, 12, "/afford 60").await;
    assert!(work_once().await?);
    command(&app, 3, 12, "Back to work").await;
    app.travel(8.seconds());
    assert!(!work_once().await?);
    command(&app, 4, 12, "Terug na Seville").await;
    app.travel(8.seconds());
    assert!(work_once().await?);
    let response = last_message(&group);
    let text = response["text"].as_str().unwrap();
    assert!(
        text.contains("Seville") && text.contains("€900") && text.contains("laaste betaling"),
        "{text}"
    );
    assert_eq!(response["disable_notification"], true);
    Ok(())
}

#[laravel::test(app=with_agent)]
async fn returning_to_an_interrupted_check_respects_its_original_expiry(app: Application) -> Result<()> {
    use app::household::worker::work_once;
    use laravel::ai::Agent;
    app.travel_to("2027-01-02T10:00:00Z".parse::<laravel::time::Timestamp>()?);
    setup_chat_finances(&app).await;
    let group = household_chat();
    let _model = ConversationAgent::fake().prevent_stray_prompts();
    command(&app, 1, 11, "/afford 85").await;
    assert!(work_once().await?);
    command(&app, 2, 12, "/holiday 900 2027-06-30").await;
    assert!(work_once().await?);
    let action = button(&last_message(&group), "Back to the purchase");
    tap(&app, 3, 11, 101, action["callback_data"].as_str().unwrap()).await;
    assert!(work_once().await?);
    assert!(
        last_message(&group)["text"].as_str().unwrap().contains("€85"),
        "{}",
        last_message(&group)
    );

    command(&app, 4, 12, "/holiday 900 2027-06-30").await;
    assert!(work_once().await?);
    app.travel(14.minutes());
    command(&app, 5, 11, "/afford 80").await;
    assert!(work_once().await?);
    app.travel(61.seconds());
    command(&app, 6, 12, "@HomeBot Back to the trip").await;
    assert!(work_once().await?);
    let expired = last_message(&group);
    assert!(expired["text"].as_str().unwrap().contains("expired"), "{expired}");
    assert!(!expired.to_string().contains("€900"));
    Ok(())
}

#[laravel::test(app=with_agent)]
async fn saved_ideas_can_prompt_once_only_by_request_and_only_when_they_fit(app: Application) -> Result<()> {
    use app::household::worker::work_once;
    use laravel::ai::Agent;
    app.travel_to("2027-01-02T10:00:00Z".parse::<laravel::time::Timestamp>()?);
    setup_chat_finances(&app).await;
    let group = household_chat();
    let _model = ConversationAgent::fake()
        .reply(contribution(
            Moment::Answer,
            0,
            json!({"ask":"afford","amount":15500,"name":"Headphones"}),
            "€155",
        ))
        .prevent_stray_prompts();
    command(&app, 1, 11, "@HomeBot Can we afford €155 headphones?").await;
    assert!(work_once().await?);
    tap(&app, 2, 12, 100, "h:save").await;
    assert!(work_once().await?);
    let offer = last_message(&group);
    assert_eq!(button(&offer, "Tell us when")["callback_data"], "h:watch");
    assert_eq!(
        board(&app, 1).await["ledger"]["state"]["cards"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let watches = async || {
        db::query!(
            "SELECT count(*) FROM home_notices WHERE check_after IS NOT NULL AND payload IS NOT NULL AND claimed=0"
        )
        .scalar::<i64>()
        .await
        .unwrap()
        .unwrap()
    };
    assert_eq!(watches().await, 0);
    command(&app, 3, 11, "/notifications").await;
    assert!(work_once().await?);
    tap(&app, 4, 11, 101, "h:watch").await;
    assert!(work_once().await?);
    assert!(last_message(&group).to_string().contains("/notifications"));
    assert_eq!(watches().await, 0);
    command(&app, 5, 12, "/notifications").await;
    assert!(work_once().await?);
    for id in [6, 7] {
        tap(&app, id, 11, 101, "h:watch").await;
        assert!(work_once().await?);
    }
    assert_eq!(watches().await, 1);
    assert_eq!(board(&app, 1).await["available"], 14000);
    app.travel(16.minutes());
    assert!(!work_once().await?);
    assert_eq!(watches().await, 1);
    // A later review makes room for the original price.
    db::query!("UPDATE financial_profiles SET profile=json_set(profile,'$.limit',18000) WHERE chat_id=0")
        .update()
        .await?;
    app.travel(16.minutes());
    assert!(work_once().await?);
    let notice = last_message(&group);
    assert!(notice.to_string().contains("#goal-"), "{notice}");
    assert!(!notice.to_string().contains("155") && !notice.to_string().contains("Headphones"));
    assert_eq!(watches().await, 0);
    app.travel(16.minutes());
    assert!(!work_once().await?);
    assert!(board(&app, 1).await["expenses"].as_array().unwrap().is_empty());
    Ok(())
}

#[laravel::test(app=with_agent)]
async fn a_saved_outing_waits_for_the_exact_slot_and_respects_quiet_hours(app: Application) -> Result<()> {
    use app::household::worker::work_once;
    use laravel::ai::Agent;
    use std::sync::atomic::{AtomicBool, Ordering};
    app.travel_to("2027-01-02T10:00:00Z".parse::<laravel::time::Timestamp>()?);
    setup_chat_finances(&app).await;
    let busy = std::sync::Arc::new(AtomicBool::new(true));
    let blocked = busy.clone();
    let group = group_with_role(json!({"type":"supergroup","id":-70}), "administrator").with(
        "http://127.0.0.1:1/calendar/v3/calendars/family/events*",
        move |_: &client::Request| {
            let items = if blocked.load(Ordering::Relaxed) {
                json!([{"id":"busy","start":{"dateTime":"2027-01-03T19:30:00+01:00"},
                    "end":{"dateTime":"2027-01-03T21:00:00+01:00"},"status":"confirmed","summary":"do not share"}])
            } else {
                json!([])
            };
            json!({"accessRole":"reader","timeZone":"Europe/Amsterdam","items":items,"nextSyncToken":"fixture"})
        },
    );
    let _model = ConversationAgent::fake()
        .reply(interpreted(json!({
            "outing":{"name":"Dinner","day":"2027-01-03","start":"19:00","end":"20:00","same_time":false,
              "price":{"field":"amount","text":"€80"},"checks":{"uncertain":[],"evidence":[
              {"field":"date","text":"Sunday"},{"field":"time","text":"19:00"},{"field":"end_time","text":"20:00"}]}}
        })))
        .prevent_stray_prompts();
    for actor in [11, 12] {
        command(&app, actor, actor, "/notifications").await;
        assert!(work_once().await?);
    }
    command(
        &app,
        13,
        11,
        "@HomeBot Dinner on Sunday from 19:00 to 20:00 for €80 total?",
    )
    .await;
    assert!(work_once().await?);
    assert!(
        last_message(&group).to_string().contains("clashes"),
        "{}",
        last_message(&group)
    );
    choose(&app, &group, 14, 12, "Save idea").await;
    assert!(last_message(&group).to_string().contains("19:00–20:00"));
    choose(&app, &group, 15, 12, "Tell us when").await;
    app.travel(16.minutes());
    assert!(!work_once().await?);
    app.travel(11.hours());
    busy.store(false, Ordering::Relaxed);
    assert!(!work_once().await?);
    app.travel(10.hours());
    assert!(work_once().await?);
    let notice = last_message(&group).to_string();
    assert!(notice.contains("#goal-") && !notice.contains("do not share") && !notice.contains("€80"));
    assert!(!work_once().await?);
    Ok(())
}

#[laravel::test(app=with_agent)]
async fn stop_or_one_cancel_retires_deferred_idea_checks_permanently(app: Application) -> Result<()> {
    use app::household::worker::work_once;
    use laravel::ai::Agent;
    app.travel_to("2027-01-02T10:00:00Z".parse::<laravel::time::Timestamp>()?);
    setup_chat_finances(&app).await;
    let group = household_chat();
    let item = |name: &str| {
        contribution(
            Moment::Answer,
            0,
            json!({"ask":"afford","amount":16000,"name":name}),
            "€160",
        )
    };
    let _model = ConversationAgent::fake()
        .reply(item("Shoes"))
        .reply(item("Books"))
        .prevent_stray_prompts();
    for actor in [11, 12] {
        command(&app, actor, actor, "/notifications").await;
        assert!(work_once().await?);
    }
    for (id, source, name) in [(13, 102, "Shoes"), (17, 106, "Books")] {
        command(&app, id, 11, &format!("@HomeBot {name} for €160?")).await;
        assert!(work_once().await?);
        tap(&app, id + 1, 12, source, "h:save").await;
        assert!(work_once().await?);
        tap(&app, id + 2, 11, source + 1, "h:watch").await;
        assert!(work_once().await?);
        let cancel = button(&last_message(&group), "Cancel this alert");
        app.travel(16.minutes());
        if id == 13 {
            tap(&app, id + 3, 12, source + 2, cancel["callback_data"].as_str().unwrap()).await;
        } else {
            command(&app, id + 3, 12, "/stop").await;
        }
        assert!(work_once().await?);
        assert_eq!(
            db::query!("SELECT count(*) FROM home_notices WHERE check_after IS NOT NULL AND payload IS NOT NULL")
                .scalar::<i64>()
                .await?,
            Some(0)
        );
    }
    command(&app, 21, 12, "/notifications").await;
    assert!(work_once().await?);
    db::query!("UPDATE financial_profiles SET profile=json_set(profile,'$.limit',18000) WHERE chat_id=0")
        .update()
        .await?;
    app.travel(16.minutes());
    assert!(!work_once().await?);
    assert_eq!(
        board(&app, 1).await["ledger"]["state"]["cards"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    Ok(())
}

#[laravel::test(app=with_agent)]
async fn time_search_in_a_group_keeps_private_events_private_and_rechecks_updated_bounds(
    app: Application,
) -> Result<()> {
    use app::household::worker::work_once;
    use laravel::ai::Agent;
    app.travel_to("2027-01-02T10:00:00Z".parse::<laravel::time::Timestamp>()?);
    setup_chat_finances(&app).await;
    let group = group_with_role(json!({"type":"supergroup","id":-70}), "administrator").with(
        "http://127.0.0.1:1/calendar/v3/calendars/family/events*",
        client::sequence().push(json!({"accessRole":"reader","timeZone":"Europe/Amsterdam","items":[
                {"id":"private","start":{"dateTime":"2027-01-03T11:00:00+01:00"},
                    "end":{"dateTime":"2027-01-03T13:00:00+01:00"},"status":"confirmed","summary":"do not share"}],"nextSyncToken":"fixture"}))
            .push(json!({"accessRole":"reader","timeZone":"Europe/Amsterdam","items":[],"nextSyncToken":"fixture"}))
            .push(503u16)
            .when_empty(client::failed_connection()),
    );
    let which = || interpreted(json!({"chat":{"topic":"which_time"}}));
    let _model = ConversationAgent::fake()
        .reply(which())
        .reply(which())
        .reply(which())
        .reply(which())
        .prevent_stray_prompts();
    for (id, text, expected) in [
        (
            1,
            "@HomeBot Can we find two hours on Sunday between 12:00 and 15:00?",
            "13:00–15:00",
        ),
        (
            2,
            "@HomeBot Can we take an hour for a walk after brunch this Sunday?",
            "What time does that event finish",
        ),
        (3, "@HomeBot It ends at 13:15.", "13:15–14:15"),
        (
            4,
            "@HomeBot Are we free for two hours on Sunday starting at 17:00?",
            "couldn’t reach",
        ),
    ] {
        command(&app, id, 11 + id % 2, text).await;
        assert!(work_once().await?);
        let message = last_message(&group);
        let reply = message["text"].as_str().unwrap();
        assert!(reply.contains(expected) && !reply.contains("do not share"), "{reply}");
        if id == 2 {
            assert_eq!(
                group.sent().iter().filter(|r| r.url().contains("calendar/v3")).count(),
                1
            )
        }
        if id == 4 {
            assert!(!reply.contains("clear"))
        }
    }
    group.assert_not_sent(|r| r.url().contains("calendar/v3") && (r.method() != "GET" || r.url().contains("summary")));
    Ok(())
}

#[laravel::test(app=with_agent)]
async fn group_checks_the_last_agreed_costs_once_at_commitment(app: Application) -> Result<()> {
    use app::household::worker::work_once;
    use laravel::ai::Agent;
    app.travel_to("2027-01-02T10:00:00Z".parse::<laravel::time::Timestamp>()?);
    app.command("huisie:finance-demo").await.assert_successful();
    let group = household_chat();
    let quiet = || Participation {
        moment: Moment::Quiet,
        source: 0,
        request: None,
        language: None,
        also: None,
    };
    let commitment = || Participation {
        moment: Moment::Suggest,
        ..interpreted(json!({"costs":{"action":"combine","items":["tickets","sitter","taxi"]}}))
    };
    let _model = ConversationAgent::fake()
        .reply(quiet())
        .reply(quiet())
        .reply(commitment())
        .reply(commitment())
        .reply(commitment())
        .prevent_stray_prompts();
    command(&app, 1, 11, "We haven’t had a night out in ages.").await;
    app.travel(9.seconds());
    assert!(!work_once().await?);
    command(&app, 2, 12, "Tickets are €55.").await;
    command(&app, 3, 11, "Plus €30 for a sitter.").await;
    command(&app, 4, 12, "And a taxi for €25.").await;
    command(&app, 5, 11, "I'm happy with that").await;
    app.travel(9.seconds());
    assert!(!work_once().await?);
    command(&app, 6, 12, "I’ll get the tickets.").await;
    app.travel(7.seconds());
    assert!(!work_once().await?);
    app.travel(2.seconds());
    assert!(work_once().await?);
    let response = last_message(&group);
    let text = response["text"].as_str().unwrap();
    assert!(
        text.contains("€110") && text.contains("€10 below") && text.contains("€15"),
        "{response}"
    );
    assert_eq!(response["reply_parameters"]["message_id"], 6);
    assert_eq!(response["disable_notification"], true);
    assert!(!response.to_string().contains("#purchase-"));
    command(&app, 7, 11, "I'll order now.").await;
    app.travel(9.seconds());
    assert!(!work_once().await?);
    app.travel(16.minutes());
    for (n, line) in [
        "Tickets are €55",
        "Plus €30 for a sitter",
        "And €25 for the taxi",
        "I'll get the tickets",
        "Wait, let's walk home instead.",
    ]
    .into_iter()
    .enumerate()
    {
        command(&app, 8 + n as i64, 11 + n as i64 % 2, line).await;
    }
    app.travel(9.seconds());
    assert!(!work_once().await?);
    assert_eq!(group.sent().iter().filter_map(telegram_message).count(), 1);
    let state = board(&app, 2).await;
    assert!(state["expenses"].as_array().unwrap().is_empty());
    assert!(state["reviews"].as_array().unwrap().is_empty());
    Ok(())
}

#[laravel::test(app=with_agent)]
async fn decision_status_follows_saved_terms_and_two_real_votes(app: Application) -> Result<()> {
    use app::household::{
        planning::{Edit, Rule, Stage},
        worker::work_once,
    };
    use laravel::ai::Agent;
    app.travel_to("2027-01-02T10:00:00Z".parse::<laravel::time::Timestamp>()?);
    setup_chat_finances(&app).await;
    let group = household_chat();
    let status = || interpreted(json!({"status":{"name":"bike"}}));
    let _model = ConversationAgent::fake()
        .reply(planning_reply(
            json!({"ask":"afford","amount":7500,"name":"bike"}),
            "€75",
        ))
        .reply(status())
        .reply(status())
        .reply(status())
        .reply(status())
        .prevent_stray_prompts();
    command(&app, 1, 11, "@HomeBot Is €75 for a bike affordable?").await;
    assert!(work_once().await?);
    tap(&app, 2, 12, 100, "h:save").await;
    assert!(work_once().await?);
    let status_button = last_message(&group);
    button(&status_button, "What changed?");
    let payload = db::query!("SELECT saved_check FROM goals WHERE name='bike'")
        .scalar::<String>()
        .await?
        .unwrap();
    assert!(!payload.contains("amount") && !payload.contains("2027-01-02"));
    let saved: Value = laravel::crypt::decrypt(&payload)?;
    assert_eq!(saved, json!({"date":"2027-01-02","amount":7500,"gap":0,"slot":null}));
    let goal = board(&app, 2).await["ledger"]["state"]["cards"][0]["rule"]["id"]
        .as_i64()
        .unwrap();
    change(
        &app,
        1,
        json!({"action":"save","entry":{"kind":"purchase","amount":9000,"name":"Radio"}}),
    )
    .await;
    app.travel(16.minutes());
    command(&app, 3, 11, "@HomeBot What changed for the bike?").await;
    assert!(work_once().await?);
    let check = last_message(&group);
    let text = check["text"].as_str().unwrap();
    assert!(
        text.contains("When saved")
            && text.contains("within budget")
            && text.contains("€25 over")
            && text.contains("€50"),
        "{text}"
    );
    change(
        &app,
        1,
        json!({"action":"submit","edit":Edit::Fund{rule: Rule {
            id:goal,name:"bike".into(),status:Stage::Active,target:Some(7500),monthly:2500,..Default::default()
        }}}),
    )
    .await;
    let review = board(&app, 2).await["reviews"][0].clone();
    for (i, expected) in ["0/2 approvals", "1/2 approvals", "Both approved"]
        .into_iter()
        .enumerate()
    {
        let before = board(&app, 2).await;
        command(&app, 4 + i as i64, 12, "@HomeBot Did we agree to the bike?").await;
        assert!(work_once().await?);
        let answer = last_message(&group);
        let text = answer["text"].as_str().unwrap();
        assert!(text.contains(expected), "{expected} → {text}");
        let after = board(&app, 2).await;
        assert_eq!(before["reviews"], after["reviews"]);
        assert_eq!(before["ledger"], after["ledger"]);
        if i < 2 {
            assert!(
                text.contains("nothing set aside") && !text.contains("Both approved"),
                "{text}"
            );
            change(
                &app,
                i as i64 + 1,
                json!({"action":"vote","approve":true,"target":{"id":review["id"],"version":review["version"]}}),
            )
            .await;
        }
    }
    assert_eq!(
        db::query!("SELECT count(*) FROM goals WHERE saved_check IS NOT NULL")
            .scalar::<i64>()
            .await?,
        Some(0)
    );
    Ok(())
}

#[laravel::test(app=with_agent)]
async fn an_unclear_voice_price_cannot_make_the_other_costs_look_affordable(app: Application) -> Result<()> {
    use app::household::worker::work_once;
    use laravel::ai::Agent;
    app.travel_to("2027-01-02T10:00:00Z".parse::<laravel::time::Timestamp>()?);
    let chat = household_chat().with(
        "*/v1/listen?*",
        words(
            "can we afford 55 euros for tickets plus 30 euros for the sitter and 25 euros for a taxi",
            "25",
        ),
    );
    let _model = ConversationAgent::fake()
        .reply(interpreted(
            json!({"costs":{"action":"combine","items":["tickets","sitter","taxi"]}}),
        ))
        .prevent_stray_prompts();
    setup_chat_finances(&app).await;
    let before = board(&app, 2).await;
    send(
        &app,
        6,
        12,
        json!({"voice":{"file_id":"voice"}}),
        chat_message(25, 13, json!({})),
    )
    .await;
    assert!(work_once().await?);
    let response = last_message(&chat);
    let reply = response["text"].as_str().unwrap();
    assert!(
        reply.contains('?') && !reply.contains("fits") && !reply.contains("€110") && !reply.contains("€85"),
        "{reply}"
    );
    let after = board(&app, 2).await;
    for key in ["available", "ledger", "expenses", "reviews", "options"] {
        assert_eq!(before[key], after[key], "{key}");
    }
    Ok(())
}

#[laravel::test(app=with_agent)]
async fn the_agent_gets_only_preview_labels_and_new_prices_across_speakers(app: Application) -> Result<()> {
    use app::household::worker::work_once;
    use laravel::ai::Agent;
    app.travel_to("2027-01-02T10:00:00Z".parse::<laravel::time::Timestamp>()?);
    setup_chat_finances(&app).await;
    let group = household_chat();
    let before = board(&app, 1).await;
    let model = ConversationAgent::fake()
        .reply(interpreted(
            json!({"costs":{"action":"combine","items":["outbound taxi","return taxi","sitter"]}}),
        ))
        .reply(interpreted(json!({"revise":{"decision":"clarify","changes":[
            {"op":"replace","targets":[1,2],"price":1,"reference":"cab"},
            {"op":"replace","targets":[3],"price":2,"reference":"sitter"}
        ]}})))
        .reply(interpreted(json!({"pick_item":{"item":2,"reference":"rit terug"}})))
        .prevent_stray_prompts();
    command(
        &app,
        1,
        11,
        "@HomeBot €16 outbound taxi, €21 return taxi, €34 sitter. Can we afford it?",
    )
    .await;
    assert!(work_once().await?);
    command(&app, 2, 12, "@HomeBot The cab is €14 and the sitter is €33.").await;
    assert!(work_once().await?);
    let response = last_message(&group);
    let question = response["text"].as_str().unwrap();
    assert!(
        question.contains("outbound taxi")
            && question.contains("return taxi")
            && question.contains("€14")
            && !question.contains("fits"),
        "{question}"
    );
    model.assert_prompted(|p| {
        let prompt = p.text();
        let data = prompt.split_once("Active preview:").unwrap().1;
        data.contains("The cab is €14")
            && data.contains(r#""id":2,"name":"return taxi""#)
            && data.contains(r#""id":2,"quote":"€33""#)
            && [
                "€16",
                "€21",
                "€34",
                "€71",
                "300000",
                "200000",
                "do not share",
                "revision",
                "actor",
                "turn\"",
            ]
            .iter()
            .all(|secret| !data.contains(secret))
    });
    command(&app, 3, 11, "@HomeBot Die rit terug").await;
    assert!(work_once().await?);
    let result = last_message(&group);
    assert!(result["text"].as_str().unwrap().contains("€63"), "{result}");
    assert!(!result.to_string().contains("#purchase-"));
    model.assert_prompted(|p| {
        let prompt = p.text();
        let data = prompt.split_once("Active preview:").unwrap().1;
        data.contains("Die rit terug") && data.contains(r#""choose_item":[1,2]"#) && !data.contains('€')
    });
    model.assert_prompted_times(3);
    let after = board(&app, 2).await;
    for key in ["available", "ledger", "options", "reviews", "expenses"] {
        assert_eq!(before[key], after[key], "{key}");
    }
    Ok(())
}

#[laravel::test(app=with_agent)]
async fn an_uncertain_voice_edit_leaves_every_item_in_place(app: Application) -> Result<()> {
    use app::household::worker::work_once;
    use laravel::ai::Agent;
    app.travel_to("2027-01-02T10:00:00Z".parse::<laravel::time::Timestamp>()?);
    setup_chat_finances(&app).await;
    let group = household_chat().with(
        "*/v1/listen?*",
        words("drop the cab and make the sitter 35 euros", "35"),
    );
    let _model = ConversationAgent::fake()
        .reply(interpreted(
            json!({"costs":{"action":"combine","items":["cinema","babysitter","taxi home"]}}),
        ))
        .reply(interpreted(json!({"revise":{"decision":"edit","changes":[
            {"op":"remove","targets":[3],"price":null,"reference":"cab"},
            {"op":"replace","targets":[2],"price":1,"reference":"sitter"}
        ]}})))
        .prevent_stray_prompts();
    command(
        &app,
        1,
        11,
        "@HomeBot €55 cinema, €30 babysitter, €25 taxi home. Can we afford it?",
    )
    .await;
    assert!(work_once().await?);
    send(
        &app,
        2,
        12,
        json!({"voice":{"file_id":"voice"}}),
        chat_message(100, 13, json!({})),
    )
    .await;
    assert!(work_once().await?);
    let reply = last_message(&group);
    let text = reply["text"].as_str().unwrap();
    assert!(
        text.contains('?') && !text.contains("fits") && !text.contains("€90"),
        "{text}"
    );
    command(&app, 3, 11, "@HomeBot Why?").await;
    assert!(work_once().await?);
    let reply = last_message(&group);
    let text = reply["text"].as_str().unwrap();
    assert!(
        text.contains("€110") && text.contains("taxi home €25") && text.contains("babysitter €30"),
        "{text}"
    );
    Ok(())
}

#[laravel::test(app=with_agent)]
async fn a_cost_selection_cannot_apply_a_pending_edit_to_a_changed_plan(app: Application) -> Result<()> {
    use app::household::worker::work_once;
    use laravel::ai::Agent;
    app.travel_to("2027-01-02T10:00:00Z".parse::<laravel::time::Timestamp>()?);
    setup_chat_finances(&app).await;
    let group = household_chat();
    let model = ConversationAgent::fake()
        .reply(interpreted(
            json!({"costs":{"action":"combine","items":["train tickets","concert tickets","hotel"]}}),
        ))
        .reply(interpreted(json!({"revise":{"decision":"clarify","changes":[
            {"op":"remove","targets":[1,2],"price":null,"reference":"tickets"},
            {"op":"replace","targets":[3],"price":1,"reference":"hotel"}
        ]}})))
        .prevent_stray_prompts();
    command(
        &app,
        1,
        11,
        "@HomeBot €15 train tickets, €20 concert tickets, €55 hotel. Can we afford it?",
    )
    .await;
    assert!(work_once().await?);
    command(&app, 2, 12, "@HomeBot Remove the tickets and make the hotel €50.").await;
    assert!(work_once().await?);
    let response = last_message(&group);
    assert!(
        response["text"]
            .as_str()
            .unwrap()
            .contains("train tickets or concert tickets"),
        "{response}"
    );
    change(
        &app,
        1,
        json!({"action":"save","entry":{"kind":"purchase","name":"Groceries","amount":9000,"reservation":null}}),
    )
    .await;
    command(&app, 3, 11, "@HomeBot Why?").await;
    assert!(work_once().await?);
    command(&app, 4, 11, "@HomeBot train tickets").await;
    assert!(work_once().await?);
    let response = last_message(&group);
    let text = response["text"].as_str().unwrap();
    assert!(text.contains("expired") && !text.contains("€70"), "{text}");
    model.assert_prompted_times(2);
    assert_eq!(board(&app, 2).await["expenses"].as_array().unwrap().len(), 1);
    Ok(())
}

#[laravel::test(app=with_agent)]
async fn group_considers_each_limit_but_intervenes_only_for_an_unresolved_commitment(app: Application) -> Result<()> {
    use app::household::worker::work_once;
    use laravel::ai::Agent;
    app.travel_to("2027-01-02T10:00:00Z".parse::<laravel::time::Timestamp>()?);
    app.command("huisie:finance-demo").await.assert_successful();
    let group = household_chat();
    let suggest = || Participation {
        moment: Moment::Suggest,
        ..interpreted(json!({"terms":{"facts":[]}}))
    };
    let answer = || interpreted(json!({"terms":{"facts":[]}}));
    let _model = ConversationAgent::fake()
        .reply(answer())
        .reply(suggest())
        .reply(suggest())
        .reply(answer())
        .reply(suggest())
        .prevent_stray_prompts();
    let before = board(&app, 1).await;
    command(&app, 1, 11, "I'd feel better keeping dinner under €70.").await;
    app.travel(9.seconds());
    assert!(!work_once().await?);
    command(&app, 2, 12, "Dinner is €82, but I'd love somewhere nicer for once.").await;
    app.travel(9.seconds());
    assert!(!work_once().await?);
    command(&app, 3, 12, "I'm about to pay for dinner.").await;
    app.travel(9.seconds());
    assert!(work_once().await?);
    let response = last_message(&group);
    let text = response["text"].as_str().unwrap();
    assert!(
        text.contains("€82") && text.contains("€70") && !text.contains("€152"),
        "{response}"
    );
    assert_eq!(response["disable_notification"], true);
    command(&app, 4, 11, "Actually, dinner is €64. Are we okay now?").await;
    app.travel(9.seconds());
    assert!(work_once().await?);
    let response = last_message(&group);
    let text = response["text"].as_str().unwrap();
    assert!(
        text.contains("€64") && text.contains("€6 under") && !text.contains("€82"),
        "{response}"
    );
    app.travel(61.seconds());
    command(&app, 5, 12, "The other meal was €105, but we've decided against it.").await;
    app.travel(9.seconds());
    assert!(!work_once().await?);
    assert_eq!(group.sent().iter().filter_map(telegram_message).count(), 2);
    let after = board(&app, 2).await;
    for key in ["available", "ledger", "options", "reviews", "expenses", "history"] {
        assert_eq!(before[key], after[key]);
    }
    Ok(())
}

#[laravel::test(app=with_agent)]
async fn group_checks_the_time_and_the_entire_cost_across_both_messages(app: Application) -> Result<()> {
    use app::household::worker::work_once;
    use laravel::ai::Agent;
    app.travel_to("2027-01-02T10:00:00Z".parse::<laravel::time::Timestamp>()?);
    app.command("huisie:finance-demo").await.assert_successful();
    let group = household_chat();
    let reading = |i, start, end, from, until, price| Participation {
        source: i,
        ..interpreted(
            json!({"outing":{"day":"2027-01-03","start":start,"end":end,"same_time":false,
          "price":{"field":"amount","text":price,"source":i},
          "checks":{"uncertain":[],"evidence":[{"field":"date","text":"Sunday","source":1-i},
          {"field":"time","text":from,"source":1-i},{"field":"end_time","text":until,"source":1-i}]}}}),
        )
    };
    let _model = ConversationAgent::fake()
        .reply(reading(0, "12:00", "14:00", "noon", "2 pm", "€90"))
        .reply(reading(1, "13:30", "15:00", "13:30", "15:00", "€96"))
        .reply(Participation {
            source: 1,
            ..interpreted(json!({"costs":{"action":"combine","items":["tickets","parking"]}}))
        })
        .prevent_stray_prompts();
    let before = board(&app, 1).await;
    command(&app, 1, 11, "The pottery class is €90 for two of us.").await;
    command(
        &app,
        2,
        12,
        "Sunday from noon to 2 pm. Can we afford it and are we free?",
    )
    .await;
    app.travel(9.seconds());
    assert!(work_once().await?);
    let pottery = last_message(&group);
    app.travel(61.seconds());
    command(
        &app,
        3,
        11,
        "Can we fit the kids' show in on Sunday from 13:30 to 15:00?",
    )
    .await;
    command(
        &app,
        4,
        12,
        "And can we cover €96 for the tickets and €10 parking today?",
    )
    .await;
    app.travel(9.seconds());
    assert!(work_once().await?);
    let show = last_message(&group);
    let a = pottery["text"].as_str().unwrap();
    let b = show["text"].as_str().unwrap();
    assert!(
        a.contains("12:00")
            && a.contains("€90")
            && a.contains("€50")
            && b.contains("13:30")
            && b.contains("€106")
            && b.contains("€6 below"),
        "{a}\n{b}"
    );
    app.travel(61.seconds());
    command(
        &app,
        5,
        11,
        "Are we free on Sunday from 12:15 to 13:15 for the matinee?",
    )
    .await;
    command(&app, 6, 12, "And would €91 for the tickets and €14 for parking work?").await;
    app.travel(9.seconds());
    assert!(work_once().await?);
    let alternative = last_message(&group);
    let text = alternative["text"].as_str().unwrap();
    assert!(
        text.contains("12:15") && text.contains("looks clear") && text.contains("€105") && !text.contains("€211"),
        "{alternative}"
    );
    assert_eq!(group.sent().iter().filter_map(telegram_message).count(), 3);
    let after = board(&app, 2).await;
    for key in ["available", "ledger", "options", "reviews", "expenses", "history"] {
        assert_eq!(before[key], after[key]);
    }
    Ok(())
}

#[laravel::test(app=with_agent)]
async fn group_keeps_a_separate_quote_out_of_the_requested_total(app: Application) -> Result<()> {
    use app::household::worker::work_once;
    use laravel::ai::Agent;
    app.travel_to("2027-01-02T10:00:00Z".parse::<laravel::time::Timestamp>()?);
    app.command("huisie:finance-demo").await.assert_successful();
    let group = household_chat();
    let _model = ConversationAgent::fake()
        .reply(interpreted(
            json!({"costs":{"action":"combine","items":["bike","lock"]}}),
        ))
        .prevent_stray_prompts();
    command(&app, 1, 11, "I found that bike for €82.").await;
    command(&app, 2, 12, "Separate thing, the blender's dropped to €46.").await;
    command(
        &app,
        3,
        11,
        "The bike needs a €25 lock. Are we okay for the bike and lock today?",
    )
    .await;
    app.travel(9.seconds());
    assert!(work_once().await?);
    let response = last_message(&group);
    let text = response["text"].as_str().unwrap();
    assert!(
        text.contains("€107") && !text.contains("€71") && !text.contains("€153"),
        "{text}"
    );
    Ok(())
}

#[laravel::test(app=with_agent)]
async fn incomplete_photo_needs_headcount_before_using_a_rate_and_one_fee(app: Application) -> Result<()> {
    use app::household::worker::work_once;
    use laravel::ai::Agent;
    app.travel_to("2027-01-02T10:00:00Z".parse::<laravel::time::Timestamp>()?);
    app.command("huisie:finance-demo").await.assert_successful();
    let group = household_chat();
    let quote = |price| {
        interpreted(json!({"plan":{"question":{"ask":"afford","name":"climbing"},
        "checks":{"uncertain":[],"evidence":[{"field":"amount","text":price},{"field":"amount","text":"Service fee €4"}]}}}))
    };
    let _model = ConversationAgent::fake()
        .reply(quote("Per person €34"))
        .reply(interpreted(json!({"terms":{"facts":[]}})))
        .reply(quote("Per person $14"))
        .prevent_stray_prompts();
    let picture = || json!({"caption":"@HomeBot Can we afford this?","photo":[{"file_id":"quote"}]});
    send(&app, 1, 11, picture(), Value::Null).await;
    assert!(work_once().await?);
    let response = last_message(&group);
    let text = response["text"].as_str().unwrap();
    assert!(
        text.contains("€34")
            && text.contains("€4")
            && text.contains("How many")
            && !text.contains("fits")
            && !response.to_string().contains("Save"),
        "{response}"
    );
    command(
        &app,
        2,
        12,
        "@HomeBot It’s for three of us, plus that one fee. What’s the total?",
    )
    .await;
    assert!(work_once().await?);
    let response = last_message(&group);
    let text = response["text"].as_str().unwrap();
    assert!(
        text.contains("€106") && text.contains("€6 over") && !text.contains("fits"),
        "{response}"
    );
    send(&app, 3, 11, picture(), Value::Null).await;
    assert!(work_once().await?);
    let response = last_message(&group);
    assert!(
        !response.to_string().contains("€14") && !response.to_string().contains("€106"),
        "{response}"
    );
    Ok(())
}

#[laravel::test(app=with_agent)]
async fn check_the_balance_on_a_booking_photo_only_with_supported_dates(app: Application) -> Result<()> {
    use app::household::worker::work_once;
    use laravel::ai::Agent;
    app.travel_to("2027-01-02T10:00:00Z".parse::<laravel::time::Timestamp>()?);
    app.command("huisie:finance-demo").await.assert_successful();
    let group = household_chat();
    let quote = |due| {
        interpreted(json!({"plan":{
            "question":{"ask":"afford","name":"studio","amount":14500,"deposit":4000,"deposit_by":"2027-01-02","deadline":"2027-01-15"},
            "checks":{"uncertain":[],"evidence":[{"field":"amount","text":"Total €145"},{"field":"amount","text":"Deposit €40"},
            {"field":"date","text":"now"},{"field":"date","text":due}]}
        }}))
    };
    let _model = ConversationAgent::fake()
        .reply(quote("15 Jan"))
        .reply(quote("after payday"))
        .prevent_stray_prompts();
    for id in 1..=2 {
        send(
            &app,
            id,
            11,
            json!({"caption":"@HomeBot Is this affordable before payday?","photo":[{"file_id":"quote"}]}),
            Value::Null,
        )
        .await;
        assert!(work_once().await?);
        let response = last_message(&group);
        let text = response["text"].as_str().unwrap();
        assert!(
            text.contains("€145")
                && text.contains("€40")
                && text.contains("€105")
                && !response.to_string().contains("Save"),
            "{response}"
        );
        if id == 1 {
            assert!(
                text.contains("€5 over") && text.contains("€45 below") && text.contains("15 January"),
                "{response}"
            );
        } else {
            assert!(
                text.contains('?') && !text.contains("15 January") && !text.contains("below"),
                "{response}"
            );
        }
    }
    Ok(())
}
