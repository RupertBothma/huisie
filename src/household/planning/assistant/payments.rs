//! Read-only trials. Each reply rechecks the agreed plan, including the cushion and other goals.
use super::*;
use intake::prices::Line;

#[derive(Clone, Serialize, Deserialize)]
pub(super) enum Projection {
    Goal {
        goal: i64,
        extra: i64,
    },
    Monthly {
        amount: i64,
        first: Option<String>,
        offset: i64,
    },
    Split {
        total: i64,
        dates: Vec<(i64, Option<String>)>,
    },
}

fn date(lang: Language, s: &str) -> String {
    day(s).map_or_else(|_| s.to_string(), |d| lang.date(d, "%-d %B %Y"))
}

fn issue(f: &forecast::Forecast, lang: Language) -> Option<String> {
    if let Some(reason) = &f.missing {
        return Some(lang.pick(
            reason.clone(),
            "Controleer eerst je bedragen in Geld.".into(),
            "Gaan eers julle bedrae in Geld na.".into(),
        ));
    }
    let reason = f.blocked.as_ref()?;
    if let Some(row) = f.schedule.iter().find(|row| row.free < row.cushion)
        && reason.contains(&row.date)
        && reason.contains("cushion")
    {
        let when = date(lang, &row.date);
        let gap = lang.amount(row.cushion - row.free);
        return Some(say!(
            lang,
            "You’d be {gap} short on {when} with the other savings and cushion intact.",
            "Op {when} kom je {gap} tekort als je de andere spaardoelen en de buffer behoudt.",
            "Op {when} kort julle {gap} om die ander spaardoelwitte en buffer te behou."
        ));
    }
    Some(lang.pick(
        reason.clone(),
        "Dit past niet in de huidige planning. Controleer Geld.".into(),
        "Dit pas nie by die huidige plan nie. Gaan Geld na.".into(),
    ))
}

fn check(l: &ledger::Ledger, after: &forecast::Forecast, lang: Language) -> String {
    if let Some(warning) = issue(after, lang) {
        return warning;
    }
    if after.warning.is_some()
        || !forecast::baseline(&l.state)
            .is_ok_and(|before| before.missing.is_none() && before.blocked.is_none() && after.on_time(&before, 0))
    {
        return lang
            .pick(
                "A goal date is at risk. Check the timeline first.",
                "Een spaardoel loopt gevaar. Controleer de planning.",
                "’n Doelwit is in gevaar. Gaan die tydlyn na.",
            )
            .into();
    }
    lang.pick(
        "This fits while keeping the agreed savings and cushion.",
        "Dit past met behoud van spaardoelen en buffer.",
        "Dit pas met julle spaardoelwitte en buffer.",
    )
    .into()
}

fn missing(lang: Language) -> Answer {
    plain(lang.pick(
        "I need up-to-date figures to check that. Open Money to review them.",
        "Controleer je bedragen in Geld voordat je beslist.",
        "Gaan julle bedrae in Geld na voor julle besluit.",
    ))
    .row(vec![link(
        lang.pick("Open Money", "Geld bekijken", "Sien Geld"),
        "#money",
    )])
}

impl Projection {
    pub fn render(self, l: &ledger::Ledger, id: i64, lang: Language, changed: bool) -> Result<Answer> {
        let today = day(&l.state.today).map_err(|_| unavailable())?;
        let mut lines = Vec::new();
        if changed {
            lines.push(
                lang.pick(
                    "The figures changed. I’ve checked again.",
                    "De bedragen zijn veranderd. Ik heb opnieuw gerekend.",
                    "Die syfers het verander. Ek het weer gekyk.",
                )
                .into(),
            )
        }
        match &self {
            Self::Goal { goal, extra } => {
                let Some(card) = l
                    .state
                    .cards
                    .iter()
                    .find(|c| c.rule.id == *goal && c.rule.status == Stage::Active)
                else {
                    return Ok(missing(lang));
                };
                let mut rule = card.rule.clone();
                let name = &rule.name;
                let Some(rate) = rule.monthly.checked_add(*extra).filter(|n| money(*n)) else {
                    return Ok(missing(lang));
                };
                let per_month = lang.amount(rate);
                if let Some(target) = rule.target {
                    if card.actual >= target {
                        return Ok(plain(say!(
                            lang,
                            "{name} is fully funded.",
                            "{name} is volledig gespaard.",
                            "{name} is ten volle befonds."
                        )));
                    }
                    let gap = lang.amount(target - card.actual);
                    lines.push(say!(
                        lang,
                        "{name} needs {gap} more.",
                        "Nog {gap} voor {name}.",
                        "Nog {gap} vir {name}."
                    ));
                } else {
                    lines.push(name.clone())
                }
                let result = if *extra == 0 {
                    forecast::baseline(&l.state)
                } else {
                    rule.monthly = rate;
                    l.trial(&Edit::Fund { rule }).map(|trial| trial.after)
                };
                let Ok(plan) = result else {
                    return Ok(plain(lang.pick(
                        "That rate doesn’t match the goal’s limits. Check its funding rules first.",
                        "Controleer de onder- en bovengrens van dit doel.",
                        "Gaan die perke van die doelwit na.",
                    )));
                };
                lines.push(if *extra == 0 {
                    say!(
                        lang,
                        "You’re saving {per_month} a month.",
                        "Jullie sparen {per_month} per maand.",
                        "Julle spaar {per_month} per maand."
                    )
                } else {
                    let before = lang.amount(card.rule.monthly);
                    say!(
                        lang,
                        "You’d go from {before} to {per_month} a month.",
                        "De inleg stijgt van {before} naar {per_month} per maand.",
                        "Die bydrae styg van {before} na {per_month} per maand."
                    )
                });
                if let Some(problem) = issue(&plan, lang) {
                    lines.push(problem);
                } else if plan.warning.is_some()
                    || *extra != 0 && !forecast::baseline(&l.state).is_ok_and(|before| plan.on_time(&before, *goal))
                {
                    lines.push(
                        lang.pick(
                            "Another goal could slip. Check the timeline.",
                            "Een doel kan vertraging oplopen.",
                            "’n Doelwit kan later klaar wees.",
                        )
                        .into(),
                    );
                } else if let Some(when) = plan.goal(*goal).and_then(|g| g.funded.as_deref()) {
                    let when = date(lang, when);
                    lines.push(say!(
                        lang,
                        "On track for {when}.",
                        "Op schema voor {when}.",
                        "Op koers vir {when}."
                    ));
                }
            }
            Self::Monthly { amount, first, offset } => {
                let monthly = lang.amount(*amount);
                let annual = lang.amount(*amount * 12);
                lines.push(say!(
                    lang,
                    "{monthly} a month is {annual} over a year.",
                    "{monthly} per maand is {annual} per jaar.",
                    "{monthly} per maand is {annual} per jaar."
                ));
                if let Some(first) = first {
                    let when = date(lang, first);
                    lines.push(say!(
                        lang,
                        "First payment on {when}.",
                        "Eerste betaling op {when}.",
                        "Eerste betaling op {when}."
                    ));
                    if *offset > 0 {
                        let amount = lang.amount(*offset);
                        lines.push(say!(
                            lang,
                            "With {amount} less regular spending each month.",
                            "Met {amount} minder vaste uitgaven per maand.",
                            "Met {amount} minder gewone uitgawes per maand."
                        ));
                    }
                    let bill = Bill {
                        name: "Trial".into(),
                        amount: *amount,
                        date: first.clone(),
                        repeat: Frequency::Monthly,
                    };
                    let Ok(after) = forecast::payments(&l.state, &[bill], *offset) else {
                        return Ok(missing(lang));
                    };
                    lines.push(check(l, &after, lang));
                    if after.blocked.is_some()
                        && after.missing.is_none()
                        && *offset == 0
                        && l.state.profile.as_ref().is_some_and(|p| p.essentials >= *amount)
                    {
                        lines.push(say!(
                            lang,
                            "Try cutting regular spending by {monthly} a month?",
                            "Zal ik {monthly} minder uitgaven per maand proberen?",
                            "Probeer ons {monthly} minder uitgawes per maand?"
                        ));
                    }
                } else {
                    lines.push(
                        lang.pick(
                            "When is the first payment due? I’ll check it against your savings.",
                            "Wanneer is de eerste betaling? Dan check ik de spaardoelen.",
                            "Wanneer is die eerste betaling? Dan gaan ek die spaardoelwitte na.",
                        )
                        .into(),
                    )
                }
            }
            Self::Split { total, dates } => {
                let sum = lang.amount(*total);
                let mut bills = Vec::new();
                let mut parts = Vec::new();
                for (value, scheduled) in dates {
                    let part = lang.amount(*value);
                    if let Some(due) = scheduled {
                        bills.push(Bill {
                            name: "Instalment".into(),
                            date: due.clone(),
                            amount: *value,
                            repeat: Frequency::Once,
                        });
                        parts.push(format!("{part} · {}", date(lang, due)));
                    } else {
                        parts.push(say!(
                            lang,
                            "When is the {part} payment due?",
                            "Wanneer moet je {part} betalen?",
                            "Wanneer is die {part} betaalbaar?"
                        ))
                    }
                }
                lines.push(format!(
                    "{} · {sum}\n{}",
                    lang.pick("Total", "Totaal", "Totaal"),
                    parts.join("\n")
                ));
                if bills.len() == dates.len() {
                    let Ok(after) = forecast::payments(&l.state, &bills, 0) else {
                        return Ok(missing(lang));
                    };
                    let this_month: i64 = bills
                        .iter()
                        .filter(|b| b.date[..7] == today.to_string()[..7])
                        .map(|b| b.amount)
                        .sum();
                    if let Some(gap) = l
                        .state
                        .available()
                        .map(|limit| this_month - limit)
                        .filter(|gap| *gap > 0)
                    {
                        let gap = lang.amount(gap);
                        lines.push(say!(
                            lang,
                            "That’s {gap} over this month’s allowance.",
                            "Dat is {gap} boven het maandbudget.",
                            "Dit is {gap} oor dié maand se perk."
                        ))
                    } else if l.state.available().is_none() {
                        return Ok(missing(lang));
                    } else {
                        lines.push(check(l, &after, lang))
                    }
                }
            }
        }
        plain(lines.join(if matches!(self, Self::Split { .. }) { "\n" } else { " " }))
            .row(vec![link(
                lang.pick("Review plan", "Bekijk planning", "Sien plan"),
                "#money",
            )])
            .remember(Discussion {
                language: lang,
                reference: id,
                revision: l.revision.clone(),
                projection: Some(self),
                ..Default::default()
            })
    }
}

// Preserve the full price even when just the next payment was mentioned by the agent.
fn split(line: &Line, d: &Discussion, today: Date) -> std::result::Result<Projection, String> {
    let lang = d.language;
    let clarify = || {
        lang.pick(
            "What’s the full price, and how much is due on each date?",
            "Wat is het totaal en welk bedrag betaal je op welke datum?",
            "Wat is die totaal en hoeveel betaal julle op elke datum?",
        )
        .to_owned()
    };
    let prices = &line.prices;
    let previous = match d.current.as_ref() {
        Some(Inquiry::Buy { amount, .. }) if d.prompt == Prompt::None => Some(*amount),
        _ => None,
    };
    if prices.is_empty() || prices.len() > 13 {
        return Err(clarify());
    }
    let mut dates = Vec::new();
    let total;
    if let Some((before, _)) = [
        "monthly payments",
        "monthly instalments",
        "monthly installments",
        "termijnen",
        "paaiemente",
    ]
    .iter()
    .find_map(|s| line.text.split_once(s))
    {
        let count = before
            .split_whitespace()
            .next_back()
            .and_then(intake::cardinal)
            .filter(|n| (2..=12).contains(n))
            .ok_or_else(clarify)?;
        if prices.len() > 2 {
            return Err(clarify());
        }
        let part = prices.last().ok_or_else(clarify)?;
        total = if prices.len() == 2 {
            prices[0].cents
        } else {
            previous.ok_or_else(clarify)?
        };
        let first = intake::payment_day(&part.after, today).ok_or_else(clarify)?;
        for n in 0..count {
            let when = first.checked_add(n.months()).map_err(|_| clarify())?;
            dates.push((part.cents, Some(when.to_string())));
        }
    } else {
        let has_total = prices[0].after.starts_with("total")
            || prices[0].after.starts_with("totaal")
            || prices[0].before.ends_with("total")
            || prices.len() > 2 && prices[0].cents == prices[1..].iter().map(|p| p.cents).sum::<i64>();
        total = if has_total {
            prices[0].cents
        } else {
            previous.ok_or_else(clarify)?
        };
        for price in &prices[usize::from(has_total)..] {
            let when = intake::payment_day(&price.after, today);
            dates.push((price.cents, when.map(|d| d.to_string())));
        }
        if dates.len() < 2 {
            return Err(clarify());
        }
    }
    let sum = dates.iter().map(|(value, _)| *value).sum::<i64>();
    if sum != total {
        let (a, b) = (lang.amount(total), lang.amount(sum));
        return Err(say!(
            lang,
            "The payments add up to {b}, but the total is {a}. Which amount should change?",
            "De betalingen zijn samen {b}, maar het totaal is {a}. Welk bedrag moet anders?",
            "Die betalings is saam {b}, maar die totaal is {a}. Watter bedrag verander?"
        ));
    }
    Ok(Projection::Split { total, dates })
}

pub(super) async fn preview(
    scope: &Scope,
    id: i64,
    line: &Line,
    d: &Discussion,
    request: &Help,
) -> Result<Option<Answer>> {
    if matches!(
        request,
        Help::Follow {
            action: Follow::StartOver | Follow::Dismiss | Follow::Bought
        }
    ) {
        return Ok(None);
    }
    let lang = d.language;
    let monthly = line.has(&[
        "a month",
        "each month",
        "every month",
        "monthly",
        "per month",
        "/month",
        "per maand",
        "elke maand",
        "maandelijks",
        "maandeliks",
    ]);
    let payment = line.has(&[
        "instalment",
        "installment",
        "monthly payments",
        "over three months",
        "spread ",
        "termijnen",
        "paaiement",
    ]) || line.prices.len() >= 2
        && (line.has(&[" now ", " now,"]) && !matches!(request, Help::Revise { .. })
            || line.has(&[
                "after payday",
                " later",
                "vandaag en",
                "vandag en",
                "nu en",
                "nou en",
                "pay the rest",
                "balance on",
            ]))
        && !line.has(&["deposit", "trip ", "holiday", "aanbetaling"])
        || line.prices.len() >= 2
            && line.has(&["today and", "today,"])
            && (line.has(&["total", "tomorrow", " on "]) || matches!(d.current, Some(Inquiry::Buy { .. })));
    let hypothetical = line.has(&["can we", "could we", "what if", "would", "we'd", "kunnen we", "kan ons"]);
    if matches!(request, Help::Plan { question, .. } if matches!(question.ask, Ask::Bought | Ask::Paid | Ask::Refund | Ask::Reserve | Ask::Skip))
        && !(payment && hypothetical)
    {
        return Ok(None);
    }
    let named = line.has(&[
        "goal",
        "deposit",
        "target",
        "when could",
        "how much more",
        "how much further",
        "how much have we saved",
        "hoeveel nog",
        "spaardoel",
        "doelwit",
        "wanneer",
    ]) || matches!(request, Help::Lookup { topic: Lookup::Goals });
    let prior = d.projection.as_ref();
    let follow = prior.is_some()
        && (line.has(&[
            "over a year",
            "per year",
            "a year",
            "per jaar",
            "first payment",
            "first debit",
            "would have to change",
            "would need to change",
            "what needs to change",
            "what would it take",
            "what changed",
            "what's changed",
            "check again",
            "does it still fit",
            "wat moet",
            "how much more",
            "regular spending",
            "instead",
        ]) || matches!(request, Help::Follow { action: Follow::Why }));
    if !payment && !named && !follow && !(monthly && !line.prices.is_empty()) && prior.is_none() {
        return Ok(None);
    }
    let today = amsterdam_now()?.date();
    let date = if line.prices.is_empty() {
        intake::payment_day(&line.text, today)
    } else {
        None
    };
    if !line.clear
        || line.uncertain
        || line.prices.iter().any(|p| !price(p.cents))
        || line
            .units()
            .any(|u| u != "each" || !line.text.contains("each month") || line.text.matches("each").count() > 1)
    {
        return Ok((payment || (monthly || follow) && !line.prices.is_empty()).then(|| costs::unknown(lang)));
    }
    let l = ledger::read(scope).await?;
    let changed = !d.revision.is_empty() && d.revision != l.revision;
    let show = |p: Projection| p.render(&l, id, lang, changed).map(Some);
    if payment {
        return match split(line, d, today) {
            Ok(trial) => show(trial),
            Err(answer) => Ok(Some(plain(answer))),
        };
    }
    if let Some(prior) = prior {
        if let [new] = line.prices.as_slice()
            && matches!(
                new.before.as_str(),
                "" | "what about"
                    | "what if"
                    | "how about"
                    | "what if it's"
                    | "what if it was"
                    | "what if it were"
                    | "wat van"
                    | "en"
            )
            && matches!(
                new.after.as_str(),
                "instead"
                    | "more instead"
                    | "extra instead"
                    | "more"
                    | "extra"
                    | "eerder"
                    | "meer"
                    | "meer eerder"
                    | "per maand"
                    | "a month"
                    | "a month instead"
            )
        {
            match prior {
                Projection::Goal { goal, extra } if *extra > 0 || line.has(&["more", "extra", "meer"]) => {
                    return show(Projection::Goal {
                        goal: *goal,
                        extra: new.cents,
                    });
                }
                Projection::Monthly { first, offset, .. } if !line.has(&["more", "extra", "meer"]) => {
                    return show(Projection::Monthly {
                        amount: new.cents,
                        first: first.clone(),
                        offset: *offset,
                    });
                }
                _ => {
                    return Ok(Some(plain(lang.pick(
                        "Which amount should change?",
                        "Welk bedrag wil je aanpassen?",
                        "Watter bedrag moet verander?",
                    ))));
                }
            }
        }
        match prior {
            Projection::Monthly { amount, first, offset } => {
                if let [cut] = line.prices.as_slice()
                    && line.has(&["cut ", "less ", "reduce ", "minder "])
                    && line.has(&["spending", "expenses", "uitgaven", "uitgawes"])
                {
                    return show(Projection::Monthly {
                        amount: *amount,
                        first: first.clone(),
                        offset: cut.cents,
                    });
                }
                if let Some(when) = date
                    && (first.is_none() || follow)
                    && !line.has(&["calendar", " free", "agenda", "kalender"])
                {
                    return show(Projection::Monthly {
                        amount: *amount,
                        first: Some(when.to_string()),
                        offset: *offset,
                    });
                }
            }
            Projection::Split { total, dates }
                if date.is_some() && dates.iter().filter(|(_, when)| when.is_none()).count() == 1 =>
            {
                let mut dates = dates.clone();
                if let Some((_, missing)) = dates.iter_mut().find(|(_, d)| d.is_none()) {
                    *missing = date.map(|d| d.to_string());
                    return show(Projection::Split { total: *total, dates });
                }
            }
            _ => (),
        }
        if follow && line.prices.is_empty() {
            return show(prior.clone());
        }
    }
    let mut matches = l.state.cards.iter().filter(|c| {
        c.rule.status == Stage::Active && intake::locate(&line.text, &c.rule.name.to_lowercase()).is_some()
    });
    let card = matches.next();
    if matches.next().is_some() {
        return Ok(None);
    }
    let goal = card.map(|card| card.rule.id).or_else(|| match prior {
        Some(Projection::Goal { goal, .. })
            if line.has(&[
                "towards it",
                "toward it",
                "that goal",
                "for it",
                "to it",
                "naar dat",
                "daarvoor",
                "daarna",
                "save more",
                "save €",
                "save an extra",
                "meer spaar",
                "meer sparen",
            ]) =>
        {
            Some(*goal)
        }
        _ => None,
    });
    if let Some(goal) = goal {
        if line.prices.is_empty() && named {
            return show(Projection::Goal { goal, extra: 0 });
        }
        if let [amount] = line.prices.as_slice()
            && monthly
        {
            if line.has(&["more", "extra", "increase by", "meer", "verhoog met"]) {
                return show(Projection::Goal {
                    goal,
                    extra: amount.cents,
                });
            }
            return Ok(Some(plain(lang.pick(
                "Is that the new monthly total or an increase?",
                "Is dat het nieuwe maandbedrag of een verhoging?",
                "Is dit die nuwe maandbedrag of ’n verhoging?",
            ))));
        }
    }
    if monthly && !line.prices.is_empty() && !line.has(&["cushion", "buffer", "holiday", "trip ", "reis ", "vakantie"])
    {
        let [cost] = line.prices.as_slice() else {
            return Ok(Some(costs::unknown(lang)));
        };
        if line.has(&["save ", "towards", "deposit", "sparen", "spaar", "goals", "doelwit"])
            && !line.has(&["membership", "subscription", "bill ", "lidmaatschap", "lidmaatskap"])
        {
            return Ok(Some(plain(lang.pick(
                "Which goal should get the monthly contribution?",
                "Voor welk doel wil je maandelijks sparen?",
                "Vir watter doelwit wil julle maandeliks spaar?",
            ))));
        }
        let first = intake::payment_day(&cost.after, today).map(|d| d.to_string());
        return show(Projection::Monthly {
            amount: cost.cents,
            first,
            offset: 0,
        });
    }
    Ok(None)
}
