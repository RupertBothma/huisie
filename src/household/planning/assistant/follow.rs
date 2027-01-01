use super::*;

pub(super) fn board_only(lang: Language) -> Answer {
    plain(lang.pick(
        BOARD,
        "Open het privébord om iets vast te leggen of goed te keuren. Er is niets gewijzigd.",
        "Maak die private bord oop om iets aan te teken of goed te keur. Niks het verander nie.",
    ))
    .row(vec![link(
        lang.pick("Open Huisie", "Open Huisie", "Maak Huisie oop"),
        "",
    )])
}

pub(super) fn no_preview(lang: Language) -> Answer {
    plain(lang.pick(
        "Which purchase or trip do you mean? You can reply to its preview or resume a saved option.",
        "Welke aankoop of reis bedoel je? Reageer op het voorbeeld of open een bewaarde optie.",
        "Watter aankoop of reis bedoel jy? Antwoord op die voorbeeld of maak ’n gestoorde opsie oop.",
    ))
    .row(vec![button(
        lang.pick("Saved options", "Bewaarde opties", "Gestoorde opsies"),
        "decide",
    )])
}

pub(super) fn purchase_confirmation(id: i64, d: Discussion, l: &ledger::Ledger) -> Result<Answer> {
    let lang = d.language;
    let Some(Inquiry::Buy {
        name,
        amount,
        reservation: None,
    }) = &d.current
    else {
        return Ok(no_preview(lang));
    };
    if l.demo || d.revision.starts_with("demo-") {
        return Ok(plain(lang.pick(
            "The demo is read-only. Nothing was recorded.",
            "De demo is alleen-lezen. Er is niets geboekt.",
            "Die demo is leesalleen. Niks is aangeteken nie.",
        )));
    }
    if d.prompt != Prompt::None {
        return Ok(plain(ask_for(&d.prompt, lang)));
    }
    let price = lang.amount(*amount);
    plain(say!(
        lang,
        "{name} · {price}. Confirm the amount on the private board. I haven’t recorded anything.",
        "{name} · {price}. Bevestig het bedrag op het privébord. Ik heb nog niets vastgelegd.",
        "{name} · {price}. Bevestig die bedrag op die private bord. Ek het nog niks aangeteken nie."
    ))
    .row(vec![link(
        lang.pick("Confirm purchase", "Aankoop bevestigen", "Bevestig aankoop"),
        &format!("#purchase-{id}"),
    )])
    .remember(d)
}

fn price_of(item: &Inquiry) -> Option<i64> {
    match item {
        Inquiry::Buy { amount, .. } => Some(*amount),
        _ => trip(item)?.target,
    }
}

fn save_prompt(mut d: Discussion, both: bool, demo: bool) -> Result<Answer> {
    let lang = d.language;
    if let Some(id) = d.saved
        && matches!(d.current, Some(Inquiry::Buy { .. }))
    {
        return Ok(plain(lang.pick(
            "That idea is on your board.",
            "Dat idee staat op het bord.",
            "Dié idee is op die bord.",
        ))
        .row(vec![link(
            lang.pick("Open idea", "Bekijk idee", "Sien idee"),
            &format!("#goal-{id}"),
        )]));
    }
    if both && d.saved.is_some() && d.earlier.is_some() && !d.earlier_saved {
        d.switch_options();
    }
    if let Some(id) = d.saved {
        return Ok(plain(lang.pick(
            "This option is already on the board.",
            "Deze optie staat al op het bord.",
            "Hierdie opsie is reeds op die bord.",
        ))
        .row(vec![link(
            lang.pick("Review together", "Samen bekijken", "Kyk saam"),
            &format!("#option-{id}"),
        )]));
    }
    if demo || !d.actions.iter().any(|a| matches!(a.as_str(), "h:save" | "h:why")) {
        return Ok(plain(lang.pick(
            "There’s no complete option to save here. Nothing changed.",
            "Er is hier geen volledige optie om te bewaren. Er is niets veranderd.",
            "Daar is nie ’n volledige opsie om te stoor nie. Niks het verander nie.",
        )));
    }
    let Some(item) = &d.current else {
        return Ok(no_preview(lang));
    };
    let (text, button_text) = if let Some(rule) = trip(item) {
        let name = &rule.name;
        let price = lang.amount(rule.target.ok_or_else(unavailable)?);
        if both && !d.earlier_saved {
            let Some(first) = d.earlier.as_ref().and_then(trip).and_then(|r| r.target) else {
                return Ok(plain(lang.pick(
                    "I only have one quote. What’s the other price?",
                    "Ik heb één offerte. Wat is de andere prijs?",
                    "Ek het net een kwotasie. Wat is die ander prys?",
                )));
            };
            let first = lang.amount(first);
            (
                say!(
                    lang,
                    "Save both {name} options, {first} and {price}? No money will be allocated.",
                    "Beide opties voor {name} bewaren, {first} en {price}? Er wordt geen geld gereserveerd.",
                    "Stoor albei opsies vir {name}, {first} en {price}? Geen geld sal toegewys word nie."
                ),
                lang.pick("Save both options", "Beide opties bewaren", "Stoor albei opsies"),
            )
        } else {
            d.earlier = None;
            (
                say!(
                    lang,
                    "Save the {price} option for {name}? No money will be allocated.",
                    "De optie van {price} voor {name} bewaren? Er wordt geen geld gereserveerd.",
                    "Stoor die opsie van {price} vir {name}? Geen geld sal toegewys word nie."
                ),
                lang.pick("Save option", "Optie bewaren", "Stoor opsie"),
            )
        }
    } else {
        let name = match item {
            Inquiry::Fact(Entry::Idea { name, .. }) | Inquiry::Buy { name, .. } if !both => name,
            _ => return Ok(no_preview(lang)),
        };
        (
            say!(
                lang,
                "Save {name} as an idea? No money will be allocated.",
                "{name} als idee bewaren? Er wordt geen geld gereserveerd.",
                "Stoor {name} as ’n idee? Geen geld sal toegewys word nie."
            ),
            lang.pick("Save idea", "Idee bewaren", "Stoor idee"),
        )
    };
    plain(text).row(vec![button(button_text, "save")]).remember(d)
}

// Text can request a preview or a confirmation. Only an authenticated tap reaches save().
pub(super) async fn follow(scope: Scope, id: i64, mut d: Discussion, action: Follow) -> Result<Answer> {
    use Follow::*;
    let lang = d.language;
    match action {
        StartOver | Dismiss => {
            d.reset();
            let mut answer = if action == StartOver {
                menu(lang)
            } else {
                plain(lang.pick(
                    "Okay, I’ll leave it there.",
                    "Prima, we laten het hierbij.",
                    "Goed, ons los dit daar.",
                ))
            };
            answer.dismissed = true;
            return answer.remember(d);
        }
        Board => return Ok(board_only(lang)),
        Back | BackToTrip | BackToPurchase => return d.back(scope, id, action, None).await,
        _ => (),
    }
    if let Some(pair) = d.basket.take() {
        let l = ledger::read(&scope).await?;
        if d.revision != l.revision {
            return Ok(plain(EXPIRED));
        }
        if pair.has_comparison() && matches!(action, Cheaper | Earlier | Latest | Compare) {
            return pair.version_reply(action, &l, id, lang);
        }
        if matches!(action, Why | Both) {
            return together(&l, id, pair, lang, true);
        }
        if pair.each && matches!(action, PriceLimit | PerPersonLimit) {
            // One cent of headroom keeps the balance strictly above the minimum.
            let check = l.purchase(1, None).ok();
            let limit = check.as_ref().and_then(|p| Some(p.maximum?.min(p.headroom?) / 2));
            if let Some(max) = limit.filter(|v| price(*v)) {
                let amount = lang.amount(max);
                return Ok(plain(say!(
                    lang,
                    "Up to {amount} each for two people today would keep you above the cash minimum.",
                    "Met maximaal {amount} per persoon voor twee blijven jullie vandaag boven het minimumsaldo.",
                    "Met hoogstens {amount} elk vir twee mense bly julle vandag bo die minimum saldo."
                )));
            }
        }
        return Ok(no_preview(lang));
    }
    let Some(current) = &d.current else {
        return Ok(no_preview(lang));
    };
    if action == Proceed
        && d.alternative.is_none()
        && d.actions.iter().any(|a| a == "h:amount0")
        && let [value] = d.choices.as_slice()
        && let Some(changed) = d.amount(*value)
    {
        d.replace(changed);
        return render(&scope, &ledger::read(&scope).await?, id, d, "").await;
    }
    if d.prompt != Prompt::None && !matches!(action, NoDeposit | PriceLimit | TryPrice) {
        return Ok(plain(ask_for(&d.prompt, lang)));
    }
    if action == CheckClash
        && let Some(rule) = trip(current)
    {
        let check = calendar_check(&scope, rule).await;
        let Some(line) = travel_line(rule, check.as_ref(), lang) else {
            return clarify(d, Prompt::Start, ask_for(&Prompt::Start, lang), vec![]);
        };
        let price = lang.amount(rule.target.ok_or_else(unavailable)?);
        let text = format!("{line}\n{} · {price}", rule.name);
        d.alternative = check.and_then(|c| c.alternative);
        d.choices.clear();
        d.reference = id;
        let mut actions = vec![];
        if d.alternative.is_some() {
            actions.push(button(
                lang.pick("Find better dates", "Andere datums", "Ander datums"),
                "dates",
            ));
        }
        actions.push(button(lang.pick("Show why", "Waarom?", "Hoekom?"), "why"));
        return plain(text).row(actions).remember(d);
    }
    let l = ledger::read(&scope).await?;
    let mut view = "";
    match action {
        Bought => return purchase_confirmation(id, d, &l),
        Save | SaveBoth => {
            if !d.revision.is_empty() && d.revision != l.revision && !l.demo {
                return render(&scope, &l, id, d, "").await;
            }
            return save_prompt(d, action == SaveBoth, l.demo);
        }
        Why => view = "why",
        ProtectDates => {
            let on_time = |item: &Inquiry| {
                let Inquiry::Compare(edit @ Edit::Holiday { rule, .. }) = item else {
                    return None;
                };
                let trial = l.trial(edit).ok()?;
                Some(trial.after.on_time(&trial.before, rule.id))
            };
            match (d.earlier.as_ref().and_then(on_time), on_time(current)) {
                (Some(true), Some(false)) => {
                    d.switch_options();
                    view = "protect";
                }
                (Some(false), Some(true)) => view = "protect",
                (Some(_), Some(_)) => view = "compare",
                _ => return Ok(no_preview(lang)),
            }
        }
        Compare | Cheaper | Earlier | Latest => {
            let Some((a, b)) = d.earlier.as_ref().and_then(price_of).zip(price_of(current)) else {
                return Ok(plain(lang.pick(
                    "I have one price. What’s the other one?",
                    "Ik heb één prijs. Wat is de andere?",
                    "Ek het een prys. Wat is die ander een?",
                )));
            };
            if action == Cheaper && a == b {
                return Ok(plain(lang.pick(
                    "Both cost the same. Would you like the first option or the latest one?",
                    "Beide kosten evenveel. Wil je de eerste of de laatste optie?",
                    "Albei kos dieselfde. Wil jy die eerste of die laaste opsie hê?",
                )));
            }
            if action == Earlier && !d.selected_earlier
                || action == Latest && d.selected_earlier
                || action == Cheaper && a < b
            {
                d.switch_options();
            }
            if action == Compare {
                view = "compare";
            }
        }
        NoDeposit => {
            let (Inquiry::Trip { rule, cushion } | Inquiry::Compare(Edit::Holiday { rule, cushion })) = current else {
                return Ok(no_preview(lang));
            };
            let mut rule = rule.clone();
            rule.deposit = None;
            rule.deposit_by = None;
            d.pending.retain(|p| !matches!(p, Prompt::Deposit | Prompt::DepositBy));
            d.replace(chat::trip(rule, *cushion));
        }
        LowerCushion => {
            let Inquiry::Compare(edit @ Edit::Holiday { rule, .. }) = current else {
                return Ok(no_preview(lang));
            };
            let Some(cushion) = l.trial(edit).ok().and_then(|t| t.suggested_cushion) else {
                return Ok(plain(lang.pick(
                    "I can’t find a smaller cushion that helps here. What monthly amount should I try?",
                    "Ik zie geen kleinere buffer die hier helpt. Welk maandbedrag zal ik proberen?",
                    "Ek kry nie ’n kleiner buffer wat hier help nie. Watter maandelikse bedrag moet ek probeer?",
                )));
            };
            d.replace(chat::trip(rule.clone(), Some(cushion)));
        }
        PriceLimit => {
            let limit = match current {
                Inquiry::Trip { rule, cushion } | Inquiry::Compare(Edit::Holiday { rule, cushion }) => {
                    forecast::holiday_ceiling(&l.state, rule, *cushion).ok().flatten()
                }
                Inquiry::Buy { amount, .. } => l.purchase(*amount, None).ok().and_then(|p| p.maximum),
                _ => None,
            };
            let Some(limit) = limit.filter(|v| price(*v)) else {
                return Ok(plain(lang.pick(
                    "I can’t verify a price that keeps the current plan intact.",
                    "Ik kan geen prijs bevestigen waarbij het huidige plan haalbaar blijft.",
                    "Ek kan nie ’n prys bevestig wat die huidige plan sal laat werk nie.",
                )));
            };
            let amount = lang.amount(limit);
            d.choices = vec![limit];
            let advice = if matches!(current, Inquiry::Buy { .. }) {
                spending_limit(&l, limit, lang)
            } else {
                say!(
                    lang,
                    "I’d stay at or below {amount} to keep the current plan.",
                    "Ik zou maximaal {amount} uitgeven om het huidige plan aan te houden.",
                    "Ek sou by {amount} of minder bly om die huidige plan te behou."
                )
            };
            return plain(advice)
                .row(vec![button(
                    &say!(lang, "Try {amount}", "Probeer {amount}", "Probeer {amount}"),
                    "amount0",
                )])
                .remember(d);
        }
        TryPrice => return clarify(d, Prompt::Total, ask_for(&Prompt::Total, lang), vec![]),
        TryDates | Proceed
            if d.alternative.is_some()
                && (action == TryDates || d.choices.is_empty())
                && d.actions.iter().any(|a| a == "h:dates") =>
        {
            d.try_dates().ok_or_else(unavailable)?;
            view = "dates";
        }
        Proceed if d.actions == ["h:save"] => {
            let both = d.earlier.is_some() && !d.earlier_saved;
            return save_prompt(d, both, l.demo);
        }
        Both => {
            return Ok(plain(lang.pick(
                "These are alternatives. To check both together I need two separate costs and when each is due.",
                "Dit zijn alternatieven. Om beide samen te toetsen heb ik twee aparte bedragen en betaaldatums nodig.",
                "Dit is alternatiewe. Om albei saam na te gaan het ek die twee bedrae en betaaldatums nodig.",
            )));
        }
        _ => {
            return Ok(plain(lang.pick(
                "Which option should I check? Nothing has changed.",
                "Welke optie zal ik checken? Er is niets veranderd.",
                "Watter opsie moet ek nagaan? Niks het verander nie.",
            )));
        }
    }
    render(&scope, &l, id, d, view).await
}
