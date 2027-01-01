use app::household::intake::conversation::{ConversationAgent, Help, Moment, Participation};
use laravel::{Result, ai::Agent, db, http::client, testing::prelude::*};
use serde_json::{Value, json};
#[path = "support/authkit.rs"]
#[allow(dead_code)]
mod authkit;

fn demo(url: &str) -> Application {
    authkit::configure(app::testing::isolated())
        .with_envs([
            ("WORKOS_CLIENT_ID", ""),
            ("HUISIE_EMAIL_A", ""),
            ("HUISIE_EMAIL_B", ""),
            ("HUISIE_DEMO_CLIENT_ID", "client_fixture"),
            ("APP_KEY", "01234567890123456789012345678901"),
            ("APP_URL", "https://demo.example.test"),
            ("DATABASE_URL", url),
            ("HUISIE_FICTIONAL_DATABASE_URL", url),
            ("HUISIE_PLAYGROUND", "true"),
            ("DEEPGRAM_API_KEY", "fixture"),
            ("HUISIE_NAME_A", "Jules"),
            ("HUISIE_NAME_B", "Ari"),
        ])
        .create()
}

async fn open(app: &Application) -> Value {
    let response = app.get("/").await;
    response
        .assert_ok()
        .assert_inertia()
        .equals("room.names.a", "Jules")
        .equals("room.available", 14000)
        .equals("messages", json!([]));
    json!({"playground_room":response.session("playground_room").unwrap()})
}
async fn send(app: &Application, guest: &Value, message: Value) -> Value {
    let reply = app.post("/chat").with_session(guest.clone()).json(message).await;
    reply.assert_ok();
    reply.json().clone()
}

#[laravel::test]
async fn chat_and_board_share_only_this_visitors_data(_app: Application) -> Result<()> {
    let dir = tempfile::tempdir()?;
    let app = demo(&format!("sqlite://{}/template.sqlite?mode=rwc", dir.path().display()));
    app.command("migrate").await.assert_successful();
    app.scope(async || -> Result<()> {
        let _http = client::fake()
            .with(
                "*/user_management/authorize*",
                client::response()
                    .status(302)
                    .header("location", "https://error.workos.com/redirect-uri-invalid"),
            )
            .prevent_stray_requests();
        app.get("/").await.assert_inertia().equals("room.workos", false);
        app.get("/auth/workos")
            .await
            .assert_redirect_to("/")
            .assert_session_missing("workos_attempt");
        app.post("/api/telegram").await.assert_not_found();
        app.post("/chat").json(json!({"text":"test"})).await.assert_status(401);
        let first = open(&app).await;
        let second = open(&app).await;
        assert_ne!(first, second);
        let _model = ConversationAgent::fake()
            .reply(Participation {
                moment: Moment::Answer,
                source: 0,
                request: Some(Help::SpendingRoom {}),
            })
            .reply(Participation {
                moment: Moment::Suggest,
                source: 0,
                request: Some(Help::Idea {
                    name: "Garden chairs".into(),
                }),
            })
            .prevent_stray_prompts();
        let money = send(&app, &first, json!({"text":"What do we have left this month?"})).await;
        assert!(money["text"].as_str().unwrap().contains("€140"), "{money}");
        let idea = send(&app, &first, json!({"text":"Let's save for garden chairs."})).await;
        assert_eq!(idea["buttons"][0][0]["callback_data"], "h:save");
        let action = json!({"button":"h:save","reply_to":idea["id"]});
        app.post("/chat")
            .with_session(second.clone())
            .json(action.clone())
            .await
            .assert_status(410);
        app.post("/chat")
            .with_session(first.clone())
            .json(json!({"button":"h:save","reply_to":money["id"]}))
            .await
            .assert_status(422);
        app.post("/chat/partner")
            .with_session(first.clone())
            .await
            .assert_ok()
            .assert_json_path("slot", "b");
        let saved = send(&app, &first, action).await;
        assert_eq!(saved["author"], "Ari");
        assert!(saved["text"].as_str().unwrap().contains("Added"), "{saved}");
        let board = app.get("/plan/household").with_session(first.clone()).await;
        board.assert_ok().assert_json_path("slot", "b");
        assert!(board.json().to_string().contains("Garden chairs"));
        let other = app.get("/plan/household").with_session(second.clone()).await;
        other.assert_ok().assert_json_path("slot", "a");
        assert!(!other.json().to_string().contains("Garden chairs"));
        app.get("/")
            .with_session(second.clone())
            .await
            .assert_inertia()
            .equals("messages", json!([]));
        app.delete("/plan/session")
            .with_session(first.clone())
            .await
            .assert_ok()
            .assert_json_path("logout", "/");
        app.get("/plan/household").with_session(first).await.assert_status(401);
        app.get("/plan/household")
            .with_session(second.clone())
            .await
            .assert_ok();
        app.travel(31.minutes());
        app.get("/plan/household").with_session(second).await.assert_status(401);
        assert_eq!(db::query!("SELECT count(*) FROM goals").scalar::<i64>().await?, Some(0));
        Ok(())
    })
    .await
}

#[laravel::test]
async fn demo_login_retires_the_guest_without_binding_a_household_account(_app: Application) -> Result<()> {
    let dir = tempfile::tempdir()?;
    let app = demo(&format!("sqlite://{}/template.sqlite?mode=rwc", dir.path().display()));
    app.command("migrate").await.assert_successful();
    app.scope(async || -> Result<()> {
        let _http = client::fake()
            .with("*/user_management/authorize*", client::sequence()
                .push(client::response().status(302).header("location", "https://error.workos.com/redirect-uri-invalid"))
                .push(client::response().status(302)
                    .header("location","https://example.authkit.app/bootstrap?redirect_uri=https%3A%2F%2Fdemo.example.test%2Fauth%2Fworkos%2Fcallback")))
            .prevent_stray_requests();
        app.get("/").await.assert_inertia().equals("room.workos", false);
        app.travel(3.minutes());
        app.get("/").await.assert_inertia().equals("room.workos", true);
        let start = app.get("/auth/workos").await;
        let redirect = laravel::http::client::reqwest::Url::parse(start.header("location").unwrap())?;
        assert!(
            redirect
                .query_pairs()
                .any(|(key, value)| key == "redirect_uri" && value == "https://demo.example.test/auth/workos/callback")
        );
        let mut guest = open(&app).await;
        guest["workos_attempt"] = start.session("workos_attempt").unwrap().clone();
        let state = guest["workos_attempt"]["state"].as_str().unwrap();
        let auth = app
            .get(format!("/auth/workos/callback?state={state}&code=other"))
            .with_session(guest.clone())
            .await;
        auth.assert_redirect_to("/")
            .assert_session_present("demo_workos")
            .assert_session_missing("workos")
            .assert_session_missing("playground_room");
        app.get("/plan/household").with_session(guest).await.assert_status(401);
        let signed = json!({"demo_workos":auth.session("demo_workos").unwrap()});
        app.get("/")
            .with_session(signed.clone())
            .await
            .assert_inertia()
            .equals("room.signedIn", true)
            .missing("room.email");
        let logout = app.delete("/plan/session").with_session(signed).await;
        let url = laravel::http::client::reqwest::Url::parse(logout.json()["logout"].as_str().unwrap())?;
        assert!(
            url.query_pairs()
                .any(|(k, v)| k == "return_to" && v == "https://demo.example.test/")
        );
        for code in ["unverified", "impersonated", "mismatch"] {
            app.get(format!("/auth/workos/callback?state=valid&code={code}"))
                .with_session(authkit::attempt())
                .await
                .assert_redirect_to("/")
                .assert_session_missing("demo_workos")
                .assert_session_present("login_error");
        }
        app.assert_database_count("workos_accounts", 0).await;
        Ok(())
    })
    .await
}

#[laravel::test]
async fn chat_reprices_a_trip_and_checks_a_public_calendar(_app: Application) -> Result<()> {
    let dir = tempfile::tempdir()?;
    let app = demo(&format!("sqlite://{}/template.sqlite?mode=rwc", dir.path().display()));
    app.command("migrate").await.assert_successful();
    app.scope(async || -> Result<()> {
        app.travel_to("2026-12-31T11:56:00Z".parse::<laravel::time::Timestamp>()?);
        let _http=client::fake().with("*/user_management/authorize*",client::failed_connection())
          .with("https://calendar.google.com/calendar/ical/*",
          "BEGIN:VCALENDAR\nBEGIN:VEVENT\nDTSTART;VALUE=DATE:20270101\nSUMMARY:New Year's Day\nSTATUS:CONFIRMED\nEND:VEVENT\nEND:VCALENDAR").prevent_stray_requests();
        let guest=open(&app).await;
        let day=send(&app,&guest,json!({"text":"/dates 2027-01-01"})).await;
        assert!(day["text"].as_str().unwrap().contains("Family dinner"),"{day}");
        assert!(day["text"].as_str().unwrap().contains("New Year's Day"),"{day}");
        assert!(!day["text"].as_str().unwrap().contains("price"));
        let weekend=send(&app,&guest,json!({"text":"/dates 2027-01-01 2027-01-03"})).await;
        let events=weekend["text"].as_str().unwrap();
        assert!(events.contains("Family dinner") && events.contains("Sunday brunch") && !events.contains("price"),"{events}");
        let next=send(&app,&guest,json!({"text":"/next"})).await;
        assert!(next["text"].as_str().unwrap().contains("Family dinner"));
        let soon=send(&app,&guest,json!({"text":"What’s coming up?"})).await;
        assert_eq!(soon["text"],next["text"]);
        let trip=|moment,question,amount|Participation{moment,source:0, request:Some(serde_json::from_value(
            json!({"plan":{"question":question,"checks":{"uncertain":[],"evidence":[{"field":"amount","text":amount}]}}})).unwrap())};
        let _ai=ConversationAgent::fake()
            .reply(trip(Moment::Answer,json!({"ask":"holiday","name":"Porto"}),""))
            .reply(trip(Moment::Continue,json!({"ask":"follow_up","amount":150000}),"€1,500"))
            .prevent_stray_prompts();
        let first = send(&app,&guest,json!({"text":"Could we go to Porto?"})).await;
        assert!(first["text"].as_str().unwrap().contains("Porto"),"{}",first["text"]);
        for ask in ["Are we free on Friday?", "Zijn we vrijdag vrij?", "Is ons Vrydag besig?"] {
            let reply=send(&app,&guest,json!({"text":ask})).await;
            assert_eq!(reply["text"],day["text"],"{ask}");
        }
        let tomorrow=send(&app,&guest,json!({"text":"Are we busy tomorrow?"})).await;
        assert_eq!(tomorrow["text"],day["text"]);
        let other=send(&app,&guest,json!({"text":"Are we free on Saturday?"})).await;
        assert!(other["text"].as_str().unwrap().contains("Saturday 2 Jan looks clear"));
        let next_week=send(&app,&guest,json!({"text":"What about next week?"})).await;
        assert!(next_week["text"].as_str().unwrap().contains("4 Jan"),"{next_week}");
        let next=send(&app,&guest,json!({"text":"What if the trip costs €1,500 instead?"})).await;
        let text=next["text"].as_str().unwrap();
        assert!(text.contains("Porto") && text.contains("€300 more") && text.contains("25 Jun → 25 Jul"),"{text}");
        assert!(next["chart"].as_str().unwrap().starts_with("iVBOR"));
        let preview=json!({"request":{"action":"timeline","reference":next["id"].to_string()}});
        app.post("/plan/previews").with_session(guest.clone()).json(preview).await
            .assert_ok().assert_json_path("edit.rule.name","Porto").assert_json_path("comparison.after.schedule.0.amounts.5",37500);
        for bad in [json!({"text":"    "}),json!({"voice":"oops"}),json!({"photo":"AA=="}),json!({"button":"h:save","text":"please","reply_to":1})]{
            app.post("/chat").with_session(guest.clone()).json(bad).await.assert_status(422);
        }
        Ok(())
    }).await
}

fn transcript(text: &str, unclear: &str) -> Value {
    let words: Vec<_> = text
        .split_whitespace()
        .enumerate()
        .map(|(i, word)| json!({"word":word,"start":i,"end":i+1,"confidence":if word==unclear {0.4} else {0.98}}))
        .collect();
    json!({"results":{"channels":[{"alternatives":[{"transcript":text,"words":words}]}]}})
}

#[laravel::test]
async fn spoken_calendar_questions_get_an_agenda_and_natural_follow_ups(_app: Application) -> Result<()> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let dir = tempfile::tempdir()?;
    let app = demo(&format!("sqlite://{}/template.sqlite?mode=rwc", dir.path().display()));
    app.command("migrate").await.assert_successful();
    app.scope(async || -> Result<()> {
        app.travel_to("2027-01-01T14:35:00Z".parse::<laravel::time::Timestamp>()?);
        let test = "testing 1 2 3 just checking if the microphone works";
        let question = "what is our calendar looking like for this week";
        let calendar = "BEGIN:VCALENDAR\nBEGIN:VEVENT\nDTSTART;VALUE=DATE:20270101\n\
                        SUMMARY:New Year's Day\nSTATUS:CONFIRMED\nEND:VEVENT\nEND:VCALENDAR";
        let _http = client::fake()
            .with("*/user_management/authorize*", client::failed_connection())
            .with("https://calendar.google.com/calendar/ical/*", calendar)
            .with(
                "https://api.deepgram.com/v1/listen*",
                client::sequence()
                    .push(transcript(test, ""))
                    .push(transcript(question, ""))
                    .push(transcript("what about next week", ""))
                    .push(transcript(question, "this")),
            )
            .prevent_stray_requests();
        let _model = ConversationAgent::fake().prevent_stray_prompts();
        let guest = open(&app).await;
        let note = json!({"voice":STANDARD.encode([0_u8;3200])});
        let heard = send(&app, &guest, note.clone()).await;
        assert_eq!(heard["question"], test);
        assert!(heard["text"].as_str().unwrap().contains("voice note"), "{heard}");
        assert_eq!(heard["buttons"], json!([]));
        let week = send(&app, &guest, note.clone()).await;
        let text = week["text"].as_str().unwrap();
        assert!(
            text.contains("Family dinner")
                && text.contains("19:00–21:00")
                && text.contains("Sunday brunch")
                && text.contains("Saturday")
                && text.contains("New Year's Day"),
            "{text}"
        );
        assert!(!text.contains("8 Jan") && !text.contains("clash"), "{text}");
        assert_eq!(text.matches("Amsterdam").count(), 1, "{text}");
        assert!(text.contains("Fri 1 Jan") && text.contains("Sun 3 Jan"), "{text}");
        assert!(!week["buttons"].to_string().contains("trip") && !week["buttons"].to_string().contains("menu"));
        for query in [
            "What's on this week?",
            "Hoe ziet onze agenda er deze week uit?",
            "Wat is op ons kalender hierdie week?",
        ] {
            let again = send(&app, &guest, json!({"text":query})).await;
            assert_eq!(again["text"], week["text"], "{query}");
        }
        let next = send(&app, &guest, note.clone()).await;
        let text = next["text"].as_str().unwrap();
        assert!(
            text.contains("4 Jan") && text.contains("10 Jan") && !text.contains("Family dinner"),
            "{text}"
        );
        let weekend = send(
            &app,
            &guest,
            json!({"text":"Can you tell me what our plans are for the weekend?"}),
        )
        .await;
        assert!(
            weekend["text"].as_str().unwrap().contains("Sunday brunch")
                && !weekend["text"].as_str().unwrap().contains("Family dinner"),
            "{weekend}"
        );
        let unclear = send(&app, &guest, note).await;
        assert!(
            unclear["text"].as_str().unwrap().contains('?')
                && !unclear["text"].as_str().unwrap().contains("Family dinner"),
            "{unclear}"
        );
        let confirmed = send(&app, &guest, json!({"button":"h:week","reply_to":unclear["id"]})).await;
        assert_eq!(confirmed["text"], week["text"]);
        Ok(())
    })
    .await
}

#[laravel::test]
async fn only_requested_help_shows_the_menu_and_quiet_turns_get_a_short_reply(_app: Application) -> Result<()> {
    use app::household::intake::conversation::Topic;
    let dir = tempfile::tempdir()?;
    let app = demo(&format!("sqlite://{}/template.sqlite?mode=rwc", dir.path().display()));
    app.command("migrate").await.assert_successful();
    app.scope(async || -> Result<()> {
        let _http = client::fake()
            .with("*/user_management/authorize*", client::failed_connection())
            .prevent_stray_requests();
        let guest = open(&app).await;
        let _model = ConversationAgent::fake()
            .reply(Participation {
                moment: Moment::Quiet,
                source: 0,
                request: None,
            })
            .reply(Participation {
                moment: Moment::Answer,
                source: 0,
                request: Some(Help::Chat {
                    topic: Topic::CalendarChange,
                }),
            })
            .reply(Participation {
                moment: Moment::Answer,
                source: 0,
                request: Some(Help::SpendingRoom {}),
            })
            .prevent_stray_prompts();
        for query in ["Hi Huisie!", "Thank you!", "Hi there bot, can you hear me?", "hmm"] {
            let turn = send(&app, &guest, json!({"text":query})).await;
            assert_eq!(turn["buttons"], json!([]));
            assert!(turn["text"].as_str().unwrap().len() < 100);
        }
        let thanks = send(&app, &guest, json!({"text":"Thanks, that was helpful."})).await;
        assert_eq!(thanks["text"], "You’re welcome!");
        let edit = send(&app, &guest, json!({"text":"Add dinner to our calendar this week"})).await;
        assert!(edit["text"].as_str().unwrap().contains("can’t change it"), "{edit}");
        let finance = send(
            &app,
            &guest,
            json!({"text":"Thanks, how much money do we have free this week?"}),
        )
        .await;
        assert!(finance["text"].as_str().unwrap().contains("€140"), "{finance}");
        let help = send(&app, &guest, json!({"text":"/help"})).await;
        assert!(help["buttons"].to_string().contains("h:check"));
        Ok(())
    })
    .await
}

#[laravel::test]
async fn a_sunday_agenda_excludes_finished_plans_and_handles_unavailable_holidays(_app: Application) -> Result<()> {
    let dir = tempfile::tempdir()?;
    let app = demo(&format!("sqlite://{}/template.sqlite?mode=rwc", dir.path().display()));
    app.command("migrate").await.assert_successful();
    app.scope(async || -> Result<()> {
        app.travel_to("2027-01-03T12:05:00Z".parse::<laravel::time::Timestamp>()?);
        let _http = client::fake()
            .with("*/user_management/authorize*", client::failed_connection())
            .with(
                "https://calendar.google.com/calendar/ical/*",
                client::failed_connection(),
            )
            .prevent_stray_requests();
        let guest = open(&app).await;
        let _model = ConversationAgent::fake().prevent_stray_prompts();
        let today = send(&app, &guest, json!({"text":"What's on this weekend?"})).await;
        let text = today["text"].as_str().unwrap();
        assert!(
            text.contains("Nothing else") && text.contains("holidays unavailable") && !text.contains("brunch"),
            "{text}"
        );
        let next = send(&app, &guest, json!({"text":"Next week?"})).await;
        let text = next["text"].as_str().unwrap();
        assert!(
            text.contains("8 Jan") && text.contains("Family dinner") && !text.contains("brunch"),
            "{text}"
        );
        Ok(())
    })
    .await
}
