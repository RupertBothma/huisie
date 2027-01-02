use super::*;

pub(super) fn week_buttons(lang: Language) -> Vec<Value> {
    vec![
        button(lang.pick("This week", "Deze week", "Hierdie week"), "week"),
        button(lang.pick("Next week", "Volgende week", "Volgende week"), "next_week"),
    ]
}

pub(super) fn which_dates(lang: Language) -> Answer {
    plain(lang.pick(
        "Which dates should I check? You can say a day or a week.",
        "Welke datums zal ik bekijken? Noem een dag of een week.",
        "Watter datums moet ek nagaan? Noem ’n dag of ’n week.",
    ))
    .calendar()
    .row(week_buttons(lang))
}

pub(super) fn chat_reply(topic: intake::conversation::Topic, voice: bool, lang: Language) -> Answer {
    use intake::conversation::Topic;
    plain(match topic {
        Topic::Test if voice => lang.pick("Loud and clear! Your voice note came through. Try asking “What’s on this week?”",
            "Ik hoor je goed! Vraag bijvoorbeeld “Wat staat er deze week op de agenda?”",
            "Ek hoor jou mooi! Vra gerus “Wat is dié week op die kalender?”"),
        Topic::Test => lang.pick("I’m here! Your message came through.", "Ik ben er! Je bericht is aangekomen.", "Ek is hier! Ek het jou boodskap gekry."),
        Topic::Greeting => lang.pick("Hi! What’s on your mind?", "Hoi! Waar denk je aan?", "Hallo! Waaraan dink jy?"),
        Topic::Thanks => lang.pick("You’re welcome!", "Graag gedaan!", "Dis ’n plesier!"),
        Topic::WhichTime => lang.pick("Which time should I check?", "Hoe laat zal ik kijken?", "Hoe laat moet ek kyk?"),
        Topic::FinalTotal => ask_for(&Prompt::Total,lang),
        Topic::FinalPrice => ask_for(&Prompt::Paid, lang),
        Topic::WhichPrices => lang.pick("What are the two separate prices in euros?",
            "Wat zijn de twee afzonderlijke prijzen in euro’s?", "Wat is die twee afsonderlike pryse in euro?"),
        Topic::WhichDates => return which_dates(lang),
        Topic::CalendarChange => lang.pick("I can check the calendar here, but I can’t change it. Which day should I check?",
            "Ik kan de agenda hier bekijken, maar niet wijzigen. Welke dag zal ik bekijken?",
            "Ek kan die kalender hier nagaan, maar dit nie verander nie. Watter dag moet ek nagaan?"),
        Topic::Help => lang.pick(
            "You can ask “What’s on this weekend?” or “Can we spend €80 on dinner?” I can also show how a new goal affects the others.",
            "Vraag bijvoorbeeld “Wat doen we dit weekend?” of “Kunnen we €80 uitgeven aan een etentje?” Ik kan ook laten zien wat een nieuw doel voor de andere doelen betekent.",
            "Vra gerus “Wat doen ons dié naweek?” of “Kan ons €80 aan aandete bestee?” Ek kan ook wys hoe ’n nuwe doel die ander raak."),
    })
}

pub(super) fn ask_for(term: &Prompt, lang: Language) -> &'static str {
    match term {
        Prompt::Deposit => lang.pick(
            "How much is the deposit in euros?",
            "Hoeveel is de aanbetaling in euro’s?",
            "Hoeveel euro is die deposito?",
        ),
        Prompt::DepositBy => lang.pick(
            "When is the deposit due?",
            "Wanneer moet de aanbetaling binnen zijn?",
            "Wanneer moet julle die deposito betaal?",
        ),
        Prompt::Deadline => lang.pick(
            "When is the final payment due?",
            "Wanneer moet het volledige bedrag betaald zijn?",
            "Wanneer is die laaste betaling nodig?",
        ),
        Prompt::Start => lang.pick(
            "When does the trip start?",
            "Wanneer vertrekken jullie?",
            "Wanneer vertrek julle?",
        ),
        Prompt::End => lang.pick(
            "When does the trip end?",
            "Wanneer komen jullie terug?",
            "Wanneer kom julle terug?",
        ),
        Prompt::Cushion => lang.pick(
            "How much should we leave free each month?",
            "Hoeveel wil je iedere maand vrijhouden?",
            "Hoeveel moet ons elke maand oorhou?",
        ),
        Prompt::Paid => lang.pick(
            "What was the final price you paid?",
            "Wat heb je uiteindelijk betaald?",
            "Wat het jy uiteindelik betaal?",
        ),
        Prompt::Idea => lang.pick(
            "What should we call the idea?",
            "Hoe zullen we het idee noemen?",
            "Wat moet ons die idee noem?",
        ),
        _ => lang.pick(
            "What’s the full price in euros?",
            "Wat is de totaalprijs in euro’s?",
            "Wat is die volle prys in euro?",
        ),
    }
}

pub(super) fn spending_limit(l: &ledger::Ledger, limit: i64, lang: Language) -> String {
    let amount = lang.amount(limit);
    let mut advice = say!(
        lang,
        "I’d keep it to {amount} today.",
        "Ik zou vandaag maximaal {amount} uitgeven.",
        "Ek sou vandag by {amount} bly."
    );
    if let Ok(p) = l.purchase(limit, None)
        && let Some(left) = p.left
    {
        let room = lang.amount(left);
        if p.headroom == Some(0) {
            let floor = p
                .low
                .filter(|_| l.demo || crate::household::playground::enabled())
                .map(|low| format!(" ({})", lang.amount(low)))
                .unwrap_or_default();
            advice.push_str(&say!(
                lang,
                " That leaves {room} of this month’s allowance and reaches your cash minimum{floor} exactly.",
                " Dan blijft er deze maand {room} over en zit je precies op het minimumsaldo{floor}.",
                " Dan bly daar dié maand {room} oor en is julle presies op die minimum saldo{floor}."
            ));
        } else {
            advice.push_str(&say!(
                lang,
                " That leaves {room} of this month’s allowance.",
                " Dan blijft er deze maand {room} over.",
                " Dan bly daar dié maand {room} oor."
            ));
        }
    }
    advice
}

pub(super) async fn lookup(
    scope: &Scope,
    topic: Lookup,
    bill: Option<(&str, BillDetail)>,
    lang: Language,
) -> Result<Answer> {
    if topic == Lookup::NextEvent {
        return Ok(next(lang).await);
    }
    let money = || link(lang.pick("Open Money", "Geld bekijken", "Maak Geld oop"), "#money");
    let l = ledger::read(scope).await?;
    let private = !l.demo && !crate::household::playground::enabled();
    if private && matches!(topic, Lookup::Income | Lookup::Bills) {
        let text = if topic == Lookup::Income {
            lang.pick(
                "Your monthly take-home pay is private. Open Money to see the income breakdown.",
                "Jullie netto-inkomen is privé. Open Geld om de inkomsten te bekijken.",
                "Julle maandelikse netto inkomste is privaat. Maak Geld oop om die besonderhede te sien.",
            )
        } else {
            lang.pick(
                "Your household bills are private. Open Money to see the amounts and due dates.",
                "Jullie vaste lasten zijn privé. Open Geld voor de bedragen en betaaldatums.",
                "Julle vaste uitgawes is privaat. Maak Geld oop vir die bedrae en betaaldatums.",
            )
        };
        return Ok(plain(text).row(vec![money()]));
    }
    let state = &l.state;
    let missing = || {
        plain(lang.pick(
            "I need the current figures in Money to check this.",
            "Ik heb de actuele bedragen in Geld nodig om dit te controleren.",
            "Ek het die jongste bedrae in Geld nodig om dit na te gaan.",
        ))
        .row(vec![money()])
    };
    let text = match topic {
        Lookup::SpendingRoom => {
            let Some(left) = state.available() else {
                return Ok(missing());
            };
            let remaining = lang.amount(left.abs());
            let mut answer = if left >= 0 {
                say!(
                    lang,
                    "You have {remaining} left for personal spending this month.",
                    "Jullie hebben deze maand nog {remaining} over voor persoonlijke uitgaven.",
                    "Julle het dié maand nog {remaining} oor vir persoonlike uitgawes."
                )
            } else {
                say!(
                    lang,
                    "You’re {remaining} over this month’s spending limit.",
                    "Jullie zitten {remaining} boven de maandlimiet.",
                    "Julle is {remaining} oor die bestedingsperk vir die maand."
                )
            };
            if let Ok(p) = l.purchase(1, None) {
                if let Some(max) = p.maximum.filter(|max| *max < left) {
                    answer.push(' ');
                    answer.push_str(&spending_limit(&l, max, lang));
                } else if p.maximum.is_none() {
                    answer.push_str(lang.pick(
                        " I can’t confirm how much is safe to spend today.",
                        " Ik kan niet bevestigen wat je vandaag veilig kunt uitgeven.",
                        " Ek kan nie bevestig hoeveel julle vandag veilig kan uitgee nie.",
                    ));
                }
            }
            answer
        }
        Lookup::Income | Lookup::Bills => {
            let Some(profile) = &state.profile else {
                return Ok(missing());
            };
            if let Some((name, detail)) = bill {
                let term = name.trim().to_lowercase();
                let mut matches = profile.bills.iter().filter(|b| {
                    let title = b.name.to_lowercase();
                    !term.is_empty()
                        && (title.contains(&term)
                            || term.contains(&title)
                            || title == "gas and electricity"
                                && matches!(term.as_str(), "energy" | "energie" | "energy bill" | "utilities"))
                });
                let Some(bill) = matches.next().filter(|_| matches.next().is_none()) else {
                    return Ok(plain(lang.pick(
                        "Which bill in Money do you mean?",
                        "Welke rekening in Geld bedoel je?",
                        "Watter rekening in Geld bedoel jy?",
                    ))
                    .row(vec![money()]));
                };
                let forecast = forecast::baseline(state).map_err(|_| unavailable())?;
                if forecast.missing.is_some()
                    || bill.date < state.today
                    || forecast.schedule.last().is_none_or(|pay| bill.date > pay.date)
                {
                    return Ok(missing());
                }
                let name = &bill.name;
                let amount = lang.amount(bill.amount);
                let due = lang.date(day(&bill.date).map_err(|_| unavailable())?, "%A %-d %b");
                let text = match detail {
                    BillDetail::Summary => say!(
                        lang,
                        "{name} · {amount} due {due}.",
                        "{name} · {amount} te betalen op {due}.",
                        "{name} · {amount} betaalbaar op {due}."
                    ),
                    BillDetail::Amount => format!("{name} · {amount}."),
                    BillDetail::Due => format!("{name} · {due}."),
                    BillDetail::Forecast => say!(
                        lang,
                        "Yes, the forecast counts the {amount} once.",
                        "Ja, de prognose telt de {amount} één keer mee.",
                        "Ja, die voorspelling tel die {amount} een keer."
                    ),
                    BillDetail::Payment => say!(
                        lang,
                        "I can’t tell whether it’s been paid. The forecast counts the {amount} once.",
                        "Ik kan niet zien of het al betaald is. De prognose telt de {amount} één keer mee.",
                        "Ek kan nie sien of dit betaal is nie. Die voorspelling tel die {amount} een keer."
                    ),
                };
                let mut reply = plain(text).row(vec![money()]);
                reply.aside = Some(Aside::Bill(name.clone()));
                return Ok(reply);
            }
            if topic == Lookup::Income {
                let income = lang.amount(profile.income + profile.incomes.iter().map(|i| i.amount).sum::<i64>());
                say!(
                    lang,
                    "The household takes home {income} each month.",
                    "Het huishouden ontvangt netto {income} per maand.",
                    "Die huishouding kry elke maand {income} ná belasting."
                )
            } else {
                let bills = lang.amount(
                    profile
                        .bills
                        .iter()
                        .filter(|b| b.repeat == Frequency::Monthly)
                        .map(|b| b.amount)
                        .sum(),
                );
                say!(
                    lang,
                    "Monthly bills total {bills}.",
                    "De vaste lasten zijn samen {bills} per maand.",
                    "Die vaste uitgawes is saam {bills} per maand."
                )
            }
        }
        Lookup::Payday => {
            let Some(pay) = state
                .profile
                .as_ref()
                .and_then(|p| p.next_pay.as_deref())
                .filter(|s| *s >= state.today.as_str())
                .and_then(|s| day(s).ok())
            else {
                return Ok(missing());
            };
            let date = lang.date(pay, "%-d %B %Y");
            say!(
                lang,
                "The next payday is {date}.",
                "Jullie volgende betaaldag is {date}.",
                "Die volgende betaaldag is {date}."
            )
        }
        Lookup::Goals => return overview(scope, &l, false, lang).await,
        Lookup::NextEvent => unreachable!(),
    };
    Ok(plain(text).row(vec![money()]))
}

pub(super) fn menu(lang: Language) -> Answer {
    let config = laravel::config();
    let username = config
        .section::<crate::config::services::Huisie>()
        .telegram
        .as_ref()
        .and_then(|tg| tg.username.as_deref())
        .unwrap_or("Huisie");
    plain(if super::super::super::playground::enabled() {
        lang.pick("I can check a price, look up dates or help you plan a goal. The demo calendar is read-only. What would you like to try?",
            "Ik kan een prijs of een datum controleren en helpen met spaardoelen. De demoagenda is alleen-lezen. Wat wil je proberen?",
            "Ek kan ’n prys of datum nagaan en met spaardoelwitte help. Ek kan die demokalender net lees. Wat wil jy probeer?").to_owned()
    } else {
        say!(lang,"What are we planning together?\n\nChat as usual. I’ll wait for a pause and help when I can check a price, a plan or the calendar. Either of you can follow up. For a direct answer, mention @{username}.\n\nBoth of you see replies. OpenAI can read group messages and photos. Deepgram transcribes voice notes. Confirm spending and funding on the board.",
            "Wat plannen we samen?\n\nPraat gerust verder. Ik wacht op een pauze om te helpen met prijzen, plannen of de agenda. Jullie kunnen allebei verder vragen. Noem @{username} voor een direct antwoord.\n\nJullie zien allebei de antwoorden. OpenAI kan groepsberichten en foto’s lezen. Deepgram schrijft spraakberichten uit. Bevestig uitgaven en bijdragen op het bord.",
            "Wat beplan ons saam?\n\nGesels gerus. Ek wag vir ’n pouse om te help met pryse, planne of die kalender. Julle kan albei opvolgvrae vra. Noem @{username} vir ’n direkte antwoord.\n\nJulle sien albei die antwoorde. OpenAI kan groepboodskappe en foto’s lees. Deepgram skryf stemboodskappe uit. Bevestig uitgawes en bydraes op die bord.")
    })
        .row(vec![button(lang.pick("Check purchase","Aankoop checken","Gaan aankoop na"),"check"),button(lang.pick("New idea","Nieuw idee","Nuwe idee"),"idea")])
        .row(vec![button(lang.pick("Plan a trip","Reis plannen","Beplan ’n reis"),"trip"),button(lang.pick("Calendar","Agenda","Kalender"),"calendar")])
        .row(vec![button(lang.pick("Goals","Doelen","Doelwitte"),"goals"),button(lang.pick("Finances","Financiën","Finansies"),"finances")])
        .row(vec![button(lang.pick("Things to decide","Beslissingen","Besluite"),"decide"),link(lang.pick("Open Huisie","Open Huisie","Maak Huisie oop"),"")])
}

pub(super) fn prompt(action: &str, lang: Language) -> Result<Answer> {
    let (text, prompt, current) = match action {
        "idea" => (ask_for(&Prompt::Idea, lang), Prompt::Idea, None),
        "check" => (
            lang.pick(
                "What’s the price? Reply with an amount like €49,95, a voice note or a screenshot.",
                "Wat kost het? Stuur een bedrag, spraakbericht of foto.",
                "Wat kos dit? Stuur ’n bedrag, stemboodskap of foto.",
            ),
            Prompt::Purchase("Purchase".into()),
            None,
        ),
        _ => (
            lang.pick(
                "What’s the total trip price? Reply with a quote, a screenshot or the amount in euros.",
                "Wat kost de reis in totaal? Stuur een offerte, foto of bedrag in euro’s.",
                "Wat kos die hele reis? Stuur ’n kwotasie, foto of bedrag in euro.",
            ),
            Prompt::Total,
            Some(Inquiry::Trip {
                rule: Rule {
                    name: "Holiday".into(),
                    status: Stage::Active,
                    fixed: true,
                    ..Default::default()
                },
                cushion: None,
            }),
        ),
    };
    plain(text).remember(Discussion {
        language: lang,
        current,
        prompt,
        ..Default::default()
    })
}

pub(super) async fn idea(name: String, lang: Language) -> Result<Answer> {
    if !name_ok(&name) {
        return prompt("idea", lang);
    }
    if demo::active().await? {
        return clarify(
            Discussion {
                language: lang,
                ..Default::default()
            },
            Prompt::Purchase(name.clone()),
            &say!(
                lang,
                "What price should we try for {name}?",
                "Welke prijs zullen we voor {name} proberen?",
                "Watter prys moet ons vir {name} probeer?"
            ),
            vec![],
        );
    }
    let entry = Entry::Idea {
        name: name.clone(),
        task: None,
        trip: None,
        saved_check: None,
    };
    plain(say!(
        lang,
        "{name} · Save this to Ideas for both of you? No money will be allocated.",
        "{name} · Voor jullie allebei als idee bewaren? Er wordt geen geld gereserveerd.",
        "{name} · Stoor dit vir julle albei as ’n idee? Geen geld sal toegewys word nie."
    ))
    .row(vec![
        button(lang.pick("Save idea", "Idee bewaren", "Stoor idee"), "save"),
        button(lang.pick("Rename", "Hernoemen", "Hernoem"), "idea"),
    ])
    .remember(Discussion {
        language: lang,
        current: Some(Inquiry::Fact(entry)),
        ..Default::default()
    })
}

pub(super) fn clarify(mut d: Discussion, prompt: Prompt, text: &str, choices: Vec<i64>) -> Result<Answer> {
    d.prompt = prompt;
    d.choices = choices.into_iter().filter(|v| price(*v)).take(2).collect();
    let lang = d.language;
    let buttons = d
        .choices
        .iter()
        .enumerate()
        .map(|(i, v)| button(&lang.amount(*v), &format!("amount{i}")))
        .collect();
    let message = match d.choices.as_slice() {
        [first, second] => format!(
            "{} {} {}?",
            lang.amount(*first),
            lang.pick("or", "of", "of"),
            lang.amount(*second)
        ),
        [first] => {
            let amount = lang.amount(*first);
            say!(
                lang,
                "Did you mean {amount}?",
                "Bedoelde je {amount}?",
                "Het jy {amount} bedoel?"
            )
        }
        _ => text.to_owned(),
    };
    plain(message)
        .row(buttons)
        .row(vec![button(
            lang.pick("Start over", "Opnieuw beginnen", "Begin oor"),
            "menu",
        )])
        .remember(d)
}

pub(super) async fn goal_summary(scope: &Scope, id: i64, text: &str, mut d: Discussion) -> Result<Answer> {
    let lang = d.language;
    let l = ledger::read(scope).await?;
    let mut named = l
        .state
        .cards
        .iter()
        .map(|card| &card.rule)
        .filter(|rule| intake::locate(text, &rule.name.to_lowercase()).is_some());
    if let Some(rule) = named.next()
        && named.next().is_none()
        && rule.status == Stage::Idea
        && rule.travel_start.is_some()
        && rule.target.is_some()
        && rule.monthly == 0
        && rule.minimum == 0
    {
        d.switch_task(true);
        d.replace(chat::trip(
            Rule {
                status: Stage::Active,
                fixed: true,
                ..rule.clone()
            },
            None,
        ));
        return render(scope, &l, id, d, "").await;
    }
    overview(scope, &l, false, lang).await
}

pub(super) async fn overview(scope: &Scope, l: &ledger::Ledger, finances: bool, lang: Language) -> Result<Answer> {
    let state = &l.state;
    let plan = forecast::baseline(state).map_err(|_| unavailable())?;
    let date = |text: &str| day(text).map_or_else(|_| text.to_owned(), |d| lang.date(d, "%-d %b %Y"));
    let mut lines = vec![];
    if finances {
        let names = scope.names().await?;
        lines.push(format!(
            "{} · {} & {}",
            lang.pick("This month", "Deze maand", "Dié maand"),
            names.a,
            names.b
        ));
        if let Some(left) = state.available() {
            let remaining = lang.amount(left.abs());
            lines.push(if left >= 0 {
                say!(
                    lang,
                    "{remaining} left for personal spending.",
                    "Nog {remaining} voor persoonlijke uitgaven.",
                    "Nog {remaining} vir persoonlike uitgawes."
                )
            } else {
                say!(
                    lang,
                    "{remaining} over the spending limit.",
                    "{remaining} boven de maandlimiet.",
                    "{remaining} oor die bestedingsperk."
                )
            });
            let spent = lang.amount(state.spent);
            let held = lang.amount(state.held);
            lines.push(say!(
                lang,
                "{spent} spent · {held} reserved.",
                "{spent} uitgegeven · {held} gereserveerd.",
                "{spent} bestee · {held} opsy gesit."
            ));
        }
        if (l.demo || crate::household::playground::enabled())
            && let (Some(p), Some(pay), Some(low)) = (&state.profile, plan.schedule.first(), plan.low)
        {
            let income = lang.amount(p.income + p.incomes.iter().map(|i| i.amount).sum::<i64>());
            let bills = lang.amount(
                p.bills
                    .iter()
                    .filter(|b| b.repeat == Frequency::Monthly)
                    .map(|b| b.amount)
                    .sum(),
            );
            let costs = lang.amount(p.essentials);
            lines.push(say!(lang,
                "{income} net income each month\n{bills} monthly bills · {costs} regular spending, including the personal allowance",
                "{income} netto per maand\n{bills} vaste maandlasten · {costs} gewone uitgaven, inclusief persoonlijk budget",
                "{income} netto per maand\n{bills} vaste maanduitgawes · {costs} gewone uitgawes, insluitend persoonlike geld"));
            let goals = lang.amount(pay.amounts.values().sum());
            let free = lang.amount(pay.free);
            lines.push(say!(
                lang,
                "{goals} for goals · {free} cushion",
                "{goals} voor doelen · {free} buffer",
                "{goals} vir doelwitte · {free} buffer"
            ));
            let balance = lang.amount(low);
            let when = date(&plan.low_date);
            let gap = lang.amount((low - p.floor).abs());
            if low >= p.floor {
                lines.push(say!(
                    lang,
                    "Lowest balance · {balance} on {when}, {gap} above the cash minimum.",
                    "Laagste saldo · {balance} op {when}, {gap} boven het minimum.",
                    "Laagste saldo · {balance} op {when}, {gap} bo die minimum."
                ));
            }
        }
        if let Some(issue) = plan.missing.or(plan.blocked).or(plan.warning) {
            lines.push(lang.pick(
                issue,
                "Controleer je planning in Geld.".into(),
                "Gaan julle plan in Geld na.".into(),
            ));
        }
        if let Some(row) = plan.schedule.first() {
            lines.push(format!(
                "{} · {}",
                lang.pick("Next payday", "Volgende betaaldag", "Volgende betaaldag"),
                date(&row.date)
            ));
        }
        return Ok(plain(lines.join("\n")).row(vec![
            button(
                lang.pick("Check purchase", "Aankoop checken", "Gaan aankoop na"),
                "check",
            ),
            link(lang.pick("Open Money", "Geld bekijken", "Maak Geld oop"), "#money"),
        ]));
    }
    for c in state.cards.iter().take(12) {
        let rule = &c.rule;
        let info = match rule.status {
            Stage::Idea => lang.pick("idea", "idee", "idee").into(),
            Stage::Paused => lang.pick("paused", "gepauzeerd", "op wag").into(),
            _ if rule.target.is_some_and(|t| t <= c.actual) => {
                lang.pick("funded", "volledig gespaard", "ten volle gespaar").into()
            }
            _ if plan.missing.is_some() || plan.blocked.is_some() => lang
                .pick("check your figures", "check je bedragen", "gaan die bedrae na")
                .into(),
            _ => plan
                .goal(rule.id)
                .and_then(|goal| goal.funded.as_deref())
                .map(date)
                .unwrap_or_else(|| lang.pick("no date yet", "nog geen datum", "nog geen datum nie").into()),
        };
        lines.push(format!("{} · {info}", rule.name));
    }
    if lines.is_empty() {
        lines.push(
            lang.pick("No goals yet.", "Nog geen doelen.", "Nog geen doelwitte nie.")
                .into(),
        );
    }
    Ok(plain(lines.join("\n"))
        .row(vec![
            button(lang.pick("New idea", "Nieuw idee", "Nuwe idee"), "idea"),
            button(
                lang.pick("Things to decide", "Te beslissen", "Nog om te besluit"),
                "decide",
            ),
        ])
        .row(vec![link(
            lang.pick("Open goals", "Doelen bekijken", "Sien doelwitte"),
            "",
        )]))
}

pub(super) async fn decisions(scope: &Scope, lang: Language) -> Result<Answer> {
    let board = board::view(scope).await?;
    let reviews = board["reviews"].as_array().ok_or_else(unavailable)?;
    let options = board["options"].as_array().ok_or_else(unavailable)?;
    let mut reply = plain(if reviews.is_empty() {
        lang.pick(
            "No open reviews. Saved options are still ideas.",
            "Niets te beoordelen. Bewaarde opties zijn nog ideeën.",
            "Niks om na te gaan nie. Gestoorde opsies is steeds idees.",
        )
        .into()
    } else {
        let n = reviews.len();
        say!(
            lang,
            "{n} open for review. Each of you signs in to approve the same version.",
            "{n} ter beoordeling. Log allebei in om dezelfde versie goed te keuren.",
            "{n} om na te gaan. Meld elkeen aan om dieselfde weergawe goed te keur."
        )
    });
    for review in reviews.iter().take(3) {
        let title = review["title"].as_str().ok_or_else(unavailable)?;
        let target = format!("#review-{}-{}", review["id"], review["version"]);
        reply = reply.row(vec![link(&format!("{} / 2 · {title}", review["votes"]), &target)]);
    }
    for option in options.iter().filter(|o| o["edit"]["kind"] == "holiday").take(3) {
        let rule = &option["edit"]["rule"];
        let name = rule["name"].as_str().ok_or_else(unavailable)?;
        let label = option["label"].as_str().ok_or_else(unavailable)?;
        reply = reply.row(vec![button(
            &say!(
                lang,
                "Resume {name} · {label}",
                "Ga verder met {name} · {label}",
                "Gaan voort met {name} · {label}"
            ),
            &format!("resume{}", option["id"]),
        )]);
    }
    Ok(reply.row(vec![
        link(
            lang.pick("All decisions", "Alle beslissingen", "Alle besluite"),
            "#decisions",
        ),
        button("Menu", "menu"),
    ]))
}

pub(super) fn purchase(l: &ledger::Ledger, id: i64, name: &str, amount: i64, view: &str, d: &mut Discussion) -> Answer {
    let lang = d.language;
    let p = match l.purchase(amount, None) {
        Ok(p) => p,
        Err(e) => return plain(e),
    };
    d.quoted = Some(status::Quote::new(l, &p, d.slot.clone()));
    let price = lang.amount(amount);
    let itemised = d.basket.as_ref().is_some_and(Basket::itemised);
    let label = if itemised || d.basket.is_some() && name == price {
        say!(lang, "{price} in total", "{price} in totaal", "{price} in totaal")
    } else if d.basket.is_some() {
        format!("{price} ({name})")
    } else if matches!(name, "Purchase" | "Aankoop" | "Outing" | "Uitje" | "Uitstappie") {
        price.clone()
    } else {
        say!(lang, "{price} for {name}", "{price} voor {name}", "{price} vir {name}")
    };
    let date = day(&p.low_date).map_or_else(|_| p.low_date.clone(), |date| lang.date(date, "%-d %B"));
    let left = p.left.map(|n| lang.amount(n.abs())).unwrap_or_default();
    let mut lines = vec![];
    if view == "compare"
        && let Some(Inquiry::Buy { name, amount, .. }) = &d.earlier
        && let Ok(old) = l.purchase(*amount, None)
    {
        let price = lang.amount(*amount);
        let verdict = match old.fits {
            Some(true) => lang.pick("fits", "past", "pas"),
            Some(false) => lang.pick("over the limit", "boven de grens", "oor die perk"),
            None => lang.pick("unconfirmed", "onzeker", "onseker"),
        };
        lines.push(format!("A · {name} · {price} · {verdict}"));
    }
    let cap = d.basket.as_ref().and_then(Basket::ceiling);
    if let Some(max) = p.maximum {
        let max = cap.map_or(max, |v| v.min(max));
        let limit = lang.amount(max);
        if p.fits == Some(true) && amount <= max {
            lines.push(
                if view != "why"
                    && cap.is_none()
                    && amount < max
                    && d.basket.as_ref().is_some_and(Basket::has_comparison)
                {
                    let gap = lang.amount(max - amount);
                    say!(
                        lang,
                        "{label} fits, {gap} under today’s limit. You’d have {left} left this month.",
                        "{label} past, {gap} onder de grens voor vandaag. Deze maand blijft {left} over.",
                        "{label} pas, {gap} onder vandag se perk. Dié maand bly {left} oor."
                    )
                } else {
                    say!(
                        lang,
                        "{label} fits. You’d have {left} left this month.",
                        "{label} past. Jullie houden deze maand {left} over.",
                        "{label} pas. Julle sal dié maand {left} oorhê."
                    )
                },
            );
            if p.at_risk {
                lines.push(
                    lang.pick(
                        "An existing savings goal is already at risk. Check the plan first.",
                        "Een bestaand spaardoel loopt al gevaar. Kijk eerst naar het plan.",
                        "’n Bestaande spaardoel is reeds in gevaar. Gaan eers die plan na.",
                    )
                    .into(),
                );
            }
        } else {
            if view != "why" || d.basket.is_some() {
                lines.push(if max == 0 {
                    lang.pick(
                        "I’d hold off today.",
                        "Ik zou vandaag even wachten.",
                        "Ek sou vandag wag.",
                    )
                    .into()
                } else if let Some(suggestion) = d.basket.as_ref().and_then(|b| b.suggestion(max, lang)) {
                    suggestion
                } else {
                    say!(
                        lang,
                        "I’d keep it to {limit} today.",
                        "Ik zou vandaag maximaal {limit} uitgeven.",
                        "Ek sou vandag by {limit} bly."
                    )
                });
            }
            if p.fits == Some(true) {
                lines.push(say!(
                    lang,
                    "{label} would leave {left} this month.",
                    "Na {label} blijft deze maand {left} over.",
                    "Ná {label} bly {left} dié maand oor."
                ));
            } else if let Some(room) = p.headroom.filter(|v| *v < 0 && p.left.is_none_or(|left| *v <= left)) {
                let gap = lang.amount(-room);
                lines.push(say!(
                    lang,
                    "{label} would leave you {gap} below the cash minimum on {date}.",
                    "Met {label} kom je op {date} {gap} onder het minimumsaldo.",
                    "Met {label} sal julle op {date} {gap} onder die minimum saldo wees."
                ));
                if p.left.is_some_and(|room| room < 0) {
                    lines.push(say!(
                        lang,
                        "That’s also {left} over the monthly allowance.",
                        "Dat is ook {left} boven het maandbudget.",
                        "Dit is ook {left} oor die maand se perk."
                    ));
                } else if p.left.is_some() {
                    lines.push(say!(
                        lang,
                        "You’d still have {left} of the monthly allowance.",
                        "Er blijft deze maand nog {left} over.",
                        "Daar bly nog {left} van die maand se toelaag oor."
                    ));
                }
            } else {
                lines.push(say!(
                    lang,
                    "{label} would put you {left} over this month’s spending limit.",
                    "Met {label} ga je {left} over het maandbudget.",
                    "Met {label} sal julle die maand se perk met {left} oorskry."
                ));
            }
            if itemised {
                lines.rotate_left(1);
            }
            if max > 0 && d.basket.is_none() {
                d.choices = vec![max];
            }
        }
        if view == "why" {
            if let Some(before) = l.state.available() {
                let before = lang.amount(before);
                lines.push(say!(
                    lang,
                    "{before} available this month, up to {limit} today.",
                    "{before} beschikbaar deze maand, maximaal {limit} vandaag.",
                    "{before} beskikbaar dié maand, hoogstens {limit} vandag."
                ));
            }
            if let (Some(low), Some(profile)) = (p.low, &l.state.profile)
                && (l.demo || crate::household::playground::enabled())
            {
                let before = lang.amount(low + amount);
                let after = lang.amount(low);
                let floor = lang.amount(profile.floor);
                lines.push(say!(
                    lang,
                    "Lowest balance on {date} · {before} → {after}. Your cash minimum is {floor}.",
                    "Laagste saldo op {date} · {before} → {after}. Jullie minimum is {floor}.",
                    "Laagste saldo op {date} · {before} → {after}. Julle minimum is {floor}."
                ));
            }
        }
    } else {
        lines.push(format!("{name} · {price}"));
        lines.push(lang.pick(
            p.message,
            "Ik kan dit nog niet bevestigen. Controleer de bedragen in Geld.".into(),
            "Ek kan dit nog nie bevestig nie. Gaan die bedrae in Geld na.".into(),
        ));
    }
    let why = button(lang.pick("Show why", "Waarom?", "Hoekom?"), "why");
    // A combined check must never open a draft for one purchase.
    if let Some(basket) = &d.basket {
        if let Some(value) = cap {
            let limit = lang.amount(value);
            let gap = lang.amount((amount - value).abs());
            if amount > value {
                lines.insert(
                    0,
                    say!(
                        lang,
                        "{gap} over your {limit} limit.",
                        "{gap} boven jullie grens van {limit}.",
                        "{gap} bo julle perk van {limit}."
                    ),
                );
            } else {
                lines.push(say!(
                    lang,
                    "Within your {limit} limit.",
                    "Binnen jullie grens van {limit}.",
                    "Binne julle perk van {limit}."
                ));
            }
        }
        let mut reply = plain(lines.join(" ")).row(vec![why]);
        reply.useful_warning = p.fits == Some(false) && p.maximum.is_some() || cap.is_some_and(|v| amount > v);
        basket.explain(&mut reply, lang, view == "why");
        return reply;
    }
    let mut actions = vec![button(
        lang.pick("Try another price", "Andere prijs", "Ander prys"),
        "price",
    )];
    if let Some(max) = d.choices.first() {
        let amount = lang.amount(*max);
        actions.push(button(
            &say!(lang, "Try {amount}", "Probeer {amount}", "Probeer {amount}"),
            "amount0",
        ));
    }
    let mut reply = plain(lines.join(" ")).row(actions);
    reply.useful_warning = p.fits == Some(false) && p.maximum.is_some();
    let mut details = vec![why];
    if d.earlier.is_some() && view != "compare" {
        details.push(button(
            lang.pick("Compare both options", "Vergelijk beide", "Vergelyk albei"),
            "compare",
        ));
    }
    if p.maximum.is_none() || l.demo {
        details.push(link(
            lang.pick("Open Money", "Geld bekijken", "Maak Geld oop"),
            "#money",
        ));
    }
    reply = reply.row(details);
    if l.demo {
        return reply;
    }
    let idea = match d.saved {
        Some(id) => link(
            lang.pick("Open idea", "Bekijk idee", "Sien idee"),
            &format!("#goal-{id}"),
        ),
        None => button(lang.pick("Save idea", "Idee bewaren", "Stoor idee"), "save"),
    };
    reply.row(vec![
        idea,
        link(
            lang.pick("I bought it", "Ik heb het gekocht", "Ek het dit gekoop"),
            &format!("#purchase-{id}"),
        ),
    ])
}

fn missing(rule: &Rule) -> Option<Prompt> {
    if rule.deposit.is_none() && rule.deposit_by.is_some() {
        Some(Prompt::Deposit)
    } else if rule.deposit.is_some() && rule.deposit_by.is_none() {
        Some(Prompt::DepositBy)
    } else if rule.deadline.is_none() {
        Some(Prompt::Deadline)
    } else if rule.target.is_none() {
        Some(Prompt::Total)
    } else if rule.travel_start.is_none() && rule.travel_end.is_some() {
        Some(Prompt::Start)
    } else if rule.travel_end.is_none() && rule.travel_start.is_some() {
        Some(Prompt::End)
    } else {
        None
    }
}

pub(super) async fn calendar_check(scope: &Scope, rule: &Rule) -> Option<calendar::TravelCheck> {
    calendar::travel_check(scope, rule.travel_start.as_ref()?, rule.travel_end.as_ref()?)
        .await
        .ok()
}

fn calendar_range(first: &str, last: &str, lang: Language) -> String {
    let (Ok(a), Ok(b)) = (day(first), day(last)) else {
        return format!("{first}–{last}");
    };
    if a == b {
        return lang.date(a, "%-d %b %Y");
    }
    let from = if a.year() != b.year() {
        "%-d %b %Y"
    } else if a.month() != b.month() {
        "%-d %b"
    } else {
        "%-d"
    };
    format!("{}–{}", lang.date(a, from), lang.date(b, "%-d %b %Y"))
}

pub(super) fn travel_line(rule: &Rule, check: Option<&calendar::TravelCheck>, lang: Language) -> Option<String> {
    let travel = calendar_range(rule.travel_start.as_ref()?, rule.travel_end.as_ref()?, lang);
    let Some(check) = check else {
        return Some(say!(
            lang,
            "I couldn’t check the calendar for {travel}.",
            "Ik kon de agenda voor {travel} niet bekijken.",
            "Ek kon nie die kalender vir {travel} nagaan nie."
        ));
    };
    let Some(clash) = &check.clash else {
        return Some(say!(
            lang,
            "{travel} · No clash on the family calendar.",
            "{travel} · Geen overlap in de gezinsagenda.",
            "{travel} · Geen botsing op die gesinskalender nie."
        ));
    };
    let date = lang.date(day(clash).ok()?, "%-d %b");
    let mut line = say!(
        lang,
        "{travel} · Busy on {date}.",
        "{travel} · Bezet op {date}.",
        "{travel} · Besig op {date}."
    );
    if let Some((a, b)) = &check.alternative {
        let dates = calendar_range(a, b, lang);
        line.push_str(&say!(
            lang,
            " {dates} looks clear if the price and terms hold.",
            " {dates} lijkt vrij als de prijs en voorwaarden gelijk blijven.",
            " {dates} lyk oop as die prys en voorwaardes dieselfde bly."
        ));
    } else {
        line.push_str(lang.pick(
            " The next two weeks also clash.",
            " Ook de volgende twee weken zijn bezet.",
            " Die volgende twee weke bots ook.",
        ));
    }
    Some(line)
}

fn summary(
    trial: &forecast::Comparison,
    rule: &Rule,
    check: Option<&calendar::TravelCheck>,
    lang: Language,
    details: bool,
) -> String {
    let after = &trial.after;
    let due = rule.deadline.as_deref().unwrap_or_default();
    let date = |s: &str| {
        day(s).map_or_else(
            |_| s.to_owned(),
            |d| {
                lang.date(
                    d,
                    if s.get(..4) == due.get(..4) {
                        "%-d %b"
                    } else {
                        "%-d %b %Y"
                    },
                )
            },
        )
    };
    let name = &rule.name;
    let total = lang.amount(rule.target.unwrap_or_default());
    let deadline = calendar_range(due, due, lang);
    let mut terms = say!(
        lang,
        "{name} · {total} by {deadline}",
        "{name} · {total} uiterlijk {deadline}",
        "{name} · {total} teen {deadline}"
    );
    if let (Some(amount), Some(by)) = (rule.deposit, &rule.deposit_by) {
        let deposit = lang.amount(amount);
        let by = date(by);
        terms.push_str(&say!(
            lang,
            " · includes {deposit} by {by}",
            " · waarvan {deposit} uiterlijk {by}",
            " · sluit {deposit} teen {by} in"
        ));
        if let Some(balance) = rule
            .target
            .and_then(|total| total.checked_sub(amount))
            .filter(|n| *n > 0)
        {
            let balance = lang.amount(balance);
            let final_day = date(due);
            terms.push_str(&say!(
                lang,
                " · {balance} after the deposit by {final_day}",
                " · na de aanbetaling nog {balance} uiterlijk {final_day}",
                " · ná die deposito nog {balance} teen {final_day}"
            ));
        }
    }
    let outcome = after.goal(rule.id);
    let next = lang.amount(outcome.map_or(0, |g| g.next));
    let mut lines = vec![];
    if let Some(reason) = &after.missing {
        lines.push(lang.pick(
            reason.clone(),
            "Ik mis nog gegevens in Geld om dit te berekenen.".into(),
            "Ek kort nog besonderhede in Geld om dit uit te werk.".into(),
        ));
    } else if let Some(reason) = &after.blocked {
        let gap = outcome.and_then(|g| {
            if g.deposit_gap > 0 {
                Some((g.deposit_gap, rule.deposit_by.as_deref()?))
            } else if g.due_gap > 0 {
                Some((g.due_gap, due))
            } else {
                None
            }
        });
        if let Some((gap, when)) = gap {
            let gap = lang.amount(gap);
            let when = date(when);
            lines.push(say!(
                lang,
                "You’d be {gap} short on {when}.",
                "Op {when} komen jullie {gap} tekort.",
                "Julle sal op {when} {gap} kortkom."
            ));
        } else {
            lines.push(lang.pick(
                reason.clone(),
                "Het huidige budget is niet toereikend.".into(),
                "Die huidige begroting is te min.".into(),
            ));
        }
    } else if let Some(reason) = &after.warning {
        lines.push(lang.pick(
            reason.clone(),
            "Een spaardoel loopt gevaar. Controleer de planning.".into(),
            "’n Spaardoel is in gevaar. Gaan die plan na.".into(),
        ));
    } else if let Some((goal, from, to)) = trial.cards.iter().filter(|c| c.rule.id != rule.id).find_map(|card| {
        let old = trial.before.goal(card.rule.id)?.funded.as_deref()?;
        let new = after.goal(card.rule.id)?.funded.as_deref();
        new.is_none_or(|v| v > old)
            .then(|| (&card.rule.name, date(old), new.map(date)))
    }) {
        let to = to.unwrap_or_else(|| {
            lang.pick("beyond the forecast", "buiten de prognose", "ná die voorspelling")
                .into()
        });
        lines.push(say!(
            lang,
            "That would delay {goal} · {from} → {to}.",
            "Dan schuift {goal} op · {from} → {to}.",
            "Dit sal {goal} uitstel · {from} → {to}."
        ));
    } else if let Some((usual, smaller)) = trial
        .before
        .schedule
        .iter()
        .zip(&after.schedule)
        .find(|(old, new)| old.cushion > new.cushion)
        .map(|(old, new)| (lang.amount(old.cushion), lang.amount(new.cushion)))
    {
        lines.push(say!(
            lang,
            "Your goal dates hold if the cushion drops from {usual} to {smaller} on tighter paydays.",
            "De doeldatums blijven haalbaar met tijdelijk {smaller} buffer in plaats van {usual}.",
            "Julle teikendatums bly haalbaar met ’n tydelike buffer van {smaller} in plaas van {usual}."
        ));
    } else if trial
        .cards
        .iter()
        .any(|c| c.rule.id != rule.id && c.rule.status == Stage::Active)
    {
        lines.push(say!(
            lang,
            "That works with {next} set aside next payday. Your other goal dates hold.",
            "Dat lukt als jullie op de volgende betaaldag {next} opzijzetten. De andere doeldatums blijven haalbaar.",
            "Dit werk as julle op die volgende betaaldag {next} opsy sit. Die ander teikendatums bly haalbaar."
        ));
    } else {
        lines.push(say!(
            lang,
            "That works with {next} set aside next payday.",
            "Dat lukt als jullie op de volgende betaaldag {next} opzijzetten.",
            "Dit werk as julle op die volgende betaaldag {next} opsy sit."
        ));
    }
    if let Some(limit) = trial.suggested_price {
        let limit = lang.amount(limit);
        lines.push(say!(
            lang,
            "I’d stick to {limit} to keep your dates and cushion.",
            "Ik zou het bij {limit} houden om de datums en de buffer te behouden.",
            "Ek sou by {limit} bly om julle datums en buffer te behou."
        ));
    } else if after.blocked.is_some() {
        lines.push(
            lang.pick(
                "Ask for a later payment date before committing.",
                "Vraag eerst om later te mogen betalen.",
                "Vra eers vir ’n latere betaaldatum.",
            )
            .into(),
        );
    }
    let mut text = lines.join(" ");
    text.push_str(&format!("\n{terms}"));
    if let Some(travel) = travel_line(rule, check, lang) {
        text.push_str(&format!("\n{travel}"));
    }
    if details
        && after.missing.is_none()
        && let Some(payday) = after.schedule.first()
    {
        let free = lang.amount(payday.free);
        let cushion = lang.amount(payday.cushion);
        text.push_str(&say!(
            lang,
            "\nNext payday · {next} for the trip, {free} unassigned including the {cushion} cushion.",
            "\nVolgende betaaldag · {next} voor de reis en {free} vrij, inclusief de buffer van {cushion}.",
            "\nVolgende betaaldag · {next} vir die reis en {free} oor, met die buffer van {cushion} ingesluit."
        ));
        if let Some(usual) = &trial.unchanged_trip
            && usual.due_gap > 0
        {
            let gap = lang.amount(usual.due_gap);
            text.push_str(&say!(
                lang,
                "\nWith other contributions unchanged you’d still be {gap} short, even without a cushion.",
                "\nZonder de andere inleg aan te passen kom je zelfs zonder buffer {gap} tekort.",
                "\nSonder om die ander bydraes te verander kom julle selfs sonder ’n buffer {gap} kort."
            ));
        }
        if let Some(v) = trial.suggested_cushion {
            let amount = lang.amount(v);
            text.push_str(&say!(
                lang,
                "\nTo keep this price and the dates you could leave {amount} free on tighter paydays.",
                "\nOm deze prijs en de datums te behouden kun je op krappe betaaldagen {amount} vrijhouden.",
                "\nOm die prys en datums te behou kan julle op knap betaaldae {amount} oorhou."
            ));
        }
    }
    text
}

fn with_timeline(
    mut reply: Answer,
    trial: &forecast::Comparison,
    edit: &Edit,
    id: i64,
    demo: bool,
    lang: Language,
    show: bool,
) -> Answer {
    if !trial.after.schedule.is_empty() && !trial.after.goals.is_empty() && trial.after.missing.is_none() {
        if show {
            reply.chart = timeline::chart(trial, edit, demo, None, lang);
        }
        let open = link(
            lang.pick("Explore timeline", "Bekijk tijdlijn", "Sien tydlyn"),
            &format!("#timeline-{id}"),
        );
        if let Some(row) = reply
            .buttons
            .first_mut()
            .filter(|row| row.len() == 1 && row[0]["callback_data"] == "h:amount0")
        {
            row.insert(0, open);
        } else {
            reply.buttons.insert(0, vec![open]);
        }
    }
    reply
}

pub(super) async fn render(
    scope: &Scope,
    l: &ledger::Ledger,
    id: i64,
    mut d: Discussion,
    view: &str,
) -> Result<Answer> {
    if d.prompt == Prompt::Paid && matches!(d.current, Some(Inquiry::Buy { .. })) {
        d.prompt = Prompt::None;
        d.choices.clear();
        return purchase_confirmation(id, d, l);
    }
    let Some(current) = d.current.take() else {
        return Ok(menu(d.language));
    };
    let lang = d.language;
    d.reference = id;
    d.speaker = scope.actor_id;
    if let Inquiry::Trip { rule, cushion } | Inquiry::Compare(Edit::Holiday { rule, cushion }) = &current {
        d.pending.retain(|term| match term {
            Prompt::Total => rule.target.is_none(),
            Prompt::Deposit => rule.deposit.is_none(),
            Prompt::Cushion => cushion.is_none(),
            Prompt::DepositBy => rule.deposit_by.is_none(),
            Prompt::Deadline => rule.deadline.is_none(),
            Prompt::Start => rule.travel_start.is_none(),
            Prompt::End => rule.travel_end.is_none(),
            _ => false,
        });
        if !d.pending.is_empty() {
            let term = d.pending.remove(0);
            let text = ask_for(&term, lang);
            d.current = Some(current);
            return clarify(d, term, text, vec![]);
        }
    }
    let revised = !d.revision.is_empty() && d.revision != l.revision;
    d.prompt = Prompt::None;
    d.choices.clear();
    d.alternative = None;
    d.revision = l.revision.clone();
    let mut reply = match &current {
        Inquiry::Buy {
            name,
            amount,
            reservation: None,
        } => purchase(l, id, name, *amount, view, &mut d),
        Inquiry::Trip { rule, cushion } | Inquiry::Compare(Edit::Holiday { rule, cushion })
            if missing(rule).is_some() =>
        {
            let prompt = missing(rule).ok_or_else(unavailable)?;
            let ask = ask_for(&prompt, lang);
            let mut lines = vec![rule.name.clone()];
            if let Some(total) = rule.target {
                lines.push(format!(
                    "{} {}",
                    lang.amount(total),
                    lang.pick("total.", "totaal.", "altesaam.")
                ));
            } else if prompt == Prompt::Total
                && let Ok(Some(limit)) = forecast::holiday_ceiling(&l.state, rule, *cushion)
            {
                let amount = lang.amount(limit);
                lines.push(say!(
                    lang,
                    "Up to {amount} to keep your goal dates.",
                    "Tot {amount} om jullie doeldatums te behouden.",
                    "Tot {amount} om julle teikendatums te behou."
                ));
            }
            if let Some(line) = travel_line(rule, calendar_check(scope, rule).await.as_ref(), lang) {
                lines.push(line);
            }
            lines.push(ask.into());
            d.prompt = prompt;
            plain(lines.join("\n"))
        }
        Inquiry::Compare(edit @ Edit::Holiday { rule, .. }) => {
            let trial = match l.trial(edit) {
                Ok(item) => item,
                Err(issue) => {
                    d.current = Some(current);
                    return plain(lang.pick(
                        format!("One detail needed · {issue} Reply with corrected terms."),
                        "Controleer de prijs, betaaldata en reisdatums en stuur de juiste gegevens.".into(),
                        "Gaan die prys, betaaldatums en reisdatums na en stuur die regte besonderhede.".into(),
                    ))
                    .row(vec![button(
                        lang.pick("Plan a trip", "Reis plannen", "Beplan ’n reis"),
                        "trip",
                    )])
                    .remember(d);
                }
            };
            let check = calendar_check(scope, rule).await;
            let text = summary(&trial, rule, check.as_ref(), lang, matches!(view, "why" | "compare"));
            let clash = check.as_ref().is_some_and(|c| c.clash.is_some());
            d.alternative = check.and_then(|c| c.alternative);
            let mut buttons = vec![];
            if let Some(amount) = trial.suggested_price.filter(|n| price(*n)) {
                d.choices.push(amount);
                let amount = lang.amount(amount);
                buttons.push(button(
                    &say!(lang, "Try {amount}", "Probeer {amount}", "Probeer {amount}"),
                    "amount0",
                ));
            }
            if rule.travel_start.is_none() {
                buttons.push(button(
                    lang.pick("Check travel dates", "Reisdatums checken", "Gaan reisdatums na"),
                    "start_date",
                ));
            }
            if d.alternative.is_some() {
                buttons.push(button(
                    lang.pick("Find better dates", "Andere datums", "Ander datums"),
                    "dates",
                ));
            }
            let mut reply = plain(text).row(buttons).row(vec![
                button(lang.pick("Try another price", "Andere prijs", "Ander prys"), "price"),
                button(lang.pick("Show why", "Waarom?", "Hoekom?"), "why"),
            ]);
            reply.useful_warning = clash
                || trial.after.missing.is_none() && (trial.after.blocked.is_some() || trial.suggested_price.is_some());
            if let Some(Inquiry::Compare(first @ Edit::Holiday { rule: old, .. })) = &d.earlier {
                let previous = old.target.unwrap_or_default();
                let delta = rule.target.unwrap_or_default() - previous;
                let difference = match delta.cmp(&0) {
                    std::cmp::Ordering::Greater => {
                        format!("{} {}", lang.amount(delta), lang.pick("more", "meer", "meer"))
                    }
                    std::cmp::Ordering::Less => {
                        format!("{} {}", lang.amount(-delta), lang.pick("less", "minder", "minder"))
                    }
                    _ => lang.pick("Same price", "Dezelfde prijs", "Dieselfde prys").into(),
                };
                if (view == "protect" || delta < 0 && !matches!(view, "why" | "compare"))
                    && trial.after.missing.is_none()
                    && trial.after.blocked.is_none()
                    && rule.id == old.id
                    && rule.name == old.name
                    && let Ok(other) = l.trial(first)
                    && let Some((name, date)) = trial.cards.iter().filter(|c| c.rule.id != rule.id).find_map(|card| {
                        let target = trial.after.goal(card.rule.id)?.funded.as_deref()?;
                        let later = other.after.goal(card.rule.id)?.funded.as_deref();
                        later
                            .is_none_or(|d| d > target)
                            .then_some((&card.rule.name, day(target).ok()?))
                    })
                {
                    let when = lang.date(date, "%-d %B");
                    if view != "protect" {
                        reply.text.push_str(&say!(
                            lang,
                            "\n{name} is back on track for {when}.",
                            "\n{name} ligt weer op schema voor {when}.",
                            "\n{name} is weer op koers vir {when}."
                        ));
                    } else {
                        let price = lang.amount(rule.target.unwrap_or_default());
                        let decision = say!(
                            lang,
                            "Choose {price} to keep {name} on {when}.",
                            "Kies {price} om {name} op {when} te houden.",
                            "Kies {price} om {name} op {when} te hou."
                        );
                        reply.text = decision;
                        if let Some(payment) = trial.after.goal(rule.id) {
                            let next = lang.amount(payment.next);
                            reply.text.push_str(&say!(
                                lang,
                                " Set aside {next} for the trip next payday.",
                                " Zet de volgende betaaldag {next} opzij voor de reis.",
                                " Sit volgende betaaldag {next} vir die reis opsy."
                            ));
                        }
                    }
                }
                if view == "compare" {
                    let before = if let Ok(t) = l.trial(first) {
                        let old_check = calendar_check(scope, old).await;
                        let summary = summary(&t, old, old_check.as_ref(), lang, true);
                        if old.id == rule.id && old.name == rule.name {
                            let pair = forecast::Comparison {
                                before: t.after,
                                ..trial.clone()
                            };
                            reply.chart = timeline::chart(&pair, edit, l.demo, Some(previous), lang);
                            reply = reply.row(vec![link(
                                lang.pick("Explore option B", "Bekijk optie B", "Sien opsie B"),
                                &format!("#timeline-{id}"),
                            )]);
                        }
                        summary
                    } else {
                        lang.pick(
                            "These terms are out of date.",
                            "Deze voorwaarden zijn verouderd.",
                            "Hierdie voorwaardes is verouderd.",
                        )
                        .into()
                    };
                    reply.text = format!(
                        "A · {before}\n\nB · {}\n\nB · {difference}. {}",
                        reply.text,
                        lang.pick(
                            "Both use today’s plan.",
                            "Beide gebruiken het huidige plan.",
                            "Albei gebruik die jongste plan."
                        )
                    );
                } else {
                    if delta != 0 && !matches!(view, "why" | "protect") {
                        reply.text.push_str(&format!(
                            "\n{difference} {} {}",
                            lang.pick("than", "dan", "as"),
                            lang.amount(previous)
                        ));
                        if let Ok(t) = l.trial(first)
                            && let (Some(a), Some(b)) = (t.after.goal(old.id), trial.after.goal(rule.id))
                            && a.next != b.next
                            && trial.after.missing.is_none()
                        {
                            let sign = if b.next > a.next { "+" } else { "" };
                            reply.text.push_str(&format!(
                                " · {sign}{} {} ({})",
                                lang.amount(b.next - a.next),
                                lang.pick("next pay", "volgende betaaldag", "volgende betaaldag"),
                                lang.amount(b.next)
                            ));
                        }
                    }
                    reply = reply.row(vec![button(
                        lang.pick("Compare both options", "Vergelijk beide", "Vergelyk albei"),
                        "compare",
                    )]);
                }
            }
            if trial.after.missing.is_some() {
                reply = reply.row(vec![link(
                    lang.pick("Check finances", "Geld bekijken", "Maak Geld oop"),
                    "#money",
                )]);
            } else if view != "compare" {
                reply = with_timeline(reply, &trial, edit, id, l.demo, lang, view == "why");
            }
            if let Some(saved) = d.saved {
                reply.row(vec![link(
                    lang.pick("Review together", "Samen bekijken", "Kyk saam"),
                    &format!("#option-{saved}"),
                )])
            } else {
                if l.demo {
                    reply
                } else {
                    reply.row(vec![button(
                        lang.pick("Save to board", "Op bord bewaren", "Stoor op bord"),
                        "save",
                    )])
                }
            }
        }
        Inquiry::Compare(edit) => match l.trial(edit) {
            Ok(trial) => with_timeline(
                plain(chat::comparison_text(&trial, edit)),
                &trial,
                edit,
                id,
                l.demo,
                lang,
                true,
            ),
            Err(message) => plain(message),
        },
        _ => return Ok(plain(BOARD)),
    };
    if revised {
        let notice = lang.pick(
            "The plan changed, so I recalculated with today’s figures.",
            "Het plan is gewijzigd. Ik heb het opnieuw berekend met de huidige bedragen.",
            "Die plan het verander. Ek het dit met die jongste bedrae herbereken.",
        );
        reply.text = format!("{notice}\n{}", reply.text);
    }
    if view == "photo" {
        reply.text = format!(
            "{}\n{}",
            lang.pick(
                "From the screenshot · Check the total and dates.",
                "Controleer het bedrag en de datums uit de foto.",
                "Gaan die bedrag en datums op die foto na."
            ),
            reply.text
        );
    }
    if view == "dates" {
        reply.text.push_str(lang.pick(
            "\nUsing the same payment terms. Confirm the new quote.",
            "\nIk gebruik dezelfde voorwaarden. Controleer de nieuwe offerte.",
            "\nEk gebruik dieselfde voorwaardes. Bevestig die nuwe kwotasie.",
        ));
    }
    if view == "suggest" {
        for row in &mut reply.buttons {
            row.retain(|button| {
                matches!(
                    button["callback_data"].as_str(),
                    Some("h:why" | "h:amount0" | "h:dates")
                )
            });
        }
        reply.buttons.retain(|row| !row.is_empty());
    }
    if d.paused.is_some() && view.is_empty() && d.prompt == Prompt::None {
        let label = if trip(&current).is_some() {
            lang.pick("Back to the purchase", "Terug naar de aankoop", "Terug na die aankoop")
        } else {
            lang.pick("Back to the trip", "Terug naar de reis", "Terug na die reis")
        };
        reply.buttons.push(vec![button(label, "back")]);
    }
    reply.limit_text();
    d.current = Some(current);
    reply.remember(d)
}
