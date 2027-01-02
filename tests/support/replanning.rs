use super::*;

async fn setup(dir: &tempfile::TempDir) -> Application {
    let app = demo(&format!("sqlite://{}/template.sqlite?mode=rwc", dir.path().display()));
    app.command("migrate").await.assert_successful();
    app
}

fn start(app: &Application) -> Result<Value> {
    app.travel_to("2027-01-02T09:00:00Z".parse::<laravel::time::Timestamp>()?);
    Ok(json!({"chat":{"topic":"final_total"}}))
}

fn outing(from: &str, until: Option<&str>, amount: Option<&str>) -> Value {
    let mut evidence = vec![json!({"field":"time","text":from})];
    if let Some(end) = until {
        evidence.push(json!({"field":"date","text":"Sunday"}));
        evidence.push(json!({"field":"end_time","text":end}));
    }
    json!({"outing":{"day":"2027-01-03","start":from,"end":until,"same_time":false,"name":"class",
        "price":amount.map(|v|json!({"field":"amount","text":v})), "checks":{"uncertain":[],"evidence":evidence}}})
}

#[laravel::test]
async fn recheck_the_new_time_even_when_only_the_start_changes() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let app = setup(&dir).await;
    app.scope(async || -> Result<()> {
        let f = start(&app)?;
        let _http = client::fake().prevent_stray_requests();
        decision(
            &app,
            &[
                (
                    "Could we do the Sunday workshop from 13:15 to 14:15 for €84?",
                    outing("13:15", Some("14:15"), Some("€84")),
                    &["clear", "€84"],
                ),
                (
                    "Keep the price but do it an hour earlier instead?",
                    f.clone(),
                    &["12:15–13:15", "clashes", "€84"],
                ),
            ],
        )
        .await?;
        for reading in [outing("12:30", None, Some("€89")), f.clone()] {
            decision(
                &app,
                &[
                    (
                        "Can we do a pottery class on Sunday from 13:15 to 14:15, €84 total paid today? Check the budget and calendar.",
                        outing("13:15", Some("14:15"), Some("€84")),
                        &["13:15–14:15", "clear", "€84"],
                    ),
                    (
                        "They moved it to 12:30 for an hour and it’s €89 total. Are we still free, and can we afford it?",
                        reading,
                        &["12:30–13:30", "clashes", "€89", "!looks clear", "!€84"],
                    ),
                    (
                        "Could we keep the price but do it an hour later instead?",
                        f.clone(),
                        &["13:30–14:30", "clear", "€89", "!clashes"],
                    ),
                ],
            )
            .await?;
        }
        decision(
            &app,
            &[
                (
                    "Sunday from 12:30 to 13:30, €84 for both. Does that work?",
                    outing("12:30", Some("13:30"), Some("€84")),
                    &["clashes", "€84"],
                ),
                (
                    "They can move it to 13:15 for an hour, but it’s €105 total. Does that fix it?",
                    outing("13:15", None, Some("€105")),
                    &["13:15–14:15", "clear", "€5 below", "!clashes"],
                ),
            ],
        )
        .await?;
        decision(
            &app,
            &[
                (
                    "Can we do a pottery class on Sunday from 13:15 to 14:15?",
                    outing("13:15", Some("14:15"), None),
                    &["clear"],
                ),
                (
                    "They moved it to 12:30. Will we still be free?",
                    f.clone(),
                    &["12:30–13:30", "clashes", "!looks clear"],
                ),
                ("They moved it to 25:30 for an hour.", f.clone(), &["?", "!clear", "!clashes"]),
            ],
        )
        .await?;
        Ok(())
    })
    .await
}

#[laravel::test]
async fn remember_travel_in_each_direction_and_keep_the_deadline() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let app = setup(&dir).await;
    app.scope(async || -> Result<()> {
        let f = start(&app)?;
        let _http = client::fake().prevent_stray_requests();
        decision(
            &app,
            &[
                (
                    "Lunch is 90 minutes on Sunday, any time from noon. It’s 15 minutes getting there and 25 back. Can we be home by 3 pm?",
                    f.clone(),
                    &["15:10", "10 min", "80 min", "!clear"],
                ),
                (
                    "I can get a lift home, so only 10 minutes back. Outbound stays the same. Will it work?",
                    f.clone(),
                    &["13:00–14:55", "25 min"],
                ),
            ],
        )
        .await?;
        decision(
            &app,
            &[
                (
                    "Can we get 90 minutes for a €89 lunch on Sunday between noon and 3 pm?",
                    f.clone(),
                    &["13:00–14:30", "€89"],
                ),
                (
                    "We’ll need 15 minutes to drive there and 20 minutes to park and walk back to the car afterwards. Do we still fit?",
                    f.clone(),
                    &["15:05", "5 min", "€89", "!clear"],
                ),
            ],
        )
        .await?;
        decision(
            &app,
            &[
                (
                    "Can we fit in a one-hour visit on Sunday between noon and 3 pm?",
                    f.clone(),
                    &["13:00–14:00"],
                ),
                (
                    "And 15 minutes there, but I don’t know how long it takes to get home.",
                    f.clone(),
                    &["?", "!clear"],
                ),
            ],
        )
        .await?;
        Ok(())
    })
    .await
}

#[laravel::test]
async fn use_calendar_anchors_and_only_compare_the_days_requested() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let app = setup(&dir).await;
    app.scope(async || -> Result<()> {
        let f = start(&app)?;
        let _http = client::fake().prevent_stray_requests();
        decision(
            &app,
            &[
                ("Are we free on Sunday from twelve to two?", f.clone(), &["clashes", "13:00–15:00"]),
                (
                    "What about the first two hours we’re both free after that brunch? We need to be done by 3 pm.",
                    f.clone(),
                    &["13:00–15:00"],
                ),
            ],
        )
        .await?;
        decision(
            &app,
            &[
                (
                    "When’s the family dinner on Friday?",
                    json!({"dates":{"first":"2027-01-08","last":null,"checks":{"uncertain":[],"evidence":[{"field":"date","text":"Friday"}]}}}),
                    &["19:00–21:00"],
                ),
                (
                    "Could we fit an hour at the gym just before that if we need 20 minutes to get home? What’s the latest we should start?",
                    f.clone(),
                    &["17:40", "18:40", "19:00", "20 minutes"],
                ),
            ],
        )
        .await?;
        decision(
            &app,
            &[(
                "For date night can we do 7 to 9 pm on either Sunday 3 January or Friday 8 January? Which night is clear?",
                f.clone(),
                &["Sunday", "Friday", "19:00–21:00", "clashes", "clear", "!Monday"],
            )],
        )
        .await?;
        Ok(())
    })
    .await
}

#[laravel::test]
async fn checkout_discounts_are_different_from_money_returned_later() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let app = setup(&dir).await;
    app.scope(async || -> Result<()> {
        start(&app)?;
        let _http = client::fake().prevent_stray_requests();
        decision(
            &app,
            &[
                (
                    "The kettle is €118 but a €20 voucher comes off at checkout. Could we buy it today?",
                    json!({"costs":{"action":"combine","items":["kettle","voucher comes off at checkout"]}}),
                    &["€98", "€42 left", "!€138"],
                ),
                (
                    "My mistake. It’s €20 cashback next month, we’d pay full price today. Is that different?",
                    json!({"revise":{"decision":"edit","version":null,"changes":[{"op":"replace","targets":[2],"price":1,"reference":"cashback next month"}]}}),
                    &["€118", "€18 below", "!€138", "!fits."],
                ),
            ],
        )
        .await?;
        decision(
            &app,
            &[
                (
                    "I’d have to put the full €156 for dinner on my card tonight. My sister will send us her €78 after payday. Can we cover it?",
                    purchase_reading("dinner", 15600, "€156"),
                    &["€156", "€56 below", "!fits."],
                ),
                (
                    "What if we split at the restaurant so we only pay our half?",
                    json!({"costs":{"action":"incomplete","items":["our half"]}}),
                    &["€78", "fits", "€62"],
                ),
            ],
        )
        .await?;
        decision(
            &app,
            &[
                (
                    "Can we afford the €78 van hire today?",
                    purchase_reading("van hire", 7800, "€78"),
                    &["€78", "€62"],
                ),
                (
                    "They’ll also block €35 on our debit card until the 26th. Would that leave enough for our bills?",
                    json!({"costs":{"action":"protect","items":["van hire","€35"]}}),
                    &["€113", "€13", "€62", "!€27 left", "!fits."],
                ),
            ],
        )
        .await?;
        decision(
            &app,
            &[
                (
                    "The kettle is €118 but a €20 voucher comes off at checkout. Could we buy it today?",
                    json!({"costs":{"action":"combine","items":["kettle","voucher comes off at checkout"]}}),
                    &["€98", "!€138"],
                ),
                (
                    "No, you need to subtract the voucher. What do we actually pay?",
                    json!({"revise":{"decision":"explain","version":null,"changes":[]}}),
                    &["€98", "!€138"],
                ),
                (
                    "And if delivery is another €7?",
                    json!({"revise":{"decision":"edit","version":null,"changes":[{"op":"add","targets":[],"price":1,"reference":"delivery"}]}}),
                    &["€105", "€5 below", "!€145"],
                ),
            ],
        )
        .await?;
        decision(
            &app,
            &[(
                "The coffee machine is €116. The discount code takes €21 off straight away at checkout. What would we pay now?",
                json!({"costs":{"action":"combine","items":["coffee machine","discount code takes €21 off"]}}),
                &["€95", "!€137"],
            )],
        )
        .await?;
        decision(
            &app,
            &[(
                "The coffee machine costs €116 now. The manufacturer refunds €21 after our next payday. How much leaves our account today?",
                json!({"costs":{"action":"combine","items":["coffee machine","manufacturer refunds after our next payday"]}}),
                &["€116", "€16 below", "!€137"],
            )],
        )
        .await?;
        Ok(())
    })
    .await
}

#[laravel::test]
async fn only_active_prices_count_when_a_quote_changes() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let app = setup(&dir).await;
    app.scope(async || -> Result<()> {
        start(&app)?;
        let _http = client::fake().prevent_stray_requests();
        decision(
            &app,
            &[(
                "Dinner for two is €78.50, sorry, €87.50. Add €9 for parking. Can we swing that today?",
                json!({"costs":{"action":"combine","items":["Dinner for two","parking"]}}),
                &["€96.50", "€43.50", "!€175"],
            )],
        )
        .await?;
        decision(
            &app,
            &[
                (
                    "That sofa delivery quote is €96 all in, including €18 delivery. Can we pay it today?",
                    json!({"costs":{"action":"included","items":["sofa delivery quote","delivery"]}}),
                    &["€96", "€44"],
                ),
                (
                    "Delivery just went up to €25. The sofa price hasn’t changed. What now?",
                    json!({"revise":{"decision":"clarify","version":null,"changes":[{"op":"replace","targets":[],"price":1,"reference":"Delivery"}]}}),
                    &["€103", "€3 below", "!€121"],
                ),
            ],
        )
        .await?;
        decision(
            &app,
            &[(
                "The vet quoted €138, wait, I read the wrong line, it’s €81. Plus €13 for the medicine. How much in total today?",
                json!({"costs":{"action":"combine","items":["vet","medicine"]}}),
                &["€94", "!€232"],
            )],
        )
        .await?;
        decision(
            &app,
            &[
                (
                    "Dinner for two is €78.50, sorry, €87.50. Add €9 for parking. Can we swing that today?",
                    json!({"costs":{"action":"combine","items":["Dinner for two","parking"]}}),
                    &["€96.50"],
                ),
                (
                    "You counted dinner twice. Only use the second price. Is that safe?",
                    json!({"revise":{"decision":"clarify","version":null,"changes":[{"op":"remove","targets":[1,2],"price":null,"reference":"dinner"}]}}),
                    &["€96.50", "dinner", "!sorry €", "!€175"],
                ),
                (
                    "Parking is free after six, so drop it. How much now?",
                    json!({"revise":{"decision":"edit","version":null,"changes":[{"op":"remove","targets":[3],"price":null,"reference":"Parking"}]}}),
                    &["€87.50", "€52.50", "!€166"],
                ),
            ],
        )
        .await?;
        Ok(())
    })
    .await
}

#[laravel::test]
async fn split_payments_and_changes_to_goal_contributions_use_the_forecast() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let app = setup(&dir).await;
    app.scope(async || -> Result<()> {
        start(&app)?;
        let _http = client::fake().prevent_stray_requests();
        decision(
            &app,
            &[(
                "Can we do the furniture in two instalments? €45 today and €70 on the 15th of January. Can we afford both before payday?",
                json!({"costs":{"action":"combine","items":["furniture","furniture"]}}),
                &["€115", "€45", "€70", "15 January", "€15", "!fits."],
            )],
        )
        .await?;
        decision(
            &app,
            &[
                (
                    "How much more do we need for our home deposit?",
                    json!({"lookup":{"topic":"goals"}}),
                    &["€4,800", "€400"],
                ),
                (
                    "Could we put another €100 in each month without changing the other goals or our cushion?",
                    json!({"plan":{"question":{"ask":"follow_up","amount":10000},"checks":{"uncertain":[],"evidence":[{"field":"amount","text":"€100","source":0}]}}}),
                    &["€500", "€100 short", "25 January"],
                ),
                (
                    "And if we cut €100 a month from regular spending, would that cover it?",
                    json!({"plan":{"question":{"ask":"follow_up","amount":10000},"checks":{"uncertain":[],"evidence":[{"field":"amount","text":"€100","source":0}]}}}),
                    &["€500", "€100", "cushion", "!payment due", "!€1,200", "!short"],
                ),
            ],
        )
        .await?;
        decision(
            &app,
            &[
                (
                    "For Porto, how much is the deposit and when do we have to pay it?",
                    json!({"plan":{"question":{"ask":"holiday","name":"Porto"},"checks":{"uncertain":[],"evidence":[]}}}),
                    &["€300", "10 Feb"],
                ),
                (
                    "The agent wants €400 as the deposit instead, same total. What balance will we still owe and when?",
                    json!({"plan":{"question":{"ask":"follow_up","deposit":40000},"checks":{"uncertain":[],"evidence":[{"field":"amount","text":"€400","source":0}]}}}),
                    &["€800", "€400", "30 Apr", "!€900"],
                ),
            ],
        )
        .await?;
        Ok(())
    })
    .await
}

#[laravel::test]
async fn recaps_keep_partner_preferences_and_distinguish_real_payments() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let app = setup(&dir).await;
    app.scope(async || -> Result<()> {
        start(&app)?;
        let _http = client::fake().prevent_stray_requests();
        decision(
            &app,
            &[
                (
                    "Could we afford a €79 floor lamp?",
                    purchase_reading("floor lamp", 7900, "€79"),
                    &["€79"],
                ),
                (
                    "I’d rather wait until payday. Don’t save it yet.",
                    json!({"chat":{"topic":"final_total"}}),
                    &["payday"],
                ),
                (
                    "Did we decide anything about the lamp?",
                    json!({"status":{"name":"lamp"}}),
                    &["floor lamp", "€79", "Ari", "payday", "!Which idea"],
                ),
            ],
        )
        .await?;
        decision(
            &app,
            &[
                (
                    "Two gig tickets together are €110. Can we pay for them today?",
                    purchase_reading("Two gig tickets", 11000, "€110"),
                    &["€110"],
                ),
                (
                    "Sounds good, book them then.",
                    json!({"follow":{"action":"board"}}),
                    &["Nothing"],
                ),
                (
                    "Did you actually pay for them?",
                    json!({"status":{}}),
                    &["didn’t pay", "!Which idea"],
                ),
            ],
        )
        .await?;
        Ok(())
    })
    .await
}

#[laravel::test]
async fn offsets_need_evidence_and_never_erase_a_later_cost() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let app = setup(&dir).await;
    app.scope(async || -> Result<()> {
        start(&app)?;
        let _http = client::fake().prevent_stray_requests();
        let both = || json!({"costs":{"action":"combine","items":["coat","voucher"]}});
        decision(
            &app,
            &[
                (
                    "Museum day costs €106 in total. Can we go?",
                    purchase_reading("Museum day", 10600, "€106"),
                    &["€106", "€6 below"],
                ),
                (
                    "Sam’s staying home. Take off one €12 child ticket. Can we go now?",
                    json!({"costs":{"action":"remove","items":["child ticket"]}}),
                    &["€94", "€46", "!€118"],
                ),
            ],
        )
        .await?;
        decision(
            &app,
            &[(
                "It’s €40 now and €105 on 15 January, the same booking. Can we do both?",
                both(),
                &["€145", "15 January", "€45 below", "€5 over"],
            )],
        )
        .await?;
        for text in [
            "The coat is €118 but the €20 voucher expired at checkout. Could we buy it?",
            "The coat is €118 and the €20 voucher hasn't been applied. Would it fit?",
            "The coat is €118. We might get €20 off. Is it safe?",
            "A €118 coat, €20 cashback and €7 shipping. Can we pay for it?",
        ] {
            decision(&app, &[(text, both(), &["leaves your account", "!€98", "!€138", "!fits."])]).await?;
        }
        decision(
            &app,
            &[(
                "We would pay €98 after the €20 discount at checkout. Does that fit?",
                both(),
                &["€98", "€42", "!€78"],
            )],
        )
        .await?;
        decision(
            &app,
            &[
                ("The coat is €118 with €20 off. Can we buy it?", both(), &["€98", "!€138"]),
                (
                    "And if delivery is another €7?",
                    json!({"revise":{"decision":"edit","version":null,"changes":[{"op":"add","targets":[],"price":1,"reference":"delivery"}]}}),
                    &["€105", "€5 below"],
                ),
                (
                    "Actually it’s €20 cashback after payday. Keep delivery.",
                    both(),
                    &["€125", "€25 below", "!€105"],
                ),
            ],
        )
        .await?;
        decision(
            &app,
            &[(
                "They'll charge €158 and also block €35 on our card until the 26th. Is that safe?",
                both(),
                &["€193", "€93", "€18 over", "!fits."],
            )],
        )
        .await?;
        decision(
            &app,
            &[(
                "Dinner is €89. Sorry, I forgot €15 for parking. Can we afford both?",
                json!({"costs":{"action":"combine","items":["dinner","parking"]}}),
                &["€104", "€4 below", "!fits."],
            )],
        )
        .await?;
        Ok(())
    })
    .await
}

#[laravel::test]
async fn changing_when_money_comes_back_updates_the_cash_check() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let app = setup(&dir).await;
    app.scope(async || -> Result<()> {
        start(&app)?;
        let _http = client::fake().prevent_stray_requests();
        let ambiguous = json!({"plan":{"question":{"ask":"afford","name":"coat"},"checks":{"uncertain":["amount"],"evidence":[{"field":"amount","text":"€24"},{"field":"amount","text":"€119"}]}}});
        for first in ["The shop can knock €24 off a €119 coat at the till. Is it safe to buy?", "They take €24 off the €119 coat today. Can I buy it?"] {
            decision(&app,&[
                (first,ambiguous.clone(),&["€95","€45","!€143"]),
                ("My mistake. We pay the full price today and only get €24 back in February.",json!({"plan":{"question":{"ask":"refund","amount":2400},"checks":{"uncertain":[],"evidence":[{"field":"amount","text":"€24"}]}}}), &["€119","€19 below","!fits."]),
                ("Please record the €24 refund we got.",json!({"plan":{"question":{"ask":"refund","amount":2400},"checks":{"uncertain":[],"evidence":[{"field":"amount","text":"€24"}]}}}), &["board","!€119"]),
            ]).await?;
        }
        decision(&app,&[("We get €24 off if we spend €119, will we qualify?", ambiguous, &["?","!€95","!fits"])]).await?;
        Ok(())
    }).await
}

#[laravel::test]
async fn shifting_time_and_revising_the_price_rechecks_the_current_slot() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let app = setup(&dir).await;
    app.scope(async || -> Result<()> {
        let f = start(&app)?;
        let _http = client::fake().prevent_stray_requests();
        for change in [outing("13:30", None, None), f.clone()] {
            decision(
                &app,
                &[
                    (
                        "Can we go skating on Sunday from 12:45 to 13:45 if tickets are €83 altogether?",
                        outing("12:45", Some("13:45"), Some("€83")),
                        &["clash", "€83"],
                    ),
                    (
                        "Keep the hour but start at 13:30. Same price.",
                        change,
                        &["13:30–14:30", "€83", "clear"],
                    ),
                    (
                        "They just changed the total to €102. Keep the later slot.",
                        json!({"plan":{"question":{"ask":"follow_up","amount":10200},"checks":{"uncertain":[],"evidence":[{"field":"amount","text":"€102"}]}}}),
                        &["13:30–14:30", "€102", "€2 below", "!12:45"],
                    ),
                    (
                        "The price changed to €106. Same time.",
                        json!({"plan":{"question":{"ask":"follow_up","amount":10600},"checks":{"uncertain":[],"evidence":[{"field":"amount","text":"€106"}]}}}),
                        &["13:30–14:30", "€106", "€6 below", "!12:45"],
                    ),
                ],
            )
            .await?;
        }
        Ok(())
    })
    .await
}

#[laravel::test]
async fn a_door_to_door_window_keeps_each_leg_when_the_drive_changes() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let app = setup(&dir).await;
    app.scope(async || -> Result<()> {
        let f = start(&app)?;
        let _http = client::fake().prevent_stray_requests();
        decision(
            &app,
            &[
                (
                    "We have 13:00 to 15:00 Sunday, door to door. Could we do an 80 minute workshop with 25 minutes there and 20 back?",
                    outing("13:00", Some("15:00"), None),
                    &["125", "5 min", "!clear"],
                ),
                (
                    "It’s actually only 15 minutes going there. The way back is still 20.",
                    f.clone(),
                    &["13:00–14:55", "115", "clear", "5 min before 15:00"],
                ),
                (
                    "The drive back is now 28 minutes. Still enough time?",
                    f.clone(),
                    &["123", "15:03", "!clear"],
                ),
            ],
        )
        .await?;
        Ok(())
    })
    .await
}

#[laravel::test]
async fn asking_about_an_extra_does_not_confirm_it() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let app = setup(&dir).await;
    app.scope(async || -> Result<()> {
        let f = start(&app)?;
        let _http = client::fake().prevent_stray_requests();
        for (answer, expected) in [
            ("Parking is extra.", &["€103", "€3", "!fits."][..]),
            ("Parking is already included.", &["€79", "€61", "!€103"]),
        ] {
            decision(
                &app,
                &[
                    (
                        "Dinner is €79 and the receipt mentions €24 for parking. I cannot tell whether that is included.",
                        f.clone(),
                        &["€79", "€103", "?"],
                    ),
                    ("I’m not sure if parking is extra.", f.clone(), &["€79", "€103", "?"]),
                    ("Is it extra or included?", f.clone(), &["€79", "€103", "?"]),
                    (answer, f.clone(), expected),
                ],
            )
            .await?;
        }
        for (answer, expected) in [
            ("I checked. Parking is already included. What does that leave us this month?", &["€79", "€61", "!€140", "!€93"][..]),
            ("Parking is extra. What does that leave us?", &["€93", "€47", "!€140"]),
            ("It's included in the price. What's left?", &["€79", "€61", "!€140"]),
        ] {
            decision(
                &app,
                &[
                    (
                        "The quote says €79 for dinner and mentions €14 for parking. I'm not sure whether parking is included.",
                        json!({"costs":{"action":"included","items":["dinner","parking"]}}),
                        &["€79", "€93", "?"],
                    ),
                    (answer, json!({"lookup":{"topic":"spending_room"}}), expected),
                ],
            )
            .await?;
        }
        Ok(())
    })
    .await
}

#[laravel::test]
async fn a_voice_quote_only_needs_the_unheard_part_confirmed() -> Result<()> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let dir = tempfile::tempdir()?;
    let app = setup(&dir).await;
    app.scope(async || -> Result<()> {
        start(&app)?;
        let _http = client::fake()
            .with(
                "https://api.deepgram.com/v1/listen*",
                client::sequence()
                    .push(transcript(
                        "dinner is 119 euros sorry wrong menu it's 79 euros plus 14 euros to park can we afford that tonight",
                        "plus",
                    ))
                    .push(transcript(
                        "de kast kost 89 euro en de bezorging 15 euro kunnen we dat vandaag betalen",
                        "89",
                    ))
                    .push(transcript("de bezorging kost maar 8 euro past het nu wel", "")),
            )
            .prevent_stray_requests();
        let reading = |intent| Participation {
            language: None,
            also: None,
            moment: Moment::Answer,
            source: 0,
            request: Some(serde_json::from_value(intent).unwrap()),
        };
        let _model = ConversationAgent::fake()
            .reply(reading(json!({"costs":{"action":"combine","items":["dinner","park"]}})))
            .reply(reading(json!({"costs":{"action":"add","items":["parking"]}})))
            .reply(reading(json!({"revise":{"decision":"edit","version":null,"changes":[{"op":"add","targets":[],"price":1,"reference":"parking"}]}})))
            .reply(reading(json!({"costs":{"action":"included","items":["parking"]}})))
            .reply(Participation {
                language: Some(app::household::intake::conversation::Language::Dutch),
                ..reading(json!({"costs":{"action":"combine","items":["de kast","de bezorging"]}}))
            })
            .reply(reading(
                json!({"revise":{"decision":"edit","version":null,"changes":[{"op":"replace","targets":[1],"price":1,"reference":"de bezorging"}]}}),
            ))
            .reply(reading(purchase_reading("kast", 8900, "€89")))
            .prevent_stray_prompts();
        let note = json!({"voice":STANDARD.encode([0_u8;3200])});
        let guest = open(&app).await;
        let before = app.get("/plan/household").with_session(guest.clone()).await;
        before.assert_ok();
        let reply = send(&app, &guest, note.clone()).await;
        let text = reply["text"].as_str().unwrap();
        assert!(
            text.contains("€93")
                && text.contains("€14")
                && text.contains('?')
                && !text.contains("fits")
                && !text.contains("€119")
                && reply["buttons"].as_array().unwrap().is_empty(),
            "{reply}"
        );
        let price = send(
            &app,
            &guest,
            json!({"text":"Yes, the parking is extra. Can we afford it?", "reply_to":reply["id"]}),
        )
        .await;
        let text = price["text"].as_str().unwrap();
        assert!(text.contains("€93") && text.contains("€47") && !text.contains("€119"), "{price}");
        for (answer, total, left) in [
            ("Yes", "€93", "€47"),
            ("No", "€79", "€61"),
            ("Yes, the €14 parking is extra.", "€93", "€47"),
            ("No, the €14 parking is already included.", "€79", "€61"),
        ] {
            let check = send(&app, &guest, json!({"text":answer, "reply_to":reply["id"]})).await;
            let text = check["text"].as_str().unwrap();
            assert!(text.contains(total) && text.contains(left) && !text.contains("€119"), "{check}");
        }
        let after = app.get("/plan/household").with_session(guest.clone()).await;
        after.assert_ok();
        for key in ["available","ledger","options","reviews","expenses","history"] { assert_eq!(before.json()[key],after.json()[key],"{key} changed"); }
        let other = open(&app).await;
        for (msg, want, skip) in [(note.clone(), "€15", "€104"), (note, "€8", "€15")] {
            let reply = send(&app, &other, msg).await;
            let text = reply["text"].as_str().unwrap();
            assert!(
                text.contains("de kast")
                    && !text.contains("de de ")
                    && text.contains('?')
                    && text.contains(want)
                    && !text.contains(skip)
                    && !text.contains("fits")
                    && !text.contains("past."),
                "{reply}"
            );
        }
        let reply = send(&app, &other, json!({"text":"De kast kost €89."})).await;
        assert!(reply["text"].as_str().unwrap().contains("€97"), "{reply}");
        Ok(())
    })
    .await
}

#[laravel::test]
async fn a_spelled_out_currency_does_not_turn_an_edit_into_a_topic_name() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let app = setup(&dir).await;
    app.scope(async || -> Result<()> {
        start(&app)?;
        let _http = client::fake().prevent_stray_requests();
        decision(
            &app,
            &[
                (
                    "can we afford a bike for 82 euros today",
                    purchase_reading("bike", 8200, "82 euros"),
                    &["€82"],
                ),
                (
                    "different topic what about a blender for 46 euros",
                    purchase_reading("blender", 4600, "46 euros"),
                    &["€46"],
                ),
                (
                    "back to the bike can we add 25 euros for a lock and still be safe",
                    json!({"costs":{"action":"add","items":["lock"]}}),
                    &["bike", "€107", "€7 below", "!€71"],
                ),
            ],
        )
        .await?;
        Ok(())
    })
    .await
}

#[laravel::test]
async fn distinguish_a_hold_from_spending_in_either_order() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let app = setup(&dir).await;
    app.scope(async || -> Result<()> {
        start(&app)?;
        let _http = client::fake().prevent_stray_requests();
        for message in [
            "The van costs €78 with a temporary hold of €35. Will that leave enough?",
            "The temporary hold is €35 and the van costs €78. Is it safe?",
            "There's a €35 card hold and a €78 rental fee. Room for both?",
            "It’s €78 to rent the van and a €35 card hold until Friday. Can we cover both?",
        ] {
            let request = json!({"costs":{"action":"combine","items":[]}});
            decision(
                &app,
                &[(
                    message,
                    request,
                    &["€113", "€13 below", "€35 hold", "€62", "!€27 this month"],
                )],
            )
            .await?;
        }
        Ok(())
    })
    .await
}

#[laravel::test]
async fn revisiting_a_cheaper_trip_names_the_goal_date_it_recovers() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let app = setup(&dir).await;
    app.scope(async || -> Result<()> {
        start(&app)?;
        let _http = client::fake().prevent_stray_requests();
        decision(
            &app,
            &[
                (
                    "Can we afford Porto?",
                    json!({"plan":{"question":{"ask":"holiday","name":"Porto"},"checks":{"uncertain":[],"evidence":[]}}}),
                    &["€1,200"],
                ),
                (
                    "What if it’s €1,500 instead?",
                    json!({"plan":{"question":{"ask":"follow_up","amount":150000},"checks":{"uncertain":[],"evidence":[{"field":"amount","text":"€1,500"}]}}}),
                    &["25 Jul", "car"],
                ),
                (
                    "Use the cheaper quote again. Does the car still happen in June?",
                    json!({"follow":{"action":"cheaper"}}),
                    &["€1,200", "25 Jun", "car", "€300", "!25 Jul"],
                ),
            ],
        )
        .await?;
        Ok(())
    })
    .await
}

#[laravel::test]
async fn give_one_remaining_balance_and_the_next_payday() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let app = setup(&dir).await;
    app.scope(async || -> Result<()> {
        start(&app)?;
        let _http = client::fake().prevent_stray_requests();
        let reading = |intent, also| Participation {
            moment: Moment::Answer,
            source: 0,
            language: None,
            request: Some(serde_json::from_value(intent).unwrap()),
            also,
        };
        let questions = Some(vec![Lookup::SpendingRoom, Lookup::Payday]);
        let _model = ConversationAgent::fake()
            .reply(reading(purchase_reading("lamp", 9500, "€95"), questions.clone()))
            .reply(reading(json!({"costs":{"action":"included","items":["lamp","shipping"]}}), None))
            .reply(reading(json!({"costs":{"action":"included","items":["shipping"]}}), questions))
            .prevent_stray_prompts();
        let guest = open(&app).await;
        let reply = send(
            &app,
            &guest,
            json!({"text":"That €95 lamp, can I get it today? How much does that leave this month, and when do we next get paid?"}),
        )
        .await;
        let text = reply["text"].as_str().unwrap();
        assert!(
            text.contains("€45") && text.contains("25 January") && !text.contains("€140"),
            "{reply}"
        );
        let other = open(&app).await;
        send(&app, &other, json!({"text":"The lamp is €95. There is €4 shipping but I'm not sure whether it's included."})).await;
        let reply = send(&app, &other, json!({"text":"Shipping is already included. What does that leave us, and when is payday?"})).await;
        let text = reply["text"].as_str().unwrap();
        assert!(text.contains("€45") && text.contains("25 January") && !text.contains("€140"), "{reply}");
        Ok(())
    })
    .await
}

#[laravel::test]
async fn move_a_calendar_check_without_rescheduling_anything() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let app = setup(&dir).await;
    app.scope(async || -> Result<()> {
        start(&app)?;
        let _http = client::fake().prevent_stray_requests();
        for change in [
            "Could you move that check to 14:15, for the same length?",
            "Can we do 14:15 instead for the same duration?",
            "I want to start at 14:15 instead. Is that free?",
        ] {
            decision(
                &app,
                &[
                    (
                        "Is Sunday from 12:15 to 13:15 free for a lesson?",
                        outing("12:15", Some("13:15"), None),
                        &["clash", "Sunday"],
                    ),
                    (
                        change,
                        outing("14:15", None, None),
                        &["14:15–15:15", "clear", "Sunday", "!moved"],
                    ),
                    (
                        "If we pay €91 for that lesson today, does it fit?",
                        purchase_reading("lesson", 9100, "€91"),
                        &["€91", "€49", "!12:15", "!booked"],
                    ),
                ],
            )
            .await?;
        }
        Ok(())
    })
    .await
}

#[laravel::test]
async fn reprice_one_dated_instalment_and_keep_the_rest() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let app = setup(&dir).await;
    app.scope(async || -> Result<()> {
        let f = start(&app)?;
        let _http = client::fake().prevent_stray_requests();
        let initial = "The bike shop wants €79 today and another €26 on January 18 for the repair. Is there enough before payday?";
        for text in [
            "They’ll take €16 on January 18 instead. The money due today is still €79. Does that work?",
            "On 18 Jan it’s €16 instead. Keep today’s payment.",
            "The payment on 18 January changed to €16. How does it look?",
            "Keep €79 today, but we’d pay €16 on the 18th of January instead.",
        ] {
            let change = json!({"plan":{"question":{"ask":"follow_up","amount":1600},"checks":{"uncertain":[],"evidence":[{"field":"amount","text":"€16"}]}}});
            decision(
                &app,
                &[
                    (initial, f.clone(), &["€105", "€5 below", "18 January"]),
                    (text, change, &["€95", "18 January", "€16", "€79", "€5 above", "!€26", "!€105"]),
                    (
                        "Change the 18 January payment to €25 instead.",
                        f.clone(),
                        &["€104", "€4 below", "!€26", "!€16"],
                    ),
                    ("The next payment is €8 instead.", f.clone(), &["?", "!fits"]),
                ],
            )
            .await?;
        }
        Ok(())
    })
    .await
}

#[laravel::test]
async fn the_other_question_rechecks_the_lookup_without_losing_the_offer() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let app = setup(&dir).await;
    app.scope(async || -> Result<()> {
        let terms = start(&app)?;
        let _http = client::fake().prevent_stray_requests();
        let model = ConversationAgent::fake()
            .reply(Participation {
                moment: Moment::Answer,
                source: 0,
                language: None,
                request: Some(serde_json::from_value(terms.clone())?),
                also: Some(vec![Lookup::Payday]),
            })
            .reply(Participation {
                moment: Moment::Continue,
                source: 0,
                language: None,
                request: Some(serde_json::from_value(terms)?),
                also: None,
            })
            .prevent_stray_prompts();
        let guest = open(&app).await;
        for (text, want) in [
            (
                "Our dinner limit is €75. The whole meal is €88. Is that within our limit? And when do we next get paid?",
                "€13 over",
            ),
            ("And the other question?", "25 January"),
            ("Okay, they've offered €69 for the meal instead. How far under are we?", "€6 under"),
        ] {
            let reply = send(&app, &guest, json!({"text":text})).await;
            assert!(reply["text"].as_str().unwrap().contains(want), "{reply}");
        }
        model.assert_prompted(|p| p.text().contains("How far under are we?"));
        Ok(())
    })
    .await
}

#[laravel::test]
async fn show_the_gap_once_when_our_limit_matches_safe_cash() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let app = setup(&dir).await;
    app.scope(async || -> Result<()> {
        let terms = start(&app)?;
        let _http = client::fake().prevent_stray_requests();
        decision(
            &app,
            &[(
                "Is the zoo under €100 today for two adults at €34 each, three children at €11 each and a €4 fee?",
                terms,
                &["€105", "€5 over", "Today", "!€105 is €5 over what"],
            )],
        )
        .await?;
        Ok(())
    })
    .await
}
