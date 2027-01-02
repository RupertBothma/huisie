//! Price corrections and offsets are part of the quote, never new expenses.
use super::*;
use intake::prices::Partial;

#[derive(Clone, Serialize, Deserialize)]
pub(in super::super) struct Credit {
    full: i64,
    reduction: i64,
    later: bool,
}

impl Credit {
    pub(super) fn due(&self) -> Option<i64> {
        (price(self.full) && price(self.reduction) && self.full > self.reduction).then(|| {
            if self.later {
                self.full
            } else {
                self.full - self.reduction
            }
        })
    }

    pub(super) fn note(&self, lang: Language) -> String {
        let (gross, credit) = (lang.amount(self.full), lang.amount(self.reduction));
        if self.later {
            say!(
                lang,
                "You pay {gross} now. The {credit} comes back later. ",
                "Je betaalt nu {gross}. De {credit} komt later terug. ",
                "Julle betaal nou {gross}. Die {credit} kom later terug. "
            )
        } else {
            say!(
                lang,
                "At checkout, {gross} − {credit}. ",
                "Bij het afrekenen, {gross} − {credit}. ",
                "By die betaalpunt, {gross} − {credit}. "
            )
        }
    }
}

fn credit_question(lang: Language) -> Answer {
    plain(lang.pick(
        "How much actually leaves your account today, after any discount?",
        "Hoeveel gaat er vandaag van de rekening, na eventuele korting?",
        "Hoeveel gaan vandag van die rekening af, ná enige afslag?",
    ))
}

fn retracted(text: &str) -> bool {
    [
        "sorry",
        "wrong menu",
        "wrong price",
        "wrong line",
        "i meant",
        "correction",
        "scratch that",
        "i misread",
        "ik bedoel",
        "ek bedoel",
        "verkeerde prijs",
        "verkeerde prys",
    ]
    .iter()
    .any(|term| intake::locate(text, term).is_some())
}

fn corrected(lines: &[Line], id: i64) -> Option<Basket> {
    let mut items: Vec<Item> = vec![];
    let mut replaced = false;
    for line in lines {
        if !line.clear && !(lines.len() == 1 && line.partial == Some(Partial::UnclearPlus))
            || line.uncertain
            || line.prices.is_empty()
            || line.unpriced_number
            || line.units().next().is_some()
            || line.has(&[
                " or ",
                "under ",
                "limit",
                "at most",
                "might",
                "maybe",
                "instead of",
                "including",
                "tomorrow",
                "next month",
                "deposit",
                "voucher",
                "discount",
            ])
        {
            return None;
        }
        for (i, p) in line.prices.iter().enumerate() {
            if !price(p.cents) {
                return None;
            }
            if retracted(&p.before) && !items.is_empty() && !p.before.contains("forgot") {
                if replaced
                    || p.before
                        .split_whitespace()
                        .any(|w| matches!(w, "plus" | "add" | "extra" | "another" | "also" | "+" | "and" | "en"))
                {
                    return None;
                }
                let last = items.last_mut()?;
                if last.actor != line.actor && !p.before.contains("that should be") {
                    return None;
                }
                last.actor = line.actor;
                last.amount = p.cents;
                replaced = true;
            } else {
                items.push(entry(line, id, i, None));
            }
        }
    }
    (replaced && total(&items).is_some()).then_some(Basket {
        items,
        ..Default::default()
    })
}

fn included(line: &Line, id: i64) -> Option<Basket> {
    let [gross, fee] = line.prices.as_slice() else {
        return None;
    };
    if !line.has(&["all in", "all-in", "in total", "total", "in totaal", "altesaam"])
        || !["including", "includes", "inclusief", "insluitend"]
            .iter()
            .any(|t| gross.after.ends_with(t))
        || line.has(&[
            "maybe",
            "not sure",
            "not including",
            "excluding",
            "per person",
            "extra ",
            " or ",
            "discount",
            "voucher",
            "each",
            "if it",
            "does that include",
            "limit",
            "under ",
        ])
        || !price(gross.cents)
        || !price(fee.cents)
        || fee.cents >= gross.cents
    {
        return None;
    }
    let mut base = entry(line, id, 0, None);
    base.amount -= fee.cents;
    base.name = None;
    let mut included = entry(line, id, 1, None);
    let name = fee
        .after
        .trim_start_matches("for ")
        .split_whitespace()
        .next()?
        .trim_matches(['.', ',', '?']);
    included.name = Some(label(name)?.to_owned());
    Some(Basket {
        items: vec![base, included],
        ..Default::default()
    })
}

fn hold(l: &ledger::Ledger, lang: Language, fee: i64, blocked: i64) -> Answer {
    let Some(tied_up) = fee.checked_add(blocked).filter(|n| price(*n)) else {
        return unknown(lang);
    };
    let (Ok(spend), Ok(combined)) = (l.purchase(fee, None), l.purchase(tied_up, None)) else {
        return unknown(lang);
    };
    let (Some(left), Some(room), Some(_)) = (spend.left, combined.headroom, combined.maximum) else {
        return plain(combined.message);
    };
    let (paid, hold, unavailable) = (lang.amount(fee), lang.amount(blocked), lang.amount(tied_up));
    let when = day(&combined.low_date).map_or(combined.low_date.clone(), |d| lang.date(d, "%-d %B"));
    let gap = lang.amount(room.abs());
    let cash = if room < 0 {
        say!(
            lang,
            "If the {hold} hold lasts through {when}, you’ll have {unavailable} tied up. That’s {gap} below the cash minimum.",
            "Als de blokkering van {hold} tot en met {when} duurt, is {unavailable} niet beschikbaar. Dat is {gap} onder de ondergrens.",
            "As die {hold} tot en met {when} gehou word, is {unavailable} nie beskikbaar nie. Dit is {gap} onder die kontantminimum."
        )
    } else {
        say!(
            lang,
            "With {hold} on hold, you’d have {unavailable} tied up and {gap} above the cash minimum.",
            "Met {hold} geblokkeerd is {unavailable} niet beschikbaar. Je blijft {gap} boven de ondergrens.",
            "Met {hold} geblokkeer is {unavailable} nie beskikbaar nie. Julle bly {gap} bo die minimum."
        )
    };
    let difference = lang.amount(left.abs());
    let monthly = if left < 0 {
        say!(
            lang,
            "The {paid} charge alone puts you {difference} over budget this month.",
            "Alleen de betaling van {paid} gaat al {difference} over het maandbudget.",
            "Die betaling van {paid} alleen is reeds {difference} oor die maandbegroting."
        )
    } else {
        say!(
            lang,
            "Only {paid} counts as spending, leaving {difference} this month.",
            "Alleen {paid} telt als uitgave. Deze maand blijft {difference} over.",
            "Net {paid} tel as uitgawe. Dié maand bly {difference} oor."
        )
    };
    let mut answer = plain(format!("{cash} {monthly}"));
    answer.useful_warning = room < 0 || left < 0;
    answer
}

pub(in super::super) async fn preview(
    scope: &Scope,
    id: i64,
    lines: &[Line],
    d: &Discussion,
    request: &Help,
) -> Result<Option<Answer>> {
    let line = lines.last().ok_or_else(unavailable)?;
    let lang = d.language;
    let prices = &line.prices;
    // A future reimbursement changes a preview. A refund already received belongs on the board.
    let later_credit = matches!(prices.as_slice(), [p] if p.after.starts_with("back ")
        && line.has(&["get ", "receive "]) && line.has(&["pay the full", "pay full", "up front", "upfront"])
        && !line.has(&["we paid", "i paid", "record ", "log ", "received ", "got back"]));
    if matches!(
        request,
        Help::Follow {
            action: Follow::StartOver | Follow::Dismiss | Follow::Bought
        }
    ) || matches!(request,Help::Plan{question,..}
        if matches!(question.ask,Ask::Bought|Ask::Paid|Ask::Reserve|Ask::Skip|Ask::Holiday)
        || question.ask==Ask::Refund && !(later_credit && d.basket.as_ref().is_some_and(|b|b.credit.is_some())))
    {
        return Ok(None);
    }
    let gross = match &d.current {
        Some(Inquiry::Buy {
            amount,
            reservation: None,
            ..
        }) if d.prompt == Prompt::None => Some(*amount),
        _ => None,
    };
    if lines.len() == 1
        && d.current.is_none()
        && d.limits.is_none()
        && d.basket.is_none()
        && let Some(Partial::UnclearPrice(missing)) = line.partial
        && let [first, second] = prices.as_slice()
        && let Help::Costs {
            action: CostAction::Combine | CostAction::Incomplete,
            items,
            ..
        } = request
        && !unit_price(line)
        && price(first.cents)
        && price(second.cents)
        && line.has(&[" and ", " plus ", " en "])
        && !line.has(&[
            " or ",
            " of ",
            "already",
            "limit",
            "under ",
            "total",
            "including",
            "each",
            "included",
            "inbegrepen",
            "minus",
            "cashback",
            "instead",
            "discount",
            "off ",
            "voucher",
            "korting",
            "afslag",
            "per ",
            "deposit",
        ])
    {
        let known = 1 - missing;
        let item = |i: usize| entry(line, id, i, items.get(i).map(String::as_str));
        if let Some(name) = item(missing).name
            && let Some(other) = item(known).name
            && name != other
        {
            let b = Basket {
                items: vec![item(known)],
                missing: Some(name),
                ..Default::default()
            };
            return together(&ledger::read(scope).await?, id, b, lang, false).map(Some);
        }
    }
    let credited = d
        .basket
        .as_ref()
        .filter(|b| b.editable() && !b.has_comparison() && b.edits.is_empty())
        .and_then(|b| Some((b, b.credit.as_ref()?)))
        .filter(|(b, c)| b.items.first().is_some_and(|x| Some(x.amount) == c.due()));
    let credit = credited.map(|(_, c)| c);
    let later = later_credit
        || line.has(&[
            "cashback",
            "cash back",
            "sends us",
            "send us",
            "pay us back",
            "reimburse",
            "refunds",
            "terugkrijgen",
            "terugbetaal",
        ]);
    let remove_one =
        gross.is_some() && prices.len() == 1 && line.has(&["take off one ", "take off a ", "subtract one "]);
    let off = remove_one
        || line.has(&[
            "discount",
            "voucher",
            "coupon",
            "promo code",
            "korting",
            "afslag",
            "less at checkout",
        ])
        || prices.iter().any(|p| {
            p.after
                .split_whitespace()
                .next()
                .is_some_and(|w| w.trim_matches(['.', ',', '?']) == "off")
        });
    let half = line.has(&["our half", "split the bill", "ons deel", "onze helft"]);
    let hold_words = [
        "also block",
        "block another",
        "card hold",
        "temporary hold",
        "will block",
        "blokkeren",
        "blokkeer",
    ];
    let blocked = line.has(&hold_words);
    let correcting = lines
        .iter()
        .flat_map(|l| &l.prices)
        .skip(1)
        .any(|p| retracted(&p.before) && !p.before.contains("forgot"));
    let recap = prices.is_empty() && line.has(&["counted", "priced twice", "only use the second", "only use the new"]);
    if lines.len() == 1
        && line.clear
        && !line.uncertain
        && !unit_price(line)
        && let [p] = prices.as_slice()
        && price(p.cents)
        && !adding(line)
        && let Some(mut basket) = d
            .basket
            .clone()
            .filter(|b| b.missing.is_some() && b.edits.is_empty() && !b.has_comparison())
        && let Some(i) = basket.named(line)
        && !basket.items[i].fixed
        && !line.has(&[
            "instead of",
            "includes",
            " or ",
            "including",
            "under ",
            "total",
            "totaal",
            "altesaam",
        ])
    {
        let l = ledger::read(scope).await?;
        if l.revision != d.revision {
            return Ok(Some(plain(EXPIRED)));
        }
        basket.items[i].amount = p.cents;
        return together(&l, id, basket, lang, false).map(Some);
    }
    let change_fee = d
        .basket
        .as_ref()
        .is_some_and(|b| b.editable() && !b.has_comparison() && b.edits.is_empty() && !b.each)
        && lines.len() == 1
        && (prices.len() == 1
            && line.has(&[
                "went up to",
                "went down to",
                "rose to",
                "changed to",
                "gestegen naar",
                "verhoog na",
            ])
            || prices.is_empty()
                && line.has(&["is free", "is gratis"])
                && line.has(&["drop", "remove", "skip", "laat weg", "los dit"]));
    let included = if line.clear && !line.uncertain && lines.len() == 1 {
        included(line, id)
    } else {
        None
    };
    if included.is_none()
        && !correcting
        && !change_fee
        && !(recap && d.basket.is_some())
        && !(half && credit.is_some())
        && !(blocked && !prices.is_empty())
        && !((off || later) && (!prices.is_empty() || credit.is_some()))
    {
        return Ok(None);
    }
    if correcting
        && lines.len() == 1
        && line.partial == Some(Partial::UnclearPlus)
        && let Some(mut proposal) = corrected(lines, id)
        && let [base, extra] = proposal.items.as_slice()
        && let Some(sum) = proposal.total()
    {
        let (base, extra, sum) = (lang.amount(base.amount), lang.amount(extra.amount), lang.amount(sum));
        let mut reply = plain(say!(
            lang,
            "I heard the correction to {base}. Is the {extra} extra? That would make {sum} in all.",
            "Ik hoorde de correctie naar {base}. Komt die {extra} erbij? Dan is het samen {sum}.",
            "Ek het die regstelling na {base} gehoor. Kom die {extra} by? Dan is dit saam {sum}."
        ));
        proposal.pending = proposal.items.pop();
        reply.aside = Some(Aside::Extra);
        return reply
            .remember(proposal.context(id, &ledger::read(scope).await?, lang))
            .map(Some);
    }
    if !line.clear || line.uncertain || prices.iter().any(|p| !price(p.cents)) {
        return Ok(Some(unknown(lang)));
    }
    let l = ledger::read(scope).await?;
    let show = |basket| together(&l, id, basket, lang, false).map(Some);
    if correcting {
        return match corrected(lines, id) {
            Some(b) => show(b),
            None => Ok(Some(unknown(lang))),
        };
    }
    if let Some(b) = included {
        return show(b);
    }
    if !d.revision.is_empty() && d.revision != l.revision && (prices.len() < 2 || recap) {
        return Ok(Some(plain(EXPIRED)));
    }
    if change_fee && let Some(mut basket) = d.basket.clone() {
        let mut matched = basket.items.iter().enumerate().filter(|(_, i)| i.mentioned(&line.text));
        let Some((pos, _)) = matched.next().filter(|_| matched.next().is_none()) else {
            return Ok(Some(unknown(lang)));
        };
        if basket.items[pos].fixed || line.has(&["each", "per person", "might", "maybe", " or "]) {
            return Ok(Some(unknown(lang)));
        }
        if let [v] = prices.as_slice() {
            basket.items[pos].amount = v.cents;
        } else {
            basket.items.remove(pos);
        }
        return show(basket);
    }
    if recap && let Some(b) = &d.basket {
        return together(&l, id, b.clone(), lang, true).map(Some);
    }
    if blocked {
        let amounts = match prices.as_slice() {
            [hold] => gross.map(|fee| (fee, hold.cents)),
            [first, second] if !unit_price(line) && !line.has(&[" or ", "under ", "limit", "included"]) => {
                let before = hold_words.iter().any(|marker| first.before.contains(marker));
                let follows = ["card hold", "temporary hold"]
                    .iter()
                    .any(|marker| first.after.starts_with(marker));
                if before || follows {
                    Some((second.cents, first.cents))
                } else {
                    Some((first.cents, second.cents))
                }
            }
            _ => None,
        };
        return Ok(Some(
            amounts.map_or_else(|| unknown(lang), |(fee, blocked)| hold(&l, lang, fee, blocked)),
        ));
    }
    if half && let Some((original, c)) = credited {
        if !c.later || c.reduction * 2 != c.full || !prices.is_empty() {
            return Ok(Some(credit_question(lang)));
        }
        let mut b = original.clone();
        b.items.first_mut().ok_or_else(unavailable)?.amount = c.reduction;
        b.credit = None;
        return show(b);
    }
    if prices.is_empty() && credit.is_some() && line.has(&["subtract", "minus", "take off", "aftrekken", "aftrek"]) {
        return show(d.basket.clone().ok_or_else(unavailable)?);
    }
    if prices.len() == 1
        && (line.has(&[
            "after the voucher",
            "after discount",
            "after the discount",
            "na korting",
            "na afslag",
        ]) || gross.is_none() && credit.is_none() && off && !later)
    {
        return Ok(None);
    }
    if line.units().next().is_some()
        || line.has(&[
            "under ",
            "limit",
            "up to ",
            "not ",
            "invalid",
            "expired",
            "hasn't",
            "isn't",
            "won't",
            "couldn't",
            "no longer",
            "might",
            "maybe",
            " or ",
            "if we get",
            "off if",
            "off when",
            "minimum spend",
            "don't",
            "doesn't",
            "excluding",
            "per month",
            "including",
            "deposit",
        ])
    {
        return Ok(Some(credit_question(lang)));
    }
    let (full, reduction) = match prices.as_slice() {
        [discount, full]
            if !later
                && matches!(
                    discount.after.as_str(),
                    "off" | "off a" | "off an" | "off the" | "off that" | "off this"
                ) =>
        {
            (full.cents, discount.cents)
        }
        [full, discount]
            if !["voucher", "discount", "off", "cashback", "refund"]
                .iter()
                .any(|term| intake::locate(&full.before, term).is_some()) =>
        {
            (full.cents, discount.cents)
        }
        [discount] if let Some(full) = credit.map(|c| c.full).or(gross) => (full, discount.cents),
        _ => return Ok(Some(credit_question(lang))),
    };
    if !later
        && let [_, saving] = prices.as_slice()
        && intake::locate(&saving.before, "after").is_some()
    {
        let item = entry(line, id, 0, None);
        return show(Basket {
            items: vec![item],
            ..Default::default()
        });
    }
    if !later
        && !line.has(&["subtract", "minus", "applied", "korting", "afslag", "less at checkout"])
        && intake::locate(&line.text, "off").is_none()
    {
        return Ok(Some(credit_question(lang)));
    }
    let credit = Credit { full, reduction, later };
    let Some(amount) = credit.due() else {
        return Ok(Some(credit_question(lang)));
    };
    if prices.len() == 1
        && let Some((original, _)) = credited
    {
        let mut b = original.clone();
        b.items.first_mut().ok_or_else(unavailable)?.amount = amount;
        b.credit = Some(credit);
        return show(b);
    }
    let item = Item {
        name: None,
        amount,
        actor: line.actor,
        turn: id,
        fixed: false,
    };
    show(Basket {
        items: vec![item],
        credit: Some(credit),
        ..Default::default()
    })
}
