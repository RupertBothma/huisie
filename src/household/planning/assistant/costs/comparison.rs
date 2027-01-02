use super::*;
use intake::conversation::CostVersion::{self, Alternative, Cheaper, Fifth, Fourth, Original, Sixth, Third};
const ORDER: [CostVersion; 6] = [Original, Alternative, Third, Fourth, Fifth, Sixth];

// The active slot lives in Basket.items. Editing it never renumbers the other choices.
#[derive(Clone, Serialize, Deserialize)]
#[serde(try_from = "Stored")]
pub(super) struct Comparison {
    active: usize,
    versions: Vec<Vec<Item>>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Stored {
    Choices { active: usize, versions: Vec<Vec<Item>> },
    Pair { other: Vec<Item>, alternative: bool },
}

impl TryFrom<Stored> for Comparison {
    type Error = &'static str;
    fn try_from(data: Stored) -> std::result::Result<Self, Self::Error> {
        match data {
            Stored::Choices { active, versions }
                if (2..=ORDER.len()).contains(&versions.len()) && versions.get(active).is_some_and(Vec::is_empty) =>
            {
                Ok(Self { active, versions })
            }
            Stored::Pair { other, alternative } => {
                let mut c = Self::alternative(other);
                if alternative {
                    c.active = 1;
                    c.versions.swap(0, 1);
                }
                Ok(c)
            }
            _ => Err("Invalid choice"),
        }
    }
}

impl Comparison {
    pub fn alternative(other: Vec<Item>) -> Self {
        Self {
            active: 0,
            versions: vec![vec![], other],
        }
    }
    pub fn active(&self) -> CostVersion {
        ORDER[self.active]
    }
    pub fn inactive(&self) -> Vec<Value> {
        self.versions
            .iter()
            .enumerate()
            .filter(|(i, _)| *i != self.active)
            .map(|(i, items)| json!({"version":ORDER[i],"items":labels(items)}))
            .collect()
    }
}

fn ordinal(line: &Line, len: usize) -> Option<CostVersion> {
    let terms: &[&[&str]] = &[
        &["first", "eerste", "original"],
        &["second", "tweede", "alternative"],
        &["third", "derde"],
        &["fourth", "vierde"],
        &["fifth", "vijfde", "vyfde"],
        &["sixth", "zesde", "sesde"],
    ];
    let mut choices = terms.iter().enumerate().filter(|(i, words)| {
        words.iter().any(|word| intake::locate(&line.text, word).is_some())
            || intake::locate(&line.text, &format!("option {}", i + 1)).is_some()
            || i + 1 == len && line.has(&["last one", "last option", "laatste", "laaste"])
            || 2 * i + 1 == len && line.has(&["middle one", "middle option", "middelste"])
    });
    let (index, _) = choices.next()?;
    choices.next().is_none().then_some(ORDER[index])
}

pub(super) fn labels(items: &[Item]) -> Vec<Value> {
    items
        .iter()
        .enumerate()
        .map(|(i, item)| {
            let mut data = json!({"id":i+1,"name":item.name.as_deref().and_then(label)});
            if item.fixed {
                data["fixed"] = json!(true);
            }
            data
        })
        .collect()
}

impl Basket {
    pub(super) fn another_option(&self, line: &Line, id: i64) -> Option<Self> {
        if !(line.text.starts_with("or ") || line.text.starts_with("of "))
            || !line.clear
            || line.uncertain
            || line.prices.len() != 1
            || unit_price(line)
            || line.unpriced_number
            || negated(line)
            || self.comparison.is_some()
            || !self.edits.is_empty()
            || self.items.len() >= ORDER.len()
            || !(self.alternatives || self.editable() && self.items.len() == 1 && self.ceilings.is_empty())
        {
            return None;
        }
        let mut b = self.clone();
        let item = entry(line, id, 0, None);
        if !price(item.amount)
            || item.name.is_none()
            || b.items.iter().any(|i| i.name.is_none() || i.mentioned(&line.text))
        {
            return None;
        }
        b.items.push(item);
        b.alternatives = true;
        Some(b)
    }

    pub fn returning_to_option(&self, line: &Line) -> bool {
        self.has_comparison()
            && line.clear
            && !line.uncertain
            && !negated(line)
            && !removing(line)
            && ["back to ", "terug naar ", "terug na "]
                .iter()
                .any(|prefix| line.text.starts_with(prefix))
            && self.requested_version(line, None).is_some()
    }

    pub fn return_to_option(&mut self, line: &Line) -> bool {
        self.requested_version(line, None)
            .is_some_and(|version| self.select_for_edit(version, line))
    }

    pub(super) fn split_extra(&mut self) -> Option<()> {
        let extra = self.items.pop()?;
        self.arrivals.truncate(self.items.len());
        if !self.select(Original) {
            return None;
        }
        self.items.push(extra.clone());
        total(&self.items)?;
        for option in self.comparison.as_mut()?.versions.iter_mut().filter(|v| !v.is_empty()) {
            option.push(extra.clone());
            total(option)?;
        }
        Some(())
    }

    pub(super) fn version_request(&self, line: &Line, request: &Help) -> Option<Help> {
        use intake::conversation::{CostChange, CostDecision, CostOp};
        if !self.has_comparison() || !line.clear || line.uncertain || negated(line) || removing(line) {
            return None;
        }
        let version = self.requested_version(line, None)?;
        let (decision, changes) = match (request, line.prices.as_slice()) {
            (Help::Follow { action: Follow::Why }, []) => (CostDecision::Explain, vec![]),
            (_, [])
                if self.keep_extra(line)
                    || !matches!(request, Help::Revise { .. })
                        && (ordinal(line, self.versions().len()).is_some()
                            || self.alternatives && !matches!(request, Help::Follow { .. })) =>
            {
                (CostDecision::Edit, vec![])
            }
            (_, [price])
                if !matches!(request,Help::Revise{changes,..} if !changes.is_empty())
                    && (adding(line) || line.has(&["include ", "with a ", "with €", "met €"])) =>
            {
                let reference = item_name(price, None)?;
                (
                    CostDecision::Edit,
                    vec![CostChange {
                        op: CostOp::Add,
                        targets: vec![],
                        price: Some(1),
                        reference,
                    }],
                )
            }
            _ => return None,
        };
        Some(Help::Revise {
            decision,
            version: Some(version),
            changes,
        })
    }

    pub(super) fn keep_extra(&self, line: &Line) -> bool {
        self.comparison.is_some()
            && self.items.len() > 1
            && line.has(&["keeping ", "keep ", "same ", "behoud ", "hou "])
    }

    pub(super) fn select_for_edit(&mut self, version: CostVersion, line: &Line) -> bool {
        let keep = self.keep_extra(line);
        let extras: Vec<_> = self
            .items
            .iter()
            .skip(1)
            .filter(|i| keep && i.mentioned(&line.text))
            .cloned()
            .collect();
        if keep && extras.is_empty() || !self.select(version) {
            return false;
        }
        for extra in extras {
            if !self.items.iter().any(|i| i.name == extra.name) {
                self.items.push(extra);
            }
        }
        true
    }

    pub(super) fn numbered_choice(&self, line: &Line) -> bool {
        if !self.has_comparison() {
            return false;
        }
        let mut words = line.text.split_whitespace().peekable();
        let mut found = false;
        while let Some(w) = words.next() {
            if w == "option"
                && !found
                && words
                    .next_if(|n| matches!(n.trim_end_matches([',', '.', '?']), "1" | "2" | "3" | "4" | "5" | "6"))
                    .is_some()
            {
                found = true;
            } else if w.contains(|c: char| c.is_ascii_digit()) && !w.contains('€') {
                return false;
            }
        }
        found
    }

    pub(super) fn forget_arrival(&mut self, version: CostVersion) {
        if let Some(i) = ORDER.iter().position(|v| *v == version)
            && let Some(t) = self.arrivals.get_mut(i)
        {
            *t = None;
        }
    }

    pub fn has_comparison(&self) -> bool {
        self.comparison.is_some() || self.alternatives
    }

    pub(super) fn requested_version(&self, line: &Line, version: Option<CostVersion>) -> Option<CostVersion> {
        if !self.has_comparison() {
            return version;
        }
        if [
            "the cheaper one",
            "the cheaper option",
            "the cheapest",
            "goedkoopste",
            "de goedkopere",
            "die goedkoper een",
        ]
        .iter()
        .any(|phrase| intake::locate(&line.text, phrase).is_some())
        {
            return Some(Cheaper);
        }
        if let Some(position) = ordinal(line, self.versions().len()) {
            return Some(position);
        }
        let choices = self.versions();
        let mut named = choices.iter().enumerate().filter(|(index, items)| {
            items.iter().any(|i| {
                i.mentioned(&line.text)
                    && !choices
                        .iter()
                        .enumerate()
                        .any(|(j, other)| j != *index && other.iter().any(|o| o.name == i.name))
            })
        });
        if let Some((index, _)) = named.next()
            && named.next().is_none()
        {
            return Some(ORDER[index]);
        }
        version
    }

    pub(super) fn versions(&self) -> Vec<&[Item]> {
        if self.alternatives {
            return self.items.iter().map(std::slice::from_ref).collect();
        }
        let Some(c) = &self.comparison else {
            return vec![];
        };
        c.versions
            .iter()
            .enumerate()
            .map(|(i, items)| {
                if i == c.active {
                    self.items.as_slice()
                } else {
                    items.as_slice()
                }
            })
            .collect()
    }

    pub(super) fn select(&mut self, version: CostVersion) -> bool {
        if !self.edits.is_empty() || !self.has_comparison() || !self.alternatives && !self.editable() {
            return false;
        }
        let index = if version == Cheaper {
            let Some(mut sorted) = self
                .versions()
                .iter()
                .enumerate()
                .map(|(i, v)| Some((total(v)?, i)))
                .collect::<Option<Vec<_>>>()
            else {
                return false;
            };
            sorted.sort();
            if sorted.len() < 2 || sorted[0].0 == sorted[1].0 {
                return false;
            }
            sorted[0].1
        } else {
            let Some(i) = ORDER.iter().position(|v| *v == version) else {
                return false;
            };
            i
        };
        self.ranking = None;
        if self.alternatives {
            if index >= self.items.len() {
                return false;
            }
            let mut versions: Vec<_> = std::mem::take(&mut self.items).into_iter().map(|i| vec![i]).collect();
            self.items = std::mem::take(&mut versions[index]);
            self.comparison = Some(Comparison {
                active: index,
                versions,
            });
            self.alternatives = false;
        } else if let Some(c) = &mut self.comparison {
            if index >= c.versions.len() {
                return false;
            }
            if index != c.active {
                c.versions[c.active] = std::mem::replace(&mut self.items, std::mem::take(&mut c.versions[index]));
                c.active = index;
            }
        }
        true
    }

    pub(super) fn show_choices(self, l: &ledger::Ledger, id: i64, lang: Language) -> Result<Answer> {
        let mut lines = Vec::new();
        for (i, v) in self.versions().into_iter().enumerate() {
            let check = together(
                l,
                id,
                Self {
                    items: v.to_vec(),
                    ceilings: self.ceilings.clone(),
                    ..Self::default()
                },
                lang,
                false,
            )?;
            let name = v.first().and_then(|i| i.name.as_deref()).unwrap_or_default();
            lines.push(format!("{} · {name} · {}", i + 1, check.text));
        }
        plain(lines.join("\n")).remember(self.context(id, l, lang))
    }

    pub(super) fn show_comparison(self, l: &ledger::Ledger, id: i64, lang: Language) -> Result<Answer> {
        let Some(pair) = &self.comparison else {
            return Ok(no_preview(lang));
        };
        if pair.versions.len() > 2 {
            return self.show_choices(l, id, lang);
        }
        let Some(amount) = self.total() else {
            return Ok(unknown(lang));
        };
        let current = lang.amount(amount);
        let other = together(
            l,
            id,
            Self {
                items: pair.versions[1 - pair.active].clone(),
                ceilings: self.ceilings.clone(),
                ..Self::default()
            },
            lang,
            false,
        )?
        .text;
        plain(say!(
            lang,
            "The current total is {current}. With the alternative, {other}",
            "Het huidige totaal is {current}. Met het alternatief, {other}",
            "Die huidige totaal is {current}. Met die alternatief, {other}"
        ))
        .remember(self.context(id, l, lang))
    }

    pub fn version_reply(mut self, action: Follow, l: &ledger::Ledger, id: i64, lang: Language) -> Result<Answer> {
        if !self.edits.is_empty() {
            return Ok(self.ask(lang));
        }
        if action == Follow::Compare {
            if self.alternatives {
                return self.compare(l, id, lang, false);
            }
            return self.show_comparison(l, id, lang);
        }
        let version = match action {
            Follow::Cheaper => Cheaper,
            Follow::Earlier => Original,
            Follow::Latest => Alternative,
            _ => return Ok(no_preview(lang)),
        };
        if !self.select(version) {
            return Ok(plain(lang.pick(
                "There’s a tie. Which option should I check?",
                "Meerdere opties kosten evenveel. Welke zal ik checken?",
                "Meer as een kos dieselfde. Watter een moet ek nagaan?",
            )));
        }
        together(l, id, self, lang, false)
    }
}
