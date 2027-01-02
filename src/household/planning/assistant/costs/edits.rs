//! Item numbers refer to the unchanged preview. Only verified edits survive a clarification.
use super::*;
use intake::conversation::{CostChange, CostDecision, CostOp, normalized};

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Edit {
    op: CostOp,
    targets: Vec<usize>,
    name: Option<String>,
    amount: Option<i64>,
    actor: i64,
    turn: i64,
}

fn restates_price(price: &Price, reference: &str) -> bool {
    let Some((_, verb)) = price.before.rsplit_once(reference) else {
        return false;
    };
    matches!(verb.trim(), "is" | "is now" | "costs" | "now costs" | "kost" | "kos")
        && !price
            .before
            .split_whitespace()
            .any(|w| matches!(w, "add" | "another" | "extra" | "additional" | "plus"))
        && !matches!(price.after.split_whitespace().next(), Some("extra" | "more" | "less"))
}

impl Edit {
    fn needs_item(&self) -> bool {
        self.op != CostOp::Add && self.targets.len() != 1
    }

    fn needs_price(&self) -> bool {
        self.op != CostOp::Remove && self.amount.is_none()
    }
}

impl Basket {
    pub fn editable(&self) -> bool {
        !self.each && !self.protected && self.pending.is_none() && self.total().is_some()
    }

    fn name(&self, id: usize) -> Option<&str> {
        label(self.items.get(id.checked_sub(1)?)?.name.as_deref()?)
    }

    fn question(&self) -> Option<&Edit> {
        self.edits.iter().find(|e| e.needs_item() || e.needs_price())
    }

    pub fn needs_price(&self) -> bool {
        self.question().is_some_and(|e| !e.needs_item() && e.needs_price())
    }

    pub fn focus(&self, line: &Line, instruction: &mut String) -> Value {
        let items = labels(&self.items);
        let mut data = if self.alternatives {
            instruction
                .push_str("\nUse revise.version original (1), alternative (2), third, fourth, fifth, sixth or cheaper. For selection alone use edit with [].");
            json!({"alternatives":items})
        } else if self.editable() {
            instruction.push_str(
                "\nUse revise for numbered items. Include every edit. Resolve paraphrases and translations against \
                 item IDs. Quote references verbatim without prices. Use each new price ID once. A swap removes \
                 the old item and adds the new one. Compare previews a change. Clarify keeps all edits when a \
                 price or target is unclear. Never guess between similar items. Leave with [] retracts the edits. \
                 For an item's ceiling use costs.limit with its exact words in items.",
            );
            json!({"items":items})
        } else {
            json!({"editable":false})
        };
        if self.editable() || self.alternatives {
            let prices: Vec<_> = line
                .prices
                .iter()
                .enumerate()
                .map(|(i, p)| json!({"id":i+1,"quote":p.quote}))
                .collect();
            data["new_prices"] = json!(prices);
        }
        if let Some(comparison) = &self.comparison {
            instruction.push_str(
                "\nSet revise.version to the specified option (original, alternative, third, fourth, fifth, sixth) or cheaper. Use its IDs for edits. \
                 Use edit with [] to select, explain to inspect without selecting.",
            );
            data["version"] = json!(comparison.active());
            data["others"] = json!(comparison.inactive());
        }
        if let Some(q) = self.question() {
            if q.needs_item() {
                instruction.push_str("\nUse pick_item for this choice. Include further edits in changes.");
                data["choose_item"] = json!(self.candidates(q));
            } else {
                data["missing_price"] = json!(self.subject(q));
            }
        } else if let Some(name) = &self.missing {
            data["missing_price"] = json!(label(name));
        } else if self.pending.is_some() {
            data["question"] = json!("extra or already included");
        } else if self.protected {
            data["question"] = json!("already budgeted");
        }
        data
    }

    fn subject<'a>(&'a self, edit: &'a Edit) -> Option<&'a str> {
        edit.name.as_deref().or_else(|| self.name(*edit.targets.first()?))
    }

    fn candidates(&self, question: &Edit) -> Vec<usize> {
        (1..=self.items.len())
            .filter(|id| {
                (question.targets.is_empty() || question.targets.contains(id))
                    && !self.edits.iter().any(|e| e.targets.as_slice() == [*id])
            })
            .collect()
    }

    // A literal match can rule out a wrong ID. Indirect phrases are resolved by the agent.
    pub(super) fn matches(&self, reference: &str) -> Vec<usize> {
        let reference = ["the ", "a ", "die ", "de ", "het ", "een "]
            .into_iter()
            .find_map(|s| reference.strip_prefix(s))
            .unwrap_or(reference);
        (1..=self.items.len())
            .filter(|&id| {
                self.name(id).is_some_and(|name| {
                    let name = normalized(name);
                    intake::locate(&name, reference).is_some() || intake::locate(reference, &name).is_some()
                })
            })
            .collect()
    }

    fn checked_edits(
        &self,
        changes: &[CostChange],
        line: &Line,
        turn: i64,
        picked: Option<usize>,
    ) -> Option<Vec<Edit>> {
        if changes.is_empty()
            || changes.len() > 12
            || !line.clear
            || line.uncertain
            || line.unpriced_number && !self.numbered_choice(line)
            || unit_price(line)
            || negated(line)
            || changes.len() == 1 && walking_with_extras(line)
            || removing(line) && !changes.iter().any(|e| e.op == CostOp::Remove)
            || line.has(&["add ", "plus "]) && !changes.iter().any(|e| e.op == CostOp::Add)
            || line.prices.iter().any(|p| !price(p.cents) || is_total(p))
        {
            return None;
        }
        let mut prices = vec![None; line.prices.len()];
        let mut edits = Vec::new();
        let mut references = Vec::new();
        for change in changes {
            let mut op = change.op;
            let reference = normalized(&change.reference);
            let start = intake::locate(&line.text, &reference)?;
            if !name_ok(&reference)
                || !reference.contains(char::is_alphabetic)
                || references.contains(&start)
                || matches!(
                    reference.as_str(),
                    "and" | "en" | "or" | "of" | "change" | "replace" | "remove" | "add" | "make"
                )
            {
                return None;
            }
            references.push(start);
            let amount = if let Some(id) = change.price {
                let i = id.checked_sub(1)?;
                let p = line.prices.get(i)?;
                if op == CostOp::Remove
                    || prices[i].is_some()
                    || intake::locate(&p.before, &reference).is_none() && intake::locate(&p.after, &reference).is_none()
                {
                    return None;
                }
                prices[i] = Some(start);
                Some(p.cents)
            } else {
                None
            };
            let mut targets = change.targets.clone();
            targets.sort_unstable();
            targets.dedup();
            if targets.len() != change.targets.len() || targets.iter().any(|&i| self.name(i).is_none()) {
                return None;
            }
            let literal = self.matches(&reference);
            if op == CostOp::Add {
                if !targets.is_empty() {
                    return None;
                }
                // Restating an existing price must not charge it twice, even if intake proposes an addition.
                if let Some(id) = change.price
                    && restates_price(&line.prices[id - 1], &reference)
                    && (literal.len() > 1
                        || literal
                            .iter()
                            .any(|&i| self.name(i).is_some_and(|name| normalized(name) == reference)))
                {
                    op = CostOp::Replace;
                }
            }
            if op != CostOp::Add {
                if !literal.is_empty() {
                    if targets.iter().any(|id| !literal.contains(id)) {
                        return None;
                    }
                    targets = literal;
                }
                if self.items.len() > 1 && matches!(reference.as_str(), "it" | "that" | "this" | "dit" | "dat" | "die")
                {
                    if let Some(item) = picked {
                        if !targets.is_empty() && targets != [item] {
                            return None;
                        }
                        targets = vec![item];
                    } else {
                        targets = (1..=self.items.len()).collect();
                    }
                }
            }
            let name = if op == CostOp::Add || targets.is_empty() {
                Some(label(&reference)?.to_owned())
            } else if op == CostOp::Replace
                && targets.len() == 1
                && let Some(id) = change.price
            {
                let price = &line.prices[id - 1];
                [
                    " compare with ",
                    " compare to ",
                    " compared with ",
                    " instead of ",
                    " rather than ",
                ]
                .iter()
                .find_map(|separator| {
                    let (new, old) = price.after.split_once(separator)?;
                    intake::locate(old, &reference)?;
                    label(new.trim()).map(str::to_owned)
                })
            } else {
                None
            };
            if targets.len() == 1 && edits.iter().any(|e: &Edit| e.targets == targets) {
                return None;
            }
            edits.push(Edit {
                op,
                targets,
                name,
                amount,
                actor: line.actor,
                turn,
            });
        }
        // The labels between two amounts can border either price. Never silently swap them.
        let order = prices.into_iter().collect::<Option<Vec<_>>>()?;
        order.is_sorted().then_some(edits)
    }

    pub fn pick(&self, text: &str) -> Option<usize> {
        let text = normalized(text);
        let q = self.question().filter(|q| q.needs_item())?;
        let ids = self.candidates(q);
        if let Some(index) = intake::conversation::choice_index(&text) {
            return ids.get(index).copied();
        }
        let mut found = ids
            .into_iter()
            .filter(|&id| self.name(id).is_some_and(|s| normalized(s) == text));
        let id = found.next()?;
        found.next().is_none().then_some(id)
    }

    pub async fn choose(
        &self,
        scope: &Scope,
        id: i64,
        d: &Discussion,
        item: usize,
        line: &Line,
        changes: &[CostChange],
    ) -> Result<Answer> {
        let Some(q) = self.question().filter(|q| q.needs_item()) else {
            return Ok(no_preview(d.language));
        };
        let mut b = self.clone();
        if !line.clear
            || line.uncertain
            || line.unpriced_number && intake::conversation::choice_index(&line.text).is_none()
            || negated(line)
            || !self.candidates(q).contains(&item)
            || changes.is_empty()
                && (!line.prices.is_empty() || removing(line) || adding(line) || line.has(&[" and ", " en "]))
        {
            return Ok(self.ask(d.language));
        }
        let change = b.edits.iter_mut().find(|e| e.needs_item()).ok_or_else(unavailable)?;
        change.targets = vec![item];
        change.name = None;
        if !changes.is_empty() {
            let Some(extra) = self.checked_edits(changes, line, id, Some(item)) else {
                return Ok(self.ask(d.language));
            };
            if !b.merge_edits(extra) {
                return Ok(self.ask(d.language));
            }
        }
        b.finish(scope, id, d, CostDecision::Edit).await
    }

    fn merge_edits(&mut self, extra: Vec<Edit>) -> bool {
        for edit in extra {
            if edit.targets.len() == 1
                && let Some(previous) = self.edits.iter_mut().find(|e| e.targets == edit.targets)
            {
                *previous = edit;
            } else {
                self.edits.push(edit);
            }
        }
        self.edits.len() <= 12
    }

    pub(super) async fn priced_with_edits(
        &self,
        scope: &Scope,
        id: i64,
        d: &Discussion,
        line: &Line,
        changes: &[CostChange],
    ) -> Result<Answer> {
        let Some(mut updates) = self.checked_edits(changes, line, id, None) else {
            return Ok(self.ask(d.language));
        };
        let mut b = self.clone();
        let pending = b.edits.iter_mut().find(|e| e.needs_price()).ok_or_else(unavailable)?;
        let mut matches = updates.iter().enumerate().filter(|(_, edit)| {
            edit.amount.is_some()
                && edit.op == pending.op
                && edit.targets == pending.targets
                && edit.name == pending.name
        });
        let Some((index, _)) = matches.next().filter(|_| matches.next().is_none()) else {
            return Ok(self.ask(d.language));
        };
        *pending = updates.remove(index);
        if !b.merge_edits(updates) {
            return Ok(self.ask(d.language));
        }
        b.finish(scope, id, d, CostDecision::Edit).await
    }

    pub(super) fn answer_price(&self, line: &Line) -> Option<i64> {
        let [p] = line.prices.as_slice() else { return None };
        if !self.needs_price()
            || !line.clear
            || line.uncertain
            || line.unpriced_number
            || unit_price(line)
            || removing(line)
            || adding(line)
            || line.has(&[" and ", " en "])
            || negated(line)
            || is_total(p)
            || !price(p.cents)
        {
            return None;
        }
        let name = self.subject(self.question()?)?;
        (intake::locate(&line.text, name).is_some()
            || p.after.is_empty()
                && matches!(
                    p.before.as_str(),
                    "" | "it's" | "that's" | "that is" | "it costs" | "dit is" | "dat is"
                ))
        .then_some(p.cents)
    }

    pub async fn priced(mut self, scope: &Scope, id: i64, d: &Discussion, value: i64) -> Result<Answer> {
        let change = self
            .edits
            .iter_mut()
            .find(|e| e.needs_price())
            .ok_or_else(unavailable)?;
        change.amount = Some(value);
        change.actor = scope.actor_id;
        change.turn = id;
        self.finish(scope, id, d, CostDecision::Edit).await
    }

    pub(super) fn ask(&self, lang: Language) -> Answer {
        let Some(q) = self.question() else {
            return unknown(lang);
        };
        let text = if q.needs_item() {
            let ids = self.candidates(q);
            let mut labels: Vec<_> = ids
                .iter()
                .map(|&i| {
                    let name = self.name(i).unwrap_or(lang.pick("Item", "Artikel", "Item"));
                    if ids.iter().filter(|&&other| self.name(other) == Some(name)).count() > 1 {
                        format!("{name} ({})", lang.amount(self.items[i - 1].amount))
                    } else {
                        name.to_owned()
                    }
                })
                .collect();
            let Some(last) = labels.pop() else {
                return unknown(lang);
            };
            let choices = if labels.is_empty() {
                last
            } else {
                let or = lang.pick("or", "of", "of");
                format!("{} {or} {last}", labels.join(", "))
            };
            if let Some(name) = &q.name {
                say!(
                    lang,
                    "I can’t find {name}. Did you mean {choices}?",
                    "Ik zie {name} niet. Bedoel je {choices}?",
                    "Ek kry nie {name} nie. Bedoel jy {choices}?"
                )
            } else if let Some(amount) = q.amount {
                let amount = lang.amount(amount);
                say!(
                    lang,
                    "Which should be {amount}, {choices}?",
                    "Welke wordt {amount}, {choices}?",
                    "Watter een kos {amount}, {choices}?"
                )
            } else if q.op == CostOp::Remove {
                say!(
                    lang,
                    "Which should I remove, {choices}?",
                    "Welke zal ik weglaten, {choices}?",
                    "Watter een moet ek uitlaat, {choices}?"
                )
            } else {
                say!(
                    lang,
                    "Which do you mean, {choices}?",
                    "Welke bedoel je, {choices}?",
                    "Watter een bedoel jy, {choices}?"
                )
            }
        } else {
            let Some(name) = self.subject(q) else {
                return unknown(lang);
            };
            say!(lang, "How much for {name}?", "Wat kost {name}?", "Hoeveel kos {name}?")
        };
        let mut answer = plain(text);
        answer.ask = true;
        answer
    }

    fn original(&self) -> Self {
        let mut basket = self.clone();
        basket.edits.clear();
        basket.comparing = false;
        basket
    }

    pub(super) async fn leave(&self, scope: &Scope, id: i64, d: &Discussion) -> Result<Answer> {
        let answer = plain(d.language.pick(
            "I’ve left the preview as it was.",
            "Ik heb het overzicht zo gelaten.",
            "Ek het die voorskou gelos soos dit was.",
        ));
        if self.edits.is_empty() {
            return Ok(answer);
        }
        let l = ledger::read(scope).await?;
        if l.revision != d.revision {
            return Ok(plain(EXPIRED));
        }
        answer.remember(self.original().context(id, &l, d.language))
    }

    // Resolve every target against the original order, including removals.
    fn apply_edits(&mut self) -> Option<()> {
        let mut edits = std::mem::take(&mut self.edits);
        for (index, mut item) in std::mem::take(&mut self.items).into_iter().enumerate() {
            if let Some(i) = edits.iter().position(|e| e.targets == [index + 1]) {
                let edit = edits.remove(i);
                if edit.op == CostOp::Remove {
                    continue;
                }
                if edit.name.is_some() {
                    item.name = edit.name;
                }
                item.amount = edit.amount?;
                item.actor = edit.actor;
                item.turn = edit.turn;
            }
            self.items.push(item);
        }
        for edit in edits {
            if edit.op != CostOp::Add {
                return None;
            }
            self.items.push(Item {
                name: edit.name,
                fixed: false,
                amount: edit.amount?,
                actor: edit.actor,
                turn: edit.turn,
            });
        }
        Some(())
    }

    async fn finish(mut self, scope: &Scope, id: i64, d: &Discussion, decision: CostDecision) -> Result<Answer> {
        let lang = d.language;
        let l = ledger::read(scope).await?;
        if l.revision != d.revision {
            return Ok(plain(EXPIRED));
        }
        let Some(before) = self.total() else {
            return Ok(unknown(lang));
        };
        let compare = self.comparing || decision == CostDecision::Compare;
        if self.question().is_some() {
            self.comparing = compare;
            return self.ask(lang).remember(self.context(id, &l, lang));
        }
        if decision == CostDecision::Clarify {
            return Ok(unknown(lang));
        }
        let restore = compare.then(|| self.original());
        if let Some(active) = self.comparison.as_ref().map(Comparison::active)
            && self
                .edits
                .iter()
                .any(|e| e.targets == [1] && (e.op == CostOp::Remove || e.name.is_some()))
        {
            self.forget_arrival(active);
        }
        if self.apply_edits().is_none() {
            return Ok(unknown(lang));
        }
        if self.items.is_empty() && !compare {
            return empty(lang);
        }
        let Some(after) = self.total() else {
            return Ok(unknown(lang));
        };
        if let Some(mut original) = restore {
            original.comparison = Some(Comparison::alternative(self.items));
            original.arrivals.clear();
            return original.show_comparison(&l, id, lang);
        }
        let mut reply = together(&l, id, self, lang, false)?;
        if before > after {
            let saved = lang.amount(before - after);
            reply.text.push_str(&say!(
                lang,
                " That saves {saved}.",
                " Dat scheelt {saved}.",
                " Dit spaar {saved}."
            ));
        }
        Ok(reply)
    }
}

pub(super) async fn preview(scope: &Scope, id: i64, lines: &[Line], d: &Discussion, request: &Help) -> Result<Answer> {
    let lang = d.language;
    let (line, earlier) = lines.split_last().ok_or_else(unavailable)?;
    let Some(mut basket) = Basket::from_discussion(d).filter(|b| {
        b.editable() && (d.basket.is_some() || line.prices.len() > 1)
            || b.alternatives
                && matches!(request, Help::Revise {version, ..} if b.requested_version(line,*version).is_some())
    }) else {
        return Ok(no_preview(lang));
    };
    if earlier.iter().any(|l| !l.prices.is_empty() || l.uncertain) {
        return Ok(unknown(lang));
    }
    match request {
        Help::PickItem {
            item,
            reference,
            changes,
        } => {
            let reference = normalized(reference);
            let literal = basket.matches(&reference);
            if !name_ok(&reference)
                || !reference.contains(char::is_alphabetic)
                || intake::locate(&line.text, &reference).is_none()
                || !literal.is_empty() && literal != [*item]
            {
                return Ok(basket.ask(lang));
            }
            basket.choose(scope, id, d, *item, line, changes).await
        }
        Help::Revise {
            decision: CostDecision::Leave,
            changes,
            ..
        } => {
            if !line.clear || line.uncertain || !changes.is_empty() {
                return Ok(basket.ask(lang));
            }
            basket.leave(scope, id, d).await
        }
        Help::Revise {
            decision,
            version,
            changes,
        } => {
            let view = basket.requested_version(line, *version);
            if let Some(view) = view
                && !basket.select_for_edit(view, line)
            {
                return Ok(no_preview(lang));
            }
            if changes.is_empty() {
                if view.is_none()
                    || line.unpriced_number && !basket.numbered_choice(line)
                    || !line.clear
                    || line.uncertain
                    || !line.prices.is_empty()
                    || adding(line) && !basket.keep_extra(line)
                    || removing(line)
                    || negated(line)
                    || !matches!(decision, CostDecision::Edit | CostDecision::Explain)
                {
                    return Ok(unknown(lang));
                }
                let l = ledger::read(scope).await?;
                if l.revision != d.revision {
                    return Ok(plain(EXPIRED));
                }
                if *decision == CostDecision::Explain || line.has(&["if ", "als ", "as ons "]) {
                    let reply = together(&l, id, basket, lang, *decision == CostDecision::Explain)?;
                    return Ok(plain(reply.text));
                }
                return together(&l, id, basket, lang, false);
            }
            if *decision == CostDecision::Explain {
                return Ok(unknown(lang));
            }
            let Some(edits) = basket.checked_edits(changes, line, id, None) else {
                return Ok(unknown(lang));
            };
            let hypothetical = *decision == CostDecision::Edit
                && line.has(&["instead of ", "in plaats van ", "in plaas van "])
                && line.has(&["what if ", "how would ", "wat als ", "wat as "]);
            basket.edits = edits;
            basket
                .finish(
                    scope,
                    id,
                    d,
                    if hypothetical { CostDecision::Compare } else { *decision },
                )
                .await
        }
        _ => Ok(unknown(lang)),
    }
}
