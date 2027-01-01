//! Ground each amount in the speaker’s words before merging it with earlier quotes.
use super::*;

fn has(text: &str, words: &[&str]) -> bool {
    words.iter().any(|w| intake::locate(text, w).is_some())
}

pub(super) fn subject(text: &str) -> Subject {
    if has(
        text,
        &[
            "whole night",
            "whole evening",
            "whole day",
            "date night",
            "entire outing",
            "hele avond",
            "hele aand",
            "in totaal voor alles",
        ],
    ) {
        Subject::Whole
    } else if has(
        text,
        &[
            "food",
            "meal",
            "lunch",
            "dinner",
            "restaurant",
            "menu",
            "breakfast",
            "brunch",
            "eten",
            "diner",
            "aandete",
            "kos",
            "maaltyd",
            "etentje",
            "lunchen",
        ],
    ) {
        Subject::Food
    } else if has(
        text,
        &[
            "taxi",
            "ride",
            "cab",
            "uber",
            "bus",
            "tram",
            "train",
            "trein",
            "rit",
            "transport",
            "parking",
        ],
    ) {
        Subject::Transport
    } else if has(
        text,
        &[
            "ticket",
            "tickets",
            "admission",
            "kaartjes",
            "kaartjies",
            "theatre",
            "show",
            "cinema",
            "concert",
        ],
    ) {
        Subject::Admission
    } else {
        Subject::Other
    }
}

fn category(p: &Price, hint: Option<&PriceFact>) -> Subject {
    let before = p.before.rsplit(['.', ',', '?', '!']).next().unwrap_or_default();
    let before = before.rsplit(" and ").next().unwrap_or(before).trim();
    let after = p.after.split(['.', ',', '?', '!']).next().unwrap_or_default();
    let nearby = subject(before);
    let next = subject(after);
    if next != Subject::Other
        && (after.starts_with("for a ") || after.starts_with("for the ") || after.starts_with("for food"))
    {
        next
    } else if nearby != Subject::Other
        && !before.ends_with("and a")
        && !before.ends_with("plus a")
        && !before.ends_with("plus")
        && !before.ends_with("and")
    {
        nearby
    } else if next != Subject::Other {
        next
    } else {
        hint.map_or(Subject::Other, |h| h.subject)
    }
}

pub(super) fn boundary(p: &Price) -> Option<Role> {
    let before = p.before.rsplit(['.', '?', '!', ';']).next()?.trim();
    let after = p.after.split(['.', '?', '!', ';']).next()?.trim();
    let suffix = |parts: &[&str]| parts.iter().any(|part| before.ends_with(part));
    let prefix = |parts: &[&str]| parts.iter().any(|part| after.starts_with(part));
    if prefix(&[
        "left above",
        "extra above",
        "above our",
        "above the usual",
        "left over and above",
        "above the cash",
        "boven ons",
        "bo ons",
    ]) {
        return Some(ExtraBuffer);
    }
    if suffix(&[
        "price up to",
        "increased to",
        "raised the price to",
        "gone up to",
        "went up to",
    ]) {
        return Some(Cost);
    }
    if suffix(&[
        "at or below",
        "at most",
        "no more than",
        "no higher than",
        "spend up to",
        "budget up to",
        "maximum of",
        "maximaal",
        "hoogstens",
        "nie meer as",
        "niet meer dan",
        "can stretch to",
        "as high as",
        "allowance is",
        "spending budget of",
        "want to spend up to",
    ]) {
        return Some(Maximum);
    }
    if suffix(&["under", "below", "less than", "minder dan", "minder as", "onder"]) {
        return Some(Below);
    }
    if has(
        before,
        &["ideally", "prefer", "aiming", "hope", "target", "liefst", "verkies"],
    ) && !before.contains("but")
    {
        return Some(Target);
    }
    if has(
        before,
        &[
            "cap",
            "ceiling",
            "limit",
            "maximum",
            "limiet",
            "perk",
            "bovengrens",
            "plafond",
        ],
    ) || suffix(&[
        "our budget is",
        "our budget for dinner is",
        "spend up to",
        "we set aside up to",
        "can spend up to",
        "have a budget of",
    ]) || prefix(&[
        "limit",
        "cap",
        "maximum",
        "ceiling",
        "budget",
        "limiet",
        "perk",
        "at most",
        "lunch limit",
        "dinner limit",
        "meal limit",
        "lunch cap",
        "dinner cap",
        "meal cap",
        "dinner budget",
        "lunch budget",
        "food budget",
        "budget for",
    ]) || (has(before, &["keep", "stick", "houden", "hou"]) && suffix(&["to", "within", "op", "by"]))
    {
        return Some(Maximum);
    }
    None
}

fn estimate(line: &Line) -> bool {
    let [a, b] = line.prices.as_slice() else { return false };
    let join = b.before.trim_matches([' ', '.', ',']);
    (a.before.ends_with("between") || a.before.ends_with("tussen")) && matches!(join, "and" | "en")
        || (a.before.ends_with("from") || a.before.ends_with("van")) && matches!(join, "to" | "tot")
        || matches!(join, "–" | "—" | "-")
}

fn conditional(p: &Price) -> bool {
    has(
        &p.after,
        &[
            "only if",
            "if it rains",
            "in case",
            "alleen als",
            "as dit reën",
            "als het regent",
        ],
    ) || has(
        &p.before,
        &[
            "might need",
            "might have",
            "may have to",
            "possibly",
            "if it rains",
            "might also",
            "misschien",
            "dalk",
        ],
    )
}

pub(super) fn quantity(line: &Line, p: &Price) -> Option<i64> {
    if !has(
        &p.after.replace("each way", ""),
        &[
            "each",
            "per person",
            "a person",
            "per head",
            "a head",
            "apiece",
            "per persoon",
            "elk",
            "per ticket",
            "per adult",
            "per guest",
            "per seat",
        ],
    ) && !p.before.ends_with("each is")
    {
        return Some(1);
    }
    headcount(line)
}

pub(super) fn headcount(line: &Line) -> Option<i64> {
    let tokens: Vec<_> = line
        .text
        .split_whitespace()
        .map(|w| w.trim_matches([',', '.', '!', '?']))
        .collect();
    let mut count = None;
    for (i, pair) in tokens.windows(2).enumerate() {
        if (matches!(
            pair[1],
            "tickets"
                | "kaartjes"
                | "kaartjies"
                | "people"
                | "personen"
                | "mense"
                | "adults"
                | "guests"
                | "seats"
                | "volwassenen"
                | "volwassenes"
        ) || pair[1] == "of" && matches!(tokens.get(i + 2), Some(&"us" | &"them"))
            || tokens.get(i + 2) == Some(&"tickets"))
            && let Some(n) = intake::cardinal(pair[0])
        {
            if !(1..=24).contains(&n) || count.is_some_and(|other| other != n) {
                return None;
            }
            count = Some(n)
        }
    }
    count.or(line.two.then_some(2))
}

pub(super) fn hint<'a>(facts: &'a [PriceFact], i: usize, line: &Line, p: &Price) -> Option<&'a PriceFact> {
    let mut found = facts.iter().filter(|f| {
        f.source == i && !f.evidence.is_empty() && f.evidence.len() <= 300 && {
            let span = normalized(&f.evidence);
            intake::locate(&line.text, &span).is_some() && intake::locate(&span, &p.quote).is_some()
        }
    });
    let matched = found.next()?;
    found.next().is_none().then_some(matched)
}

fn contains_extra(line: &Line) -> bool {
    line.prices.len() == 2
        && line.has(&[
            "already including",
            "including the",
            "already included in this",
            "inclusief",
            "insluitend",
        ])
        && !line.has(&["whether", "don't know", "not sure", "maybe"])
}
fn unclear_extra(line: &Line) -> bool {
    line.prices.len() == 2
        && line.has(&["included", "inbegrepen", "ingesluit"])
        && line.has(&[
            "cannot tell",
            "can’t tell",
            "can't tell",
            "not sure whether",
            "unclear whether",
            "weet nie of",
            "weet niet of",
        ])
}
pub(super) fn unpriced(line: &Line) -> Option<Fare> {
    if line.prices.len() > 1
        || !line.has(&[
            "don't yet have",
            "don't know",
            "not sure how much",
            "unknown fare",
            "no price",
            "plus a taxi",
            "plus a cab",
            "pay for parking",
            "plus parking",
            "weet nog niet",
            "weet nog nie",
        ])
    {
        return None;
    }
    if line.has(&["taxi", "cab", "ride home"]) {
        Some(Fare::Taxi)
    } else if line.has(&["parking"]) {
        Some(Fare::Parking)
    } else {
        None
    }
}

pub(super) fn needs_plan(line: &Line, hints: &[PriceFact], i: usize) -> bool {
    estimate(line)
        || unclear_extra(line)
        || contains_extra(line)
        || unpriced(line).is_some()
        || line.prices.iter().any(|p| {
            boundary(p).is_some_and(is_limit)
                || conditional(p)
                || quantity(line, p).is_some_and(|n| n > 2)
                || hint(hints, i, line, p).is_some_and(|f| f.role != Cost)
        })
}

impl Plan {
    fn resolve_extras(&mut self, line: &Line) {
        if self.inclusion && line.prices.is_empty() {
            if line.has(&[
                "already included",
                "it's included",
                "included in",
                "already in",
                "is included",
                "inbegrepen",
                "ingesluit",
            ]) && !line.has(&["not included"])
            {
                self.terms.retain(|term| term.role != Conditional);
                self.inclusion = false;
            } else if line.has(&["extra", "on top", "not included", "comes on top", "apart", "ekstra"]) {
                for term in &mut self.terms {
                    if term.role == Conditional {
                        term.role = Cost;
                    }
                }
                self.inclusion = false;
            }
        }
        if line.prices.is_empty()
            && line.has(&[
                "skip the",
                "drop the",
                "without the",
                "going to walk",
                "walk instead",
                "let's walk",
                "we lopen",
                "ons stap",
            ])
        {
            let item = subject(&line.text);
            if item != Subject::Other
                && self
                    .terms
                    .iter()
                    .filter(|t| t.subject == item && t.role == Conditional)
                    .count()
                    == 1
            {
                self.terms.retain(|t| t.subject != item || t.role != Conditional);
            }
        }
    }
    fn prices(&mut self, line: &Line, index: usize, hints: &[PriceFact], ambiguous: bool) -> Option<Vec<Term>> {
        let range = estimate(line);
        let included = contains_extra(line);
        let mut current: Vec<Term> = vec![];
        if let Some(unit) = self.unit {
            if line.prices.is_empty() {
                if let Some(count) = headcount(line) {
                    let amount = unit.amount.checked_mul(count).filter(|n| price(*n))?;
                    current.push(Term { amount, ..unit });
                    self.unit = None;
                }
            } else if line.has(&[
                "in total",
                "all in",
                "each",
                "per person",
                "a person",
                "per persoon",
                "totaal",
                "altesaam",
            ]) {
                self.unit = None;
            } else {
                return None;
            }
        }
        for (i, p) in line.prices.iter().enumerate() {
            if !price(p.cents) {
                return None;
            }
            let hinted = hint(hints, index, line, p);
            let matching_limit = self
                .terms
                .iter()
                .rev()
                .find(|t| t.actor != line.actor && matches!(t.role, Maximum | Below))
                .filter(|_| {
                    i == 0
                        && !self.terms.iter().any(|t| is_quote(t.role))
                        && has(&p.before, &["mine is", "mine would be", "die van mij is", "myne is"])
                });
            let bare_limit = self.needs_limit && line.prices.len() == 1 && p.before.is_empty() && p.after.is_empty();
            let role = if matching_limit.is_some() || bare_limit {
                Maximum
            } else if ambiguous || included {
                if i == 0 {
                    Cost
                } else if ambiguous {
                    Conditional
                } else if p.cents <= line.prices[0].cents {
                    continue;
                } else {
                    return None;
                }
            } else if range {
                if i == 0 { Low } else { High }
            } else if let Some(role) = boundary(p) {
                role
            } else if conditional(p) {
                Conditional
            } else if has(&p.before, &["quote is", "price is", "meal costs", "costs in total"]) {
                Cost
            } else {
                hinted.map_or(Cost, |h| h.role)
            };
            if role == Unclear {
                return None;
            }
            let mut item = matching_limit.map_or_else(|| category(p, hinted), |old| old.subject);
            if item == Subject::Other && line.prices.len() == 1 && unpriced(line).is_none() {
                item = subject(&line.text);
            }
            if is_limit(role)
                && matches!(item, Subject::Other | Subject::Whole)
                && !matches!(role, Target | ExtraBuffer)
                && has(
                    &p.before,
                    &[
                        "my own limit",
                        "my limit",
                        "raised my",
                        "can stretch",
                        "my maximum",
                        "as high as",
                        "my cap",
                        "mijn limiet",
                        "my perk",
                    ],
                )
                && let Some(previous) = current
                    .iter()
                    .rev()
                    .chain(self.terms.iter().rev())
                    .find(|t| is_limit(t.role) && t.role != ExtraBuffer && t.actor == line.actor)
                && subject(&p.before) != Subject::Whole
            {
                item = previous.subject;
            }
            if role == ExtraBuffer || (item == Subject::Other && is_limit(role)) {
                item = Subject::Whole
            }
            let Some(quantity) = (if is_quote(role) { quantity(line, p) } else { Some(1) }) else {
                if role != Cost || self.unit.is_some() {
                    return None;
                }
                self.unit = Some(Term {
                    actor: line.actor,
                    subject: item,
                    role,
                    amount: p.cents,
                });
                continue;
            };
            let amount = p.cents.checked_mul(quantity).filter(|n| price(*n))?;
            current.push(Term {
                actor: line.actor,
                subject: item,
                role,
                amount,
            });
        }
        if range && let [low, high] = current.as_mut_slice() {
            let kind = subject(&line.text);
            if kind != Subject::Other {
                low.subject = kind;
                high.subject = kind;
            }
        }
        Some(current)
    }
    fn replace_prices(&mut self, current: &mut [Term]) -> Option<()> {
        let mut prices = self.terms.iter().filter(|t| is_quote(t.role));
        let first = prices.next().map(|t| t.subject);
        let multiple = prices.any(|t| Some(t.subject) != first);
        let mut quotes = current.iter_mut().filter(|t| is_quote(t.role));
        let replace = match (quotes.next(), quotes.next()) {
            (Some(new), None) if multiple && new.subject != Subject::Whole => {
                if new.subject == Subject::Other
                    || !self.terms.iter().any(|t| is_quote(t.role) && t.subject == new.subject)
                {
                    return None;
                }
                Some(new.subject)
            }
            (Some(new), None) if new.subject == Subject::Other => {
                new.subject = first
                    .or_else(|| self.terms.iter().find(|t| is_limit(t.role)).map(|t| t.subject))
                    .unwrap_or(Subject::Other);
                None
            }
            _ => None,
        };
        self.terms
            .retain(|t| !is_quote(t.role) || replace.is_some_and(|subject| subject != t.subject));
        Some(())
    }
    pub(super) fn apply(&mut self, line: &Line, index: usize, hints: &[PriceFact]) -> Option<()> {
        if !line.clear && line.partial != Some(Partial::Money)
            || line.uncertain
            || line.prices.len() > 12
            || line.has(&[
                "per week",
                "per month",
                "a month",
                "monthly",
                "per maand",
                "aanbetaling",
                "deposit due",
                "per night",
                "per dag",
            ])
        {
            return None;
        }

        self.resolve_extras(line);
        let ambiguous = unclear_extra(line);
        let mut current = self.prices(line, index, hints, ambiguous)?;
        let fare = self.missing.is_some()
            && current
                .iter()
                .any(|t| t.role == Cost && t.subject == Subject::Transport);
        if fare {
            self.missing = None;
        }
        let mut categories = self
            .terms
            .iter()
            .chain(current.iter())
            .filter(|t| is_limit(t.role) && t.subject != Subject::Whole)
            .map(|t| t.subject);
        if let Some(kind) = categories.next()
            && categories.all(|other| other == kind)
            && self.terms.iter().filter(|t| is_quote(t.role)).count() < 2
            && current.iter().filter(|t| is_quote(t.role)).count() == 1
            && let Some(expense) = current
                .iter_mut()
                .find(|t| is_quote(t.role) && matches!(t.subject, Subject::Other | Subject::Whole))
        {
            expense.subject = kind;
        }
        let replacing = !fare
            && current.iter().any(|term| is_quote(term.role))
            && !costs::adding(line)
            && !line.has(&[
                "on top",
                "another",
                "also need",
                "plus ",
                "extra for",
                "in addition",
                "ook nog",
                "bykomend",
            ]);
        if replacing {
            self.replace_prices(&mut current)?;
        }
        if ambiguous || (replacing && !self.terms.iter().any(|t| t.role == Conditional)) {
            self.inclusion = ambiguous;
        }
        for term in current {
            if is_limit(term.role) {
                self.needs_limit = false;
                self.terms.retain(|old| {
                    old.actor != term.actor
                        || old.subject != term.subject
                        || (old.role == Target) != (term.role == Target)
                        || (old.role == ExtraBuffer) != (term.role == ExtraBuffer)
                        || !is_limit(old.role)
                });
            }
            self.terms.push(term);
        }
        (self.terms.len() <= 16).then_some(())
    }
}
