use super::*;
use intake::conversation::CostVersion::{self, Alternative, Cheaper, Original};

// Keep one other version, never a chain of previous previews.
#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Comparison {
    pub other: Vec<Item>,
    pub alternative: bool,
}

impl Comparison {
    pub fn active(&self) -> CostVersion {
        if self.alternative { Alternative } else { Original }
    }

    pub fn inactive(&self) -> CostVersion {
        if self.alternative { Original } else { Alternative }
    }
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
    // A reference to a version can accompany an ordinary addition or a question.
    pub(super) fn version_request(&self, line: &Line, request: &Help) -> Option<Help> {
        use intake::conversation::{CostChange, CostDecision, CostOp};
        if !self.has_comparison() {
            return None;
        }
        let version = self.requested_version(line, None)?;
        let (decision, changes) = match (request, line.prices.as_slice()) {
            (Help::Follow { action: Follow::Why }, []) => (CostDecision::Explain, vec![]),
            (
                Help::Costs {
                    action: CostAction::Add | CostAction::Combine,
                    ..
                }
                | Help::Together { first: None, .. }
                | Help::Follow {
                    action: Follow::Cheaper | Follow::Latest | Follow::Earlier,
                },
                [price],
            ) if adding(line) => {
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

    pub fn has_comparison(&self) -> bool {
        self.comparison.is_some() || self.alternatives && self.items.len() == 2
    }

    pub(super) fn requested_version(&self, line: &Line, version: Option<CostVersion>) -> Option<CostVersion> {
        if !self.has_comparison() {
            return version;
        }
        if [
            "the cheaper one",
            "the cheaper option",
            "de goedkopere",
            "die goedkoper een",
        ]
        .iter()
        .any(|phrase| intake::locate(&line.text, phrase).is_some())
        {
            return Some(Cheaper);
        }
        let Some(pair) = &self.comparison else {
            return self
                .named(line)
                .map(|i| if i == 0 { Original } else { Alternative })
                .or(version);
        };
        let mentions = |items: &[Item], other: &[Item]| {
            items
                .iter()
                .any(|i| !other.iter().any(|j| i.name == j.name) && i.mentioned(&line.text))
        };
        match (mentions(&self.items, &pair.other), mentions(&pair.other, &self.items)) {
            (true, false) => Some(pair.active()),
            (false, true) => Some(pair.inactive()),
            _ => version,
        }
    }

    pub(super) fn select(&mut self, version: CostVersion) -> bool {
        if self.alternatives && self.items.len() == 2 {
            self.comparison = Some(Comparison {
                other: self.items.split_off(1),
                alternative: false,
            });
            self.alternatives = false;
        }
        if !self.editable() || !self.edits.is_empty() {
            return false;
        }
        let Some(pair) = &mut self.comparison else { return false };
        let swap = match version {
            Cheaper => {
                let (Some(a), Some(b)) = (total(&self.items), total(&pair.other)) else {
                    return false;
                };
                if a == b {
                    return false;
                }
                b < a
            }
            _ => version == pair.inactive(),
        };
        if swap {
            std::mem::swap(&mut self.items, &mut pair.other);
            pair.alternative = !pair.alternative;
        }
        true
    }

    pub(super) fn show_comparison(self, l: &ledger::Ledger, id: i64, lang: Language) -> Result<Answer> {
        let Some(pair) = &self.comparison else {
            return Ok(no_preview(lang));
        };
        let Some(amount) = self.total() else {
            return Ok(unknown(lang));
        };
        let current = lang.amount(amount);
        let other = together(
            l,
            id,
            Self {
                items: pair.other.clone(),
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
                "Both cost the same. Which version should I check?",
                "Beide kosten evenveel. Welke versie zal ik checken?",
                "Albei kos dieselfde. Watter weergawe moet ek nagaan?",
            )));
        }
        together(l, id, self, lang, false)
    }
}
