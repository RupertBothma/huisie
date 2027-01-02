//! Resolve explicitly named groups on the board, without sending board data to the model.
use super::*;
use intake::prices::Line;

fn mentioned(text: &str, name: &str, titles: &[String]) -> bool {
    let title = name.to_lowercase();
    intake::locate(text, &title).is_some()
        || title.split_whitespace().any(|word| {
            word.len() >= 3
                && !matches!(word, "and" | "for" | "the" | "two" | "our" | "van" | "voor" | "die")
                && intake::locate(text, word).is_some()
                && titles
                    .iter()
                    .filter(|s| s.split_whitespace().any(|w| w == word))
                    .count()
                    == 1
        })
}

pub(super) async fn named(
    scope: &Scope,
    line: &Line,
    aside: Option<&Aside>,
    request: &Help,
    lang: Language,
) -> Result<Option<(Lookup, Answer)>> {
    if !line.clear || !line.prices.is_empty() || line.uncertain {
        return Ok(None);
    }
    let previous = match aside {
        Some(Aside::Bills(names))
            if line.has(&[
                "both",
                "those",
                "them",
                "these",
                "that pair",
                "the pair",
                "have they",
                "are they",
                "beide",
                "albei",
            ]) =>
        {
            Some(names)
        }
        _ => None,
    };
    let goals = matches!(request, Help::Lookup { topic: Lookup::Goals } | Help::Status { .. })
        || line.has(&[
            "left to save",
            "save on",
            "hit first",
            "which goal",
            "spaardoel",
            "doelwit",
        ]);
    let bills = matches!(request, Help::Lookup { topic: Lookup::Bills } | Help::Bill { .. }) || previous.is_some();
    if !goals && !bills {
        return Ok(None);
    }
    let ledger = ledger::read(scope).await?;
    if goals && let Some(answer) = compare_goals(&ledger, line, lang)? {
        return Ok(Some((Lookup::Goals, answer)));
    }
    if !bills || !ledger.demo && !crate::household::playground::enabled() {
        return Ok(None);
    }
    let state = &ledger.state;
    let Some(profile) = &state.profile else { return Ok(None) };
    let titles: Vec<_> = profile.bills.iter().map(|b| b.name.to_lowercase()).collect();
    let mut selected: Vec<_> = profile
        .bills
        .iter()
        .filter(|bill| {
            mentioned(&line.text, &bill.name, &titles)
                || bill.name.eq_ignore_ascii_case("gas and electricity") && line.has(&["energy", "energie"])
        })
        .collect();
    if selected.is_empty()
        && let Some(previous) = previous
    {
        selected = profile.bills.iter().filter(|b| previous.contains(&b.name)).collect();
        if selected.len() != previous.len() {
            return Ok(Some((Lookup::Bills, plain(EXPIRED))));
        }
    }
    let payment = matches!(
        request,
        Help::Bill {
            detail: BillDetail::Payment,
            ..
        }
    ) || line.has(&["paid", "cleared", "settled", "debited", "betaald", "betaal"])
        || line.has(&["come out"]) && line.has(&["has", "have", "already"]);
    let counted = matches!(
        request,
        Help::Bill {
            detail: BillDetail::Forecast,
            ..
        }
    ) || line.has(&["forecast", "allowed for", "counted", "included", "begroot", "ingereken"]);
    if let [bill] = selected.as_slice()
        && matches!(request, Help::Lookup { topic: Lookup::Bills })
    {
        let detail = if payment {
            BillDetail::Payment
        } else if counted {
            BillDetail::Forecast
        } else {
            BillDetail::Summary
        };
        let answer = lookup(scope, Lookup::Bills, Some((&bill.name, detail)), lang).await?;
        return Ok(Some((Lookup::Bills, answer)));
    }
    if selected.len() < 2 {
        return Ok(None);
    }
    let forecast = forecast::baseline(state).map_err(|_| unavailable())?;
    if forecast.missing.is_some()
        || selected
            .iter()
            .any(|b| b.date < state.today || forecast.schedule.last().is_none_or(|pay| b.date > pay.date))
    {
        return Ok(Some((
            Lookup::Bills,
            plain(lang.pick(
                "I need up-to-date bill dates in Money.",
                "Ik heb actuele betaaldata nodig in Geld.",
                "Ek het huidige betaaldatums in Geld nodig.",
            )),
        )));
    }
    let mut lines = Vec::new();
    let mut sum = 0_i64;
    let mut before = 0_i64;
    for bill in &selected {
        sum = sum.checked_add(bill.amount).ok_or_else(unavailable)?;
        if profile.next_pay.as_ref().is_some_and(|p| bill.date < *p) {
            before += bill.amount;
        }
        let due = lang.date(day(&bill.date).map_err(|_| unavailable())?, "%A %-d %b");
        lines.push(format!("{} · {} · {due}", bill.name, lang.amount(bill.amount)));
    }
    let total = lang.amount(sum);
    if counted || payment {
        lines.push(say!(
            lang,
            "The forecast counts {total} once.",
            "De prognose telt {total} één keer mee.",
            "Die voorspelling tel {total} een keer."
        ));
        if line.has(&["before payday", "voor betaaldag", "voor salaris"]) && profile.next_pay.is_some() {
            let due = lang.amount(before);
            lines.push(say!(
                lang,
                "{due} is due before payday.",
                "{due} vervalt voor de betaaldag.",
                "{due} is voor betaaldag betaalbaar."
            ));
        }
        if payment {
            lines.push(
                lang.pick(
                    "I can’t confirm payment.",
                    "Ik kan de betaling niet bevestigen.",
                    "Ek kan nie betaling bevestig nie.",
                )
                .into(),
            );
        }
    } else {
        lines.push(format!("{total} {}", lang.pick("in total.", "in totaal.", "altesaam.")));
    }
    let mut answer = plain(lines.join("\n")).row(vec![link(
        lang.pick("Open Money", "Geld bekijken", "Maak Geld oop"),
        "#money",
    )]);
    answer.aside = Some(Aside::Bills(selected.iter().map(|b| b.name.clone()).collect()));
    Ok(Some((Lookup::Bills, answer)))
}

fn compare_goals(ledger: &ledger::Ledger, line: &Line, lang: Language) -> Result<Option<Answer>> {
    let titles: Vec<_> = ledger.state.cards.iter().map(|c| c.rule.name.to_lowercase()).collect();
    let cards: Vec<_> = ledger
        .state
        .cards
        .iter()
        .filter(|c| c.rule.status == Stage::Active && mentioned(&line.text, &c.rule.name, &titles))
        .collect();
    if cards.len() < 2 {
        return Ok(None);
    }
    let plan = forecast::baseline(&ledger.state).map_err(|_| unavailable())?;
    let mut lines = vec![];
    let mut dates = Vec::new();
    for card in &cards {
        let rule = &card.rule;
        let name = &rule.name;
        let mut line = name.clone();
        if let Some(target) = rule.target {
            let left = lang.amount((target - card.actual).max(0));
            let (saved, total) = (lang.amount(card.actual), lang.amount(target));
            line.push_str(&say!(
                lang,
                " · {saved} of {total}, {left} left",
                " · {saved} van {total}, nog {left}",
                " · {saved} van {total}, nog {left}"
            ));
        }
        if plan.missing.is_none()
            && plan.blocked.is_none()
            && let Some(date) = plan.goal(rule.id).and_then(|g| g.funded.as_deref())
        {
            dates.push((date, name));
            line.push_str(&format!(
                " · {}",
                lang.date(day(date).map_err(|_| unavailable())?, "%-d %b %Y")
            ));
        }
        lines.push(line);
    }
    dates.sort();
    if dates.len() == cards.len() && dates[0].0 != dates[1].0 {
        let name = dates[0].1;
        lines.insert(
            0,
            say!(
                lang,
                "On the current plan, {name} comes first.",
                "Volgens het huidige plan is {name} eerst aan de beurt.",
                "Volgens die huidige plan kom {name} eerste."
            ),
        );
    } else if dates.len() < cards.len() {
        lines.push(
            lang.pick(
                "I can’t verify all the dates yet.",
                "Ik kan nog niet alle datums verifiëren.",
                "Ek kan nog nie al die datums bevestig nie.",
            )
            .into(),
        );
    }
    Ok(Some(plain(lines.join("\n"))))
}
