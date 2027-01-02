//! A quantity belongs to one rate. Shared charges never inherit a headcount.
use super::*;

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum Group {
    Adults,
    Children,
    General,
}

#[derive(Clone, Copy, Serialize, Deserialize)]
pub(super) struct Rate {
    pub(super) group: Group,
    count: i64,
    each: i64,
}

fn tokens(text: &str) -> impl DoubleEndedIterator<Item = &str> {
    text.split_whitespace()
        .map(|w| w.trim_matches([',', '.', '!', '?', ':', ';']))
}

fn group(word: &str) -> Option<Group> {
    match word {
        "adults" | "adult" | "grown-ups" | "grown-up" | "volwassene" | "volwassenen" | "volwassenes" => {
            Some(Group::Adults)
        }
        "children" | "child" | "kid" | "kids" | "kinderen" | "kind" | "kinders" => Some(Group::Children),
        _ => None,
    }
}

fn counts(text: &str) -> Vec<(Group, i64)> {
    let words: Vec<_> = tokens(text).collect();
    let mut found = vec![];
    for (i, pair) in words.windows(2).enumerate() {
        let Some(mut n) = intake::cardinal(pair[0]) else {
            continue;
        };
        if let Some(tens) = i.checked_sub(1).and_then(|j| intake::cardinal(words[j])) {
            n = if (20..=90).contains(&tens) && tens % 10 == 0 && (1..=9).contains(&n) {
                tens + n
            } else {
                -1
            };
        }
        let next = words.get(i + 2).copied().unwrap_or("");
        if let Some(g) = group(pair[1]) {
            found.push((g, n));
        } else if matches!(
            pair[1],
            "tickets"
                | "kaartjes"
                | "kaartjies"
                | "people"
                | "persons"
                | "personen"
                | "mense"
                | "guests"
                | "seats"
                | "passengers"
                | "travellers"
                | "riders"
        ) || matches!(next, "tickets" | "kaartjes" | "kaartjies")
            || pair[1] == "of" && matches!(next, "us" | "them")
            || pair[1] == "extra" && next.ends_with('s') && !duration(next)
        {
            found.push((Group::General, n));
        }
    }
    found
}

fn duration(word: &str) -> bool {
    matches!(
        word,
        "hour"
            | "hours"
            | "min"
            | "minute"
            | "minutes"
            | "days"
            | "day"
            | "nights"
            | "night"
            | "weeks"
            | "months"
            | "years"
            | "courses"
            | "uur"
            | "uren"
            | "minuten"
            | "dae"
            | "dagen"
            | "nagte"
            | "nachten"
    )
}

fn valid(n: i64) -> bool {
    (1..=24).contains(&n)
}

pub(super) fn headcount(line: &Line) -> Option<i64> {
    let counts = counts(&line.text);
    match counts.as_slice() {
        [] if line.two => Some(2),
        [] if line.prices.is_empty() => intake::cardinal(&line.text).filter(|n| valid(*n)),
        [(.., n)] if valid(*n) => Some(*n),
        _ => None,
    }
}

fn local(p: &Price) -> (&str, &str) {
    let mut before = p.before.as_str();
    let mut after = p.after.as_str();
    for split in [". ", ", ", "? ", "! ", " and ", " plus ", " en "] {
        if let Some((_, tail)) = before.rsplit_once(split) {
            before = tail;
        }
        if let Some((head, _)) = after.split_once(split) {
            after = head;
        }
    }
    if before.ends_with(['.', ',', '?', '!']) || [" and", " plus", " en"].iter().any(|s| before.ends_with(s)) {
        before = "";
    }
    (before, after)
}

fn unit(p: &Price) -> bool {
    let (before, after) = local(p);
    let after = after.trim_end_matches([',', '.', '!', '?']);
    !after.starts_with("each way")
        && !after.starts_with("each of us")
        && ([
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
            "per child",
            "per kid",
            "per guest",
            "per passenger",
            "per rider",
            "per traveller",
            "per seat",
            "per kind",
            "per volwassene",
        ]
        .iter()
        .any(|s| {
            after
                .strip_prefix(s)
                .is_some_and(|tail| tail.is_empty() || tail.starts_with(|c: char| !c.is_alphabetic()))
        }) || before.ends_with("each is")
            || after.split_whitespace().nth(1).is_some_and(|w| w == "each"))
}

fn at_rate(before: &str) -> bool {
    [" at", " à", " teen"].iter().any(|s| before.ends_with(s))
}

pub(super) fn needed(line: &Line) -> bool {
    if !line
        .prices
        .iter()
        .any(|p| unit(p) || at_rate(&p.before) && !counts(local(p).0).is_empty())
        || line.has(&[" or ", " versus ", " vs ", " per month", "a month", "each month"])
    {
        return false;
    }
    let c = counts(&line.text);
    line.prices.len() > 1 || !line.two || c.iter().any(|(g, n)| *g != Group::General || *n != 2)
}

impl Rate {
    pub(super) fn read(line: &Line, p: &Price, fact: Option<&PriceFact>) -> Option<Option<Self>> {
        let (before, after) = local(p);
        let mut mentions = counts(before);
        if mentions.is_empty() && unit(p) {
            mentions = counts(after);
        }
        let at_price = at_rate(before);
        let hint = fact
            .and_then(|f| f.quantity.as_deref().map(|q| (f, q)))
            .and_then(|(f, q)| {
                let q = normalized(q);
                (q.len() <= 80
                    && tokens(&q).count() > 1
                    && !tokens(&q).any(duration)
                    && intake::locate(&normalized(&f.evidence), &q).is_some()
                    && (intake::locate(before, &q).is_some() || intake::locate(after, &q).is_some()))
                .then_some(q)
            });
        if !unit(p) && !(at_price && (!mentions.is_empty() || hint.is_some())) {
            return Some(None);
        }
        let kind = tokens(before)
            .rev()
            .find_map(group)
            .or_else(|| tokens(after).find_map(group))
            .or_else(|| mentions.first().map(|(g, _)| *g))
            .unwrap_or(Group::General);
        if mentions.is_empty()
            && let Some(n) = hint
                .as_deref()
                .and_then(|q| tokens(q).next())
                .and_then(intake::cardinal)
        {
            mentions.push((kind, n));
        }
        let count = match mentions.as_slice() {
            [(g, n)] if *g == kind => *n,
            [] => {
                let all = counts(&line.text);
                let mut matching = all.iter().filter(|(g, _)| *g == kind);
                if let Some((_, n)) = matching.next() {
                    if matching.next().is_some() {
                        return None;
                    }
                    *n
                } else if all.is_empty() && line.two && kind == Group::General {
                    2
                } else {
                    0
                }
            }
            _ => return None,
        };
        (count == 0 && mentions.is_empty() || valid(count)).then_some(Some(Self {
            group: kind,
            count,
            each: p.cents,
        }))
    }

    pub(super) fn amount(self) -> Option<i64> {
        self.count.checked_mul(self.each).filter(|n| price(*n))
    }

    pub(super) fn pending(self) -> bool {
        self.count == 0
    }

    pub(super) fn with_count(self, n: i64) -> Self {
        Self { count: n, ..self }
    }
}

fn conditional_free(line: &Line) -> bool {
    line.has(&[
        "under ",
        "younger than",
        "older than",
        "below ",
        "aged ",
        "if ",
        "only when",
        "up to ",
        "onder ",
        "jonger dan",
        "jonger as",
    ])
}

fn paying_count(line: &Line, kind: Group, count: i64) -> Option<i64> {
    if conditional_free(line) {
        return None;
    }
    let waived = if line.has(&["one of", "one ticket", "one place"]) {
        1
    } else {
        match counts(&line.text).as_slice() {
            [(g, n)] if *g == kind => *n,
            [] if line.has(&["all ", "free entry", "free admission", "gratis"])
                || tokens(&line.text).any(|s| group(s) == Some(kind))
                || line.text == "free" =>
            {
                count
            }
            _ => return None,
        }
    };
    (1..=count).contains(&waived).then_some(count - waived)
}

fn free_entry(line: &Line) -> bool {
    line.prices.is_empty()
        && !line.has(&[
            "not free",
            "aren't free",
            "isn't free",
            "no longer free",
            "niet gratis",
            "nie gratis",
        ])
        && (matches!(line.text.as_str(), "free" | "gratis")
            || line.has(&[
                "gets in free",
                "get in free",
                "travel free",
                "go free",
                "goes free",
                "rides free",
                "free entry",
                "free admission",
                "for free",
                "gratis",
            ])
            || tokens(&line.text).any(|w| group(w).is_some()) && line.has(&["are free", "is free"]))
}

impl Plan {
    // A picture can supply a rate, never the number of people or consent to pay.
    pub(in super::super) fn photo_rate(actor: i64, request: &Help, lang: Language) -> Option<(Self, String)> {
        let Help::Plan { question, checks } = request else {
            return None;
        };
        if question.ask != Ask::Afford
            || question.amount.is_some()
            || question.deposit.is_some()
            || !checks.uncertain.is_empty()
            || !(1..=2).contains(&checks.evidence.len())
        {
            return None;
        }
        let mut plan = Self::default();
        for span in &checks.evidence {
            if span.field != intake::Field::Amount || span.source.unwrap_or(0) != 0 {
                return None;
            }
            let text = normalized(&span.text);
            let (label, euros) = text.split_once('€')?;
            let amount = intake::parse_euros(&format!("€{euros}")).filter(|v| price(*v))?;
            let term = Term {
                actor,
                amount,
                role: Cost,
                subject: Subject::Other,
                rate: None,
            };
            match label.trim().trim_end_matches(':') {
                "per person" | "per head" | "per persoon" if plan.unit.is_none() => {
                    plan.unit = Some(Term {
                        subject: Subject::Admission,
                        rate: Some(Rate {
                            group: Group::General,
                            each: amount,
                            count: 0,
                        }),
                        ..term
                    });
                }
                "service fee" | "booking fee" | "reserveringskosten" | "besprekingsfooi" if plan.terms.is_empty() => {
                    plan.terms.push(term)
                }
                _ => return None,
            }
        }
        let each = lang.amount(plan.unit?.amount);
        let once = plan
            .terms
            .first()
            .map(|t| {
                let fee = lang.amount(t.amount);
                say!(
                    lang,
                    " plus one {fee} fee",
                    " plus één keer {fee}",
                    " plus eenmalig {fee}"
                )
            })
            .unwrap_or_default();
        let text = say!(
            lang,
            "I read {each} per person{once}. How many people?",
            "Ik lees {each} per persoon{once}. Voor hoeveel mensen?",
            "Ek lees {each} per persoon{once}. Vir hoeveel mense?"
        );
        Some((plan, text))
    }

    pub(super) fn pending_group(&mut self, line: &Line) -> Option<()> {
        if !self
            .terms
            .iter()
            .any(|t| t.rate.is_some_and(|r| r.group != Group::General))
        {
            return Some(());
        }
        for (g, n) in counts(&line.text) {
            if g == Group::General || self.terms.iter().any(|t| t.rate.is_some_and(|r| r.group == g)) {
                continue;
            }
            if !valid(n) || self.missing_rate.is_some() {
                return None;
            }
            self.missing_rate = Some((g, n));
        }
        Some(())
    }

    pub(super) fn rate_follow_up(&self, line: &Line) -> bool {
        let group_named = tokens(&line.text).any(|s| group(s).is_some());
        if self.missing_rate.is_some() {
            return group_named
                || line.prices.len() == 1 && (line.prices.iter().any(unit) || line.prices[0].before.is_empty())
                || free_entry(line);
        }
        self.terms.iter().any(|t| t.rate.is_some())
            && (line.prices.is_empty()
                && (!counts(&line.text).is_empty()
                    || free_entry(line)
                    || line.has(&[
                        "counted",
                        "worked it out",
                        "how did",
                        "why",
                        "fewer",
                        "one less",
                        "one more",
                    ]))
                || line.prices.len() == 1 && group_named)
    }

    // Work on a copy of the active preview. An ambiguous correction must leave every line intact.
    pub(super) fn revise_rates(&mut self, line: &Line) -> Option<bool> {
        let stated = tokens(&line.text).find_map(group);
        let free = free_entry(line);
        if let Some(rate) = self.unit.and_then(|t| t.rate) {
            if rate.group != Group::General && stated.is_some_and(|group| group != rate.group) {
                return Some(true);
            }
            if free {
                let left = paying_count(line, rate.group, rate.count)?;
                let mut term = self.unit.take()?;
                if left > 0 {
                    let rate = rate.with_count(left);
                    term.amount = rate.amount()?;
                    term.rate = Some(rate);
                    self.terms.push(term);
                }
                return Some(true);
            }
            if headcount(line).is_some() {
                return Some(false);
            }
        }
        if !self.rate_follow_up(line) {
            return Some(false);
        }
        if let Some((g, count)) = self.missing_rate {
            if stated.is_some_and(|other| other != g) || !free && line.prices.is_empty() {
                return Some(true);
            }
            if free {
                let left = paying_count(line, g, count)?;
                self.missing_rate = (left > 0).then_some((g, left));
                return Some(true);
            }
            let [p] = line.prices.as_slice() else { return None };
            let rate = Rate {
                group: g,
                count,
                each: p.cents,
            };
            if count > 1 && !unit(p) && !line.has(&["each", "per ", "elk", "in total", "all together", "totaal"]) {
                return None;
            }
            let total = line.has(&["in total", "all together", "totaal"]);
            self.terms.push(Term {
                actor: line.actor,
                subject: Subject::Admission,
                role: Cost,
                amount: if total { p.cents } else { rate.amount()? },
                rate: (!total).then_some(rate),
            });
            self.missing_rate = None;
            return Some(true);
        }
        let changes = counts(&line.text);
        let mut updated = false;
        if !free {
            for (g, n) in changes {
                let mut matching = self.terms.iter_mut().filter(|t| t.rate.is_some_and(|r| r.group == g));
                let term = matching.next()?;
                if !valid(n) || matching.next().is_some() {
                    return None;
                }
                let rate = term.rate?.with_count(n);
                term.amount = rate.amount()?;
                term.rate = Some(rate);
                updated = true;
            }
        }
        if !line.prices.is_empty() || !updated && (free || line.has(&["one less", "one fewer", "one more"])) {
            let mut matching = self
                .terms
                .iter()
                .enumerate()
                .filter(|(_, t)| t.rate.is_some_and(|r| stated.is_none_or(|g| g == r.group)));
            let (i, term) = matching.next()?;
            if matching.next().is_some() {
                return None;
            }
            let mut rate = term.rate?;
            if let [p] = line.prices.as_slice() {
                if rate.count > 1 && !unit(p) && !line.has(&["price", "fare", "rate", "prijs", "prys"]) {
                    return None;
                }
                rate.each = p.cents;
            } else if free && conditional_free(line) {
                if self.unit.is_some() {
                    return None;
                }
                self.unit = Some(Term {
                    amount: rate.each,
                    ..self.terms.remove(i)
                });
                return Some(true);
            } else if free {
                rate.count = paying_count(line, rate.group, rate.count)?;
            } else if line.has(&["one less", "one fewer"]) {
                rate.count -= 1;
            } else if line.has(&["one more"]) {
                rate.count += 1;
            } else {
                return None;
            }
            if rate.count == 0 {
                self.terms.remove(i);
            } else {
                if !valid(rate.count) {
                    return None;
                }
                self.terms[i].amount = rate.amount()?;
                self.terms[i].rate = Some(rate);
            }
        }
        Some(true)
    }

    pub(super) fn breakdown(&self, lang: Language) -> Option<String> {
        if !self.terms.iter().any(|t| t.rate.is_some())
            || self.terms.iter().any(|t| matches!(t.role, Low | High | Conditional))
        {
            return None;
        }
        let parts: Vec<String> = self
            .terms
            .iter()
            .filter(|t| t.role == Cost)
            .map(|t| {
                t.rate.map_or_else(
                    || lang.amount(t.amount),
                    |r| format!("{} × {}", r.count, lang.amount(r.each)),
                )
            })
            .collect();
        Some(format!(
            "{} = {}",
            parts.join(" + "),
            lang.amount(self.bounds(Subject::Whole)?.1)
        ))
    }
}
