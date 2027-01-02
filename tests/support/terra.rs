//! The 20 context and 16 multi-edit trials, through both speakers and the actual planner.
use super::*;
use app::household::intake::conversation::Language;

fn revise(decision: &str, changes: &[Value]) -> Value {
    json!({"revise":{"decision":decision, "changes":changes}})
}
fn remove(item: usize, reference: &str) -> Value {
    json!({"op":"remove","targets":[item],"price":null,"reference":reference})
}
fn replace(item: usize, price: usize, reference: &str) -> Value {
    json!({"op":"replace","targets":[item],"price":price,"reference":reference})
}
fn add(price: usize, name: &str) -> Value {
    json!({"op":"add","targets":[],"price":price,"reference":name})
}
fn edit(changes: &[Value]) -> Value {
    revise("edit", changes)
}
fn list(labels: &[&str]) -> Value {
    json!({"costs":{"action":"combine","items":labels}})
}

const NIGHT: &str = "€55 cinema tickets, €30 babysitter, €25 taxi home. Can we afford it?";
const RIDES: &str = "€15 outbound taxi, €20 return taxi, €30 babysitter. Does it fit?";
const TRIP: &str = "€65 hotel, €20 train tickets, €10 museum. Can we afford it?";
const CINEMA: &str = "€55 cinema, €30 babysitter, €25 taxi home. Can we afford it?";

fn night() -> Value {
    list(&["cinema tickets", "babysitter", "taxi home"])
}

type Turn<'a> = (&'a str, Option<Language>, &'a Value, &'a [&'a str]);

pub(super) struct Suite<'a> {
    app: &'a Application,
    live: bool,
    cases: usize,
    failed: Vec<usize>,
}

impl<'a> Suite<'a> {
    pub(super) fn new(app: &'a Application, live: bool) -> Self {
        Self {
            app,
            live,
            cases: 0,
            failed: Vec::new(),
        }
    }

    pub(super) fn check(&self) {
        assert_eq!(self.cases, 42 + 20 + 16);
        assert!(
            self.failed.is_empty(),
            "failed conversations out of {}: {:?}",
            self.cases,
            self.failed
        );
    }

    pub(super) async fn run(&mut self, run: &str, steps: &[Turn<'_>]) -> Result<()> {
        let app = self.app;
        let guest = open(app).await;
        let before = app.get("/plan/household").with_session(guest.clone()).await;
        before.assert_ok();
        self.cases += 1;
        let swapped = run == "swapped";
        for (i, &(text, language, intent, expected)) in steps.iter().enumerate() {
            if i > 0 || swapped {
                app.post("/chat/partner").with_session(guest.clone()).await.assert_ok();
            }
            let model = if self.live {
                None
            } else {
                let mut fake = ConversationAgent::fake();
                if !intent.is_null() || language.is_none() {
                    fake = fake.reply(Participation {
                        language,
                        moment: if intent.is_null() {
                            Moment::Quiet
                        } else {
                            Moment::Answer
                        },
                        source: 0,
                        also: if swapped && !intent["bill"].is_null() {
                            Some(vec![Lookup::Bills])
                        } else {
                            (swapped
                                && (intent["follow"]["action"] == "per_person_limit"
                                    || !intent["outing"]["price"].is_null()))
                            .then_some(vec![Lookup::SpendingRoom])
                        },
                        request: (!intent.is_null())
                            .then(|| serde_json::from_value(intent.clone()))
                            .transpose()?,
                    });
                }
                Some(fake.prevent_stray_prompts())
            };
            let answer = send(app, &guest, json!({"text":text})).await;
            assert_eq!(answer["slot"], if (i % 2 == 0) ^ swapped { "a" } else { "b" });
            let reply = answer["text"].as_str().unwrap();
            let missing: Vec<_> = expected
                .iter()
                .filter(|word| match word.strip_prefix('!') {
                    Some(excluded) => reply.contains(excluded),
                    None => !reply.contains(**word),
                })
                .collect();
            if self.live {
                println!(
                    "{}",
                    json!({"case":self.cases,"variant":run,"turn":i+1,"text":text,"slot":answer["slot"],"reply":reply,"missing":missing})
                );
                if !missing.is_empty() && self.failed.last() != Some(&self.cases) {
                    self.failed.push(self.cases);
                }
            } else {
                assert!(missing.is_empty(), "{run} · {text} → {reply} (expected {missing:?})");
                if !intent["together"].is_null() {
                    model
                        .unwrap()
                        .assert_prompted(|p| p.text().contains("One purchase already has a verified price"));
                }
            }
            let after = app.get("/plan/household").with_session(guest.clone()).await;
            after.assert_ok();
            for key in ["available", "ledger", "options", "reviews", "expenses", "history"] {
                assert_eq!(before.json()[key], after.json()[key], "{text} changed {key}");
            }
        }
        app.delete("/plan/session").with_session(guest).await.assert_ok();
        app.travel(61.seconds());
        Ok(())
    }

    pub(super) async fn decision(&mut self, steps: &[(&str, Value, &[&str])]) -> Result<()> {
        let turns = steps
            .iter()
            .map(|(text, intent, checks)| (*text, None, intent, *checks))
            .collect::<Vec<_>>();
        self.run("edits", &turns).await
    }

    pub(super) async fn revisions(&mut self) -> Result<()> {
        let cinema = || list(&["cinema", "babysitter", "taxi home"]);
        let stay = "€65 hotel, €20 train tickets, €10 luggage storage. Does it fit?";
        let hotel = || list(&["hotel", "train tickets", "luggage storage"]);
        let gig = "€40 concert tickets, €50 hotel, €10 parking. Does it fit?";
        let tickets = || list(&["concert tickets", "hotel", "parking"]);
        for (start, items, text, change, total, detail) in [
            (
                CINEMA,
                cinema(),
                "Drop the ride home.",
                remove(3, "ride home"),
                "€85",
                "!taxi home",
            ),
            (
                CINEMA,
                cinema(),
                "Mum can watch the kids for free. Take that cost out.",
                remove(2, "watch the kids"),
                "€80",
                "!babysitter",
            ),
            (
                CINEMA,
                cinema(),
                "De oppas kost toch €35.",
                replace(2, 1, "oppas"),
                "€115",
                "babysitter €35",
            ),
            (
                CINEMA,
                cinema(),
                "Los die rit terug uit.",
                remove(3, "rit terug"),
                "€85",
                "!taxi home",
            ),
            (
                stay,
                hotel(),
                "The place we’re sleeping is €95 now.",
                replace(1, 1, "place we’re sleeping"),
                "€125",
                "hotel €95",
            ),
            (
                gig,
                tickets(),
                "We’re taking the train. Scrap the charge for leaving the car there.",
                remove(3, "charge for leaving the car there"),
                "€90",
                "!parking",
            ),
            (
                "€20 pizza, €5 soft drinks, €3 delivery. Does it fit?",
                list(&["pizza", "soft drinks", "delivery"]),
                "We’ll collect it ourselves. Take that fee off.",
                remove(3, "collect it ourselves"),
                "€25",
                "!delivery",
            ),
            (
                "€30 school lunches, €50 football boots, €20 bus pass. Does it fit?",
                list(&["school lunches", "football boots", "bus pass"]),
                "Maak die skoene €45.",
                replace(2, 1, "skoene"),
                "€95",
                "football boots €45",
            ),
            (
                CINEMA,
                cinema(),
                "Actually the babysitter is €35.",
                replace(2, 1, "babysitter"),
                "€115",
                "babysitter €35",
            ),
            (
                gig,
                tickets(),
                "Take parking off.",
                remove(3, "parking"),
                "€90",
                "!parking",
            ),
            (
                stay,
                hotel(),
                "Make the hotel €95.",
                replace(1, 1, "hotel"),
                "€125",
                "hotel €95",
            ),
            (
                CINEMA,
                cinema(),
                "No taxi home after all.",
                remove(3, "taxi home"),
                "€85",
                "!taxi home",
            ),
            (
                CINEMA,
                cinema(),
                "And €5 for popcorn on top.",
                add(1, "popcorn"),
                "€115",
                "popcorn €5",
            ),
            (
                stay,
                hotel(),
                "Voeg ook €10 voor ontbijt toe.",
                add(1, "ontbijt"),
                "€105",
                "ontbijt €10",
            ),
        ] {
            self.decision(&[
                (start, items, &["€"]),
                (text, edit(&[change]), &[total]),
                ("Why?", Value::Null, &[total, detail]),
            ])
            .await?;
        }
        let clarify = |op, targets: &[usize], price: Option<usize>, reference| {
            revise(
                "clarify",
                &[json!({"op":op,"targets":targets,"price":price,"reference":reference})],
            )
        };
        for (start, items, text, request, first, second, reply, total) in [
            (
                "€15 outbound taxi, €25 return taxi, €55 cinema. Does it fit?",
                list(&["outbound taxi", "return taxi", "cinema"]),
                "The taxi will be €20 instead.",
                clarify("replace", &[1, 2], Some(1), "taxi"),
                "outbound taxi",
                "return taxi",
                "The second one",
                "€90",
            ),
            (
                "€20 train tickets, €40 concert tickets, €50 hotel. Does it fit?",
                list(&["train tickets", "concert tickets", "hotel"]),
                "Take the tickets off.",
                clarify("remove", &[1, 2], None, "tickets"),
                "train tickets",
                "concert tickets",
                "train tickets",
                "€90",
            ),
            (
                CINEMA,
                cinema(),
                "Make that €35.",
                clarify("replace", &[1, 2, 3], Some(1), "that"),
                "cinema",
                "babysitter",
                "babysitter",
                "€115",
            ),
            (
                "€10 bus home, €25 taxi home, €55 cinema. Does it fit?",
                list(&["bus home", "taxi home", "cinema"]),
                "Drop the ride home.",
                clarify("remove", &[1, 2], None, "ride home"),
                "bus home",
                "taxi home",
                "taxi home",
                "€65",
            ),
        ] {
            self.decision(&[
                (start, items, &["€"]),
                (text, request, &[first, second, "?", "!fits"]),
                (reply, Value::Null, &[total]),
            ])
            .await?;
        }
        for (start, items, text, total) in [
            (CINEMA, cinema(), "Thanks, that works.", "€110"),
            (gig, tickets(), "Sounds good. Don’t change anything yet.", "€100"),
        ] {
            self.decision(&[
                (start, items, &[total]),
                (text, revise("leave", &[]), &["!fits", "!?"]),
                ("Why?", Value::Null, &[total]),
            ])
            .await?;
        }
        let rides = || list(&["outbound taxi", "return taxi", "babysitter"]);
        let trip = || list(&["hotel", "train tickets", "museum"]);
        for (start, items, text, changes, total, first, second) in [
            (
                NIGHT,
                night(),
                "Leave out the ride back and make the sitter €35.",
                vec![remove(3, "ride back"), replace(2, 1, "sitter")],
                "€90",
                "babysitter €35",
                "!taxi home",
            ),
            (
                NIGHT,
                night(),
                "A lift back is €18 now. Add €6 for popcorn too.",
                vec![replace(3, 1, "lift back"), add(2, "popcorn")],
                "€109",
                "taxi home €18",
                "popcorn €6",
            ),
            (
                NIGHT,
                night(),
                "Let’s swap the cab for a €7 bus ticket.",
                vec![remove(3, "cab"), add(1, "bus ticket")],
                "€92",
                "bus ticket €7",
                "!taxi home",
            ),
            (
                NIGHT,
                night(),
                "Make the sitter €28 and the movie tickets €50.",
                vec![replace(2, 1, "sitter"), replace(1, 2, "movie tickets")],
                "€103",
                "babysitter €28",
                "cinema tickets €50",
            ),
            (
                NIGHT,
                night(),
                "Neem de trein voor €8 in plaats van de taxi en maak de oppas €32.",
                vec![remove(3, "taxi"), add(1, "trein"), replace(2, 2, "oppas")],
                "€95",
                "trein €8",
                "babysitter €32",
            ),
            (
                NIGHT,
                night(),
                "Los die oppasser uit en maak die rit huis toe €18.",
                vec![remove(2, "oppasser"), replace(3, 1, "rit huis toe")],
                "€73",
                "taxi home €18",
                "!babysitter",
            ),
            (
                RIDES,
                rides(),
                "Getting there is now €12 and getting back is €18.",
                vec![replace(1, 1, "Getting there"), replace(2, 2, "getting back")],
                "€60",
                "outbound taxi €12",
                "return taxi €18",
            ),
            (
                TRIP,
                trip(),
                "Skip the museum and add €12 for lunch.",
                vec![remove(3, "museum"), add(1, "lunch")],
                "€97",
                "lunch €12",
                "!museum",
            ),
            (
                NIGHT,
                night(),
                "Change the last price to €15.",
                vec![replace(3, 1, "last price")],
                "€100",
                "taxi home €15",
                "babysitter €30",
            ),
        ] {
            self.decision(&[
                (start, items, &["€"]),
                (text, edit(&changes), &[total]),
                ("Why?", Value::Null, &[total, first, second]),
            ])
            .await?;
        }
        self.decision(&[
            (RIDES, rides(), &["€65"]),
            (
                "The cab is €14 and the sitter is €33.",
                revise(
                    "clarify",
                    &[
                        json!({"op":"replace","targets":[1,2],"price":1,"reference":"cab"}),
                        replace(3, 2, "sitter"),
                    ],
                ),
                &["outbound taxi", "return taxi", "?", "!fits"],
            ),
            (
                "The one home",
                json!({"pick_item":{"item":2,"reference":"one home"}}),
                &["€62"],
            ),
            (
                "Why?",
                Value::Null,
                &["outbound taxi €15", "return taxi €14", "babysitter €33"],
            ),
        ])
        .await?;
        self.decision(&[
            (TRIP, trip(), &["€95"]),
            (
                "Add breakfast as well and skip the museum.",
                revise(
                    "clarify",
                    &[
                        json!({"op":"add","targets":[],"price":null,"reference":"breakfast"}),
                        remove(3, "museum"),
                    ],
                ),
                &["breakfast", "?", "!fits"],
            ),
            ("€9", Value::Null, &["€94"]),
            ("Why?", Value::Null, &["breakfast €9", "!museum"]),
        ])
        .await?;
        self.decision(&[
            (NIGHT, night(), &["€110"]),
            (
                "Remove the parking fee and change the sitter to €28.",
                revise(
                    "clarify",
                    &[
                        json!({"op":"remove","targets":[],"price":null,"reference":"parking fee"}),
                        replace(2, 1, "sitter"),
                    ],
                ),
                &["parking fee", "?", "!fits"],
            ),
            ("taxi home", Value::Null, &["€83"]),
        ])
        .await?;
        for text in [
            "Drop the taxi. Actually, keep it as it is.",
            "That works, go ahead and book it.",
        ] {
            self.decision(&[
                (NIGHT, night(), &["€110"]),
                (text, revise("leave", &[]), &["!fits", "!booked"]),
                ("Why?", Value::Null, &["€110", "taxi home €25"]),
            ])
            .await?;
        }
        for (start, items, text, change, original, other) in [
            (
                NIGHT,
                night(),
                "How would the €7 bus compare with the cab?",
                replace(3, 1, "cab"),
                "€110",
                "€92",
            ),
            (
                TRIP,
                trip(),
                "Would the overnight train for €40 be better than the hotel?",
                replace(1, 1, "hotel"),
                "€95",
                "€70",
            ),
        ] {
            self.decision(&[
                (start, items, &[original]),
                (text, revise("compare", &[change]), &[other, original]),
                ("Why?", Value::Null, &[original]),
            ])
            .await?;
        }
        Ok(())
    }
}

#[laravel::test]
async fn an_invalid_revision_cannot_partly_change_a_preview() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let app = demo(&format!("sqlite://{}/template.sqlite?mode=rwc", dir.path().display()));
    app.command("migrate").await.assert_successful();
    app.scope(async || -> Result<()> {
        app.travel_to("2027-01-01T14:35:00Z".parse::<laravel::time::Timestamp>()?);
        let _http = client::fake()
            .with("*/user_management/authorize*", client::failed_connection())
            .prevent_stray_requests();
        for (text, changes) in [
            (
                "Skip the taxi and make the sitter €35.",
                vec![remove(0, "taxi"), replace(2, 1, "sitter")],
            ),
            (
                "Skip the taxi and make the sitter €35.",
                vec![remove(4, "taxi"), replace(2, 1, "sitter")],
            ),
            (
                "Skip the taxi and make the sitter €35.",
                vec![remove(1, "taxi"), replace(2, 1, "sitter")],
            ),
            ("Skip the taxi and make the sitter €35.", vec![remove(3, "taxi")]),
            ("Skip the taxi and make the sitter €35.", vec![replace(2, 1, "sitter")]),
            ("Don't drop the taxi.", vec![remove(3, "taxi")]),
            ("What if we walk home and have dinner?", vec![remove(3, "walk home")]),
            ("Add breakfast and skip the taxi.", vec![remove(3, "taxi")]),
            (
                "Skip the taxi and make the sitter €35.",
                vec![remove(3, "cab"), replace(2, 1, "sitter")],
            ),
            (
                "Skip the taxi and make the sitter €35.",
                vec![remove(3, "taxi"), replace(2, 0, "sitter")],
            ),
            (
                "Skip the taxi and make the sitter €35.",
                vec![remove(3, "taxi"), replace(2, 2, "sitter")],
            ),
            (
                "Skip the taxi and make the sitter €35.",
                vec![remove(3, "taxi"), replace(3, 1, "sitter")],
            ),
            (
                "Make the sitter €35 and the cab €10.",
                vec![replace(2, 1, "sitter"), replace(3, 1, "cab")],
            ),
            (
                "Make the sitter €35 and the cab €10.",
                vec![replace(2, 2, "sitter"), replace(3, 1, "cab")],
            ),
            (
                "Make it €35 sitter and cab €10.",
                vec![replace(2, 2, "sitter"), replace(3, 1, "cab")],
            ),
            (
                "Make the sitter €35 and add £15 for food.",
                vec![replace(2, 1, "sitter")],
            ),
            ("Make the sitter €35 per person.", vec![replace(2, 1, "sitter")]),
            ("Make the sitter €35 and the taxi 10.", vec![replace(2, 1, "sitter")]),
            (
                "Make the sitter €35 and change the taxi to €8.",
                vec![replace(2, 1, "sitter"), replace(3, 2, "taxi"), remove(1, "change")],
            ),
        ] {
            decision(
                &app,
                &[
                    (NIGHT, night(), &["€110"]),
                    (text, edit(&changes), &["?", "!fits"]),
                    (
                        "Why?",
                        Value::Null,
                        &["€110", "cinema tickets €55", "babysitter €30", "taxi home €25"],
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
async fn a_cost_question_survives_an_interruption_but_not_a_reset_or_expiry() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let app = demo(&format!("sqlite://{}/template.sqlite?mode=rwc", dir.path().display()));
    app.command("migrate").await.assert_successful();
    app.scope(async || -> Result<()> {
        app.travel_to("2027-01-01T14:35:00Z".parse::<laravel::time::Timestamp>()?);
        let _http = client::fake()
            .with("*/user_management/authorize*", client::failed_connection())
            .prevent_stray_requests();
        let rides = || list(&["outbound taxi", "return taxi", "babysitter"]);
        let ask = || edit(&[remove(1, "the taxi"), replace(3, 1, "sitter")]);
        decision(
            &app,
            &[
                (RIDES, rides(), &["€65"]),
                (
                    "Drop the taxi and make the sitter €40.",
                    ask(),
                    &["outbound taxi", "return taxi", "?", "!fits"],
                ),
                (
                    "How much spending room do we have?",
                    json!({"lookup":{"topic":"spending_room"}}),
                    &["€140"],
                ),
                ("The second one", Value::Null, &["€55"]),
                (
                    "Why?",
                    Value::Null,
                    &["outbound taxi €15", "babysitter €40", "!return taxi"],
                ),
            ],
        )
        .await?;
        for reset in [true, false] {
            let guest = open(&app).await;
            let _model = ConversationAgent::fake()
                .reply(reading(rides()))
                .reply(reading(ask()))
                .reply(reading(json!({"pick_item":{"item":2,"reference":"return taxi"}})))
                .prevent_stray_prompts();
            send(&app, &guest, json!({"text":RIDES})).await;
            send(&app, &guest, json!({"text":"Drop the taxi and make the sitter €40."})).await;
            if reset {
                send(&app, &guest, json!({"text":"start over"})).await;
            } else {
                app.travel(16.minutes());
            }
            let response = send(&app, &guest, json!({"text":"return taxi"})).await;
            let reply = response["text"].as_str().unwrap();
            assert!(
                !reply.contains("€55") && !reply.contains("€40") && !reply.contains("outbound taxi"),
                "{reply}"
            );
            app.delete("/plan/session").with_session(guest).await.assert_ok();
            app.travel(61.seconds());
        }
        Ok(())
    })
    .await
}

fn reading(request: Value) -> Participation {
    Participation {
        moment: Moment::Continue,
        source: 0,
        request: Some(serde_json::from_value(request).unwrap()),
        also: None,
        language: None,
    }
}

#[laravel::test]
async fn a_purchase_can_grow_into_a_list_and_finish_one_detail_at_a_time() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let app = demo(&format!("sqlite://{}/template.sqlite?mode=rwc", dir.path().display()));
    app.command("migrate").await.assert_successful();
    app.scope(async || -> Result<()> {
        app.travel_to("2027-01-01T14:35:00Z".parse::<laravel::time::Timestamp>()?);
        let _http = client::fake()
            .with("*/user_management/authorize*", client::failed_connection())
            .prevent_stray_requests();
        decision(
            &app,
            &[
                (
                    "Could we pay €60 for cinema tickets?",
                    purchase_reading("cinema tickets", 6000, "€60"),
                    &["€60"],
                ),
                (
                    "The tickets are €50 and add €30 for a sitter.",
                    edit(&[replace(1, 1, "tickets"), add(2, "sitter")]),
                    &["€80", "€60 left"],
                ),
                ("Why?", Value::Null, &["cinema tickets €50", "sitter €30"]),
            ],
        )
        .await?;
        decision(
            &app,
            &[
                (RIDES, list(&["outbound taxi", "return taxi", "babysitter"]), &["€65"]),
                (
                    "Skip a taxi and add breakfast.",
                    revise(
                        "clarify",
                        &[
                            json!({"op":"remove","targets":[1,2],"price":null,"reference":"a taxi"}),
                            json!({"op":"add","targets":[],"price":null,"reference":"breakfast"}),
                        ],
                    ),
                    &["outbound taxi", "return taxi", "?", "!fits"],
                ),
                ("The first one", Value::Null, &["breakfast", "?", "!fits"]),
                (
                    "Breakfast isn't €9.",
                    edit(&[add(1, "Breakfast")]),
                    &["breakfast", "?", "!fits"],
                ),
                ("Breakfast is €12.", edit(&[add(1, "Breakfast")]), &["€62"]),
                (
                    "Why?",
                    Value::Null,
                    &["breakfast €12", "!outbound taxi", "return taxi €20"],
                ),
            ],
        )
        .await?;
        decision(
            &app,
            &[
                (RIDES, list(&["outbound taxi", "return taxi", "babysitter"]), &["€65"]),
                (
                    "Remove a taxi.",
                    revise(
                        "clarify",
                        &[json!({"op":"remove","targets":[1,2],"price":null,"reference":"a taxi"})],
                    ),
                    &["outbound taxi", "return taxi"],
                ),
                ("Actually, keep it as it is.", Value::Null, &["!?"]),
                ("Why?", Value::Null, &["€65", "return taxi €20", "outbound taxi €15"]),
            ],
        )
        .await?;
        decision(
            &app,
            &[
                (RIDES, list(&["outbound taxi", "return taxi", "babysitter"]), &["€65"]),
                (
                    "How would a €7 bus compare with the taxi?",
                    revise(
                        "compare",
                        &[json!({"op":"replace","targets":[1,2],"price":1,"reference":"taxi"})],
                    ),
                    &["outbound taxi", "return taxi", "?", "!fits"],
                ),
                ("return taxi", Value::Null, &["€65", "€52"]),
                ("Why?", Value::Null, &["€65", "return taxi €20", "!€52"]),
            ],
        )
        .await?;
        Ok(())
    })
    .await
}

#[path = "continuations.rs"]
mod continuations;
