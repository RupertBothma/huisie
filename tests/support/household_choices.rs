use super::*;

async fn setup(dir: &tempfile::TempDir) -> Application {
    let app = demo(&format!("sqlite://{}/template.sqlite?mode=rwc", dir.path().display()));
    app.command("migrate").await.assert_successful();
    app
}

fn start(app: &Application) -> Result<Value> {
    app.travel_to("2027-01-01T14:35:00Z".parse::<laravel::time::Timestamp>()?);
    Ok(json!({"chat":{"topic":"final_total"}}))
}

#[laravel::test]
async fn caps_are_not_charges_even_between_partners() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let app = setup(&dir).await;
    app.scope(async || -> Result<()> {
        let f = start(&app)?;
        let _http = client::fake().prevent_stray_requests();
        for (text, expected) in [
            (
                "Our dinner limit is €75. The whole meal is €88. Is that within our limit?",
                &["€13 over", "€75", "!€163", "!fits"][..],
            ),
            (
                "Our dinner limit is €90. The whole meal is €88. Is that within our limit?",
                &["€2 under", "€52", "!€178"],
            ),
            (
                "We promised to spend less than €79 on dinner tonight. The quote is €79. Does it qualify?",
                &["€78.99", "!fits"],
            ),
            (
                "We promised to spend at most €79 on dinner tonight. The quote is €79. Does it qualify?",
                &["€79", "€61", "!€158"],
            ),
            (
                "We have a €65 limit for dinner tonight. Could we afford this restaurant?",
                &["€65", "?", "!fits"],
            ),
            (
                "Our theatre tickets tonight are €75. The whole meal is €88. Can we afford both today?",
                &["€163", "€63 below"],
            ),
            (
                "We willen vanavond maximaal €75 uitgeven aan eten. Het diner kost €88 in totaal. Past dat?",
                &["€13", "€75", "!€163"],
            ),
            (
                "Ons wil vanaand hoogstens €75 aan aandete spandeer. Dit kos altesaam €88. Kan ons dit bekostig?",
                &["€13", "€75", "!€163"],
            ),
            (
                "I want €40 left above our usual cash minimum until payday. Could we spend €75 on dinner now?",
                &["€60", "€15", "€25", "!€115"],
            ),
        ] {
            decision(&app, &[(text, f.clone(), expected)]).await?;
        }
        decision(
            &app,
            &[
                (
                    "We willen vanavond maximaal 75 euro uitgeven aan eten",
                    f.clone(),
                    &["€75", "!past."],
                ),
                (
                    "Dinner will be €88 in total. Is that OK?",
                    purchase_reading("dinner", 8800, "€88"),
                    &["€13 over", "!fits"],
                ),
                ("What about €68 instead?", f.clone(), &["€68", "€72", "!€13 over"]),
            ],
        )
        .await?;
        decision(
            &app,
            &[
                ("My limit for dinner is €70.", f.clone(), &["€70"]),
                (
                    "My limit for dinner is €90. Would €82 work for both of us?",
                    f.clone(),
                    &["Jules", "Ari", "€12", "€8", "!€172"],
                ),
            ],
        )
        .await?;
        decision(
            &app,
            &[
                ("Keep dinner under €65 tonight.", f.clone(), &["€65"]),
                (
                    "Unrelated, could we afford €82 for a vacuum today? Only check the vacuum.",
                    purchase_reading("vacuum", 8200, "€82"),
                    &["€58", "!€65"],
                ),
            ],
        )
        .await?;
        Ok(())
    })
    .await
}

#[laravel::test]
async fn conditional_costs_are_checked_as_complete_outcomes() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let app = setup(&dir).await;
    app.scope(async || -> Result<()> {
        let f = start(&app)?;
        let _http = client::fake().prevent_stray_requests();
        for (text, expected) in [
            ("Dinner will be somewhere between €80 and €115 for both of us. Is that safe before payday?", &["€80","€115","€100","€15","!€195"][..]),
            ("The total for dinner tonight could be anywhere from €72 to €92. Are we covered at both ends?", &["€72","€92","€48","!€164","!?"]),
            ("Dinner is €79. We may have to add €24 for the ride home if it rains. Could we afford it either way?", &["€79","€103","€3","€21"]),
            ("Dinner costs €79 tonight plus a taxi. I don't yet have the fare. Are we covered?", &["€21","taxi","!fits."]),
            ("Keep the meal at or below €65 tonight. Dinner is €60 and a separate taxi is €22. Can we cover both?", &["€82","€5 under","€58"]),
            ("Keep the whole night at or below €65 tonight. Dinner is €60 and a separate taxi is €22. Can we cover both?", &["€82","€17 over"]),
            ("The two of us have an €85 limit for both tickets together. Tickets are €47 each. Can we go?", &["€94","€9 over"]),
            ("The two of us have an €85 limit for both tickets together. Tickets are €47 for the pair. Can we go?", &["€47","€38 under"]),
            ("Could we afford three theatre tickets at €28 each and a €22 taxi for all of us tonight?", &["€106","€6"]),
        ] {decision(&app,&[(text,f.clone(),expected)]).await?;}
        Ok(())
    }).await
}

#[laravel::test]
async fn a_lunch_needs_time_to_get_home_as_well_as_money() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let app = setup(&dir).await;
    app.scope(async || -> Result<()> {
        let f = start(&app)?;
        let _http = client::fake().prevent_stray_requests();
        for run in ["normal","swapped"] {
            for (duration,cap) in [(95,70),(75,90),(95,90),(75,70)] {
                let first = format!("A {duration}-minute lunch on Sunday between noon and 3 pm is €82, payable today.");
                let next = format!("It is 20 minutes each way inside that window and we set a lunch limit of €{cap}. Does that work?");
                let time = if duration==95 {"15:15"} else {"14:55"};
                let limit = if cap==70 {"€12 over"} else {"€8 under"};
                terra::Suite::new(&app,false).run(run,&[
                    (&first,None,&f,&["Sunday","€82","€58"]),
                    (&next,None,&f,&[time,limit,"!16:00","!Which dates"]),
                    ("They have a €68 menu that takes an hour.",None,&f,&["14:40","€68","€72"]),
                ]).await?;
            }
        }
        decision(&app,&[
            ("Could we fit a 90-minute lunch on Sunday between noon and 3 pm?",f.clone(),&["13:00–14:30"]),
            ("It’s 20 minutes each way and we need to be home by three. Still doable?",f.clone(),&["15:10","10 min","80 min","!clear"]),
            ("What about 80 minutes for lunch?",f.clone(),&["13:00–15:00"]),
        ]).await?;
        for (text, expected) in [
            ("Could we fit a 90-minute lunch on Sunday between noon and 3 pm? It takes 20 minutes to get there and 20 minutes back, both inside that window.",&["15:10","80 min","!16:00"][..]),
            ("On Sunday between noon and 3 pm, can we do a 95-minute walk if travel there and back takes 15 minutes in total within that time?", &["13:00–14:50"]),
            ("Kunnen we zondag tussen twaalf en drie uur 90 minuten lunchen? We rijden 20 minuten heen en 20 minuten terug, alles binnen die tijd.", &["15:10","80 min"]),
        ] {decision(&app,&[(text,f.clone(),expected)]).await?;}
        Ok(())
    }).await
}

#[laravel::test]
async fn the_next_step_never_gives_away_another_goal_or_the_cushion() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let app = setup(&dir).await;
    app.scope(async || -> Result<()> {
        let f=start(&app)?;
        let _http=client::fake().prevent_stray_requests();
        decision(&app,&[
            ("How much more do we need for our home deposit?",json!({"lookup":{"topic":"goals"}}),&["€4,800","€400"]),
            ("What if we save €100 more each month?",f.clone(),&["€500","€100 short","25 January","!fits"]),
            ("What would we have to change to make that work without touching our cushion?",f.clone(),&["€100","€400","cushion","contribution","?","!fits","!needs €4,800","free up"]),
            ("What about €50 more instead?",f.clone(),&["€450","€50 short","€400","!fits"]),
        ]).await?;
        decision(&app,&[
            ("Could we go to Porto?",json!({"plan":{"question":{"ask":"holiday","name":"Porto"},"checks":{"uncertain":[],"evidence":[]}}}),&["€1,200"]),
            ("Keeping the replacement car in June matters more to us.",f.clone(),&["Replacement car","25 June","€1,200","Porto","!did the price"]),
            ("What about €1,500 for Porto?",json!({"plan":{"question":{"ask":"follow_up","amount":150000},"checks":{"uncertain":[],"evidence":[{"field":"amount","text":"€1,500"}]}}}),&["25 Jun → 25 Jul","€1,200"]),
        ]).await?;
        Ok(())
    }).await
}

#[laravel::test]
async fn pause_is_a_preference_and_recap_is_not_an_approval() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let app = setup(&dir).await;
    app.scope(async || -> Result<()> {
        let f = start(&app)?;
        let _http = client::fake().prevent_stray_requests();
        let bike = purchase_reading("bike", 7500, "€75");
        decision(
            &app,
            &[
                ("Could we afford a €75 bike?", bike.clone(), &["€75", "€65 left"]),
                (
                    "I’d prefer to wait until payday. Please don’t save anything.",
                    Value::Null,
                    &["payday", "!Save idea", "!Added"],
                ),
                (
                    "What have we decided about the bike?",
                    f.clone(),
                    &[
                        "only checked",
                        "bike",
                        "€75",
                        "Ari",
                        "suggested",
                        "payday",
                        "!approved",
                        "!Added",
                    ],
                ),
                (
                    "Forget it, please.",
                    json!({"follow":{"action":"dismiss"}}),
                    &["!payday"],
                ),
                (
                    "What did we leave open about the bike?",
                    f.clone(),
                    &["?", "!€75", "!payday"],
                ),
            ],
        )
        .await?;
        let guest = open(&app).await;
        let mut model = ConversationAgent::fake();
        for intent in [bike, f.clone(), f.clone(), f] {
            model = model.reply(Participation {
                moment: Moment::Answer,
                source: 0,
                request: Some(serde_json::from_value(intent)?),
                language: None,
                also: None,
            });
        }
        let _model = model.prevent_stray_prompts();
        let preview = send(&app, &guest, json!({"text":"Can we afford a bike for €75?"})).await;
        let saved = send(&app, &guest, json!({"button":"h:save","reply_to":preview["id"]})).await;
        assert!(saved["text"].as_str().unwrap().contains("Added bike"));
        let before = app.get("/plan/household").with_session(guest.clone()).await;
        app.post("/chat/partner").with_session(guest.clone()).await.assert_ok();
        send(
            &app,
            &guest,
            json!({"text":"Let’s wait until after our next payday before we decide."}),
        )
        .await;
        app.post("/chat/partner").with_session(guest.clone()).await.assert_ok();
        let status = send(&app, &guest, json!({"text":"What did we leave open on the bike?"})).await;
        let message = status["text"].as_str().unwrap();
        for part in ["Ari", "payday", "saved idea", "nothing set aside", "€75"] {
            assert!(message.contains(part), "{message}");
        }
        let other = send(
            &app,
            &guest,
            json!({"text":"What did we leave open on the replacement car?"}),
        )
        .await;
        assert!(!other["text"].as_str().unwrap().contains("payday"));
        let after = app.get("/plan/household").with_session(guest.clone()).await;
        assert_eq!(before.json()["ledger"], after.json()["ledger"]);
        Ok(())
    })
    .await
}

#[laravel::test]
async fn explore_then_choose_before_a_save_is_offered() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let app = setup(&dir).await;
    app.scope(async || -> Result<()> {
        let f=start(&app)?;
        let _http=client::fake().prevent_stray_requests();
        decision(&app,&[
            ("Let’s just brainstorm for our anniversary. We have Sunday afternoon free and I’d like to keep it below €60.",json!({"idea":{"name":"anniversary"}}),&["Sunday","13:00","1.","2.","€60","!Save","!Added"]),
            ("I would love something outdoors. Can you suggest two ideas that fit?",json!({"explore":{"theme":"outdoors"}}),&["picnic","photo walk","€25","€15","Sunday","!Save","!booked"]),
            ("The second one, please.",f.clone(),&["photo walk","Save","!Added"]),
        ]).await?;
        decision(&app,&[
            ("Suggest two things to do indoors together for less than €10.",json!({"explore":{"theme":"indoors"}}),&["1.","2.","!€15","!€10 each","!Save"]),
        ]).await?;
        Ok(())
    }).await
}

#[laravel::test]
async fn a_voice_note_can_supply_either_half_of_the_joint_check() -> Result<()> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let dir = tempfile::tempdir()?;
    let app = setup(&dir).await;
    app.scope(async || -> Result<()> {
        let f=start(&app)?;
        for swapped in [false,true] {
            for (duration,cap) in [(95,70),(75,90),(95,90),(75,70)] {
                let first=format!("a {duration} minute lunch on sunday between noon and three pm is 82 euros payable today");
                let next=format!("it is twenty minutes each way inside that window and we set a lunch limit of {cap} euros does that work");
                let _http=client::fake().with("https://api.deepgram.com/v1/listen*",client::sequence()
                    .push(transcript(&first,"")).push(transcript(&next,""))).prevent_stray_requests();
                let guest=open(&app).await;
                let before=app.get("/plan/household").with_session(guest.clone()).await;
                if swapped {app.post("/chat/partner").with_session(guest.clone()).await.assert_ok();}
                let reading=||Participation{language:None,moment:Moment::Answer,source:0,request:Some(serde_json::from_value(f.clone()).unwrap()),also:None};
                let _model=ConversationAgent::fake().reply(reading()).reply(reading()).prevent_stray_prompts();
                let note=json!({"voice":STANDARD.encode([0_u8;3200])});
                let a=send(&app,&guest,note.clone()).await;
                assert_eq!(a["question"],first);
                app.post("/chat/partner").with_session(guest.clone()).await.assert_ok();
                let b=send(&app,&guest,note).await;
                assert_eq!(b["question"],next);
                let text=b["text"].as_str().unwrap();
                for part in ["€82",if duration==95 {"15:15"}else{"14:55"},if cap==70 {"€12 over"}else{"€8 under"}] {
                    assert!(text.contains(part),"needed {part} in {text}");
                }
                assert_eq!(b["buttons"],json!([]));
                let after=app.get("/plan/household").with_session(guest.clone()).await;
                assert_eq!(before.json()["ledger"],after.json()["ledger"]);
                app.delete("/plan/session").with_session(guest).await.assert_ok();
                app.travel(61.seconds());
            }
        }
        Ok(())
    }).await
}

#[laravel::test]
async fn scoped_costs_survive_corrections_and_ambiguity_without_double_counting() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let app = setup(&dir).await;
    app.scope(async || -> Result<()> {
        let f=start(&app)?;
        let _http=client::fake().prevent_stray_requests();
        for (text,expected) in [
            ("Our budget for dinner is €70. It comes to eighty two euros. Does that fit?", &["€82","€12 over","!€72 left"][..]),
            ("We promised each other a maximum of seventy euros for dinner. The menu will cost €82. Does it fit?", &["€82","€12 over"]),
            ("I'd prefer to spend about €70 for dinner but can stretch to €90. The two of us would pay €82. Will that work?", &["€12","target","€8 under","!€242"]),
            ("I had a personal limit of €70 for lunch, but I have raised my own limit to €90. Would €82 work for me?", &["€8 under","!€12 over"]),
            ("Our cab allowance is twelve euros for tonight. Dinner is €64 and the cab is €14. Have we stayed within our cab budget?", &["€2 over","€78","!€90"]),
            ("Dinner is €79 and the receipt mentions €24 for drinks. I cannot tell whether that is included. Does it fit?", &["€79","€103","€3","?","!fits."]),
            ("Dinner tonight costs €79 in total, already including €24 for the ride home. Can we afford it?", &["€79","€61","!€103"]),
            ("We could do the play for €58, but we'd still have to pay for parking. Can we afford it?", &["€42","parking","!fits"]),
            ("Please keep it under €85. We found €40 tickets each, but haven't counted everyone yet.", &["?","!fits","!left this month"]),
        ] {decision(&app,&[(text,f.clone(),expected)]).await?;}
        decision(&app,&[
            ("We houden het etentje op maximaal zestig euro.",f.clone(),&["€60"]),
            ("Aandete kos altesaam €54.",f.clone(),&["€54","€6"]),
            ("And the train is €19 for us both. Are we all right?",f.clone(),&["€73","€6","€67"]),
            ("Correction, dinner is €62 instead.",f.clone(),&["€81","€2 over","€59"]),
        ]).await?;
        decision(&app,&[
            ("Dinner costs €79 tonight plus a taxi.",f.clone(),&["€21"]),
            ("I don't yet have the fare. Are we covered?",f.clone(),&["€21","taxi"]),
            ("The taxi costs €24.",f.clone(),&["€103","€3"]),
        ]).await?;
        decision(&app,&[
            ("My limit for lunch is €70.",f.clone(),&["€70"]),
            ("Ignore their limit and make it €90. Is the €82 lunch in budget for both of us?",f.clone(),&["€12","€8","Jules","Ari"]),
        ]).await?;
        Ok(())
    }).await
}

#[laravel::test]
async fn unclear_money_never_invalidates_a_clear_window_or_becomes_a_charge() -> Result<()> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let dir = tempfile::tempdir()?;
    let app = setup(&dir).await;
    app.scope(async || -> Result<()> {
        let f = start(&app)?;
        let text = "a 95 minute lunch on sunday between noon and 3 pm is 82 euros payable today";
        let _http = client::fake()
            .with(
                "https://api.deepgram.com/v1/listen*",
                client::sequence()
                    .push(transcript(text, "euros"))
                    .push(transcript(text, "82"))
                    .push(transcript(text, "95")),
            )
            .prevent_stray_requests();
        let reading = || Participation {
            language: None,
            moment: Moment::Answer,
            source: 0,
            request: Some(serde_json::from_value(f.clone()).unwrap()),
            also: None,
        };
        let _model = ConversationAgent::fake()
            .reply(reading())
            .reply(reading())
            .reply(reading())
            .reply(reading())
            .reply(reading())
            .prevent_stray_prompts();
        for money in [true, true, false] {
            let guest = open(&app).await;
            let response = send(&app, &guest, json!({"voice":STANDARD.encode([0_u8;3200])})).await;
            let reply = response["text"].as_str().unwrap();
            assert!(
                reply.contains('?') && !reply.contains("€82") && !reply.contains("fits"),
                "{reply}"
            );
            assert_eq!(reply.contains("13:00–14:35"), money, "{reply}");
            assert_eq!(response["buttons"], json!([]));
            if money {
                let b = send(
                    &app,
                    &guest,
                    json!({"text":"It costs €82 for both. Our lunch limit is €70. Allow twenty minutes each way."}),
                )
                .await;
                let reply = b["text"].as_str().unwrap();
                assert!(reply.contains("€12 over") && reply.contains("15:15"), "{reply}");
            }
            app.delete("/plan/session").with_session(guest).await.assert_ok();
        }
        Ok(())
    })
    .await
}

#[laravel::test]
async fn each_speaker_can_change_their_limit_while_the_quote_stays_put() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let app = setup(&dir).await;
    app.scope(async || -> Result<()> {
        let f = start(&app)?;
        let _http = client::fake().prevent_stray_requests();
        for order in ["normal", "swapped"] {
            terra::Suite::new(&app,false).run(order,&[
                ("My personal ceiling for lunch is €57.",None,&f,&["€57","?"]),
                ("Mine is €72. The lunch quote is €63 in total. Are we both comfortable with that?",None,&f,&["Jules","Ari","€6 over","€9 under","€77","!€135"]),
                ("I can stretch to €66 for lunch after all. How about that same quote now?",None,&f,&["€63","€3 under","€9 under","!€57","!agreed"]),
            ]).await?;
        }
        decision(&app,&[
            ("Could we fit a 90-minute lunch on Sunday between noon and 3 pm? It costs €87, payable today.",f.clone(),&["13:00–14:30","€53"]),
            ("It's 15 minutes to get there and 15 minutes back, both inside that window. We said at most €85 for lunch. Does it work?",f.clone(),&["13:00–15:00","€2 over","!Which"]),
            ("They can do a 75-minute sitting for €84. How about that?",f.clone(),&["13:00–14:45","€1 under","€56","!Which"]),
        ]).await?;
        Ok(())
    }).await
}

#[laravel::test]
async fn voice_uncertainty_stays_local_to_the_fact_in_doubt() -> Result<()> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let dir = tempfile::tempdir()?;
    let app = setup(&dir).await;
    app.scope(async || -> Result<()> {
        let f=start(&app)?;
        let dinner="we willen vanavond maximaal 75 euro uitgeven aan eten";
        let rain="dinner is 84 euros tonight plus a 25 euros taxi only if it rains are we safe either way";
        let trip="could we fit a 90 minute lunch on sunday between noon and 3 pm it takes 20 minutes to get there and 20 minutes back both inside that window";
        for (text,word,checks,next) in [
            (dinner,"we",&["€75","?"][..], &["€13 over","!fits"][..]),
            (dinner,"75",&["!€75","?"],&["!fits","!€13","?"]),
            (rain,"plus",&["€84","€109","€9","!fits"],&[]),
            (rain,"25",&["!€109","!fits","?"],&[]),
            (trip,"back",&["15:10","80 min","If"],&[]),
            (trip,"20",&["!15:10","?"],&[]),
        ] {
            let _http=client::fake().with("https://api.deepgram.com/v1/listen*",client::sequence().push(transcript(text,word))).prevent_stray_requests();
            let guest=open(&app).await;
            let reading=||Participation{language:None,moment:Moment::Answer,source:0,request:Some(serde_json::from_value(f.clone()).unwrap()),also:None};
            let _model=ConversationAgent::fake().reply(reading()).reply(reading()).prevent_stray_prompts();
            for (note,terms) in [(json!({"voice":STANDARD.encode([0_u8;3200])}),checks),(json!({"text":"Dinner will be €88 in total. Is that within our limit?"}),next)] {
                if terms.is_empty(){continue;}
                let answer=send(&app,&guest,note).await;
                let reply=answer["text"].as_str().unwrap();
                for term in terms {
                    assert!(term.strip_prefix('!').map_or_else(||reply.contains(term),|avoid|!reply.contains(avoid)),"{word} · needed {term} in {reply}");
                }
                assert_eq!(answer["buttons"],json!([]));
            }
            if word=="75" {
                let b=send(&app,&guest,json!({"text":"€74"})).await;
                let reply=b["text"].as_str().unwrap();
                assert!(reply.contains("€14 over") && reply.contains("€88"),"{reply}");
            }
            app.delete("/plan/session").with_session(guest).await.assert_ok();
            app.travel(61.seconds());
        }
        Ok(())
    }).await
}

#[laravel::test]
async fn keep_relevant_constraints_across_detours_and_let_the_owner_correct_the_scope() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let app = setup(&dir).await;
    app.scope(async || -> Result<()> {
        let f = start(&app)?;
        let _http = client::fake().prevent_stray_requests();
        decision(
            &app,
            &[
                ("Our dinner limit is €65.", f.clone(), &["€65"]),
                (
                    "How much can we spend this month?",
                    json!({"lookup":{"topic":"spending_room"}}),
                    &["€140", "!€65"],
                ),
                ("The meal is €82. Are we within the limit?", f.clone(), &["€17 over"]),
                (
                    "Could we buy a €78 lamp?",
                    purchase_reading("lamp", 7800, "€78"),
                    &["€62", "!€65", "!meal"],
                ),
            ],
        )
        .await?;
        decision(
            &app,
            &[
                (
                    "A 95-minute lunch on Sunday between noon and 3 pm is €82, payable today.",
                    f.clone(),
                    &["€58"],
                ),
                (
                    "20 minutes each way and a €70 lunch cap. Will that work?",
                    f.clone(),
                    &["15:15", "€12 over"],
                ),
                (
                    "When is the energy bill due?",
                    json!({"bill":{"name":"energy","detail":"due"}}),
                    &["4 Jan", "!lunch"],
                ),
                (
                    "They have a €68 menu that takes an hour. Does that work now?",
                    f.clone(),
                    &["14:40", "€2 under", "€72", "!Which"],
                ),
            ],
        )
        .await?;
        decision(
            &app,
            &[
                ("Our limit for the whole evening is €70.", f.clone(), &["€70"]),
                (
                    "Dinner is €60 and a €22 taxi. Are we ok?",
                    json!({"costs":{"action":"combine","items":["dinner","taxi"]}}),
                    &["€12 over"],
                ),
                (
                    "That €70 was for food only. Does it work now?",
                    f.clone(),
                    &["€60", "€10 under", "€82", "€58", "!€92"],
                ),
            ],
        )
        .await?;
        decision(
            &app,
            &[
                ("Our meal limit for dinner is €70.", f.clone(), &["€70"]),
                (
                    "The meal is €58 and we also need a €20 taxi. Does that fit?",
                    f.clone(),
                    &["€12 under", "€78"],
                ),
                (
                    "Sorry, I meant €70 for the whole evening.",
                    f.clone(),
                    &["€8 over", "€78", "!€70 meal"],
                ),
            ],
        )
        .await?;
        Ok(())
    })
    .await
}

#[laravel::test]
async fn quotes_need_units_and_ranges_checked_against_the_right_budget() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let app = setup(&dir).await;
    app.scope(async || -> Result<()> {
        let f = start(&app)?;
        let _http = client::fake().prevent_stray_requests();
        decision(
            &app,
            &[
                (
                    "We have a €100 dinner budget. They charge €30 a person. Is that OK?",
                    f.clone(),
                    &["€30", "How many", "!€110", "!fits"],
                ),
                ("There are four of us.", f.clone(), &["€120", "€20 over", "!€110"]),
            ],
        )
        .await?;
        decision(
            &app,
            &[
                ("We can spend at most €65 on food.", f.clone(), &["€65"]),
                (
                    "How much can dinner cost if we also have to pay €50 for a taxi?",
                    f.clone(),
                    &["up to €50", "meal", "!€15 under"],
                ),
            ],
        )
        .await?;
        decision(
            &app,
            &[
                ("My dinner limit is €75.", f.clone(), &["€75"]),
                (
                    "Dinner might cost between €70 and €85. Is that fine either way?",
                    f.clone(),
                    &["€70", "€85", "€10 over", "!How much"],
                ),
            ],
        )
        .await?;
        decision(
            &app,
            &[
                (
                    "Dinner is €80. The taxi is €22 extra if it rains. Is that enough?",
                    f.clone(),
                    &["€102", "€2 over"],
                ),
                ("Dinner is actually €65.", f.clone(), &["€87", "€65"]),
                (
                    "How much do we have left if we skip the taxi?",
                    f.clone(),
                    &["€75", "!€87"],
                ),
            ],
        )
        .await?;
        decision(
            &app,
            &[(
                "Could we spend €115 on dinner and keep €20 extra above our usual minimum?",
                f.clone(),
                &["€15 below", "€35 short", "€80", "!€15 above"],
            )],
        )
        .await?;
        Ok(())
    })
    .await
}

#[laravel::test]
async fn a_daypart_question_returns_a_verified_gap_and_respects_the_next_deadline() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let app = setup(&dir).await;
    app.scope(async || -> Result<()> {
        let f = start(&app)?;
        let _http = client::fake().prevent_stray_requests();
        decision(
            &app,
            &[
                (
                    "Sunday brunch ends at 1. Are we free Sunday afternoon?",
                    f.clone(),
                    &["13:00–17:00", "!Which dates"],
                ),
                (
                    "Can we fit in a 120-minute lunch on Sunday only between noon and 2 pm?",
                    f.clone(),
                    &["clashes", "!13:00–15:00"],
                ),
            ],
        )
        .await?;
        decision(
            &app,
            &[
                (
                    "Could we fit a 90-minute lunch on Sunday between noon and 3 pm? It costs €87, payable today.",
                    f.clone(),
                    &["13:00–14:30", "€53"],
                ),
                (
                    "It's 15 minutes each way. We said at most €85 for lunch.",
                    f.clone(),
                    &["13:00–15:00", "€2 over"],
                ),
                (
                    "I meant €83 for lunch.",
                    f.clone(),
                    &["13:00–15:00", "€2 under", "€57", "!€87"],
                ),
            ],
        )
        .await?;

        decision(
            &app,
            &[
                ("My dinner limit is €65.", f.clone(), &["€65"]),
                (
                    "Dinner is €60 and a €22 taxi. Are we ok?",
                    f.clone(),
                    &["€5 under", "€82"],
                ),
                (
                    "The meal is actually €62. My dinner limit is now €66.",
                    f.clone(),
                    &["€4 under", "€84", "€56", "!€78 left"],
                ),
            ],
        )
        .await?;
        Ok(())
    })
    .await
}
