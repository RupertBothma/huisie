use app::household::intake::conversation::{ConversationAgent, Help, Lookup, Moment, Participation};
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
async fn partners_can_finish_each_others_plans_without_changing_the_board(_app: Application) -> Result<()> {
    use app::household::intake::conversation::Language::{self, *};
    let dir = tempfile::tempdir()?;
    let app = demo(&format!("sqlite://{}/template.sqlite?mode=rwc", dir.path().display()));
    app.command("migrate").await.assert_successful();
    app.scope(async || -> Result<()> {
        app.travel_to("2027-01-01T15:20:00Z".parse::<laravel::time::Timestamp>()?);
        let _http = client::fake()
            .with("*/user_management/authorize*", client::failed_connection())
            .with("https://calendar.google.com/calendar/ical/*", "BEGIN:VCALENDAR\nEND:VCALENDAR")
            .prevent_stray_requests();
        let amount = |value:&str| json!({"field":"amount","text":value});
        let price = |item:&str,cents:i64,span:&str| json!({"plan":{"question":{"ask":"afford","amount":cents,"name":item},
            "checks":{"uncertain":[],"evidence":[amount(span)]}}});
        let follow = |action:&str| json!({"follow":{"action":action}});
        // Only interpretation is scripted. Both partners use the HTTP chat, real calendar fixtures and ledger.
        type Example<'a> = (&'a str, Language, Value, &'a [&'a str]);
        for (swapped, reworded) in [(false, false), (true, false), (false, true)] {
            let say = |first, second| if reworded {second} else {first};
            let scripts: &[&[Example]] = &[
                &[
                    (say("Could we buy €60 headphones?", "I’m looking at headphones for €60. Can we buy them?"), English, price("headphones",6000,"€60"), &["€60","€80 left"]),
                    (say("And could we also spend €50 on dinner tonight?", "We’d also like to spend €50 on dinner tonight."), English,
                        if reworded {json!({"together":{"first":null,"second":amount("€50"),"name":"dinner"}})}
                        else if swapped {json!({"plan":{"question":{"ask":"afford","amount":5000,"name":"dinner","deadline":"tonight"},
                            "checks":{"uncertain":[],"evidence":[amount("€50"),{"field":"date","text":"tonight"}]}}})}
                        else {price("dinner",5000,"€50")}, &["€110","€10 below","dinner","€40"]),
                    (say("Can we afford both before payday?", "Would the two of them together work before payday?"), English,
                        if swapped {json!({"lookup":{"topic":"spending_room"}})}
                        else if reworded {json!({"plan":{"question":{"ask":"afford"},"checks":{"uncertain":[],"evidence":[]}}})}
                        else {follow("both")}, &["€110","€30","€390","€400","€40"]),
                ],
                &[
                    (say("Could we do dinner on Saturday at 7 pm and spend €80 on it?", "Saturday dinner, seven in the evening, €80. Are we free and can we afford it?"), English,
                        json!({"outing":{"day":"2027-01-02","start":"19:00","same_time":false,"name":"dinner","price":amount("€80"),
                            "checks":{"uncertain":[],"evidence":[{"field":"date","text":"Saturday"},{"field":"time","text":say("7 pm","seven in the evening")}]}}}),
                        &["Saturday 2 Jan","19:00","clear","total","€80","€60 left"]),
                    (say("Actually, €80 each. There are two of us.", "Correction, that’s €80 a head and there are two of us."), English,
                        json!({"for_two":{"unit":amount(if swapped {"€80"} else {say("€80 each","€80 a head")})}}),
                        &["€160","€60 below","€20 over"]),
                    (say("What would be safe per person if we want to stay above the cash minimum?", "What could we pay per head and still be above the cash minimum?"), English,
                        if reworded {json!({"lookup":{"topic":"spending_room"}})} else {follow("per_person_limit")}, &["€49.99 each","above"]),
                ],
                &[
                    (say("What is our calendar looking like for this week?", "Anything planned for the rest of the week?"), English, Value::Null, &["Family dinner","Sunday brunch"]),
                    (say("Are we free on Sunday from 12:00 to 14:00?", "Do we have a free slot on Sunday between 12 and 2 in the afternoon for the full two hours?"), English,
                        json!({"outing":{"day":"2027-01-03","start":"12:00","end":"14:00","same_time":false,
                            "checks":{"uncertain":[],"evidence":[{"field":"date","text":"Sunday"},{"field":"time","text":say("12:00","between 12")},{"field":"end_time","text":say("14:00","2")}]}}}),
                        &["12:00–14:00","Sunday brunch","13:00–15:00"]),
                    (say("Same time on Saturday?", "What about that slot the day before?"), English, Value::Null, &["Saturday 2 Jan","12:00–14:00","clear"]),
                    ("Dezelfde tijd op zondag?", Dutch, Value::Null, &["zondag","12:00–14:00","bezet"]),
                    ("Are we free on Friday at 19:30?", English, Value::Null, &["Friday","19:30","clashes"]),
                    ("Is ons Saterdag om 15:00 vry?", Afrikaans, Value::Null, &["Saterdag","15:00","oop"]),
                ],
                &[
                    (say("Can we afford €80 headphones?", "Would headphones costing €80 fit the budget?"), English, price("headphones",8000,"€80"), &["€60 left"]),
                    (say("What if they cost €120 instead?", "Change the price to €120."), English,
                        if swapped {price("headphones",12000,"€120")} else {follow("price_limit")}, &["€100","€20 below","€20 of the monthly allowance"]),
                    (say("Why?", "What makes that too much?"), English, if reworded {follow("why")} else {Value::Null}, &["€500 → €380", "€400"]),
                    (say("So what is the most we can spend on them today without dipping below our cash minimum?", "So how high can we go today and keep our cash minimum intact?"), English,
                        if swapped {json!({"lookup":{"topic":"spending_room"}})} else {follow("price_limit")}, &["€100","€40 of","minimum","€400"]),
                ],
                &[
                    (say("How much have we got left to spend this month?", "How much of our personal allowance is left for this month?"), English, json!({"lookup":{"topic":"spending_room"}}), &["€140","€100"]),
                    (say("When is the gas and electricity bill due, and how much is it?", "What’s the amount and due date for the energy bill?"), English,
                        json!({"bill":{"name":say("gas and electricity","energy")}}), &["€170","Monday 4 Jan"]),
                    (say("Is that bill already included in the forecast?", "Did you already allow for that when you worked out the forecast?"), English,
                        if reworded {follow("why")} else {json!({"bill":{"name":null}})},
                        &["€170","includes that payment once","whether it’s been paid"]),
                ],
                &[
                    (say("Could we go to Porto?", "How does our Porto idea look?"), English,
                        if reworded {json!({"lookup":{"topic":"goals"}})}
                        else if swapped {json!({"plan":{"question":{"ask":"summary","name":"Porto"},"checks":{"uncertain":[],"evidence":[]}}})}
                        else {json!({"plan":{"question":{"ask":"holiday","name":"Porto"},"checks":{"uncertain":[],"evidence":[]}}})},
                        &["€1,200","8–15 May","Busy on 9 May"]),
                    (say("What if the trip costs €1,500 instead?", "What happens if they’ve put the price up to €1,500?"), English,
                        json!({"plan":{"question":{"ask":"follow_up","amount":150000},"checks":{"uncertain":[],"evidence":[amount("€1,500")]}}}),
                        &["25 Jun → 25 Jul","€1,500"]),
                    (say("We want the car in June. Which of those prices keeps it on track?", "June for the car is important. Which quote can we take?"), English,
                        follow("protect_dates"), &["Choose €1,200","Replacement car","25 June"]),
                    (say("Would that one still clash with anything?", "Are we free on the dates for the one you picked?"), English, follow("check_clash"),
                        &["€1,200","Busy on 9 May","15–22 May","terms hold"]),
                ],
                &[
                    (say("Zijn we zondag om twaalf uur vrij voor lunch?", "Kunnen we zondag om twaalf uur samen lunchen?"), Dutch, Value::Null,
                        &["zondag","12:00","bezet","Sunday brunch"]),
                    (say("Wat van dieselfde tyd Saterdag?", "Sal dieselfde tyd Saterdag werk?"), Afrikaans, Value::Null, &["Saterdag","12:00","oop"]),
                    (say("Could we spend €80 on that lunch?", "How about €80 total for lunch then?"), English,
                        if reworded {follow("board")} else {price("lunch",8000,"€80")}, &["€80","€60 left"]),
                ],
            ];
            for script in scripts {
                let guest = open(&app).await;
                let before = app.get("/plan/household").with_session(guest.clone()).await;
                let mut model = ConversationAgent::fake();
                for (_, language, intent, _) in *script {
                    if !intent.is_null() {
                        model = model.reply(Participation {
                            language:Some(*language), moment:Moment::Answer, source:0,
                            also:if swapped && !intent["bill"].is_null() {Some(Lookup::Bills)} else {
                                (swapped && (intent["follow"]["action"]=="per_person_limit" || !intent["outing"]["price"].is_null())).then_some(Lookup::SpendingRoom)
                            },
                            request:Some(serde_json::from_value(intent.clone())?),
                        });
                    }
                }
                let _model = model.prevent_stray_prompts();
                for (i,(text, _, intent, expected)) in script.iter().enumerate() {
                    if i>0 || swapped {
                        app.post("/chat/partner").with_session(guest.clone()).await.assert_ok();
                    }
                    let answer = send(&app, &guest, json!({"text":text})).await;
                    assert_eq!(answer["slot"], if (i%2==0)^swapped {"a"} else {"b"});
                    let reply = answer["text"].as_str().unwrap();
                    for word in *expected {
                        assert!(reply.contains(word), "{text} → {reply} (expected {word})");
                    }
                    if intent["follow"]["action"] == "check_clash" {
                        assert!(reply.starts_with("8–15 May") && !reply.contains("€1,500"), "{reply}");
                    }
                    if intent["follow"]["action"] == "per_person_limit" || !intent["outing"]["price"].is_null() {
                        assert!(!reply.contains("€100"), "{reply}");
                    }
                    if !intent["together"].is_null() {
                        _model.assert_prompted(|p| p.text().contains("One purchase already has a verified price"));
                    }
                    if !intent["bill"].is_null() {
                        assert!(!reply.contains("Monthly bills total"), "{reply}");
                    }
                    let after = app.get("/plan/household").with_session(guest.clone()).await;
                    after.assert_ok();
                    for key in ["available","ledger","options","reviews","expenses"] {
                        assert_eq!(before.json()[key],after.json()[key],"{text} changed {key}");
                    }
                }
                app.delete("/plan/session").with_session(guest).await.assert_ok();
                app.travel(61.seconds());
            }
        }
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
