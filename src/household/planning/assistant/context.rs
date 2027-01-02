use super::*;
use intake::conversation::normalized;

pub(super) fn return_to(text: &str) -> Option<(Language, String)> {
    let words = normalized(text);
    if intake::conversation::short_follow_up(&words).is_some() || words.contains(['€', '$', '£']) {
        return None;
    }
    [
        ("back to ", Language::English),
        ("terug naar ", Language::Dutch),
        ("terug na ", Language::Afrikaans),
    ]
    .into_iter()
    .find_map(|(prefix, lang)| {
        words
            .strip_prefix(prefix)
            .filter(|s| name_ok(s))
            .map(|name| (lang, name.to_owned()))
    })
}

fn subject_name(words: &str) -> &str {
    let noun = words.split_once(' ').map_or(words, |(first, rest)| match first {
        "a" | "the" | "our" | "die" | "'n" | "ons" | "de" | "het" | "een" | "onze" => rest,
        _ => words,
    });
    noun.split_once(' ').map_or(noun, |(first, rest)| match first {
        "new" | "nuwe" | "nieuwe" => rest,
        _ => noun,
    })
}

impl Aside {
    pub(in crate::household) fn window(&self) -> Option<Value> {
        Some(match self {
            Self::Slot { date, start, end } => json!({"date":date,"start":start,"end":end}),
            Self::Day(day) => json!({"day":day}),
            Self::Search(search) => search.window(),
            _ => return None,
        })
    }
}

impl Discussion {
    // Deliberately project only what this turn can refer to. Never serialize the discussion into a prompt.
    pub(super) fn focus(&self, line: &intake::prices::Line) -> String {
        if let Some(ideas) = &self.explore {
            return ideas.focus();
        }
        if self.limits.is_some() {
            return "A spending check is open. Keep its limits and preview price through corrections. For a new price or limit use terms. For an unrelated question answer it independently.".into();
        }
        let mut instruction = guidance(self, costs::adding(line)).to_owned();
        let mut preview = json!({});
        if let Some(basket) = &self.basket {
            preview = basket.focus(line, &mut instruction);
        } else if line.prices.len() > 1
            && let Some(basket) = Basket::from_discussion(self)
        {
            preview = basket.focus(line, &mut instruction);
        } else if let Some(rule) = self.current.as_ref().and_then(trip) {
            let dates = |r: &Rule| json!({"start":r.travel_start,"end":r.travel_end});
            preview["trip"] = dates(rule);
            if let Some(other) = self.earlier.as_ref().and_then(trip) {
                preview["other_quote"] = dates(other);
            }
            if let Some((start, end)) = &self.alternative {
                preview["alternative_dates"] = json!({"start":start,"end":end});
            }
        } else if let Prompt::Purchase(name) = &self.prompt {
            preview["missing_price"] = json!(costs::label(name));
        } else if let Some(Inquiry::Buy {
            name,
            reservation: None,
            ..
        }) = &self.current
        {
            preview["purchase"] = json!(costs::label(name));
            if self.earlier.is_some() {
                preview["earlier_quote"] = json!(true);
            }
        }
        if preview != json!({}) {
            instruction.push('\n');
            instruction.push_str(&preview.to_string());
        }
        instruction
    }

    // Only keep the reference. A side conversation must not renew an old preview.
    pub(super) fn pause_for(&self, holiday: bool) -> Option<i64> {
        let switching = if holiday { self.is_purchase() } else { self.is_trip() };
        if switching {
            (self.reference > 0).then_some(self.reference)
        } else {
            self.paused
        }
    }

    pub(super) fn switch_task(&mut self, holiday: bool) {
        let paused = self.pause_for(holiday);
        self.reset();
        self.paused = paused;
    }

    fn is_purchase(&self) -> bool {
        matches!(self.prompt, Prompt::Purchase(_))
            || matches!(self.current, Some(Inquiry::Buy { .. })) && matches!(self.prompt, Prompt::None | Prompt::Total)
    }

    fn is_trip(&self) -> bool {
        self.prompt != Prompt::Destination && self.current.as_ref().and_then(trip).is_some()
    }

    fn subject(&self) -> Option<&str> {
        match (&self.prompt, &self.current) {
            (Prompt::Purchase(name), _) | (_, Some(Inquiry::Buy { name, .. })) => Some(name),
            (_, Some(active)) => trip(active).map(|rule| rule.name.as_str()),
            _ => None,
        }
    }

    pub(super) async fn back(self, scope: Scope, id: i64, action: Follow, name: Option<&str>) -> Result<Answer> {
        let lang = self.language;
        let wanted = |d: &Self| match action {
            Follow::BackToTrip => d.is_trip(),
            Follow::BackToPurchase => d.is_purchase(),
            _ => {
                (d.is_trip() || d.is_purchase())
                    && name.is_none_or(|s| {
                        d.subject()
                            .is_some_and(|subject| subject_name(&normalized(subject)) == subject_name(s))
                    })
            }
        };
        let mut previous = if (action != Follow::Back || name.is_some() || self.paused.is_none()) && wanted(&self) {
            self
        } else if self
            .other
            .as_ref()
            .is_some_and(|(other, _)| name == Some(normalized(other).as_str()))
        {
            let Some(d) = self.other_trip().await? else {
                return Ok(plain(EXPIRED));
            };
            d
        } else if let Some(reference) = self.paused {
            let payload = crate::household::alerts::preview_context(&reference.to_string()).await?;
            let Some(d) = payload
                .as_deref()
                .and_then(discussion)
                .filter(|d| d.reference == reference)
            else {
                return Ok(plain(lang.pick(
                    "That earlier preview expired. You can reopen a saved option on the board.",
                    "Dat eerdere voorbeeld is verlopen. Je kunt een bewaarde optie op het bord openen.",
                    "Daardie vorige voorskou het verval. Maak ’n gestoorde opsie op die bord oop.",
                )));
            };
            if !wanted(&d) {
                return Ok(no_preview(lang));
            }
            d
        } else {
            return Ok(no_preview(lang));
        };
        previous.paused = None;
        previous.language = lang;
        if previous.prompt != Prompt::None {
            let mut label = previous.subject().unwrap_or_default().to_owned();
            if let Some(total) = previous.current.as_ref().and_then(trip).and_then(|rule| rule.target) {
                label.push_str(&format!(" · {}", lang.amount(total)));
            }
            previous.reference = id;
            let question = ask_for(&previous.prompt, lang);
            let choices = std::mem::take(&mut previous.choices);
            let prompt = std::mem::take(&mut previous.prompt);
            return clarify(previous, prompt, &format!("{label}\n{question}"), choices);
        }
        render(&scope, &ledger::read(&scope).await?, id, previous, "").await
    }

    pub(super) fn classify_price(&mut self, holiday: bool, lang: Language) -> bool {
        let [amount] = self.choices.as_slice() else {
            return false;
        };
        if !self.actions.iter().any(|a| a == "h:as_buy") || self.current.is_some() {
            return false;
        }
        self.language = lang;
        self.replace(if holiday {
            chat::trip(
                Rule {
                    name: lang.pick("Holiday", "Vakantie", "Vakansie").into(),
                    status: Stage::Active,
                    fixed: true,
                    target: Some(*amount),
                    ..Default::default()
                },
                None,
            )
        } else {
            buy(*amount, lang.pick("Purchase", "Aankoop", "Aankoop").into())
        });
        true
    }

    pub(super) fn answer_price_kind(&mut self, text: &str) -> bool {
        let words = normalized(text);
        let holiday = match words.as_str() {
            "purchase" | "a purchase" | "it's a purchase" | "it is a purchase" | "the purchase" | "check purchase"
            | "aankoop" | "een aankoop" | "'n aankoop" => false,
            "a trip" | "trip" | "it's a trip" | "it is a trip" | "a holiday" | "the trip" | "plan a trip" | "reis"
            | "een reis" | "'n reis" => true,
            _ => return false,
        };
        let lang = match words.split_whitespace().next() {
            Some("een") => Language::Dutch,
            Some("'n") => Language::Afrikaans,
            Some("reis" | "aankoop") => self.language,
            _ => Language::English,
        };
        self.classify_price(holiday, lang)
    }

    pub(super) fn repair(&self, retry: bool) -> Option<Answer> {
        let lang = self.language;
        let text = if self.actions.iter().any(|a| a == "h:as_buy") {
            lang.pick(
                "Is the price for a purchase or a trip?",
                "Is de prijs voor een aankoop of een reis?",
                "Is die prys vir ’n aankoop of ’n reis?",
            )
            .into()
        } else if self.prompt != Prompt::None && self.prompt != Prompt::Destination {
            ask_for(&self.prompt, lang).to_string()
        } else if self.basket.is_some() {
            lang.pick(
                "Which price changed? Please name the item and its new price.",
                "Welke prijs is veranderd? Noem het artikel en de nieuwe prijs.",
                "Watter prys het verander? Noem die item en die nuwe prys.",
            )
            .into()
        } else if let Some(Inquiry::Buy { name, amount, .. }) = &self.current {
            let price = lang.amount(*amount);
            if retry {
                lang.pick(
                    "Try “Why?” for the calculation or send just the new price.",
                    "Vraag “Waarom?” voor de berekening of stuur alleen de nieuwe prijs.",
                    "Vra “Hoekom?” vir die berekening of stuur net die nuwe prys.",
                )
                .into()
            } else {
                say!(
                    lang,
                    "I have {name} at {price}. What changed?",
                    "Ik heb {name} voor {price}. Wat is er veranderd?",
                    "Ek het {name} teen {price}. Wat het verander?"
                )
            }
        } else {
            let name = &self.current.as_ref().and_then(trip)?.name;
            if retry {
                lang.pick(
                    "Send the new total, or say “Show why” for the current plan.",
                    "Stuur het nieuwe totaal of vraag “Waarom?” voor het huidige plan.",
                    "Stuur die nuwe totaal of vra “Hoekom?” vir die huidige plan.",
                )
                .into()
            } else {
                say!(
                    lang,
                    "For {name}, did the price or the dates change?",
                    "Zijn de prijs of de datums voor {name} veranderd?",
                    "Het die prys of die datums vir {name} verander?"
                )
            }
        };
        let mut answer = plain(text);
        answer.aside = Some(Aside::Retry);
        answer.language = lang;
        Some(answer)
    }
}

// Keep references, never nested discussions. A different purchase must not renew an older quote.
#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Preview {
    name: String,
    reference: i64,
    expires: i64,
}

impl Preview {
    pub(super) async fn load(&self) -> Result<Option<Discussion>> {
        if self.expires <= wall_now() {
            return Ok(None);
        }
        let value = crate::household::alerts::preview_context(&self.reference.to_string()).await?;
        Ok(value
            .as_deref()
            .and_then(discussion)
            .filter(|d| d.reference == self.reference))
    }
}

impl Discussion {
    fn label(&self) -> Option<String> {
        let name = if let Some(b) = &self.basket {
            b.plan_name()?
        } else if let Some(plan) = &self.limits {
            plan.name.as_deref()?
        } else if self.is_purchase() {
            self.subject()?
        } else {
            return None;
        };
        let name = normalized(costs::label(name)?);
        let short = subject_name(&name);
        (!matches!(
            short,
            "purchase" | "aankoop" | "it" | "that" | "something" | "this" | "both" | "both of us"
        ))
        .then(|| short.to_owned())
    }

    pub(super) fn referenced(&self, line: &intake::prices::Line) -> Option<&Preview> {
        if !line.clear || line.uncertain {
            return None;
        }
        let text = line.text.as_str();
        let wanted = ["back to ", "terug naar ", "terug na ", "i meant the ", "i meant "]
            .into_iter()
            .find_map(|s| {
                text.strip_prefix(s)
                    .or_else(|| text.rsplit_once(&format!(". {s}")).map(|(_, t)| t))
            })?;
        let wanted = subject_name(wanted);
        let subject = wanted.split([',', '.', '?', '!']).next()?.trim_end();
        let short = [" with ", " and ", " if ", " can ", " could ", " met ", " en "]
            .into_iter()
            .filter_map(|join| subject.split_once(join).map(|(name, _)| name))
            .min_by_key(|s| s.len())
            .unwrap_or(subject);
        let mut matches = self.previews.iter().filter(|p| {
            wanted
                .strip_prefix(&p.name)
                .is_some_and(|tail| tail.is_empty() || tail.starts_with([' ', ',', '.', '?', '!']))
                || short.chars().count() >= 3 && p.name.strip_suffix(short).is_some_and(|prefix| prefix.ends_with(' '))
        });
        let found = matches.next()?;
        matches.next().is_none().then_some(found)
    }

    pub(super) fn focus_with_previews(&self, line: &intake::prices::Line) -> String {
        let mut prompt = self.focus(line);
        let others: Vec<_> = self
            .previews
            .iter()
            .filter(|p| p.expires > wall_now() && p.reference != self.reference)
            .map(|p| &p.name)
            .collect();
        if !others.is_empty() {
            prompt.push_str(&format!(
                "\nOther open checks (labels only): {}. Never combine unrelated plans.",
                json!(others)
            ));
        }
        prompt
    }

    pub(super) async fn recheck(mut self, scope: Scope, id: i64, line: &intake::prices::Line) -> Result<Answer> {
        let lang = self.language;
        self.reference = id;
        if let Some(plan) = &self.limits {
            let mut answer = plan.check(&scope, lang, false).await?;
            if let Some(window) = plan.window.clone()
                && let Some(calendar) = slots::bounded(&scope, line, Some(&Aside::Search(window)), lang).await?
            {
                answer.text = format!("{}\n{}", calendar.text, answer.text);
                answer.aside = calendar.aside;
            }
            return answer.remember(self);
        }
        let ledger = ledger::read(&scope).await?;
        if let Some(basket) = self.basket.take() {
            return together(&ledger, id, basket, lang, true);
        }
        if self.prompt != Prompt::None {
            return self.back(scope, id, Follow::BackToPurchase, None).await;
        }
        render(&scope, &ledger, id, self, "").await
    }
}

impl Answer {
    pub(super) fn carry(&mut self, mut previous: Vec<Preview>, id: i64, lookups: Vec<Lookup>) -> Result<()> {
        if self.dismissed {
            return Ok(());
        }
        let Some(mut d) = self.context.as_deref().and_then(discussion) else {
            return Ok(());
        };
        let now = wall_now();
        previous.retain(|p| p.expires > now);
        if d.reference == id
            && let Some(name) = d.label()
        {
            if d.basket.is_some()
                && previous.iter().skip(1).any(|p| p.name == name)
                && intake::locate(&self.text.to_lowercase(), &name).is_none()
            {
                self.text.insert_str(
                    0,
                    &say!(
                        d.language,
                        "Back to the {name} · ",
                        "Terug naar de {name} · ",
                        "Terug na die {name} · "
                    ),
                );
            }
            previous.retain(|p| p.name != name);
            previous.insert(
                0,
                Preview {
                    name,
                    reference: id,
                    expires: now + 900,
                },
            );
        }
        previous.truncate(4);
        d.previews = previous;
        d.follow_up_lookups = lookups;
        self.context = Some(crypt::encrypt(d)?);
        Ok(())
    }
}
