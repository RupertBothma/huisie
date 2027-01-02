//! Constraints on a quote are never debits. Keep the speaker and the scope local to the preview.
mod check;
mod terms;
mod units;
use super::*;
use Role::*;
use intake::{
    conversation::{PriceFact, Role, Subject, normalized},
    prices::{Line, Partial, Price},
};
use terms::{boundary, hint, needs_plan, subject, unpriced};
use units::{Group, Rate, headcount};

#[derive(Clone, Copy, Serialize, Deserialize)]
struct Term {
    actor: i64,
    subject: Subject,
    role: Role,
    amount: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    rate: Option<Rate>,
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub(super) struct Plan {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) name: Option<String>,
    terms: Vec<Term>,
    #[serde(default)]
    missing: Option<Fare>,
    #[serde(default)]
    inclusion: bool,
    #[serde(default)]
    needs_limit: bool,
    #[serde(default)]
    unit: Option<Term>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    missing_rate: Option<(Group, i64)>,
    #[serde(default)]
    pub(super) window: Option<slots::Search>,
}

#[derive(Clone, Copy, Serialize, Deserialize)]
enum Fare {
    Taxi,
    Parking,
}

fn is_quote(role: Role) -> bool {
    matches!(role, Cost | Low | High | Conditional)
}

fn is_limit(role: Role) -> bool {
    matches!(role, Maximum | Below | Target | ExtraBuffer)
}

impl Plan {
    pub(super) fn awaiting_count(&self) -> bool {
        self.unit.is_some()
    }

    pub(super) fn from_list<'a>(items: impl Iterator<Item = (i64, &'a str, i64)>, ceilings: &[(i64, i64)]) -> Self {
        let terms = items
            .map(|(actor, name, amount)| Term {
                actor,
                rate: None,
                subject: subject(&name.to_lowercase()),
                amount,
                role: Cost,
            })
            .chain(ceilings.iter().map(|&(actor, amount)| Term {
                actor,
                rate: None,
                subject: Subject::Whole,
                amount,
                role: Maximum,
            }))
            .collect();
        Self {
            terms,
            ..Default::default()
        }
    }

    fn change_scope(&mut self, line: &Line) -> Option<()> {
        let scope = subject(&line.text);
        let mut matching = self.terms.iter_mut().filter(|t| {
            t.actor == line.actor
                && matches!(t.role, Maximum | Below | Target)
                && line.prices.first().is_none_or(|p| p.cents == t.amount)
        });
        let limit = matching.next()?;
        if matching.next().is_some() || scope == Subject::Other {
            return None;
        }
        limit.subject = scope;
        Some(())
    }

    // Only quoted line items and hard limits on the entire list can move into an editable preview.
    fn itemised(&self, line: &Line, id: i64, previous: Option<&Basket>, request: &Help) -> Option<Basket> {
        if self.unit.is_some()
            || self.missing_rate.is_some()
            || self.terms.iter().any(|t| t.rate.is_some())
            || self.needs_limit
            || self.missing.is_some()
            || line.prices.is_empty()
        {
            return None;
        }
        let offset = self.terms.len().checked_sub(line.prices.len())?;
        let mut prices = Vec::new();
        let mut ceilings = Vec::new();
        for (index, term) in self.terms.iter().enumerate() {
            let current = index.checked_sub(offset);
            if let Some(i) = current
                && (term.actor != line.actor || term.amount != line.prices[i].cents)
            {
                return None;
            }
            match term.role {
                Cost => prices.push(current?),
                Maximum | Below if term.subject == Subject::Whole => {
                    ceilings.push((term.actor, term.amount - i64::from(term.role == Below)));
                }
                _ => return None,
            }
        }
        if ceilings.is_empty() {
            return None;
        }
        Basket::capped(previous, line, id, &prices, ceilings, request)
    }
}

pub(super) fn new_topic(line: &Line) -> bool {
    line.has(&[
        "unrelated",
        "separate question",
        "separate thing",
        "different question",
        "new question",
        "different plan",
        "something else",
        "ander onderwerp",
        "iets anders",
        "los hiervan",
    ])
}

async fn unclear_money(
    scope: &Scope,
    line: &Line,
    known: Option<&Plan>,
    aside: Option<&Aside>,
    d: &Discussion,
) -> Result<Option<Answer>> {
    let lang = d.language;
    let mut plan = known.cloned().unwrap_or_default();
    let limit = line.prices.iter().any(|p| boundary(p).is_some_and(is_limit));
    if !limit && known.is_none() && !line.has(&["minute", "hour", "each way", "per rit", "per rigting", "uur"]) {
        return Ok(None);
    }
    if limit && known.is_none() && line.prices.len() == 1 && !new_topic(line) {
        seed(&mut plan, d, line, aside);
    }
    plan.needs_limit |= limit;
    let ask = if limit && line.prices.len() == 1 {
        lang.pick(
            "What limit should I use in euros?",
            "Welke limiet in euro’s moet ik gebruiken?",
            "Watter perk in euro moet ek gebruik?",
        )
    } else if limit {
        lang.pick(
            "What price and limit should I check in euros?",
            "Wat zijn de prijs en limiet in euro’s?",
            "Wat is die prys en perk in euro?",
        )
    } else {
        lang.pick(
            "What’s the price in euros?",
            "Wat is de prijs in euro’s?",
            "Wat is die prys in euro?",
        )
    };
    let mut answer = slots::bounded(scope, line, aside, lang)
        .await?
        .unwrap_or_else(|| plain(""));

    if let Some(Aside::Search(window)) = &answer.aside {
        plan.window = Some(window.clone());
    }
    if !answer.text.is_empty() {
        answer.text.push('\n');
    }
    answer.text.push_str(ask);
    answer
        .remember(Discussion {
            language: lang,
            limits: Some(plan),
            ..Default::default()
        })
        .map(Some)
}

fn seed(plan: &mut Plan, d: &Discussion, line: &Line, aside: Option<&Aside>) {
    let target = subject(&line.text);
    let seed = match (&d.current, aside) {
        (_, Some(Aside::Search(s))) if s.cost.is_some() => s.cost.map(|n| (target, n)),
        (
            Some(Inquiry::Buy {
                name,
                amount,
                reservation: None,
            }),
            _,
        ) if d.basket.is_none() && d.other.is_none() => {
            let old = subject(&name.to_lowercase());
            (target == old || target == Subject::Whole || line.has(&["that", "it ", "on top", "also", " in total"]))
                .then_some((old, *amount))
        }
        _ => None,
    };
    if let Some((subject, amount)) = seed {
        plan.terms.push(Term {
            rate: None,
            actor: d.speaker,
            role: Cost,
            subject,
            amount,
        });
    }
}
pub(super) async fn preview(
    scope: &Scope,
    id: i64,
    lines: &[Line],
    d: &Discussion,
    aside: Option<&Aside>,
    request: &Help,
) -> Result<Option<Answer>> {
    let Some(line) = lines.last() else { return Ok(None) };
    let confirms_fee = line.prices.is_empty()
        && d.limits.as_ref().is_some_and(|p| p.inclusion)
        && !line.has(&["forecast", "prognose", "voorspelling"])
        && costs::confirmed_extra(line).is_some();
    if !confirms_fee && line.has(&["included in the"]) {
        return Ok(None);
    }
    if matches!(
        request,
        Help::Explore { .. }
            | Help::Follow {
                action: Follow::Dismiss | Follow::StartOver | Follow::Bought | Follow::Save | Follow::SaveBoth
            }
            | Help::Chat {
                topic: intake::conversation::Topic::CalendarChange
            }
    ) || line.has(&[
        "per month",
        "each month",
        "every month",
        "a month",
        "monthly",
        "per maand",
        "elke maand",
        " per night",
        "per dag",
        "pay a deposit",
        "due by ",
        "instead of ",
        " vs ",
        " versus ",
    ]) {
        return Ok(None);
    }
    let lang = d.language;
    if matches!(request, Help::Outing(_)) && line.prices.len() == 1 && headcount(line).is_none() && units::needed(line)
        || d.basket.is_some() && matches!(request, Help::Revise { .. } | Help::PickItem { .. }) && units::needed(line)
    {
        return Ok(None);
    }
    let hints = match request {
        Help::Terms { facts } if facts.len() <= 16 => facts.as_slice(),
        _ => &[],
    };
    let balance = matches!(
        request,
        Help::Lookup {
            topic: Lookup::SpendingRoom
        }
    );
    if line.prices.is_empty()
        && !(confirms_fee && balance)
        && matches!(
            request,
            Help::Bill { .. } | Help::Lookup { .. } | Help::Dates { .. } | Help::Status { .. }
        )
        && !d
            .limits
            .as_ref()
            .is_some_and(|p| (p.unit.is_some() && headcount(line).is_some()) || p.rate_follow_up(line))
        && !line.has(&[
            "minut",
            "each way",
            "an hour",
            "per rit",
            "skip the",
            "drop the",
            "without the",
            "that limit",
        ])
    {
        return Ok(None);
    }
    let independent = d.limits.is_some()
        && !line.prices.is_empty()
        && !costs::adding(line)
        && subject(&line.text) == Subject::Other
        && (line.has(&["buy a ", "buy an ", "buy this ", "buy the ", "get a ", "kopen", "koop "])
            || matches!(request,Help::Plan{question,..} if matches!(question.ask,Ask::Afford|Ask::Holiday)
            && question.name.as_ref().is_some_and(|name| intake::locate(&line.text,&name.to_lowercase()).is_some())));
    let clear = new_topic(line) || independent;
    let known = d.limits.as_ref().filter(|_| !clear);
    let remembered = known.and_then(|plan| plan.window.clone()).map(Aside::Search);
    let aside = remembered.as_ref().or(aside.filter(|_| !clear));
    let rescope = lines.len() == 1
        && !clear
        && line.clear
        && !line.uncertain
        && line.prices.len() <= 1
        && (known.is_some() || d.basket.is_some())
        && subject(&line.text) != Subject::Other
        && (line.has(&["i meant ", "ik bedoel ", "ek bedoel "]) && subject(&line.text) == Subject::Whole
            || line.has(&[
                "was for ",
                "for food only",
                "for the meal only",
                "only for the meal",
                "i meant the limit",
                "only applies to",
                "geldt alleen voor",
                "net vir die",
            ]));
    let relevant = rescope
        || confirms_fee && known.is_some()
        || known.is_some_and(|p| p.rate_follow_up(line))
        || known.is_some()
            && (!line.prices.is_empty()
                || known.is_some_and(|p| p.unit.is_some() && headcount(line).is_some())
                || known.is_some_and(|p| p.inclusion)
                    && line.has(&["includ", "extra", "on top", "ingesluit", "inbegrepen"])
                || line.has(&["fare", "parking", "walk instead", "going to walk"])
                || line.has(&[
                    "minut",
                    "each way",
                    "an hour",
                    "per rit",
                    "still work",
                    "would that",
                    "how much",
                    "why is",
                    "is that ok",
                ]));
    if line.partial == Some(Partial::Calendar) {
        return unclear_money(scope, line, known, aside, d).await;
    }
    let quote = matches!(request, Help::Chat { .. } | Help::Terms { .. })
        && line.prices.len() == 1
        && subject(&line.text) == Subject::Food
        && line.has(&["altesaam", "kos saam", "in totaal", "costs in total"]);
    let uncounted = d.basket.is_none()
        && line.prices.len() == 1
        && line.has(&["a person", "per adult", "per guest", "per seat"])
        && headcount(line).is_none();
    if !relevant
        && !quote
        && !uncounted
        && !(independent && matches!(request, Help::Terms { .. } | Help::Chat { .. }))
        && !lines.iter().enumerate().any(|(i, l)| needs_plan(l, hints, i))
    {
        return Ok(None);
    }
    let mut plan = known.cloned().unwrap_or_default();
    if rescope {
        if let Some(basket) = &d.basket {
            if d.revision != ledger::read(scope).await?.revision {
                return Ok(Some(plain(EXPIRED)));
            }
            let Some(old) = basket.scoped() else {
                return Ok(Some(costs::unknown(lang)));
            };
            plan = old;
        }
        if plan.change_scope(line).is_none() {
            return Ok(Some(plain(lang.pick(
                "Which of your spending limits should change?",
                "Welke van je limieten wil je wijzigen?",
                "Watter van jou perke moet verander?",
            ))));
        }
    } else {
        if known.is_none()
            && !clear
            && lines.len() == 1
            && (costs::adding(line)
                || line.prices.iter().all(|p| {
                    boundary(p)
                        .or_else(|| hint(hints, 0, line, p).map(|h| h.role))
                        .is_some_and(is_limit)
                }))
        {
            seed(&mut plan, d, line, aside);
        }
        for (i, l) in lines.iter().enumerate() {
            if new_topic(l) {
                plan = Plan::default();
            }
            if l.has(&["going to walk", "walk instead", "let's walk", "we lopen", "ons stap"]) {
                plan.missing = None;
            }
            if plan.apply(l, i, hints).is_none() {
                return Ok(Some(costs::unknown(lang)));
            }
            plan.missing = unpriced(l).or(plan.missing);
        }
    }
    if plan.name.is_none() {
        plan.name = lines.iter().find_map(|l| {
            [
                "dinner",
                "lunch",
                "breakfast",
                "brunch",
                "eten",
                "diner",
                "aandete",
                "meal",
                "tickets",
                "concert",
                "cinema",
                "museum",
                "restaurant",
                "bike",
                "fiets",
            ]
            .into_iter()
            .find(|word| intake::locate(&l.text, word).is_some())
            .map(str::to_owned)
        });
    }
    if plan.terms.is_empty() && plan.unit.is_none() {
        return Ok(None);
    }
    if !rescope
        && lines.len() == 1
        && !matches!(aside, Some(Aside::Search(_)))
        && let Some(basket) = plan.itemised(line, id, d.basket.as_ref().filter(|_| !clear), request)
    {
        let ledger = ledger::read(scope).await?;
        if d.basket.is_some() && d.revision != ledger.revision {
            return Ok(Some(plain(EXPIRED)));
        }
        return together(&ledger, id, basket, lang, false).map(Some);
    }
    let ask_max = subject(&line.text) == Subject::Food && line.has(&["how much", "at most for", "hoeveel"]);
    let mut answer = plan.check(scope, lang, ask_max).await?;
    if let Some(before) = known.and_then(Plan::quoted_total)
        && let Some(after) = plan.quoted_total()
        && before != after
        && (line.has(&[
            "save us",
            "would we save",
            "saving",
            "difference",
            "how much more",
            "scheelt",
            "bespaar",
            "verskil",
        ]) || matches!(
            request,
            Help::Follow {
                action: Follow::Compare
            }
        ))
    {
        let delta = lang.amount((before - after).abs());
        answer.text.push_str(&if after < before {
            say!(
                lang,
                " That saves {delta}.",
                " Dat scheelt {delta}.",
                " Dit spaar {delta}."
            )
        } else {
            say!(
                lang,
                " That’s {delta} more.",
                " Dat is {delta} meer.",
                " Dit is {delta} meer."
            )
        });
    }
    if plan.unit.is_none()
        && let Some(calendar) = slots::bounded(scope, line, aside, lang).await?
    {
        answer.text = format!("{}\n{}", calendar.text, answer.text);
        if let Some(Aside::Search(window)) = &calendar.aside {
            plan.window = Some(window.clone());
        }
        answer.aside = calendar.aside;
        answer.useful_warning |= calendar.useful_warning;
    }
    answer
        .remember(Discussion {
            language: lang,
            reference: id,
            limits: Some(plan),
            paused: d.pause_for(false),
            ..Default::default()
        })
        .map(Some)
}
