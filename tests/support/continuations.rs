use super::*;

fn cab() -> Value {
    revise(
        "clarify",
        &[
            json!({"op":"replace","targets":[1,2],"price":1,"reference":"cab"}),
            replace(3, 2, "sitter"),
        ],
    )
}

fn home(changes: &[Value]) -> Value {
    json!({"pick_item":{"item":2,"reference":"one home","changes":changes}})
}

fn bus() -> Value {
    revise("compare", &[remove(3, "cab"), add(1, "bus")])
}

fn version(choice: &str, changes: &[Value]) -> Value {
    json!({"revise":{"decision":"edit","version":choice,"changes":changes}})
}

async fn setup(dir: &tempfile::TempDir) -> Application {
    let app = demo(&format!("sqlite://{}/template.sqlite?mode=rwc", dir.path().display()));
    app.command("migrate").await.assert_successful();
    app
}

#[laravel::test]
async fn clarify_and_change_the_same_preview() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let app = setup(&dir).await;
    app.scope(async || -> Result<()> {
        app.travel_to("2027-01-01T14:35:00Z".parse::<laravel::time::Timestamp>()?);
        let _http = client::fake().prevent_stray_requests();
        for (text, changes, new_total, detail) in [
            (
                "The one home, and add €6 for popcorn.",
                vec![add(1, "popcorn")],
                "€68",
                "popcorn €6",
            ),
            (
                "The one home. Drop the babysitter too.",
                vec![remove(3, "babysitter")],
                "€29",
                "!babysitter",
            ),
            (
                "The one home, but make it €12.",
                vec![replace(2, 1, "it")],
                "€60",
                "return taxi €12",
            ),
        ] {
            decision(
                &app,
                &[
                    (RIDES, list(&["outbound taxi", "return taxi", "babysitter"]), &["€65"]),
                    (
                        "The cab is €14 and the sitter is €33.",
                        cab(),
                        &["outbound taxi", "return taxi", "?"],
                    ),
                    (text, home(&changes), &[new_total, "!which", "!Which"]),
                    ("Why?", Value::Null, &[new_total, "outbound taxi €15", detail]),
                ],
            )
            .await?;
        }
        Ok(())
    })
    .await
}

#[laravel::test]
async fn incomplete_or_conflicting_changes_leave_the_whole_draft_alone() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let app = setup(&dir).await;
    app.scope(async || -> Result<()> {
        app.travel_to("2027-01-01T14:35:00Z".parse::<laravel::time::Timestamp>()?);
        let _http = client::fake().prevent_stray_requests();
        for (text, reading) in [
            ("The one home. Drop the babysitter too.", home(&[])),
            ("The one home and add €6 for popcorn.", home(&[add(1, "parking")])),
            (
                "The one home, add €6 for popcorn and €3 for tea.",
                home(&[add(1, "popcorn")]),
            ),
            (
                "The one home, and add €6 for popcorn.",
                home(&[add(1, "popcorn"), add(1, "home")]),
            ),
            ("The one home, not €12.", home(&[replace(2, 1, "one home")])),
        ] {
            decision(
                &app,
                &[
                    (RIDES, list(&["outbound taxi", "return taxi", "babysitter"]), &["€65"]),
                    (
                        "The cab is €14 and the sitter is €33.",
                        cab(),
                        &["outbound taxi", "return taxi", "?"],
                    ),
                    (text, reading, &["?", "!fits", "!€62"]),
                    ("Option 2", Value::Null, &["€62"]),
                    ("Why?", Value::Null, &["return taxi €14", "babysitter €33", "!popcorn"]),
                ],
            )
            .await?;
        }
        Ok(())
    })
    .await
}

#[laravel::test]
async fn both_versions_survive_a_comparison_until_a_partner_selects_or_edits_one() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let app = setup(&dir).await;
    app.scope(async || -> Result<()> {
        app.travel_to("2027-01-01T14:35:00Z".parse::<laravel::time::Timestamp>()?);
        let _http = client::fake().prevent_stray_requests();
        let compare = "How would the €7 bus compare with the cab?";
        for (text, reading, expected) in [
            ("The cheaper one", Value::Null, "€92"),
            ("Use the bus version.", version("alternative", &[]), "€92"),
            (
                "Use the bus and add €6 for popcorn.",
                version("alternative", &[add(1, "popcorn")]),
                "€98",
            ),
            ("With the bus, add €6 for popcorn.", edit(&[add(1, "popcorn")]), "€98"),
            (
                "With the bus, add €6 for popcorn.",
                json!({"costs":{"action":"add","items":["popcorn"]}}),
                "€98",
            ),
            ("The cheaper one plus €6 popcorn.", edit(&[add(1, "popcorn")]), "€98"),
            (
                "The cheaper one plus €6 popcorn.",
                json!({"follow":{"action":"cheaper"}}),
                "€98",
            ),
        ] {
            decision(
                &app,
                &[
                    (NIGHT, night(), &["€110"]),
                    (compare, bus(), &["€110", "€92"]),
                    ("Why?", Value::Null, &["€110", "taxi home €25", "!bus €7"]),
                    (
                        text,
                        reading,
                        &[
                            expected,
                            if expected == "€98" {
                                "€2 under"
                            } else {
                                "€8 under"
                            },
                            "!€116",
                        ],
                    ),
                    ("Why?", Value::Null, &[expected, "bus €7", "!taxi home €25"]),
                    ("Back to the original version", version("original", &[]), &["€110"]),
                    ("Why?", Value::Null, &["taxi home €25", "!bus €7"]),
                ],
            )
            .await?;
        }
        decision(
            &app,
            &[
                (NIGHT, night(), &["€110"]),
                (compare, revise("compare", &[replace(3, 1, "cab")]), &["€92"]),
                (
                    "Why does the bus work?",
                    json!({"revise":{"decision":"explain","version":"alternative","changes":[]}}),
                    &["€92", "bus €7", "!taxi home €25"],
                ),
                ("Why?", Value::Null, &["€110", "taxi home €25"]),
                (
                    "Why does the bus work?",
                    json!({"follow":{"action":"why"}}),
                    &["€92", "bus €7", "!taxi home €25"],
                ),
                ("Why?", Value::Null, &["€110", "taxi home €25"]),
            ],
        )
        .await?;
        Ok(())
    })
    .await
}

#[laravel::test]
async fn suggest_only_an_adjustment_that_respects_fixed_costs() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let app = setup(&dir).await;
    app.scope(async || -> Result<()> {
        app.travel_to("2027-01-01T14:35:00Z".parse::<laravel::time::Timestamp>()?);
        let _http = client::fake().prevent_stray_requests();
        decision(&app, &[
            ("€55 cinema tickets, €30 babysitter, €25 taxi home. The taxi and babysitter are fixed. Does it fit?",
             json!({"costs":{"action":"combine","items":["cinema tickets","babysitter","taxi home"],"fixed":["taxi","babysitter"]}}),
             &["€110","€45","€10 less","cinema tickets","!get home for"]),
            ("Why?", Value::Null, &["€110","!get home for"]),
        ]).await?;
        decision(&app,&[
            (NIGHT, night(), &["€110"]),
            ("The taxi and babysitter are fixed. What can we spend on cinema tickets?",
             json!({"costs":{"action":"limit","items":["cinema tickets"],"fixed":["taxi","babysitter"]}}),
             &["cinema tickets","€45","€10 less","!€15","!which purchase"]),
            ("Make the tickets €45.",edit(&[replace(1,1,"tickets")]),&["€100"]),
        ]).await?;
        decision(&app,&[
            (NIGHT, night(), &["€110"]),
            ("We need the taxi and the babysitter. What's the most we can spend on tickets?",
             json!({"follow":{"action":"price_limit"}}), &["cinema tickets","€45"]),
        ]).await?;
        decision(&app,&[
            ("€55 cinema tickets, €30 babysitter, €25 taxi home is fixed. Can we afford it?",
             night(), &["€110","!get home for","babysitter","€20"]),
            ("The taxi is actually €26.",json!({"costs":{"action":"replace","items":["taxi"]}}),
             &["€111","!get home for","babysitter","€19"]),
        ]).await?;
        Ok(())
    }).await
}

#[laravel::test]
async fn the_answer_tracks_which_fact_was_asked_about() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let app = setup(&dir).await;
    app.scope(async || -> Result<()> {
        app.travel_to("2027-01-01T14:35:00Z".parse::<laravel::time::Timestamp>()?);
        let _http = client::fake().prevent_stray_requests();
        decision(
            &app,
            &[
                (
                    "How much is the energy bill?",
                    json!({"bill":{"name":"energy","detail":"amount"}}),
                    &["€170", "!forecast", "!Monday", "!paid"],
                ),
                (
                    "When is it due?",
                    json!({"bill":{"name":null,"detail":"due"}}),
                    &["Monday 4 Jan", "!forecast", "!paid"],
                ),
                (
                    "Did the forecast already include it?",
                    json!({"bill":{"name":null,"detail":"forecast"}}),
                    &["Yes", "€170", "once", "!Monday", "!paid"],
                ),
                (
                    "Has it been paid?",
                    json!({"bill":{"name":null,"detail":"payment"}}),
                    &["can’t tell", "paid", "!Yes"],
                ),
            ],
        )
        .await?;
        Ok(())
    })
    .await
}

#[laravel::test]
async fn a_shared_limit_stays_with_both_versions_and_their_adjustments() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let app = setup(&dir).await;
    app.scope(async || -> Result<()> {
        app.travel_to("2027-01-01T14:35:00Z".parse::<laravel::time::Timestamp>()?);
        let _http = client::fake().prevent_stray_requests();
        let limit = "Our limit for the whole evening is €95.";
        let terms = || json!({"terms":{"facts":[]}});
        decision(
            &app,
            &[
                (NIGHT, night(), &["€110"]),
                (limit, terms(), &["€110", "€15 over", "€95", "!€205"]),
                (
                    "How would the €7 bus compare with the cab?",
                    bus(),
                    &["€110", "€92", "€95"],
                ),
                (
                    "The cheaper one plus €6 popcorn.",
                    version("cheaper", &[add(1, "popcorn")]),
                    &["€98", "€3 over", "€95", "!fits"],
                ),
                ("Why?", Value::Null, &["€3 over", "bus €7", "popcorn €6", "!taxi home"]),
                ("Back to the original", Value::Null, &["€110", "€15 over"]),
                (
                    "The taxi and babysitter are fixed. How much for the tickets?",
                    json!({"costs":{"action":"limit","items":["tickets"],"fixed":["taxi","babysitter"]}}),
                    &["€40", "!€45"],
                ),
                (
                    "The tickets are €40.",
                    edit(&[replace(1, 1, "tickets")]),
                    &["€95", "fits", "€45 left"],
                ),
            ],
        )
        .await?;
        decision(
            &app,
            &[
                (limit, terms(), &["€95", "?"]),
                (NIGHT, night(), &["€110", "€15 over"]),
                (
                    "The tickets are €45.",
                    edit(&[replace(1, 1, "tickets")]),
                    &["€100", "€5 over", "!fits"],
                ),
            ],
        )
        .await?;
        decision(
            &app,
            &[
                (
                    "Keep the whole evening under €95. €55 tickets, €30 sitter, €25 taxi home.",
                    terms(),
                    &["€110", "€94.99", "!€205"],
                ),
                (
                    "The tickets are €40.",
                    edit(&[replace(1, 1, "tickets")]),
                    &["€95", "€0.01 over", "!fits"],
                ),
            ],
        )
        .await?;
        Ok(())
    })
    .await
}

#[laravel::test]
async fn a_spoken_choice_needs_clear_evidence_and_survives_a_side_question() -> Result<()> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let dir = tempfile::tempdir()?;
    let app = setup(&dir).await;
    app.scope(async || -> Result<()> {
        app.travel_to("2027-01-01T14:35:00Z".parse::<laravel::time::Timestamp>()?);
        let spoken = "neem de goedkopere en voeg 6 euro voor popcorn toe";
        let _http = client::fake()
            .with(
                "https://api.deepgram.com/v1/listen*",
                client::sequence()
                    .push(transcript("de goedkopere, graag", "goedkopere,"))
                    .push(transcript(spoken, "")),
            )
            .prevent_stray_requests();
        let guest = open(&app).await;
        let mut model = ConversationAgent::fake();
        for intent in [
            night(),
            bus(),
            json!({"bill":{"name":"energy","detail":"amount"}}),
            version("cheaper", &[add(1, "popcorn")]),
        ] {
            model = model.reply(reading(intent));
        }
        let model = model.prevent_stray_prompts();
        let note = json!({"voice":STANDARD.encode([0_u8;3200])});
        for (message, want, avoid) in [
            (json!({"text":NIGHT}), "€110", "€92"),
            (
                json!({"text":"How would the €7 bus compare with the cab?"}),
                "€92",
                "€117",
            ),
            (json!({"text":"How much is the energy bill?"}), "€170", "€110"),
            (note.clone(), "?", "€92"),
            (json!({"text":"Why?"}), "€110", "bus €7"),
            (note, "€98", "€116"),
            (json!({"text":"Why?"}), "bus €7", "taxi home €25"),
        ] {
            let answer = send(&app, &guest, message).await;
            let text = answer["text"].as_str().unwrap();
            assert!(text.contains(want) && !text.contains(avoid), "{text}");
            app.post("/chat/partner").with_session(guest.clone()).await.assert_ok();
        }
        model.assert_prompted_times(4);
        model.assert_prompted(|p| p.text().contains(NIGHT) && !p.text().contains("pick_item"));
        model.assert_prompted(|p| {
            let prompt = p.text();
            let preview = prompt.split_once("Active preview:").unwrap().1;
            preview.contains(spoken)
                && preview.contains("taxi home")
                && preview.contains("bus")
                && !["€110", "€92", "€170", "€25", "€7", "revision", "actor"]
                    .iter()
                    .any(|term| preview.contains(term))
        });
        Ok(())
    })
    .await
}

#[laravel::test]
async fn repricing_one_part_of_a_constrained_plan_keeps_the_other_costs() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let app = setup(&dir).await;
    app.scope(async || -> Result<()> {
        app.travel_to("2027-01-01T14:35:00Z".parse::<laravel::time::Timestamp>()?);
        let _http = client::fake().prevent_stray_requests();
        let terms = || json!({"terms":{"facts":[]}});
        decision(
            &app,
            &[
                (
                    "Keep dinner at or below €65 tonight. Dinner is €60 and a separate taxi is €22.",
                    terms(),
                    &["€82", "€5 under"],
                ),
                ("Dinner is actually €62.", terms(), &["€84", "€3 under", "€56 left"]),
                ("The taxi is €39 now.", terms(), &["€101", "€1 over", "€3 under"]),
                ("Actually €44.", terms(), &["?", "!€44 left"]),
                ("The taxi fare changed to €12.", terms(), &["€74", "€66 left"]),
            ],
        )
        .await?;
        decision(
            &app,
            &[
                (
                    "Dinner is €79. We may have to add €24 for the ride home if it rains.",
                    terms(),
                    &["€103", "€3"],
                ),
                ("Dinner will be €74.", terms(), &["€74", "€98", "€42 left"]),
            ],
        )
        .await?;
        Ok(())
    })
    .await
}

#[laravel::test]
async fn choosing_between_two_quoted_options_supports_the_next_edit() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let app = setup(&dir).await;
    app.scope(async || -> Result<()> {
        app.travel_to("2027-01-01T14:35:00Z".parse::<laravel::time::Timestamp>()?);
        let _http = client::fake().prevent_stray_requests();
        let show = "How about €65 for comedy or €95 for jazz?";
        let options = || json!({"costs":{"action":"compare","items":["comedy","jazz"]}});
        for choice in ["The cheaper one", "The first one", "Option 1"] {
            decision(
                &app,
                &[
                    (show, options(), &["€65", "€95", "!€160"]),
                    (choice, Value::Null, &["€65", "!€95"]),
                    ("And add €6 popcorn.", edit(&[add(1, "popcorn")]), &["€71", "!€101"]),
                    ("Why?", Value::Null, &["comedy €65", "popcorn €6", "!jazz"]),
                    ("Option 2", Value::Null, &["€95", "!€71"]),
                    ("Why?", Value::Null, &["jazz €95", "!popcorn", "!comedy"]),
                ],
            )
            .await?;
        }
        for reading in [version("cheaper", &[add(1, "popcorn")]), edit(&[add(1, "popcorn")])] {
            decision(
                &app,
                &[
                    (show, options(), &["€65", "€95"]),
                    ("The cheaper one plus €6 popcorn.", reading, &["€71", "!€101"]),
                    ("Why?", Value::Null, &["comedy €65", "popcorn €6", "!jazz"]),
                ],
            )
            .await?;
        }
        decision(
            &app,
            &[
                (show, options(), &["€65", "€95"]),
                (
                    "Let's go with jazz.",
                    json!({"pick_item":{"item":2,"reference":"jazz"}}),
                    &["€95"],
                ),
                ("Add €6 for popcorn.", edit(&[add(1, "popcorn")]), &["€101"]),
                ("The first one", Value::Null, &["€65", "!€101"]),
            ],
        )
        .await?;
        Ok(())
    })
    .await
}

#[laravel::test]
async fn asking_about_a_substitute_does_not_discard_the_original() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let app = setup(&dir).await;
    app.scope(async || -> Result<()> {
        app.travel_to("2027-01-01T14:35:00Z".parse::<laravel::time::Timestamp>()?);
        let _http = client::fake().prevent_stray_requests();
        decision(
            &app,
            &[
                (NIGHT, night(), &["€110"]),
                (
                    "What if we take the €7 bus instead of the taxi?",
                    edit(&[remove(3, "taxi"), add(1, "bus")]),
                    &["€110", "€92"],
                ),
                (
                    "Let's do the cheaper one and add €6 for popcorn.",
                    version("cheaper", &[add(1, "popcorn")]),
                    &["€98", "€2 under"],
                ),
                ("Back to the original", Value::Null, &["€110", "!€98"]),
                ("Why?", Value::Null, &["taxi home €25", "!popcorn"]),
            ],
        )
        .await?;
        Ok(())
    })
    .await
}

#[laravel::test]
async fn answering_a_missing_price_applies_the_other_edits_or_none() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let app = setup(&dir).await;
    app.scope(async || -> Result<()> {
        app.travel_to("2027-01-01T14:35:00Z".parse::<laravel::time::Timestamp>()?);
        let _http = client::fake().prevent_stray_requests();
        let pending = || {
            revise(
                "clarify",
                &[
                    remove(3, "taxi"),
                    json!({"op":"add","targets":[],"price":null,"reference":"popcorn"}),
                ],
            )
        };
        for (text, changes, total, detail) in [
            (
                "Popcorn is €6. Drop the babysitter too.",
                vec![add(1, "popcorn"), remove(2, "babysitter")],
                "€61",
                "!babysitter",
            ),
            (
                "Popcorn is €6 and add €3 for tea.",
                vec![add(1, "popcorn"), add(2, "tea")],
                "€94",
                "tea €3",
            ),
        ] {
            decision(
                &app,
                &[
                    (NIGHT, night(), &["€110"]),
                    ("Drop the taxi and add popcorn.", pending(), &["popcorn", "?", "!fits"]),
                    (text, edit(&changes), &[total, "!€91"]),
                    ("Why?", Value::Null, &[total, "popcorn €6", "!taxi home", detail]),
                ],
            )
            .await?;
        }
        decision(
            &app,
            &[
                (NIGHT, night(), &["€110"]),
                ("Drop the taxi and add popcorn.", pending(), &["popcorn", "?"]),
                (
                    "Popcorn is €6. Drop the babysitter too.",
                    edit(&[add(1, "popcorn")]),
                    &["?", "!€91"],
                ),
                ("€8", Value::Null, &["€93"]),
                ("Why?", Value::Null, &["babysitter €30", "popcorn €8", "!taxi home"]),
            ],
        )
        .await?;
        Ok(())
    })
    .await
}

#[laravel::test]
async fn asking_for_an_item_ceiling_is_not_a_reprice_or_a_generic_explanation() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let app = setup(&dir).await;
    app.scope(async || -> Result<()> {
        app.travel_to("2027-01-01T14:35:00Z".parse::<laravel::time::Timestamp>()?);
        let _http = client::fake().prevent_stray_requests();
        let fixed = "The taxi and babysitter are fixed. How much for the tickets?";
        for (text, request) in [
            (fixed, json!({"follow":{"action":"why"}})),
            (fixed, json!({"follow":{"action":"price_limit"}})),
            (fixed, json!({"lookup":{"topic":"spending_room"}})),
            (
                fixed,
                json!({"revise":{"decision":"explain","version":"original","changes":[]}}),
            ),
            (
                fixed,
                json!({"costs":{"action":"limit","items":["cinema tickets"],"fixed":["taxi","babysitter"]}}),
            ),
            (
                "What's the maximum we can pay for the tickets?",
                json!({"follow":{"action":"why"}}),
            ),
        ] {
            for (cap, maximum, reduction) in [(false, "€45", "€10 less"), (true, "€40", "€15 less")] {
                let mut turns = vec![];
                if cap {
                    turns.push((
                        "Our limit for the whole evening is €95.",
                        json!({"terms":{"facts":[]}}),
                        &["€95"][..],
                    ));
                }
                let check = [maximum, reduction, "cinema tickets", "!get home for", "!Lowest balance"];
                turns.extend([
                    (NIGHT, night(), &["€110"][..]),
                    ("How would the €7 bus compare with the cab?", bus(), &["€92"][..]),
                    (
                        "The cheaper one plus €6 popcorn.",
                        version("cheaper", &[add(1, "popcorn")]),
                        &["€98"][..],
                    ),
                    ("Why?", Value::Null, &["bus €7", "popcorn €6"][..]),
                    ("Back to the original", Value::Null, &["€110"][..]),
                    (text, request.clone(), &check[..]),
                    (
                        "Why?",
                        Value::Null,
                        &[
                            "€110",
                            "cinema tickets €55",
                            "taxi home €25",
                            "babysitter €30",
                            "!popcorn",
                        ][..],
                    ),
                ]);
                decision(&app, &turns).await?;
            }
        }
        Ok(())
    })
    .await
}

#[laravel::test]
async fn a_restated_price_is_not_an_extra_even_when_the_model_says_add() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let app = setup(&dir).await;
    app.scope(async || -> Result<()> {
        app.travel_to("2027-01-01T14:35:00Z".parse::<laravel::time::Timestamp>()?);
        let _http = client::fake().prevent_stray_requests();
        let show = "We need to pay €64 for the theatre, €33 to park and €12 booking costs. Could we do that?";
        let correction = "Hang on, parking is €20 and there’s no booking fee after all. Where does that put us?";
        for change in [replace(2, 1, "parking"), add(1, "parking")] {
            decision(
                &app,
                &[
                    (show, list(&["theatre", "park", "booking costs"]), &["€109", "€9 below"]),
                    (
                        correction,
                        edit(&[change, remove(3, "booking fee")]),
                        &["€84", "€56", "!€117"],
                    ),
                ],
            )
            .await?;
        }
        decision(
            &app,
            &[
                (
                    "€42 tickets and €32 sitter. Can we go?",
                    list(&["tickets", "sitter"]),
                    &["€74"],
                ),
                ("The sitter now costs €23.", edit(&[add(1, "sitter")]), &["€65", "!€97"]),
            ],
        )
        .await?;
        let parking = edit(&[add(1, "parking")]);
        decision(
            &app,
            &[
                (
                    "€36 tickets and €18 parking. Can we go?",
                    list(&["tickets", "parking"]),
                    &["€54"],
                ),
                (
                    "Extra parking is €12 for the other car.",
                    parking.clone(),
                    &["€66", "!€48 in total"],
                ),
            ],
        )
        .await?;
        decision(
            &app,
            &[
                (
                    "€39 for the park and €12 lunch. Could we go?",
                    list(&["park", "lunch"]),
                    &["€51"],
                ),
                ("Parking is €20.", parking.clone(), &["€71", "!€32 in total"]),
            ],
        )
        .await?;
        decision(
            &app,
            &[
                (
                    "It’s €30 day parking and €25 night parking. Is that OK?",
                    list(&["day parking", "night parking"]),
                    &["€55"],
                ),
                (
                    "Actually parking is €12.",
                    parking,
                    &["day parking", "night parking", "?", "!€67"],
                ),
                ("Night parking.", Value::Null, &["€42"]),
            ],
        )
        .await?;
        Ok(())
    })
    .await
}
