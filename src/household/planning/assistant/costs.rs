//! A short-lived itemised check can never become a single transaction.
mod edits;
use super::*;
use intake::{
    conversation::{CostAction, Topic},
    prices::{Line, Price},
};

#[derive(Clone, Serialize, Deserialize)]
struct Item {
    name: Option<String>,
    amount: i64,
    actor: i64,
    turn: i64,
}

impl Item {
    fn transport(&self) -> bool {
        self.name.as_deref().is_some_and(|name| {
            name.to_lowercase()
                .split_whitespace()
                .any(|word| matches!(word, "taxi" | "cab" | "uber" | "ride"))
        })
    }
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub(super) struct Basket {
    items: Vec<Item>,
    pub each: bool,
    protected: bool,
    pending: Option<Item>,
    missing: Option<String>,
    alternatives: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    edits: Vec<edits::Edit>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    comparing: bool,
}

pub(super) fn label(name: &str) -> Option<&str> {
    (name_ok(name)
        && name.split_whitespace().count() <= 5
        && name
            .chars()
            .all(|c| c.is_alphabetic() || matches!(c, ' ' | '-' | '\'' | '’')))
    .then_some(name)
}

// In-flight encrypted previews from 1.1 remain usable for the original fifteen minutes.
pub(super) fn read_basket<'de, D: serde::Deserializer<'de>>(input: D) -> std::result::Result<Option<Basket>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Stored {
        Current(Basket),
        Pair {
            first: i64,
            second: i64,
            first_name: Option<String>,
            second_name: Option<String>,
            each: bool,
        },
    }
    Ok(Option::<Stored>::deserialize(input)?.map(|record| match record {
        Stored::Current(b) => b,
        Stored::Pair {
            first,
            second,
            first_name,
            second_name,
            each,
        } => Basket {
            items: vec![
                Item {
                    name: first_name,
                    amount: first,
                    actor: 0,
                    turn: 0,
                },
                Item {
                    name: second_name,
                    amount: second,
                    actor: 0,
                    turn: 0,
                },
            ],
            each,
            ..Default::default()
        },
    }))
}

impl Basket {
    pub fn per_person(unit: i64, actor: i64, turn: i64) -> Self {
        Self {
            items: vec![
                Item {
                    name: None,
                    amount: unit,
                    actor,
                    turn
                };
                2
            ],
            each: true,
            ..Default::default()
        }
    }

    pub(super) fn from_discussion(d: &Discussion) -> Option<Self> {
        if d.prompt != Prompt::None {
            return None;
        }
        if let Some(b) = &d.basket {
            return Some(b.clone());
        }
        let Inquiry::Buy {
            name,
            amount,
            reservation: None,
        } = d.current.as_ref()?
        else {
            return None;
        };
        Some(Self {
            items: vec![Item {
                name: Some(name.clone()),
                amount: *amount,
                actor: d.speaker,
                turn: d.reference,
            }],
            ..Default::default()
        })
    }

    fn total(&self) -> Option<i64> {
        if self.missing.is_some()
            || self.alternatives
            || self.items.len() > 12
            || self.items.iter().any(|i| !price(i.amount))
        {
            return None;
        }
        self.items
            .iter()
            .try_fold(0i64, |sum, i| sum.checked_add(i.amount))
            .filter(|n| price(*n))
    }

    fn label(&self, lang: Language) -> String {
        if self.each {
            return format!("2 × {}", lang.amount(self.items[0].amount));
        }
        self.items
            .iter()
            .map(|i| lang.amount(i.amount))
            .collect::<Vec<_>>()
            .join(" + ")
    }

    fn breakdown(&self, lang: Language) -> String {
        let items: Vec<_> = self
            .items
            .iter()
            .filter_map(|item| Some(format!("{} {}", item.name.as_ref()?, lang.amount(item.amount))))
            .collect();
        if items.len() != self.items.len() {
            return String::new();
        }
        format!("\n{}", items.join(" · "))
    }

    pub fn itemised(&self) -> bool {
        self.items.len() > 2
    }

    pub fn suggestion(&self, maximum: i64, lang: Language) -> Option<String> {
        if self.each || self.items.len() < 2 || self.pending.is_some() {
            return None;
        }
        let adjustable = self
            .items
            .iter()
            .rev()
            .find(|item| item.transport())
            .unwrap_or(self.items.last()?);
        let room = maximum - (self.total()? - adjustable.amount);
        if room <= 0 {
            return None;
        }
        let cap = lang.amount(room);
        if self.itemised() && adjustable.transport() {
            return Some(say!(
                lang,
                "Could you get home for {cap} or less?",
                "Kunnen jullie voor {cap} of minder thuiskomen?",
                "Kan julle vir {cap} of minder by die huis kom?"
            ));
        }
        let item = adjustable
            .name
            .as_deref()
            .unwrap_or(lang.pick("the rest", "de rest", "die res"));
        let limit = lang.amount(maximum);
        Some(say!(
            lang,
            "Keep {item} to {cap} to stay within {limit} today.",
            "Houd {item} op maximaal {cap} om vandaag binnen {limit} te blijven.",
            "Hou {item} by {cap} om vandag binne {limit} te bly."
        ))
    }

    fn named(&self, line: &Line) -> Option<usize> {
        let walking = walking(line);
        let mut matches = self.items.iter().enumerate().filter_map(|(i, item)| {
            let name = item.name.as_deref()?.to_lowercase();
            let found = intake::locate(&line.text, &name).is_some()
                || name.split_whitespace().any(|word| {
                    word.len() > 2
                        && !matches!(
                            word,
                            "the" | "for" | "our" | "home" | "this" | "tonight" | "today" | "die" | "een" | "het"
                        )
                        && (intake::locate(&line.text, word).is_some()
                            || walking && item.transport()
                            || matches!(word, "babysitter" | "sitter") && line.has(&["sitter"]))
                });
            found.then_some(i)
        });
        let index = matches.next()?;
        matches.next().is_none().then_some(index)
    }

    pub fn supply(&mut self, amount: i64, actor: i64, turn: i64) -> bool {
        let Some(name) = self.missing.take() else { return false };
        self.items.push(Item {
            name: Some(name),
            amount,
            actor,
            turn,
        });
        true
    }

    fn context(self, id: i64, l: &ledger::Ledger, lang: Language) -> Discussion {
        Discussion {
            language: lang,
            reference: id,
            basket: Some(self),
            revision: l.revision.clone(),
            ..Default::default()
        }
    }

    pub fn explain(&self, reply: &mut Answer, lang: Language, detail: bool) {
        if detail {
            reply.text.push_str(&self.breakdown(lang));
        }
        if self.protected {
            let protected = lang.amount(self.items[0].amount);
            let line = say!(
                lang,
                "Assuming the {protected} isn’t already budgeted. ",
                "Als de {protected} nog niet is meegerekend. ",
                "As die {protected} nog nie begroot is nie. "
            );
            reply.text.insert_str(0, &line);
        }
    }

    fn compare(self, l: &ledger::Ledger, id: i64, lang: Language, why: bool) -> Result<Answer> {
        let mut lines = Vec::new();
        for (i, item) in self.items.iter().enumerate() {
            let mut d = Discussion {
                language: lang,
                ..Default::default()
            };
            let name = item.name.as_deref().unwrap_or(lang.pick("Option", "Optie", "Opsie"));
            let verdict = purchase(l, id, name, item.amount, if why { "why" } else { "" }, &mut d);
            lines.push(format!("{} · {}", i + 1, verdict.text));
        }
        plain(lines.join("\n"))
            .row(vec![button(lang.pick("Show why", "Waarom?", "Hoekom?"), "why")])
            .remember(self.context(id, l, lang))
    }

    fn protect(self, l: &ledger::Ledger, id: i64, lang: Language, fixed: bool) -> Result<Answer> {
        let amount = self.items[0].amount;
        let saved = lang.amount(amount);
        let Some(max) = l.purchase(amount, None).ok().and_then(|p| p.maximum) else {
            return Ok(unknown(lang));
        };
        if max < amount || self.items.len() > 1 {
            return together(l, id, self, lang, false);
        }
        let limit = lang.amount(max - amount);
        if fixed {
            return plain(say!(
                lang,
                "With {saved} fixed, you can spend up to {limit} more today.",
                "Als {saved} vaststaat, kun je vandaag nog {limit} uitgeven.",
                "Met {saved} vas kan julle vandag nog {limit} uitgee."
            ))
            .remember(self.context(id, l, lang));
        }
        plain(say!(lang,
            "Keep the other spending to {limit} today if the {saved} is extra. Is it already in the budget? I haven’t reserved anything.",
            "Houd de rest vandaag op maximaal {limit} als de {saved} extra is. Zit het al in het budget? Ik heb niets gereserveerd.",
            "Hou die res vandag by {limit} as die {saved} ekstra is. Is dit reeds begroot? Ek het niks opsy gesit nie."
        )).remember(self.context(id,l,lang))
    }

    fn inclusion(mut self, l: &ledger::Ledger, id: i64, extra: Item, lang: Language) -> Result<Answer> {
        let Some(before) = self.total() else {
            return Ok(unknown(lang));
        };
        let Some(after) = before.checked_add(extra.amount).filter(|n| price(*n)) else {
            return Ok(unknown(lang));
        };
        let (a, b, part) = (lang.amount(before), lang.amount(after), lang.amount(extra.amount));
        let same = match (l.purchase(before, None), l.purchase(after, None)) {
            (Ok(p), Ok(q))
                if p.maximum.is_some() && q.maximum.is_some() && !p.at_risk && !q.at_risk && p.fits == q.fits =>
            {
                p.fits
            }
            _ => None,
        };
        let text = match same {
            Some(true) => say!(
                lang,
                "Both totals fit today, from {a} to {b}.",
                "Beide bedragen passen vandaag, van {a} tot {b}.",
                "Albei bedrae pas vandag, van {a} tot {b}."
            ),
            Some(false) => say!(
                lang,
                "I’d hold off either way. The total is between {a} and {b}.",
                "Ik zou wachten. Het totaal ligt tussen {a} en {b}.",
                "Ek sou wag. Die totaal is tussen {a} en {b}."
            ),
            None => say!(
                lang,
                "Is the {part} extra on top of {a}, or already included?",
                "Komt {part} bovenop {a} of zit het er al bij?",
                "Is die {part} bo en behalwe die {a}, of reeds ingesluit?"
            ),
        };
        self.pending = Some(extra);
        plain(text).remember(self.context(id, l, lang))
    }
}

fn protecting(line: &Line) -> bool {
    line.has(&[
        "aside",
        "untouched",
        "of that is fixed",
        "leave room for",
        "keep back",
        "opzij",
        "apart houden",
        "opsy",
        "voorbehou",
    ]) || line.has(&["keep ", "houden ", "hou "])
        && line.has(&[" for ", " voor ", " vir "])
        && !line.has(&["to keep", "keep it to", "keep the price", "keep our goals"])
}

fn correction(line: &Line) -> bool {
    line.has(&[
        "instead",
        "actually",
        "correction",
        "i mean",
        "after all",
        "rather than",
        "not ",
        "eigenlijk",
        "eintlik",
        "eerder",
        "in plaats",
        "bedoel",
    ])
}

pub(super) fn adding(line: &Line) -> bool {
    !correction(line)
        && (line.has(&[
            "also ",
            "plus ",
            "another ",
            " too",
            "on top",
            "in addition",
            "add ",
            "as well",
            "extra ",
            "ook ",
            "en nog ",
            "daarby ",
            " + ",
        ]) || line.text.starts_with("and ")
            || line.text.starts_with("en ")
            || line.text.starts_with('+'))
}

fn named_extra(line: &Line) -> bool {
    line.prices.first().is_some_and(|p| !is_total(p)) && !line.has(&["for everything", "all in", "all three together"])
}

fn walking(line: &Line) -> bool {
    line.has(&[
        "walk home",
        "walk instead",
        "walking instead",
        "lopen naar huis",
        "huis toe stap",
    ])
}

fn removing(line: &Line) -> bool {
    walking(line)
        || line.has(&[
            "skip ",
            "drop ",
            "remove ",
            "without the ",
            "leave out ",
            "zonder ",
            "sonder ",
            "laat weg ",
        ])
}

fn unit_price(line: &Line) -> bool {
    line.units().next().is_some() || line.has(&["/night", "p.p."])
}

fn negated(line: &Line) -> bool {
    line.has(&["n't ", "cannot ", "not ", "never ", "niet ", "nie "])
}

fn walking_with_extras(line: &Line) -> bool {
    walking(line)
        && (line.has(&[" and ", " plus ", " en ", " also ", " or ", " of ", " with ", " + "])
            || !line.prices.is_empty())
}

fn missing_item(line: &Line) -> Option<&str> {
    let item = if let Some(last) = line.prices.last() {
        if let Some((_, extra)) = last.after.split_once("plus ") {
            extra
        } else {
            let prefix = line.prices.first()?.before.strip_suffix(" and")?;
            ["plus ", "and ", "add "]
                .into_iter()
                .find_map(|s| prefix.strip_prefix(s))?
        }
    } else {
        [
            "plus ",
            "and a ",
            "add ",
            "we also need ",
            "we'll also need ",
            "we need ",
            "ook nog ",
            "en nog ",
        ]
        .into_iter()
        .find_map(|s| line.text.strip_prefix(s))?
    };
    let name = ["a ", "the ", "een ", "die "]
        .into_iter()
        .find_map(|article| item.strip_prefix(article))
        .unwrap_or(item);
    (name_ok(name) && name.split_whitespace().count() <= 3 && name.chars().all(|c| c.is_alphabetic() || c == ' '))
        .then_some(name)
}

// Prefer a short adjacent noun phrase. A suggested label can't point to another price.
fn item_name(price: &Price, proposed: Option<&str>) -> Option<String> {
    let after = price.after.split([',', '.', '?', '!', '+']).next()?;
    let before = price
        .before
        .trim_end_matches("another")
        .trim_end_matches([',', ' '])
        .rsplit([',', '.', '?', '!', '+'])
        .next()?;
    let plain = |s: &str| label(s).is_some();
    let article = [
        "for", "a", "an", "the", "voor", "vir", "de", "die", "een", "on", "each", "to", "total", "totaal", "uitgeven",
        "aan",
    ];
    let stop = [
        "and",
        "or",
        "en",
        "of",
        "today",
        "together",
        "tonight",
        "this",
        "but",
        "by",
        "before",
        "until",
        "tomorrow",
        "total",
        "to",
        "is",
        "are",
        "does",
        "now",
        "instead",
        "too",
        "from",
        "if",
        "then",
        "can",
        "could",
        "would",
        "work",
        "fit",
        "untouched",
        "aside",
        "do",
        "on",
        "plus",
        "top",
        "each",
        "per",
    ];
    let tail = after
        .split_whitespace()
        .skip_while(|w| article.contains(w))
        .take_while(|w| !stop.contains(w))
        .take(3)
        .collect::<Vec<_>>()
        .join(" ");
    let head = before
        .split_whitespace()
        .rev()
        .take_while(|w| !matches!(*w, "and" | "or" | "en" | "of" | "plus"))
        .find(|w| {
            !article.contains(w)
                && !stop.contains(w)
                && !matches!(
                    *w,
                    "spend"
                        | "pay"
                        | "afford"
                        | "about"
                        | "need"
                        | "also"
                        | "at"
                        | "another"
                        | "costs"
                        | "cost"
                        | "be"
                        | "we"
                        | "only"
                        | "add"
                )
        });
    if let Some(label) = proposed.filter(|s| plain(s)) {
        let label = label.to_lowercase();
        if intake::locate(&tail, &label).is_some() && plain(&tail) {
            return Some(tail);
        }
        if head.is_some_and(|w| label.ends_with(w) && intake::locate(before, &label).is_some()) {
            return Some(label);
        }
    }
    if plain(&tail) {
        Some(tail)
    } else {
        head.filter(|s| plain(s)).map(str::to_owned)
    }
}

fn entry(line: &Line, id: i64, index: usize, proposed: Option<&str>) -> Item {
    let price = &line.prices[index];
    Item {
        name: item_name(price, proposed),
        amount: price.cents,
        actor: line.actor,
        turn: id,
    }
}

pub(super) fn unknown(lang: Language) -> Answer {
    plain(lang.pick(
        "I can’t check the whole cost yet. What’s the total in euros, including the extras?",
        "Wat is het totaal in euro’s, inclusief alle extra’s?",
        "Wat is die volle bedrag in euro, met al die ekstra koste?",
    ))
}

fn mismatch(total: i64, sum: i64, lang: Language) -> Answer {
    let (a, b) = (lang.amount(total), lang.amount(sum));
    plain(say!(
        lang,
        "The items add up to {b}. You mentioned {a} in total. Which amount covers everything?",
        "De bedragen zijn samen {b}. Je noemde {a} in totaal. Welk bedrag is inclusief alles?",
        "Die bedrae is saam {b}. Jy het {a} altesaam genoem. Watter bedrag sluit alles in?"
    ))
}

fn is_total(p: &Price) -> bool {
    p.after.starts_with("total")
        || p.after.starts_with("in total")
        || p.after.starts_with("totaal")
        || p.before.ends_with("total")
        || p.before.ends_with("total of")
        || p.before.ends_with("totaal")
}

fn alternatives(line: &Line, id: i64, labels: &[String]) -> Option<Basket> {
    let [a, b] = line.prices.as_slice() else { return None };
    if !line.clear
        || line.uncertain
        || line.has(&["not each", "per night", " per day", "/night", "p.p."])
        || line.units().any(|label| {
            line.text.matches(label).count() != line.prices.iter().filter(|p| p.after.starts_with(label)).count()
        })
    {
        return None;
    }
    let mut list = Basket {
        alternatives: true,
        ..Default::default()
    };
    for (index, p) in [a, b].iter().enumerate() {
        let mut item = entry(line, id, index, labels.get(index).map(String::as_str));
        if line.units().any(|term| p.after.starts_with(term)) {
            if !line.two {
                return None;
            }
            item.amount = item.amount.checked_mul(2)?;
        }
        if !price(item.amount) {
            return None;
        }
        list.items.push(item);
    }
    if list.items.iter().any(|item| item.name.is_none()) {
        return None;
    }
    Some(list)
}

async fn options(
    scope: &Scope,
    id: i64,
    line: &Line,
    d: &Discussion,
    action: Option<CostAction>,
    labels: &[String],
) -> Result<Option<Answer>> {
    let lang = d.language;
    let known = d.basket.as_ref();
    if let Some(b) = known.filter(|b| b.alternatives)
        && line.prices.is_empty()
        && line.clear
    {
        let index = if line.has(&["second", "tweede", "option 2", "last one"]) {
            Some(1)
        } else if line.has(&["first", "eerste", "option 1"]) {
            Some(0)
        } else {
            b.named(line)
        };
        if let Some(pick) = index.and_then(|i| b.items.get(i)) {
            let l = ledger::read(scope).await?;
            let mut context = Discussion {
                language: lang,
                ..Default::default()
            };
            let reply = purchase(
                &l,
                id,
                pick.name.as_deref().unwrap_or("Purchase"),
                pick.amount,
                "",
                &mut context,
            );
            // Keep both alternatives available for another comparison. Only report the selected option.
            return Ok(Some(plain(reply.text)));
        }
    }
    if let [a, b] = line.prices.as_slice()
        && line.clear
        && !unit_price(line)
    {
        let between = a.after.as_str();
        let included =
            if between.contains("includes ") || between.ends_with("includes") || between.ends_with("including") {
                Some((0, b.cents))
            } else if between.contains("included in") {
                Some((1, a.cents))
            } else {
                None
            };
        if let Some((i, part)) = included {
            let item = entry(line, id, i, None);
            if part > item.amount
                || line.has(&[
                    "not ", "maybe", "does ", "is the ", "is it ", "not sure", "could ", "might ",
                ])
            {
                return Ok(Some(unknown(lang)));
            }
            let basket = Basket {
                items: vec![item],
                ..Default::default()
            };
            return together(&ledger::read(scope).await?, id, basket, lang, false).map(Some);
        }
    }
    let choice = line.prices.first().is_some_and(|p| {
        p.after
            .split_whitespace()
            .any(|w| w == "or" || lang != Language::English && w == "of")
    }) || line.has(&[
        " versus ",
        " vs ",
        "compare ",
        "either ",
        "which one",
        "vergelijk ",
        "vergelyk ",
    ]);
    if line.prices.len() >= 2 && choice && !line.has(&["instead of "]) {
        if let Some(options) = alternatives(line, id, labels) {
            return options.compare(&ledger::read(scope).await?, id, lang, false).map(Some);
        }
        return Ok(unit_price(line).then(|| unknown(lang)));
    }
    let inside = line.clear
        && !line.has(&["not included", "not already", "is it included"])
        && line.has(&[
            "already included",
            "that's included",
            "it's included",
            "already counted",
            "already in the budget",
            "already budgeted",
            "already covered",
            "al inbegrepen",
            "reeds ingesluit",
        ]);
    let extra = line.has(&[
        "is extra",
        "'s extra",
        "on top",
        "in addition",
        "comes on top",
        "komt erbij",
        "kom by",
    ]);
    if action == Some(CostAction::Included)
        && !inside
        && !line.prices.is_empty()
        && !line.has(&["maybe", "not sure", "is it included"])
    {
        return Ok(Some(unknown(lang)));
    }
    if let Some(known) = known
        && let Some(part) = &known.pending
        && line.prices.is_empty()
        && line.clear
        && extra != inside
    {
        let mut b = known.clone();
        b.pending = None;
        if extra {
            b.items.push(part.clone())
        }
        return together(&ledger::read(scope).await?, id, b, lang, false).map(Some);
    }
    if let [proposed] = line.prices.as_slice()
        && line.clear
        && !line.uncertain
        && !unit_price(line)
        && let Some(basket) = Basket::from_discussion(d)
        && line.has(&[
            "maybe",
            "not sure",
            "included?",
            " or included",
            "is it included",
            "maybe included",
            "misschien",
            "dalk",
        ])
    {
        let value = entry(line, id, 0, None);
        if price(proposed.cents) {
            return basket.inclusion(&ledger::read(scope).await?, id, value, lang).map(Some);
        }
    }
    let protect = action == Some(CostAction::Protect) || protecting(line);
    if !protect && !known.is_some_and(|b| b.protected) {
        return Ok(None);
    }
    if line.uncertain || !line.clear || line.prices.len() > 2 || unit_price(line) {
        return Ok(Some(unknown(lang)));
    }
    if (protect && !known.is_some_and(|b| b.protected) || line.has(&["of that is fixed", "untouched", "aside"]))
        && !line.prices.is_empty()
    {
        let mut b = Basket {
            protected: true,
            ..Default::default()
        };
        b.items.push(entry(line, id, 0, None));
        if let [fixed, other] = line.prices.as_slice() {
            if line.has(&["of that is fixed", "instead of "]) {
                if let Some(old) = Basket::from_discussion(d).and_then(|b| b.total())
                    && fixed.cents.checked_add(other.cents) != Some(old)
                {
                    return Ok(Some(unknown(lang)));
                }
            } else {
                b.items.push(entry(line, id, 1, None));
            }
        }
        return b
            .protect(&ledger::read(scope).await?, id, lang, line.has(&["of that is fixed"]))
            .map(Some);
    }
    if let Some(mut b) = known.cloned() {
        if line.prices.len() > 1 {
            return Ok(Some(unknown(lang)));
        }
        if inside && line.prices.is_empty() {
            b.protected = false;
            b.items.remove(0);
            if b.items.is_empty() {
                return Ok(Some(
                    plain(lang.pick(
                        "I’ll count that only once. What should I check?",
                        "Ik tel het maar één keer. Wat zal ik checken?",
                        "Ek tel dit net een keer. Wat moet ek nagaan?",
                    ))
                    .remember(Discussion {
                        language: lang,
                        ..Default::default()
                    })?,
                ));
            }
        } else if let [_] = line.prices.as_slice() {
            if b.items.len() > 1 && !adding(line) && action != Some(CostAction::Add) {
                let Some(i) = b
                    .named(line)
                    .or_else(|| (b.items.len() == 2 && correction(line)).then_some(1))
                else {
                    return Ok(Some(unknown(lang)));
                };
                b.items[i].amount = line.prices[0].cents;
            } else {
                b.items.push(entry(line, id, 0, None));
            }
        } else {
            return Ok(None);
        }
        return together(&ledger::read(scope).await?, id, b, lang, false).map(Some);
    }
    Ok(None)
}

fn empty(lang: Language) -> Result<Answer> {
    plain(lang.pick(
        "That leaves no items to check.",
        "Er blijft niets over om te checken.",
        "Daar is niks meer om na te gaan nie.",
    ))
    .remember(Discussion {
        language: lang,
        ..Default::default()
    })
}

pub(super) fn together(l: &ledger::Ledger, id: i64, mut basket: Basket, lang: Language, why: bool) -> Result<Answer> {
    if !basket.edits.is_empty() {
        return Ok(basket.ask(lang));
    }
    if let Some(name) = &basket.missing {
        let known = basket.label(lang);
        let text = say!(
            lang,
            "I have {known}. How much for the {name}?",
            "Ik heb {known}. Wat kost de {name}?",
            "Ek het {known}. Hoeveel kos die {name}?"
        );
        return plain(text).remember(basket.context(id, l, lang));
    }
    if let Some(extra) = basket.pending.take() {
        return basket.inclusion(l, id, extra, lang);
    }
    if basket.alternatives {
        return basket.compare(l, id, lang, why);
    }
    let Some(total) = basket.total() else {
        return Ok(chat_reply(intake::conversation::Topic::FinalTotal, false, lang));
    };
    let name = basket.label(lang);
    let mut d = Discussion {
        language: lang,
        reference: id,
        basket: Some(basket),
        revision: l.revision.clone(),
        ..Default::default()
    };
    purchase(l, id, &name, total, if why { "why" } else { "" }, &mut d).remember(d)
}

// Interpret the relation between prices first. The model may suggest labels, never a sum.
pub(super) async fn preview(
    scope: &Scope,
    id: i64,
    lines: &[Line],
    d: &Discussion,
    request: &Help,
    continuing: bool,
) -> Result<Option<Answer>> {
    let line = lines.last().ok_or_else(unavailable)?;
    let lang = d.language;
    if let Some(basket) = &d.basket
        && line.clear
        && line.prices.is_empty()
        && line.has(&[
            "don't change",
            "do not change",
            "keep it as it is",
            "leave it as it is",
            "keep it unchanged",
            "laat het zo",
            "verander niets",
            "los dit so",
            "verander niks",
        ])
    {
        return basket.leave(scope, id, d).await.map(Some);
    }
    if let Some(basket) = &d.basket
        && !basket.edits.is_empty()
    {
        if lines.len() == 1
            && let Some(amount) = basket.answer_price(line)
        {
            return basket.clone().priced(scope, id, d, amount).await.map(Some);
        }
        if !matches!(
            request,
            Help::PickItem { .. }
                | Help::Revise {
                    decision: intake::conversation::CostDecision::Leave,
                    ..
                }
        ) {
            // A side question cannot rebuild the list underneath the pending item IDs.
            if line.prices.is_empty()
                && matches!(
                    request,
                    Help::Lookup { .. }
                        | Help::Follow { .. }
                        | Help::Bill { .. }
                        | Help::Dates { .. }
                        | Help::Outing(_)
                )
            {
                return Ok(None);
            }
            return Ok(Some(basket.ask(lang)));
        }
    }
    let present = Basket::from_discussion(d);
    let named = present.as_ref().and_then(|b| b.named(line));
    // A clear switch to walking can identify a single ride without quoting its name.
    let walk_instead = lines.len() == 1
        && line.clear
        && !line.uncertain
        && !line.unpriced_number
        && walking(line)
        && !negated(line)
        && !walking_with_extras(line)
        && named
            .and_then(|i| present.as_ref()?.items.get(i))
            .is_some_and(Item::transport);
    let choosing = present.as_ref().is_some_and(|b| b.alternatives) && line.prices.is_empty();
    if matches!(request, Help::Revise { .. } | Help::PickItem { .. }) && !walk_instead && !choosing {
        return edits::preview(scope, id, lines, d, request).await.map(Some);
    }
    let (action, labels) = match request {
        Help::Costs { action, items } => (Some(*action), items.as_slice()),
        _ => (None, &[][..]),
    };
    let add = adding(line)
        || matches!(action, Some(CostAction::Add | CostAction::Combine))
            && line.prices.len() == 1
            && !correction(line)
            && named_extra(line);
    let remove = removing(line);
    if action == Some(CostAction::Remove) && !remove {
        return Ok(Some(unknown(lang)));
    }
    let multi = line.prices.len() > 1;
    let combined = matches!(request, Help::Together { .. });
    let combine = line.has(&[
        "together",
        "whole ",
        "all three",
        "all four",
        "both ",
        "in totaal",
        "albei",
        "samen",
        "al drie",
    ]);
    let count = lines.iter().map(|l| l.prices.len()).sum::<usize>();
    let batched = lines.len() > 1
        && count > 1
        && (combine
            || add
            || combined
            || remove
            || matches!(action, Some(CostAction::Combine | CostAction::Replace))
            || line.prices.is_empty()
                && lines.iter().any(adding)
                && line.has(&[
                    "i'll get",
                    "i will buy",
                    "i'll order",
                    "i'm ordering",
                    "ik koop",
                    "ek koop",
                ]));
    // Asking whether money can be kept aside is a preview, even if classified as a board action.
    let board = matches!(request, Help::Follow { action: Follow::Board })
        || matches!(request, Help::Plan {question,..} if question.ask == Ask::Reserve);
    let hold_question = !line.prices.is_empty()
        && protecting(line)
        && line.has(&[
            "can we ",
            "could we ",
            "if we ",
            "would ",
            "kunnen we ",
            "als we ",
            "kan ons ",
            "as ons ",
        ])
        && !line.has(&["record ", "approve ", "log ", "save it ", "boek ", "teken aan "]);
    if board && !hold_question
        || matches!(request, Help::Plan {question,..} if matches!(question.ask, Ask::Bought | Ask::Paid | Ask::Refund | Ask::Skip))
        || matches!(request, Help::Plan {question,..} if question.ask == Ask::Holiday &&
            (question.travel_start.is_some() || line.has(&["trip","holiday","vakantie","vakansie","reis "])))
        || matches!(
            request,
            Help::Follow {
                action: Follow::StartOver | Follow::Dismiss | Follow::Bought
            }
        )
        || d.current.as_ref().and_then(trip).is_some() && !combined && action.is_none() && !hold_question
    {
        return Ok(None);
    }
    if matches!(request, Help::Plan{checks,..} if !checks.choices.is_empty())
        || matches!(
            request,
            Help::Chat {
                topic: Topic::WhichPrices
            }
        ) && line.prices.len() == 2
            && !line.has(&["each"])
    {
        return Ok(None);
    }
    if line.uncertain && line.clear && !line.prices.is_empty() {
        return Ok(Some(unknown(lang)));
    }
    let missing = missing_item(line);
    let required = if line.has(&["all three", "alle drie", "al drie"]) {
        3
    } else if line.has(&["all four", "alle vier", "al vier"]) {
        4
    } else {
        0
    };
    let known_count = count + present.as_ref().map_or(0, |b| b.items.len());
    if known_count < required && !line.prices.iter().any(is_total) {
        return Ok(Some(unknown(lang)));
    }
    if let Some(reply) = options(scope, id, line, d, action, labels).await? {
        return Ok(Some(reply));
    }
    if let Some(mut list) = present.clone().filter(|b| b.missing.is_some())
        && let [p] = line.prices.as_slice()
    {
        let name = list.missing.as_deref().unwrap_or_default();
        if line.uncertain || !line.clear || unit_price(line) || !price(p.cents) {
            return Ok(Some(unknown(lang)));
        }
        if is_total(p) {
            list.items = vec![entry(line, id, 0, None)];
            list.missing = None;
        } else if !adding(line)
            && (intake::locate(&line.text, name).is_some()
                || matches!(
                    p.before.as_str(),
                    "it's" | "that is" | "that's" | "it costs" | "dat is" | "dit is"
                ) && p.after.is_empty())
        {
            list.supply(p.cents, line.actor, id);
        }
        return together(&ledger::read(scope).await?, id, list, lang, false).map(Some);
    }
    // The planner can verify an explicit item count against the previous check.
    let complete_addition = required > 0
        && known_count == required
        && adding(line)
        && line.clear
        && !line.has(&["included", "maybe", "not sure", "unclear", "misschien", "dalk"]);
    if action == Some(CostAction::Incomplete) && missing.is_none() && !complete_addition && !walk_instead {
        return Ok(Some(unknown(lang)));
    }
    if !batched
        && missing.is_none()
        && !multi
        && !combined
        && action.is_none()
        && !(present.is_some()
            && (add
                || remove
                || d.basket.is_some()
                    && (named.is_some() || continuing || combine || line.prices.first().is_some_and(is_total))))
    {
        return Ok(None);
    }
    if line.prices.is_empty() && !batched && !remove {
        if let (Some(mut list), Some(item)) = (present.clone(), missing)
            && line.clear
        {
            if list.missing.is_some() || list.pending.is_some() || list.alternatives {
                return Ok(Some(unknown(lang)));
            }
            list.missing = Some(item.into());
            return together(&ledger::read(scope).await?, id, list, lang, false).map(Some);
        }
        if let Some(b) = present.filter(|_| combine || action == Some(CostAction::Combine)) {
            return together(&ledger::read(scope).await?, id, b, lang, true).map(Some);
        }
        return Ok(None);
    }
    if multi
        && line.has(&[
            " or ",
            " of €",
            "instead",
            "actually",
            "correction",
            "deposit",
            "aanbetaling",
            "cushion",
            "buffer",
        ])
    {
        return Ok(None);
    }
    let inputs = if batched { lines } else { std::slice::from_ref(line) };
    let mut list = present.unwrap_or_default();
    if list.each && !add {
        return Ok(None);
    }
    if list.alternatives || list.pending.is_some() {
        return Ok(Some(unknown(lang)));
    }
    if (multi || batched) && !add && !(batched && inputs.iter().find(|l| !l.prices.is_empty()).is_some_and(adding)) {
        list = Basket::default();
    }
    let mut pos = 0;
    for current in inputs {
        let last = std::ptr::eq(current, line);
        if current.uncertain
            || unit_price(current)
            || current.prices.iter().any(|p| !price(p.cents))
            || !current.clear && (batched || remove || correction(current))
        {
            return Ok(Some(unknown(lang)));
        }
        if let Some(item) = missing_item(current)
            && list.missing.replace(item.into()).is_some()
        {
            return Ok(Some(unknown(lang)));
        }
        let target = list.named(current);
        if removing(current) || last && remove {
            if negated(current) || walking_with_extras(current) {
                return Ok(Some(unknown(lang)));
            }
            let Some(index) = target.filter(|i| {
                current.prices.len() <= 1 && current.prices.first().is_none_or(|p| p.cents == list.items[*i].amount)
            }) else {
                return Ok(Some(unknown(lang)));
            };
            list.items.remove(index);
            continue;
        }
        let mut total = None;
        for (index, p) in current.prices.iter().enumerate() {
            if is_total(p) && (count > 1 || !list.items.is_empty()) {
                if total.replace(p.cents).is_some() {
                    return Ok(Some(unknown(lang)));
                }
                continue;
            }
            let label = match request {
                Help::Plan { question, .. } if count == 1 => question.name.as_deref(),
                Help::Together { name, .. } if last && index + 1 == current.prices.len() => name.as_deref(),
                _ => labels.get(pos).map(String::as_str),
            };
            pos += 1;
            let mut item = entry(current, id, index, label);
            if current.prices.len() == 1 {
                let append = adding(current) || last && add;
                if let Some(i) = target.filter(|_| !append) {
                    item.name = list.items.remove(i).name;
                } else if !batched
                    && (list.items.is_empty() && list.missing.is_none() && (append || combined)
                        || !list.items.is_empty() && (!append && !combined || target.is_some()))
                    || batched && correction(current) && !list.items.is_empty()
                {
                    return Ok(Some(unknown(lang)));
                }
            }
            list.items.push(item);
        }
        if let (Some(stated), Some(sum)) = (total, list.total())
            && stated != sum
        {
            if correction(current) && current.prices.len() == 1 && !list.protected {
                list.items = vec![Item {
                    name: None,
                    amount: stated,
                    actor: current.actor,
                    turn: id,
                }];
            } else {
                return Ok(Some(mismatch(stated, sum, lang)));
            }
        }
    }
    if list.items.len() < required && !line.prices.iter().any(is_total) {
        return Ok(Some(unknown(lang)));
    }
    list.each = false;
    if list.items.is_empty() {
        return empty(lang).map(Some);
    }
    let ledger = ledger::read(scope).await?;
    let mut reply = together(&ledger, id, list, lang, false)?;
    if batched
        && add
        && !combine
        && let [new] = line.prices.as_slice()
        && let Ok(p) = ledger.purchase(new.cents, None)
        && let Some(left) = p.left.filter(|v| *v < 0)
    {
        let cost = lang.amount(new.cents);
        let gap = lang.amount(-left);
        reply.text.push_str(&say!(
            lang,
            " Even {cost} alone is {gap} over the monthly limit.",
            " Zelfs {cost} alleen is {gap} boven de maandlimiet.",
            " Selfs {cost} alleen is {gap} oor die maand se perk."
        ));
    }
    Ok(Some(reply))
}
