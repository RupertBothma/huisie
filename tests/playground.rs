use app::household::intake::conversation::{ConversationAgent, Help, Lookup, Moment, Participation};
use laravel::{Result, ai::Agent, db, http::client, testing::prelude::*};
use serde_json::{Value, json};
#[path = "support/authkit.rs"]
#[allow(dead_code)]
mod authkit;
#[path = "support/decisions.rs"]
mod decisions;
#[path = "support/household_choices.rs"]
mod household_choices;
#[path = "support/replanning.rs"]
mod replanning;
#[path = "support/terra.rs"]
mod terra;

fn demo(url: &str) -> Application {
    demo_builder(url).create()
}

fn demo_builder(url: &str) -> laravel::foundation::ApplicationBuilder {
    authkit::configure(app::testing::isolated()).with_envs([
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
                language: None,
                also: None,
                moment: Moment::Answer,
                source: 0,
                request: Some(Help::Lookup {
                    topic: Lookup::SpendingRoom,
                }),
            })
            .reply(Participation {
                language: None,
                also: None,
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
        let trip=|moment,question,amount|Participation {language:None,also:None,moment,source:0, request:Some(serde_json::from_value(
            json!({"plan":{"question":question,"checks":{"uncertain":[],"evidence":[{"field":"amount","text":amount}]}}})).unwrap())};
        let _ai=ConversationAgent::fake()
            .reply(trip(Moment::Answer,json!({"ask":"holiday","name":"Porto"}),""))
            .reply(trip(Moment::Continue,json!({"ask":"follow_up","amount":150000}),"€1,500"))
            .prevent_stray_prompts();
        let first = send(&app,&guest,json!({"text":"Could we go to Porto?"})).await;
        assert!(first["text"].as_str().unwrap().contains("Porto"),"{}",first["text"]);
        for (ask,heading,first) in [("Are we free on Friday?","Plans","Fri 1 Jan"),
            ("Zijn we vrijdag vrij?","Plannen","vr 1 jan"), ("Is ons Vrydag besig?","Planne","Vr 1 Jan")] {
            let reply=send(&app,&guest,json!({"text":ask})).await;
            let text=reply["text"].as_str().unwrap();
            for expected in [heading, first, "Family dinner","19:00–21:00","New Year's Day"] {
                assert!(text.contains(expected),"{ask} — {text}");
            }
            assert!(!text.contains("Sunday brunch"));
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
        assert!(next["chart"].is_null());
        let why=send(&app,&guest,json!({"text":"Why?"})).await;
        assert!(why["chart"].as_str().unwrap().starts_with("iVBOR"));
        assert!(why["text"].as_str().unwrap().contains("€375"));
        let cheaper=send(&app,&guest,json!({"text":"De goedkopere, graag"})).await;
        let answer=cheaper["text"].as_str().unwrap();
        assert!(answer.contains("Porto") && answer.contains("€1.200") && answer.contains("€300 minder"), "{answer}");
        for (request, expected) in [("The first one","€1,200"), ("The latest one","€1,500"), ("The latest one", "€1,500")] {
            let selected=send(&app,&guest,json!({"text":request})).await;
            let info=selected["text"].as_str().unwrap();
            assert!(info.contains(&format!("Porto · {expected} by")), "{request} → {info}");
        }
        let reset=send(&app,&guest,json!({"text":"Start over"})).await;
        assert!(reset["buttons"].as_array().is_some_and(|buttons| !buttons.is_empty()));
        let forgotten=send(&app,&guest,json!({"text":"Why?"})).await;
        assert!(!forgotten["text"].as_str().unwrap().contains("Porto"));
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
                    .push(transcript(question, "this"))
                    .push(transcript("same time the day before", ""))
                    .push(transcript("same time on sunday", "sunday")),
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
        for (query, open_day, all_day) in [
            ("What's on this week?", "Saturday is open", "All day"),
            ("Hoe ziet onze agenda er deze week uit?", "zaterdag is vrij", "Hele dag"),
            ("Wat is op ons kalender hierdie week?", "Saterdag is oop", "Heeldag"),
        ] {
            let again = send(&app, &guest, json!({"text":query})).await;
            let text = again["text"].as_str().unwrap();
            for expected in [
                open_day,
                all_day,
                "Family dinner",
                "19:00–21:00",
                "Sunday brunch",
                "11:00–13:00",
                "New Year's Day",
            ] {
                assert!(text.contains(expected), "{query} — {text}");
            }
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
        let unclear = send(&app, &guest, note.clone()).await;
        assert!(
            unclear["text"].as_str().unwrap().contains('?')
                && !unclear["text"].as_str().unwrap().contains("Family dinner"),
            "{unclear}"
        );
        let confirmed = send(&app, &guest, json!({"button":"h:week","reply_to":unclear["id"]})).await;
        assert_eq!(confirmed["text"], week["text"]);

        drop(_model);
        let _slot = ConversationAgent::fake()
            .reply(Participation {
                moment: Moment::Answer,
                source: 0,
                language: None,
                also: None,
                request: Some(serde_json::from_value(json!({"outing":{
                    "day":"2027-01-03","start":"12:00","end":"14:00","same_time":false,
                    "checks":{"uncertain":[],"evidence":[{"field":"date","text":"Sunday"},
                        {"field":"time","text":"12:00"},{"field":"end_time","text":"14:00"}]}
                }}))?),
            })
            .prevent_stray_prompts();
        let slot = send(
            &app,
            &guest,
            json!({"text":"Are we free on Sunday from 12:00 to 14:00?"}),
        )
        .await;
        assert!(slot["text"].as_str().unwrap().contains("Sunday brunch"), "{slot}");
        app.post("/chat/partner").with_session(guest.clone()).await.assert_ok();
        let repeat = send(&app, &guest, note.clone()).await;
        assert!(
            repeat["text"]
                .as_str()
                .unwrap()
                .contains("Saturday 2 Jan · 12:00–14:00"),
            "{repeat}"
        );
        let miss = send(&app, &guest, note).await;
        let text = miss["text"].as_str().unwrap();
        assert!(text.contains("Which dates") && !text.contains("12:00"), "{text}");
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
                language: None,
                also: None,
                moment: Moment::Quiet,
                source: 0,
                request: None,
            })
            .reply(Participation {
                language: None,
                also: None,
                moment: Moment::Answer,
                source: 0,
                request: Some(Help::Chat {
                    topic: Topic::CalendarChange,
                }),
            })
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

#[laravel::test]
async fn partners_can_finish_each_others_plans_without_changing_the_board() -> Result<()> {
    conversations(false).await
}

#[laravel::test]
#[ignore = "Uses a paid OpenAI account with Terra access and fictional data"]
async fn live_terra_conversations() -> Result<()> {
    conversations(true).await
}

async fn conversations(live: bool) -> Result<()> {
    use app::household::intake::conversation::Language::{self, *};
    let dir = tempfile::tempdir()?;
    let mut builder = demo_builder(&format!("sqlite://{}/template.sqlite?mode=rwc", dir.path().display()));
    if live {
        let key = std::env::var("HUISIE_TERRA_EVAL_KEY").expect("Set HUISIE_TERRA_EVAL_KEY for this run only");
        assert!(!key.trim().is_empty());
        builder = builder.with_envs([
            ("AI_PROVIDER", "openai"),
            ("OPENAI_MODEL", "gpt-6.1-terra"),
            ("OPENAI_API_KEY", &key),
        ]);
    }
    let app = builder.create();
    app.command("migrate").await.assert_successful();
    app.scope(async || -> Result<()> {
        app.travel_to("2027-01-01T15:20:00Z".parse::<laravel::time::Timestamp>()?);
        let http = client::fake()
            .with("*/user_management/authorize*", client::failed_connection())
            .with("https://calendar.google.com/calendar/ical/*", "BEGIN:VCALENDAR\nEND:VCALENDAR")
            .prevent_stray_requests();
        let _http = if live { http.allow_stray_requests(["https://api.openai.com/v1/responses"]) } else { http };
        let mut suite = terra::Suite::new(&app,live);
        let amount = |value:&str| json!({"field":"amount","text":value});
        let price = |item:&str,cents:i64,span:&str| json!({"plan":{"question":{"ask":"afford","amount":cents,"name":item},
            "checks":{"uncertain":[],"evidence":[amount(span)]}}});
        let follow = |action:&str| json!({"follow":{"action":action}});
        // Only interpretation is scripted. Both partners use the HTTP chat, real calendar fixtures and ledger.
        type Example<'a> = (&'a str, Language, Value, &'a [&'a str]);
        // Six sets of seven conversations. Replays use the same wording with another plausible reading.
        for run in ["original", "swapped", "alternative", "repeat", "informal", "informal repeat"] {
            let swapped = run == "swapped";
            let informal = run.starts_with("informal");
            let reworded = run == "alternative";
            let repeat = run.ends_with("repeat");
            let say = |first, second, casual| if informal {casual} else if reworded {second} else {first};
            let scripts: &[&[Example]] = &[
                &[
                    (say("Could we buy €60 headphones?", "I’m looking at headphones for €60. Can we buy them?", "Those headphones are €60. Do we have room for them?"), English, price("headphones",6000,"€60"), &["€60","€80 left"]),
                    (say("And could we also spend €50 on dinner tonight?", "We’d also like to spend €50 on dinner tonight.", "I was thinking dinner too, €50 on top of that."), English,
                        if informal && !repeat {json!({"chat":{"topic":"which_prices"}})}
                        else if reworded || repeat {json!({"together":{"first":null,"second":amount("€50"),"name":"dinner"}})}
                        else if swapped {json!({"plan":{"question":{"ask":"afford","amount":5000,"name":"dinner","deadline":"tonight"},
                            "checks":{"uncertain":[],"evidence":[amount("€50"),{"field":"date","text":"tonight"}]}}})}
                        else {price("dinner",5000,"€50")}, &["€110","€10 below","dinner","€40"]),
                    (say("Can we afford both before payday?", "Would the two of them together work before payday?", "If we pay for both before payday, what does that leave us?"), English,
                        if swapped || repeat {json!({"lookup":{"topic":"spending_room"}})}
                        else if reworded {json!({"plan":{"question":{"ask":"afford"},"checks":{"uncertain":[],"evidence":[]}}})}
                        else {follow("both")}, &["€110","€30","€390","€400","€40"]),
                ],
                &[
                    (say("Could we do dinner on Saturday at 7 pm and spend €80 on it?", "Saturday dinner, seven in the evening, €80. Are we free and can we afford it?", "Is this Saturday at 7 pm good for dinner, calendar and money wise? It’d be €80 all in."), English,
                        json!({"outing":{"day":"2027-01-02","start":"19:00","same_time":false,"name":"dinner","price":amount("€80"),
                            "checks":{"uncertain":[],"evidence":[{"field":"date","text":if informal {"this Saturday"} else {"Saturday"}},{"field":"time","text":say("7 pm","seven in the evening","7 pm")}]}}}),
                        &["Saturday 2 Jan","19:00","clear","total","€80","€60 left","!€100"]),
                    (say("Actually, €80 each. There are two of us.", "Correction, that’s €80 a head and there are two of us.", "Oops, they’re charging €80 per person. It’s just the two of us."), English,
                        json!({"for_two":{"unit":amount(if swapped {"€80"} else {say("€80 each","€80 a head","€80 per person")})}}),
                        &["€160","€60 below","€20 over"]),
                    (say("What would be safe per person if we want to stay above the cash minimum?", "What could we pay per head and still be above the cash minimum?", "How much can we each pay today and still be above the cash minimum?"), English,
                        if reworded || repeat {json!({"lookup":{"topic":"spending_room"}})} else {follow("per_person_limit")}, &["€49.99 each","above","!€100"]),
                ],
                &[
                    (say("What is our calendar looking like for this week?", "Anything planned for the rest of the week?", "What’s still in our diaries this week?"), English, if informal {json!({"lookup":{"topic":"next_event"}})} else {Value::Null}, &["Family dinner","Sunday brunch"]),
                    (say("Are we free on Sunday from 12:00 to 14:00?", "Do we have a free slot on Sunday between 12 and 2 in the afternoon for the full two hours?", "Any clashes on Sunday between 12:00 and 14:00?"), English,
                        json!({"outing":{"day":"2027-01-03","start":"12:00","end":"14:00","same_time":false,
                            "checks":{"uncertain":[],"evidence":[{"field":"date","text":"Sunday"},{"field":"time","text":say("12:00","between 12","12:00")},{"field":"end_time","text":say("14:00","2","14:00")}]}}}),
                        &["12:00–14:00","Sunday brunch","13:00–15:00"]),
                    (say("Same time on Saturday?", "What about that slot the day before?", "And if we move that slot to Saturday?"), English, if informal {
                        json!({"outing":{"day":"2027-01-02","same_time":true,"checks":{"uncertain":[],"evidence":[{"field":"date","text":"Saturday"}]}}})
                    } else {Value::Null}, &["Saturday 2 Jan","12:00–14:00","clear"]),
                    ("Dezelfde tijd op zondag?", Dutch, Value::Null, &["zondag","12:00–14:00","bezet"]),
                    ("Are we free on Friday at 19:30?", English, Value::Null, &["Friday","19:30","clashes"]),
                    ("Is ons Saterdag om 15:00 vry?", Afrikaans, Value::Null, &["Saterdag","15:00","oop"]),
                ],
                &[
                    (say("Can we afford €80 headphones?", "Would headphones costing €80 fit the budget?", "There’s a pair of headphones for €80. Is that doable?"), English, price("headphones",8000,"€80"), &["€60 left"]),
                    (say("What if they cost €120 instead?", "Change the price to €120.", "I read the wrong price. They’re €120."), English,
                        if swapped || informal || repeat {price("headphones",12000,"€120")} else {follow("price_limit")}, &["€100","€20 below","€20 of the monthly allowance"]),
                    (say("Why?", "What makes that too much?", "What’s pushing us below the minimum?"), English, if reworded || informal {follow("why")} else {Value::Null}, &["€500 → €380", "€400"]),
                    (say("So what is the most we can spend on them today without dipping below our cash minimum?", "So how high can we go today and keep our cash minimum intact?", "Where would you draw the line on the price if I paid today?"), English,
                        if swapped || repeat {json!({"lookup":{"topic":"spending_room"}})} else {follow("price_limit")}, &["€100","€40 of","minimum","€400"]),
                ],
                &[
                    (say("How much have we got left to spend this month?", "How much of our personal allowance is left for this month?", "How much wiggle room have I got left for personal spending this month?"), English, json!({"lookup":{"topic":"spending_room"}}), &["€140","€100"]),
                    (say("When is the gas and electricity bill due, and how much is it?", "What’s the amount and due date for the energy bill?", "What date and amount should I expect for gas and electricity?"), English,
                        json!({"bill":{"name":say("gas and electricity","energy","gas and electricity")}}), &["€170","Monday 4 Jan","!forecast","!Monthly bills total"]),
                    (say("Is that bill already included in the forecast?", "Did you already allow for that when you worked out the forecast?", "Have you already allowed for that one in the forecast?"), English,
                        if reworded || repeat {follow("why")} else {json!({"bill":{"name":null}})},
                        &["Yes","€170","once","!Monday","!paid","!Monthly bills total"]),
                ],
                &[
                    (say("Could we go to Porto?", "How does our Porto idea look?", "How’s that Porto trip looking on our budget?"), English,
                        if reworded || repeat {json!({"lookup":{"topic":"goals"}})}
                        else if swapped {json!({"plan":{"question":{"ask":"summary","name":"Porto"},"checks":{"uncertain":[],"evidence":[]}}})}
                        else {json!({"plan":{"question":{"ask":"holiday","name":"Porto"},"checks":{"uncertain":[],"evidence":[]}}})},
                        &["€1,200","8–15 May","Busy on 9 May"]),
                    (say("What if the trip costs €1,500 instead?", "What happens if they’ve put the price up to €1,500?", "There’s a second quote for €1,500. How does that change things?"), English,
                        json!({"plan":{"question":{"ask":"follow_up","amount":150000},"checks":{"uncertain":[],"evidence":[amount("€1,500")]}}}),
                        &["25 Jun → 25 Jul","€1,500"]),
                    (say("We want the car in June. Which of those prices keeps it on track?", "June for the car is important. Which quote can we take?", "Which works if we’re keeping June for the car?"), English,
                        follow("protect_dates"), &["Choose €1,200","Replacement car","25 June"]),
                    (say("Would that one still clash with anything?", "Are we free on the dates for the one you picked?", "And on that quote, anything in our diary that gets in the way?"), English, follow("check_clash"),
                        &["8–15 May","€1,200","Busy on 9 May","15–22 May","terms hold","!€1,500"]),
                ],
                &[
                    (say("Zijn we zondag om twaalf uur vrij voor lunch?", "Kunnen we zondag om twaalf uur samen lunchen?", "Hebben we zondag om twaalf uur tijd voor een lunch?"), Dutch, if informal {
                        json!({"outing":{"day":"2027-01-03","start":"12:00","same_time":false,"checks":{"uncertain":[],"evidence":[{"field":"date","text":"zondag"},{"field":"time","text":"twaalf uur"}]}}})
                    } else {Value::Null},
                        &["zondag","12:00","bezet","Sunday brunch"]),
                    (say("Wat van dieselfde tyd Saterdag?", "Sal dieselfde tyd Saterdag werk?", "En as ons dit op dieselfde tyd Saterdag doen?"), Afrikaans, if informal {
                        json!({"outing":{"day":"2027-01-02","same_time":true,"checks":{"uncertain":[],"evidence":[{"field":"date","text":"Saterdag"}]}}})
                    } else {Value::Null}, &["Saterdag","12:00","oop"]),
                    (say("Could we spend €80 on that lunch?", "How about €80 total for lunch then?", "Would €80 in total work for that lunch?"), English,
                        if reworded {follow("board")} else {price("lunch",8000,"€80")}, &["€80","€60 left"]),
                ],
            ];
            for script in scripts {
                let steps = script.iter().map(|(text, lang, intent, checks)| (*text,Some(*lang),intent,*checks)).collect::<Vec<_>>();
                suite.run(run, &steps).await?;
            }
        }
        suite.revisions().await?;
        suite.check();
        Ok(())
    }).await
}

#[laravel::test]
async fn a_named_summary_finds_the_saved_trip_in_text_and_clear_speech(_app: Application) -> Result<()> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let dir = tempfile::tempdir()?;
    let app = demo(&format!("sqlite://{}/template.sqlite?mode=rwc", dir.path().display()));
    app.command("migrate").await.assert_successful();
    app.scope(async || -> Result<()> {
        app.travel_to("2027-01-01T15:20:00Z".parse::<laravel::time::Timestamp>()?);
        let question = "how does our porto idea look";
        let _http = client::fake()
            .with("*/user_management/authorize*", client::failed_connection())
            .with(
                "https://calendar.google.com/calendar/ical/*",
                "BEGIN:VCALENDAR\nEND:VCALENDAR",
            )
            .with(
                "https://api.deepgram.com/v1/listen*",
                client::sequence()
                    .push(transcript(question, "porto"))
                    .push(transcript(question, "")),
            )
            .prevent_stray_requests();
        let summary = || Participation {
            moment: Moment::Answer,
            source: 0,
            also: None,
            language: None,
            request: Some(
                serde_json::from_value(json!({"plan":{
                    "question":{"ask":"summary","name":"Porto"},
                    "checks":{"uncertain":[],"evidence":[]}
                }}))
                .unwrap(),
            ),
        };
        let _model = ConversationAgent::fake()
            .reply(summary())
            .reply(summary())
            .reply(summary())
            .reply(summary())
            .prevent_stray_prompts();
        let note = json!({"voice":STANDARD.encode([0_u8;3200])});
        let guest = open(&app).await;
        for message in [json!({"text":"How does our garden idea look?"}), note.clone()] {
            let answer = send(&app, &guest, message).await;
            assert!(!answer["text"].as_str().unwrap().contains("€1,200"), "{answer}");
        }
        for message in [json!({"text":question}), note] {
            let guest = open(&app).await;
            let answer = send(&app, &guest, message).await;
            assert!(answer["text"].as_str().unwrap().contains("€1,200"), "{answer}");
            app.post("/chat/partner").with_session(guest.clone()).await.assert_ok();
            let update = send(&app, &guest, json!({"text":"€1,500"})).await;
            let text = update["text"].as_str().unwrap();
            assert!(
                text.contains("Porto") && text.contains("€1,500") && text.contains("30 Apr"),
                "{text}"
            );
        }
        Ok(())
    })
    .await
}

#[laravel::test]
async fn a_purchase_can_interrupt_a_trip_without_erasing_its_missing_detail(_app: Application) -> Result<()> {
    let dir = tempfile::tempdir()?;
    let app = demo(&format!("sqlite://{}/template.sqlite?mode=rwc", dir.path().display()));
    app.command("migrate").await.assert_successful();
    app.scope(async || -> Result<()> {
        app.travel_to("2027-01-01T15:20:00Z".parse::<laravel::time::Timestamp>()?);
        let _http = client::fake()
            .with("*/user_management/authorize*", client::failed_connection())
            .with(
                "https://calendar.google.com/calendar/ical/*",
                "BEGIN:VCALENDAR\nEND:VCALENDAR",
            )
            .prevent_stray_requests();
        let guest = open(&app).await;
        let stranger = open(&app).await;
        let request = |name: &str, ask: &str, price: i64| Participation {
            moment: Moment::Answer,
            source: 0,
            also: None,
            language: None,
            request: Some(
                serde_json::from_value(json!({"plan":{
                    "question":{"ask":ask,"name":name,"amount":price*100},
                    "checks":{"uncertain":[],"evidence":[{"field":"amount","text":format!("€{price}")}]}
                }}))
                .unwrap(),
            ),
        };
        let _model = ConversationAgent::fake()
            .reply(request("Seville", "afford", 900))
            .reply(request("headphones", "afford", 60))
            .reply(Participation {
                moment: Moment::Answer,
                source: 0,
                language: None,
                also: None,
                request: Some(Help::Lookup { topic: Lookup::Goals }),
            })
            .prevent_stray_prompts();
        let trip = send(
            &app,
            &guest,
            json!({"text":"What if we spent €900 on a trip to Seville?"}),
        )
        .await;
        assert!(trip["text"].as_str().unwrap().contains("final payment"), "{trip}");
        let other = send(&app, &guest, json!({"text":"Could we buy €60 headphones?"})).await;
        assert!(other["text"].as_str().unwrap().contains("€80 left"), "{other}");
        app.post("/chat/partner").with_session(guest.clone()).await.assert_ok();
        let back = send(&app, &guest, json!({"text":"Back to the trip"})).await;
        let text = back["text"].as_str().unwrap();
        assert!(
            text.contains("Seville") && text.contains("€900") && text.contains("final payment"),
            "{text}"
        );
        let filled = send(&app, &guest, json!({"text":"2027-06-30"})).await;
        assert!(
            filled["text"].as_str().unwrap().contains("Seville") && filled["text"].as_str().unwrap().contains("€900"),
            "{filled}"
        );
        let foreign = send(&app, &stranger, json!({"text":"Back to the trip"})).await;
        assert!(!foreign.to_string().contains("Seville"));
        send(&app, &guest, json!({"text":"/afford 80"})).await;
        let wrong = send(&app, &guest, json!({"text":"Back to Porto"})).await;
        assert!(!wrong.to_string().contains("Seville") && !wrong.to_string().contains("€900"));
        let named = send(&app, &guest, json!({"text":"Terug na Seville"})).await;
        assert!(
            named["text"].as_str().unwrap().contains("Seville") && named.to_string().contains("€900"),
            "{named}"
        );
        let corrected = send(&app, &guest, json!({"text":"€750"})).await;
        assert!(
            corrected.to_string().contains("€750") && corrected.to_string().contains("Seville"),
            "{corrected}"
        );
        send(&app, &guest, json!({"text":"start over"})).await;
        let expired = send(&app, &guest, json!({"text":"Back to the trip"})).await;
        assert!(!expired.to_string().contains("Seville"));
        send(&app, &guest, json!({"text":"/afford 65"})).await;
        let porto = send(&app, &guest, json!({"text":"How does our Porto idea look?"})).await;
        assert!(porto["text"].as_str().unwrap().contains("€1,200"), "{porto}");
        let resumed = send(&app, &guest, json!({"text":"Back to the purchase"})).await;
        assert!(resumed["text"].as_str().unwrap().contains("€65"), "{resumed}");
        Ok(())
    })
    .await
}

#[laravel::test]
async fn a_bare_price_can_be_clarified_in_words_and_repeated_misses_get_useful_choices(
    _app: Application,
) -> Result<()> {
    let dir = tempfile::tempdir()?;
    let app = demo(&format!("sqlite://{}/template.sqlite?mode=rwc", dir.path().display()));
    app.command("migrate").await.assert_successful();
    app.scope(async || -> Result<()> {
        app.travel_to("2027-01-01T15:20:00Z".parse::<laravel::time::Timestamp>()?);
        let _http = client::fake()
            .with("*/user_management/authorize*", client::failed_connection())
            .prevent_stray_requests();
        let guest = open(&app).await;
        let missed = || Participation {
            moment: Moment::Quiet,
            source: 0,
            also: None,
            language: None,
            request: None,
        };
        let _model = ConversationAgent::fake()
            .reply(missed())
            .reply(missed())
            .prevent_stray_prompts();
        let amount = send(&app, &guest, json!({"text":"€85"})).await;
        assert!(amount["text"].as_str().unwrap().contains("purchase or as a trip"));
        let purchase = send(&app, &guest, json!({"text":"A purchase"})).await;
        assert!(purchase["text"].as_str().unwrap().contains("€55 left"), "{purchase}");
        let first = send(&app, &guest, json!({"text":"and if that thing?"})).await;
        let retry = send(&app, &guest, json!({"text":"what about that then"})).await;
        assert!(first["text"].as_str().unwrap().contains("€85"), "{first}");
        assert_ne!(first["text"], retry["text"]);
        assert!(retry["text"].as_str().unwrap().contains("Why"), "{retry}");
        let why = send(&app, &guest, json!({"text":"Why?"})).await;
        assert!(why["text"].as_str().unwrap().contains("€85"), "{why}");
        let saved = send(&app, &guest, json!({"button":"h:save","reply_to":purchase["id"]})).await;
        assert!(
            saved["buttons"].to_string().contains("h:recheck") && !saved.to_string().contains("h:watch"),
            "{saved}"
        );
        app.post("/chat")
            .with_session(guest.clone())
            .json(json!({"button":"h:watch","reply_to":saved["id"]}))
            .await
            .assert_status(422);
        let again = send(&app, &guest, json!({"button":"h:recheck","reply_to":saved["id"]})).await;
        assert!(again["text"].as_str().unwrap().contains("€55 left"), "{again}");
        assert!(!again["buttons"].to_string().contains("h:save"));
        send(&app, &guest, json!({"text":"start over"})).await;
        send(&app, &guest, json!({"text":"€55"})).await;
        let dutch = send(&app, &guest, json!({"text":"Een aankoop"})).await;
        assert!(dutch["text"].as_str().unwrap().contains("€85 over"), "{dutch}");
        let saved = send(&app, &guest, json!({"button":"h:save","reply_to":dutch["id"]})).await;
        assert!(saved["text"].as_str().unwrap().contains("Aankoop"), "{saved}");
        send(&app, &guest, json!({"text":"start over"})).await;
        send(&app, &guest, json!({"text":"€550"})).await;
        let trip = send(&app, &guest, json!({"text":"’n reis"})).await;
        assert!(trip["text"].as_str().unwrap().contains("laaste betaling"), "{trip}");
        let board = app.get("/plan/household").with_session(guest).await;
        board.assert_json_path("available", 14000);
        Ok(())
    })
    .await
}

// A plausible but incomplete interpretation must never turn a subtotal into a verdict.
fn purchase_reading(name: &str, amount: i64, span: &str) -> Value {
    json!({"plan":{"question":{"ask":"afford","amount":amount,"name":name},
        "checks":{"uncertain":[],"evidence":[{"field":"amount","text":span}]}}})
}

async fn decision(app: &Application, steps: &[(&str, Value, &[&str])]) -> Result<()> {
    terra::Suite::new(app, false).decision(steps).await
}

#[laravel::test]
async fn the_whole_decision_keeps_each_cost_across_revisions(_app: Application) -> Result<()> {
    let dir = tempfile::tempdir()?;
    let app = demo(&format!("sqlite://{}/template.sqlite?mode=rwc", dir.path().display()));
    app.command("migrate").await.assert_successful();
    app.scope(async || -> Result<()> {
        app.travel_to("2027-01-01T14:35:00Z".parse::<laravel::time::Timestamp>()?);
        let _http = client::fake()
            .with("*/user_management/authorize*", client::failed_connection())
            .prevent_stray_requests();
        let fallback = json!({"chat":{"topic":"final_total"}});
        let price = purchase_reading;
        decision(
            &app,
            &[
                (
                    "Can we afford €55 for the cinema tonight?",
                    price("cinema", 5500, "€55"),
                    &["€55", "€85 left"],
                ),
                (
                    "We’ll also need €30 for a babysitter.",
                    price("babysitter", 3000, "€30"),
                    &["€85", "€55 left"],
                ),
                (
                    "And €25 for the taxi home. Does the whole evening still fit?",
                    price("taxi home", 2500, "€25"),
                    &[
                        "€110",
                        "€10 below",
                        "20 January",
                        "get home for €15",
                        "€30",
                        "!€115 left",
                    ],
                ),
                (
                    "Actually, the babysitter costs €35 instead.",
                    price("babysitter", 3500, "€35"),
                    &["€115", "€15 below"],
                ),
                (
                    "The sitter is €30 after all.",
                    price("sitter", 3000, "€30"),
                    &["€110", "€10 below"],
                ),
                ("Does it still fit?", fallback.clone(), &["€110", "€10 below", "€15"]),
                (
                    "So that's €110 total, right?",
                    price("total", 11000, "€110"),
                    &["€110", "!€220"],
                ),
                (
                    "Let’s walk home instead. How much does that make it?",
                    fallback.clone(),
                    &["€85", "€55 left", "!€110"],
                ),
            ],
        )
        .await?;
        decision(
            &app,
            &[
                (
                    "Can we afford €55 cinema tickets, a €30 sitter and a €25 taxi together tonight?",
                    fallback.clone(),
                    &["€110", "€10 below", "€15"],
                ),
                (
                    "Skip the taxi. What's left this month?",
                    fallback.clone(),
                    &["€85", "€55 left"],
                ),
                (
                    "Add €18 for two soft drinks.",
                    price("soft drinks", 1800, "€18"),
                    &["€103", "€3 below"],
                ),
                (
                    "And another €12 for snacks?",
                    price("snacks", 1200, "€12"),
                    &["€115", "€15 below"],
                ),
            ],
        )
        .await?;
        decision(
            &app,
            &[
                (
                    "Kunnen we vanavond €55 uitgeven aan de bioscoop?",
                    price("bioscoop", 55, "€55"),
                    &["€55"],
                ),
                ("En nog €30 vir die oppasser?", price("oppasser", 3000, "€30"), &["€85"]),
                (
                    "Plus €25 for the taxi home. Can we afford all three?",
                    json!({"costs":{"action":"incomplete","items":["taxi"]}}),
                    &["€110", "€10 below", "€15"],
                ),
            ],
        )
        .await?;
        decision(
            &app,
            &[
                (
                    "Can we afford €55 for the cinema tonight?",
                    price("cinema", 5500, "€55"),
                    &["€55"],
                ),
                (
                    "Plus a sitter and €25 for the taxi?",
                    price("taxi", 2500, "€25"),
                    &["sitter", "!fits", "?"],
                ),
                (
                    "Actually €105 total for all three.",
                    price("total", 10500, "€105"),
                    &["€105", "€5 below"],
                ),
            ],
        )
        .await?;
        decision(
            &app,
            &[
                (
                    "Could we pay €55 for the cinema plus €30 for a sitter?",
                    fallback.clone(),
                    &["€85"],
                ),
                (
                    "We'd need a cab too, another €25. Can we cover all three?",
                    fallback.clone(),
                    &["€110", "€10 below", "€15", "!€55 +", "!cinema €55"],
                ),
                (
                    "Skip the cab, then. What would we have left this month?",
                    fallback.clone(),
                    &["€85", "€55 left"],
                ),
            ],
        )
        .await?;
        decision(
            &app,
            &[
                (
                    "Plus €25 for the taxi home. Can we afford all three?",
                    price("taxi", 2500, "€25"),
                    &["!fits", "?"],
                ),
                (
                    "Can we cover all three with €30 for food and €25 for a show?",
                    fallback.clone(),
                    &["!fits", "?"],
                ),
            ],
        )
        .await?;
        decision(
            &app,
            &[
                (
                    "Could we pay €55 for the show, €30 for food and €25 for travel, €100 in total?",
                    fallback.clone(),
                    &["!fits", "€110", "€100", "?"],
                ),
                (
                    "Could we spend €12 for flowers, €8 for snacks and £50 on tickets?",
                    fallback,
                    &["!fits", "?"],
                ),
            ],
        )
        .await
    })
    .await
}

#[laravel::test]
async fn the_whole_decision_separates_reserves_options_and_replacements(_app: Application) -> Result<()> {
    let dir = tempfile::tempdir()?;
    let app = demo(&format!("sqlite://{}/template.sqlite?mode=rwc", dir.path().display()));
    app.command("migrate").await.assert_successful();
    app.scope(async || -> Result<()> {
        app.travel_to("2027-01-01T14:35:00Z".parse::<laravel::time::Timestamp>()?);
        let _http = client::fake().with("*/user_management/authorize*", client::failed_connection()).prevent_stray_requests();
        let fallback = json!({"chat":{"topic":"final_total"}});
        let price = purchase_reading;
        let budget = json!({"lookup":{"topic":"spending_room"}});
        decision(&app,&[
            ("Can we keep €38 aside for a birthday gift before payday?",json!({"follow":{"action":"board"}}),&["€38","€62","!Open the private board","haven’t reserved"]),
            ("Would €70 for a takeaway work?",price("takeaway",7000,"€70"),&["€108","€8 below","!fits"]),
        ]).await?;
        decision(&app,&[
            ("Could we keep €35 aside for lunches?",json!({"plan":{"question":{"ask":"reserve","amount":3500},"checks":{"uncertain":[],"evidence":[{"field":"amount","text":"€35"}]}}}),&["€35","€65","haven’t reserved"]),
            ("Would €75 for dinner fit then?",price("dinner",7500,"€75"),&["€110","€10 below","!fits"]),
        ]).await?;
        decision(&app,&[
            ("Please record €35 for lunches on the board.",json!({"follow":{"action":"board"}}),&["Open the private board","Nothing was changed"]),
        ]).await?;
        decision(&app,&[
            ("If we keep €30 aside for school lunches before payday, what’s the most we can spend on dinner tonight?",budget.clone(),&["€30","€70","already","!€110 left"]),
            ("So would €80 for dinner work?",price("dinner",8000,"€80"),&["€110","€10 below","€70","!€60 left"]),
            ("The lunch money is already included in the budget.",fallback.clone(),&["€80","€60 left","!€110"]),
        ]).await?;
        decision(&app,&[
            ("Leave €30 untouched for school lunches until payday. How much does that leave us for dinner today?",price("lunch",3000,"€30"),&["€70"]),
            ("Is €80 too much, keeping that lunch money safe?",price("dinner",8000,"€80"),&["€10 below","€70"]),
            ("How much have we really spent this month?",budget.clone(),&["€140"]),
        ]).await?;
        decision(&app,&[
            ("Can we pay €110 for a night out?",price("night out",11000,"€110"),&["€10 below"]),
            ("€85 of that is fixed. How much could we spend on getting home instead of a €25 cab?",fallback.clone(),&["€15","€85","!€25 fits","!extra","!budgeted"]),
        ]).await?;
        decision(&app,&[
            ("There are two of us. €60 each for dinner or €90 total for a picnic, which one fits?",fallback.clone(),&["€120","dinner","€20 below","picnic","€90","€50 left","!€150"]),
            ("How much is left if we choose the picnic?",budget.clone(),&["€90","€50 left","!€140"]),
        ]).await?;
        decision(&app,&[
            ("We could do dinner for €60 each or a picnic for €90 total. There are two of us. Which fits our budget today?",fallback.clone(),&["€120","dinner","€20 below","picnic","€90","€50 left","!€150"]),
            ("If we go with the second one, how much is left this month?",budget.clone(),&["€90","€50 left","!€140"]),
            ("If we go with the second one, how much is left this month?",json!({"pick_item":{"item":2,"reference":"second one"}}),&["€90","€50 left","!€140"]),
            ("The first one",fallback.clone(),&["€120","€20 below"]),
        ]).await?;
        decision(&app,&[
            ("Two of us. €60 each for dinner or €45 each for lunch?",fallback.clone(),&["€120","€90","€50 left","!€55 left"]),
            ("The second one, please.",json!({"follow":{"action":"board"}}),&["€90","€50 left","!Open the private board"]),
            ("Dinner is €60 for each of us or a picnic for €90 total. There are two of us.",fallback.clone(),&["?","!fits"]),
            ("How about dinner for €60 each or a picnic for €90 total?",fallback.clone(),&["?","!fits"]),
            ("How about €65 for comedy or €95 for jazz?",json!({"costs":{"action":"compare","items":["comedy","jazz"]}}),&["€65","€75 left","€95","€45 left","!€160"]),
        ]).await?;
        decision(&app,&[
            ("Can we afford €30 for lunch and €80 for dinner today?",fallback.clone(),&["€110","€10 below"]),
            ("And €25 for transport, maybe that's included?",price("transport",2500,"€25"),&["€135","€110","!fits"]),
        ]).await?;
        decision(&app,&[
            ("Can we afford €55 for the cinema tonight?",price("cinema",5500,"€55"),&["€55"]),
            ("Plus a sitter and €25 for a taxi?",json!({"costs":{"action":"incomplete","items":["sitter","taxi"]}}),&["sitter","€25","?","!fits"]),
            ("€30",Value::Null,&["€110","€10 below","€15"]),
        ]).await?;
        decision(&app,&[
            ("There are two of us. Can we cover €70 for tickets and €40 for a ride?",json!({"costs":{"action":"compare","items":["tickets","ride"]}}),&["€110","€10 below","!fits"]),
        ]).await?;
        decision(&app,&[
            ("€85 for the evening already includes €25 for the taxi.",json!({"costs":{"action":"included","items":["evening","taxi"]}}),&["€85","€55 left","!€110","!€60 left"]),
            ("Is the €25 taxi included in the €85?",fallback.clone(),&["?","!fits"]),
        ]).await?;
        decision(&app,&[
            ("Could we pay €55 for the movie and 50 for food?",price("movie",5500,"€55"),&["!fits","?"]),
            ("Could we do €50 for the movie, €20 for food and 45 for the taxi?",fallback.clone(),&["!fits","?"]),
            ("Can we do €15 lunch plus forty five euros for the show?",fallback.clone(),&["!fits","?"]),
            ("Can we spend €45 on the show, €20 on snacks, and €12 000 for a car?",fallback.clone(),&["!fits","?"]),
        ]).await?;
        decision(&app,&[
            ("Can we afford €55 cinema tickets, €30 for a sitter plus a taxi?",price("tickets",5500,"€55"),&["taxi","?","!fits"]),
            ("€25",Value::Null,&["€110","€10 below","€15"]),
        ]).await?;
        decision(&app,&[
            ("Could we spend €65 on a show?",price("show",6500,"€65"),&["€65"]),
            ("We also need a taxi.",fallback.clone(),&["taxi","?","!fits"]),
            ("It's €45",price("taxi",4500,"€45"),&["€110","€10 below"]),
        ]).await?;
        decision(&app,&[
            ("€55 tickets, €30 sitter, €25 taxi. Can we afford it?",json!({"costs":{"action":"combine","items":["€55 tickets","€30 sitter","€25 taxi"]}}),&["€110","€10 below","€15","!€55 tickets €55"]),
            ("What if we walk home instead?",Value::Null,&["€85","€55 left"]),
        ]).await?;
        decision(&app,&[
            ("€55 cinema tickets, €30 sitter, €25 taxi home. Is that OK?",Value::Null,&["€110","€10 below"]),
            ("Let’s walk home instead. How much does that make it?",json!({"revise":{"decision":"edit","changes":[{"op":"remove","targets":[3],"price":null,"reference":"taxi home"}]}}),&["€85","€55 left"]),
        ]).await?;
        decision(&app,&[
            ("How about a cinema trip for €55?",price("cinema trip",5500,"€55"),&["€55"]),
            ("Then add €30 for the babysitter.",price("babysitter",3000,"€30"),&["€85"]),
            ("And €25 for the ride home. Can we afford all three?",price("ride home",2500,"€25"),&["€110","€10 below"]),
            ("What if we walk home instead?",json!({"costs":{"action":"incomplete","items":[]}}),&["€85","€55 left"]),
        ]).await?;
        decision(&app,&[
            ("€55 tickets, €30 sitter, €25 taxi. Can we afford it?",Value::Null,&["€110","€10 below"]),
            ("What if we can't walk home instead?",json!({"costs":{"action":"remove","items":["taxi"]}}),&["!€85","!fits"]),
            ("What if we walk home and get dinner?",json!({"costs":{"action":"incomplete","items":[]}}),&["!€85","!fits"]),
            ("And if we walk home and also get a meal?",json!({"costs":{"action":"remove","items":["taxi"]}}),&["!€85","!fits"]),
        ]).await?;
        decision(&app,&[
            ("Keep €30 aside for food today.",budget.clone(),&["€30","€70"]),
            ("Can we cover €50 for tickets and €25 for a taxi?",fallback.clone(),&["!fits","?"]),
        ]).await?;
        decision(&app,&[
            ("Could we spend €85 for the concert?",price("concert",8500,"€85"),&["€85"]),
            ("€25 for a taxi, I'm not sure if that's extra.",price("taxi",2500,"€25"), &["€85","€25","included","?","!fits"]),
            ("That’s extra.",fallback,&["€110","€10 below","€15"]),
        ]).await
    }).await
}

#[laravel::test]
async fn the_whole_decision_checks_every_payday_and_keeps_real_savings_intact(_app: Application) -> Result<()> {
    let dir = tempfile::tempdir()?;
    let app = demo(&format!("sqlite://{}/template.sqlite?mode=rwc", dir.path().display()));
    app.command("migrate").await.assert_successful();
    app.scope(async || -> Result<()> {
        app.travel_to("2027-01-01T14:35:00Z".parse::<laravel::time::Timestamp>()?);
        let _http = client::fake()
            .with("*/user_management/authorize*", client::failed_connection())
            .prevent_stray_requests();
        let fallback = json!({"chat":{"topic":"final_total"}});
        let price = purchase_reading;
        let goals = json!({"lookup":{"topic":"goals"}});
        decision(
            &app,
            &[
                (
                    "Could we add a €30 a month gym membership without cutting our savings?",
                    price("gym membership", 3000, "€30"),
                    &["€30", "first", "?", "!fits"],
                ),
                (
                    "What would that cost us over a year?",
                    fallback.clone(),
                    &["€360", "€30", "!fits"],
                ),
                (
                    "First payment on 4 January.",
                    fallback.clone(),
                    &["4 January", "€30 short", "25 January", "!fits"],
                ),
                (
                    "What would have to change?",
                    fallback.clone(),
                    &["€30", "month", "cushion"],
                ),
                (
                    "What if we cut our regular spending by €30 a month?",
                    price("spending", 3000, "€30"),
                    &["€30", "cushion", "fits"],
                ),
            ],
        )
        .await?;
        decision(
            &app,
            &[
                (
                    "How much more do we need for our home deposit?",
                    goals.clone(),
                    &["Home deposit", "€4,800", "€400", "25 December"],
                ),
                (
                    "Could we put €100 more towards it each month without delaying our other goals?",
                    price("deposit", 10000, "€100"),
                    &["€500", "€100 short", "25 January", "!Oct", "!fits"],
                ),
                (
                    "What would have to change?",
                    fallback.clone(),
                    &["€100", "cushion", "!Oct"],
                ),
                (
                    "What about €50 more instead?",
                    price("increase", 5000, "€50"),
                    &["Home deposit", "€450", "€50 short", "25 January", "!fits"],
                ),
                (
                    "How much could we spend today?",
                    json!({"lookup":{"topic":"spending_room"}}),
                    &["€100", "€140", "!€500"],
                ),
            ],
        )
        .await?;
        decision(
            &app,
            &[
                (
                    "Could we afford a €30 gym membership per month?",
                    price("membership", 3000, "€30"),
                    &["first", "€360", "!fits"],
                ),
                ("2027-01-04", Value::Null, &["4 January", "€30 short"]),
                (
                    "What if it's €20 instead?",
                    price("membership", 2000, "€20"),
                    &["€240", "4 January", "€20 short", "!fits"],
                ),
                (
                    "What if we buy a €20 book instead?",
                    price("book", 2000, "€20"),
                    &["€120 left", "!€240"],
                ),
            ],
        )
        .await?;
        decision(
            &app,
            &[
                (
                    "How much more do we need for our home deposit?",
                    goals.clone(),
                    &["€4,800"],
                ),
                (
                    "Could we save €100 more each month?",
                    fallback.clone(),
                    &["€500", "€100 short"],
                ),
                (
                    "What if we paid €60 a month each for the gym?",
                    fallback.clone(),
                    &["?", "!fits", "!€720"],
                ),
            ],
        )
        .await?;
        for split in [
            "We’d only pay €30 now and the other €90 on 26 January, after payday. Does that change things?",
            "€120 total, but €30 today and €90 on 26 January. Can we do it that way?",
        ] {
            decision(
                &app,
                &[
                    (
                        "Can we afford a €120 table?",
                        price("table", 12000, "€120"),
                        &["€120", "€20 below"],
                    ),
                    (
                        split,
                        if split.starts_with("€120") {
                            json!({"plan":{"question":{"ask":"paid"},"checks":{"uncertain":[],"evidence":[]}}})
                        } else {
                            fallback.clone()
                        },
                        &["€120", "€30", "€90", "26 January", "€90 short", "!fits"],
                    ),
                ],
            )
            .await?;
        }
        decision(
            &app,
            &[(
                "What if we pay for a €120 chair in three monthly payments of €40, starting today?",
                fallback.clone(),
                &["€120", "€40", "1 January", "1 February", "1 March", "short", "!fits"],
            )],
        )
        .await?;
        decision(
            &app,
            &[
                (
                    "What if we pay for a €120 chair in three monthly payments of €30, starting today?",
                    fallback.clone(),
                    &["€120", "€90", "?", "!fits"],
                ),
                (
                    "€120 total, €30 now and €90 later?",
                    fallback.clone(),
                    &["€120", "€90", "?", "!fits"],
                ),
                ("2027-01-26", Value::Null, &["€120", "26 January", "€90 short", "!fits"]),
                ("Does it still fit?", fallback.clone(), &["€90 short", "!fits"]),
                ("Can we spread €120 over three months?", fallback, &["?", "!fits"]),
            ],
        )
        .await
    })
    .await
}

#[laravel::test]
async fn the_whole_decision_checks_the_entire_visit_and_price(_app: Application) -> Result<()> {
    let dir = tempfile::tempdir()?;
    let app = demo(&format!("sqlite://{}/template.sqlite?mode=rwc", dir.path().display()));
    app.command("migrate").await.assert_successful();
    app.scope(async || -> Result<()> {
        app.travel_to("2027-01-01T14:35:00Z".parse::<laravel::time::Timestamp>()?);
        let _http = client::fake()
            .with("*/user_management/authorize*", client::failed_connection())
            .with("https://calendar.google.com/calendar/ical/*", "BEGIN:VCALENDAR\nEND:VCALENDAR")
            .prevent_stray_requests();
        let fallback = json!({"chat":{"topic":"which_time"}});
        let agenda=json!({"dates":{"first":"2027-01-03","checks":{"uncertain":[],"evidence":[{"field":"date","text":"Sunday"}]}}});
        let hour=json!({"outing":{"day":"2027-01-03","start":"10:00","same_time":false,
            "checks":{"uncertain":[],"evidence":[{"field":"date","text":"Sunday"},{"field":"time","text":"10 am"}]}}});
        decision(&app,&[
            ("What’s the amount and due date for the energy bill?",json!({"bill":{"name":"energy"}}),&["€170","4 Jan"]),
            ("Did you already allow for that when you worked out the forecast?",Value::Null,&["Yes","€170","once","!Monday","!paid"]),
        ]).await?;
        decision(&app,&[
            ("What have we got on Sunday?",agenda.clone(),&["Sunday brunch"]),
            ("Have we got an hour free straight after brunch for a walk?",fallback.clone(),&["13:00–14:00","clear"]),
        ]).await?;
        decision(&app,&[
            ("Wat staat er zondag in onze agenda?",fallback.clone(),&["Sunday brunch"]),
            ("Kunnen we direct na de brunch een uur wandelen?",fallback.clone(),&["13:00–14:00","vrij"]),
        ]).await?;
        decision(&app,&[
            ("Are we free on Sunday between 13:00 and 14:00 for a walk?",fallback.clone(),&["Sunday","13:00–14:00","clear"]),
            ("Can we go for a walk from 1 pm to 2 pm this Sunday?",
              json!({"outing":{"day":"2027-01-03","start":"13:00","end":"14:00","same_time":false,"checks":{"uncertain":["date"],"evidence":[]}}}),&["Sunday","13:00–14:00","clear"]),
            ("Can we go for a walk from 10:00 to noon this Sunday?",fallback.clone(),&["Sunday","10:00–12:00","clashes"]),
        ]).await?;
        decision(&app,&[
            ("Are we free for a two-hour walk on Sunday starting at 10 am?",hour.clone(),&["10:00–12:00","clashes","13:00–15:00","!looks clear"]),
        ]).await?;
        decision(&app,&[
            ("Are we free at 10 am on Sunday?",hour,&["10:00","clear"]),
            ("We’ll need two hours. Still okay?",fallback.clone(),&["10:00–12:00","clashes","13:00–15:00","!looks clear"]),
            ("Only 60 minutes after all.",fallback.clone(),&["10:00–11:00","clear"]),
        ]).await?;
        decision(&app,&[
            ("Can we find two hours for lunch this weekend between noon and four? €80 total for both of us.",fallback.clone(),&["Saturday","12:00–14:00","€80","€60 left"]),
            ("Sunday only, actually. We need to be done by three.",fallback.clone(),&["Sunday","13:00–15:00","€80","€60 left","!Saturday"]),
            ("Actually we have to finish by 14:30.",fallback.clone(),&["14:30","!clear","!13:00–15:00"]),
        ]).await?;
        decision(&app,&[
            ("Could we fit a two-hour lunch after brunch this Sunday, finishing by 3 pm, for €80 in total?",agenda,&["Sunday","13:00–15:00","€80","€60 left"]),
            ("Same time on Monday?",fallback.clone(),&["Monday","13:00–15:00","€80","!brunch"]),
        ]).await?;
        decision(&app,&[
            ("We need a two-hour walk from 10:00 on Sunday, home by 14:00.",fallback.clone(),&["10:00–12:00","clashes","!13:00–15:00"]),
            ("Can we walk from 01:30 for two hours on 28 March 2027?",fallback.clone(),&["?","!clear"]),
            ("Can we walk at 02:30 for an hour on 31 October 2027?",fallback.clone(),&["?","!clear"]),
        ]).await?;
        decision(&app,&[
            ("Can we fit in a 90-minute walk on Sunday?",fallback.clone(),&["?","!clear"]),
            ("At 10 am.",Value::Null,&["10:00–11:30","clashes","13:00–14:30"]),
        ]).await?;
        decision(&app,&[
            ("Can we find two hours for lunch between noon and 4 pm?",fallback.clone(),&["?","!clear"]),
            ("Sunday",fallback.clone(),&["Sunday","13:00–15:00"]),
        ]).await?;
        decision(&app,&[
            ("Can we find two hours on Sunday between 11:00 and 14:00 for €80?",fallback.clone(),&["14:00","!clear","!13:00–15:00","€80","! fits"]),
        ]).await?;
        decision(&app,&[
            ("Are we free for an hour and a half on Sunday from 10 am?",fallback.clone(),&["10:00–11:30","clashes"]),
            ("Are we free for an hour or two on Sunday at 10 am?",fallback.clone(),&["?","!clear"]),
        ]).await?;
        decision(&app,&[
            ("Are we free for 90 minutes on Sunday starting at 10:00?",fallback.clone(),&["10:00–11:30","clashes","13:00–14:30"]),
            ("After the dentist on Sunday, could we walk for two hours?",fallback.clone(),&["?","!clear"]),
        ]).await?;
        decision(&app,&[
            ("Have we got 90 minutes on Sunday between 12:00 and 14:15?",
              json!({"outing":{"day":"2027-01-03","start":"12:00","end":"14:15","same_time":false,
                  "checks":{"uncertain":[],"evidence":[{"field":"date","text":"Sunday"},{"field":"time","text":"12:00"},{"field":"end_time","text":"14:15"}]}}}),
              &["90-minute","14:15","!clear","!13:00–","!next opening"]),
            ("Have we got 90 minutes on Sunday from 12:00 to 14:15?",fallback.clone(),&["90-minute","14:15","!clear","!13:00–"]),
            ("And between 12:00 and 14:30?",fallback.clone(),&["13:00–14:30","clear"]),
        ]).await?;
        decision(&app,&[
            ("Could we find two hours on Sunday between 11:00 and 14:00?",fallback.clone(),&["14:00","!clear","!13:00–15:00"]),
            ("Could we fit a one-hour walk on Sunday starting at 10:00?",fallback.clone(),&["10:00–11:00","clear"]),
        ]).await?;
        for day in ["2027-03-28","2027-10-31"] {
            decision(&app,&[(&format!("Are we free for two hours on {day} at 02:15?"),fallback.clone(),&["?","!clear"])]).await?;
        }
        Ok(())
    }).await
}

#[laravel::test]
async fn the_whole_decision_distinguishes_a_quote_an_idea_and_logged_spending(_app: Application) -> Result<()> {
    let dir = tempfile::tempdir()?;
    let app = demo(&format!("sqlite://{}/template.sqlite?mode=rwc", dir.path().display()));
    app.command("migrate").await.assert_successful();
    app.scope(async || -> Result<()> {
        app.travel_to("2027-01-01T14:35:00Z".parse::<laravel::time::Timestamp>()?);
        let _http = client::fake().with("*/user_management/authorize*", client::failed_connection()).prevent_stray_requests();
        let fallback=json!({"lookup":{"topic":"goals"}});
        decision(&app,&[
            ("Could we buy a bike for €75?",purchase_reading("bike",7500,"€75"),&["€75","€65 left"]),
            ("What did we actually agree to about the bike?",fallback.clone(),&["bike","€75","only checked","!Replacement car"]),
            ("Is it saved on our board or just an idea we've talked about?",fallback.clone(),&["only checked","!Porto"]),
            ("How much have we actually got left this month?",json!({"lookup":{"topic":"spending_room"}}),&["€140"]),
        ]).await?;
        decision(&app,&[
            ("We always talk about going away and then forget. Could we keep a weekend at the coast as an idea for later?",json!({"idea":{"name":"weekend at the coast"}}),&["coast","Save"]),
            ("Can we leave the dates and cost open for now?",Value::Null,&["coast","open","Save","!Which dates"]),
        ]).await?;
        let guest=open(&app).await;
        let other=open(&app).await;
        let mut model=ConversationAgent::fake();
        for intent in [purchase_reading("bike",7500,"€75"),fallback.clone(),fallback.clone(),fallback.clone(),fallback.clone(),fallback]{
            model=model.reply(Participation{moment:Moment::Answer,source:0,request:Some(serde_json::from_value(intent)?),language:None,also:None});
        }
        let _model=model.prevent_stray_prompts();
        let bike=send(&app,&guest,json!({"text":"Is €75 for a bike affordable?"})).await;
        let before=app.get("/plan/household").with_session(guest.clone()).await;
        assert!(!before.json().to_string().contains("bike"));
        let saved=send(&app,&guest,json!({"button":"h:save","reply_to":bike["id"]})).await;
        assert!(saved["text"].as_str().unwrap().contains("bike"));
        app.post("/chat/partner").with_session(guest.clone()).await.assert_ok();
        let status=send(&app,&guest,json!({"text":"Is it saved on our board or just an idea we've talked about?"})).await;
        let text=status["text"].as_str().unwrap();
        assert!(text.contains("bike") && text.contains("saved") && text.contains("€75") && text.contains("nothing set aside") && !text.contains("Porto"),"{text}");
        let after=app.get("/plan/household").with_session(guest.clone()).await;
        for key in ["available","options","reviews","expenses","history"] {assert_eq!(before.json()[key],after.json()[key]);}
        let initial=after.json().clone();
        assert!(!initial.to_string().contains("saved_check"));
        app.travel(16.minutes());
        let lost=send(&app,&other,json!({"text":"What changed for the bike?"})).await;
        assert!(!lost["text"].as_str().unwrap().contains("€75"),"{lost}");
        let recall=send(&app,&guest,json!({"text":"What changed for the bike?"})).await;
        let text=recall["text"].as_str().unwrap();
        assert!(text.contains("€75") && text.contains("€65 left") && text.contains("When saved"),"{text}");
        let expense=app.post("/plan/actions").with_session(guest.clone()).json(json!({
            "request_id":"fixture-the-bike-buy","revision":initial["ledger"]["revision"],"request":{"action":"save",
            "entry":{"kind":"purchase","amount":7500,"name":"bike","reservation":null}}
        })).await;
        expense.assert_ok();
        let status=send(&app,&guest,json!({"text":"Did we pay for the bike?"})).await;
        let text=status["text"].as_str().unwrap();
        assert!(text.contains("logged") && text.contains("€75"),"{text}");
        Ok(())
    }).await
}
