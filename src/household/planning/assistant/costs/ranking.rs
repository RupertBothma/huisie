//! Compare only quoted prices and same-day arrival times.
use super::*;

#[derive(Clone, Default, Serialize, Deserialize)]
pub(super) struct Ranking {
    cheap: bool,
    affordable: bool,
    deadline: Option<(String, bool)>,
}

pub(super) fn arrival(p: &Price) -> Option<String> {
    let segment = p.after.split([',', ';', '.', '?', '!']).next()?;
    let mut times = segment.split_whitespace().filter(|t| intake::valid_time(t));
    let t = times.next()?;
    let prefix = segment.split_once(t)?.0.trim_end();
    (times.next().is_none()
        && [
            "arrives",
            "arrives at",
            "home",
            "home by",
            "home at",
            "back at",
            "aankomst",
            "thuis om",
            "tuis om",
        ]
        .iter()
        .any(|a| prefix.ends_with(a)))
    .then(|| t.to_owned())
}

fn earliest(line: &Line) -> bool {
    line.has(&[
        "earliest",
        "home first",
        "arrives first",
        "gets us back first",
        "vroegst",
        "eerste thuis",
        "eerste tuis",
    ])
}
fn cheapest(line: &Line) -> bool {
    line.has(&["cheapest", "cheaper", "goedkoopste", "least expensive"])
}

fn times(text: &str) -> impl Iterator<Item = &str> {
    text.split_whitespace()
        .map(|w| w.trim_matches([',', ';', '.', '?', '!']))
        .filter(|w| intake::valid_time(w))
}

fn missing_arrivals(lang: Language) -> Answer {
    plain(lang.pick(
        "What’s the arrival time for each option?",
        "Hoe laat komt elke optie aan?",
        "Hoe laat kom elke opsie aan?",
    ))
}

impl Basket {
    pub(super) fn asks_rank(&self, line: &Line) -> bool {
        earliest(line)
            || cheapest(line)
                && line.has(&[
                    "which", "what", "welke", "watter", "by ", "before ", "voor ", "afford", "fits", "past", "pas ",
                ])
            || self.ranking.is_some() && times(&line.text).next().is_some()
    }

    fn set_arrivals(&mut self, line: &Line) -> Option<()> {
        if line.has(&["depart", "leaves", "start", "vertrek", "leaving"]) {
            return None;
        }
        let routes = self.versions();
        let mut seen = vec![false; routes.len()];
        let mut arrivals = self.arrivals.clone();
        arrivals.resize(routes.len(), None);
        let mut name = String::new();
        for word in line.text.split_whitespace() {
            let w = word.trim_matches([',', ';', '.', '?', '!']);
            if !intake::valid_time(w) {
                name.push(' ');
                name.push_str(w);
                continue;
            }
            let mut matching = routes
                .iter()
                .enumerate()
                .filter(|(_, r)| r.first().is_some_and(|item| item.mentioned(&name)));
            let (i, _) = matching.next()?;
            if seen[i] || matching.next().is_some() {
                return None;
            }
            seen[i] = true;
            arrivals[i] = Some(w.into());
            name.clear();
        }
        self.arrivals = arrivals;
        Some(())
    }

    pub(super) fn rank(mut self, line: &Line, l: &ledger::Ledger, id: i64, lang: Language) -> Result<Answer> {
        if !line.clear
            || line.uncertain
            || negated(line)
            || line.has(&["overnight", "next day", "tomorrow morning", "midnight"])
        {
            return Ok(missing_arrivals(lang));
        }
        let mut query = if earliest(line) || cheapest(line) {
            Ranking {
                cheap: cheapest(line),
                affordable: line.has(&["afford", "fits", "budget", "within", "kunnen betalen", "kan bekostig"]),
                deadline: None,
            }
        } else {
            self.ranking.clone().unwrap_or_default()
        };
        let question = line.text.rsplit(['.', '?', '!']).next().unwrap_or_default();
        let cutoff = ["before ", "by ", "voor "].iter().find_map(|s| {
            let (prefix, tail) = question.rsplit_once(s)?;
            let uses_time = tail.starts_with(|c: char| c.is_ascii_digit())
                || prefix.ends_with("home ")
                || prefix.ends_with("back ");
            (uses_time && !tail.contains('€')).then_some((tail, *s != "by "))
        });
        if let Some((tail, strict)) = cutoff {
            let Some(t) = tail.split_whitespace().next().filter(|w| intake::valid_time(w)) else {
                return Ok(plain(lang.pick(
                    "What time should we be back by?",
                    "Hoe laat moeten we terug zijn?",
                    "Hoe laat moet ons terug wees?",
                )));
            };
            query.deadline = Some((t.into(), strict));
        } else if line.prices.is_empty() && times(&line.text).next().is_some() && self.set_arrivals(line).is_none() {
            return Ok(missing_arrivals(lang));
        }
        if earliest(line) && cheapest(line) {
            let mut first = query.clone();
            first.cheap = false;
            let early = self.clone().ranked(first, l, id, lang)?;
            let mut low = self.ranked(query, l, id, lang)?;
            let (a, b) = (early.text, low.text);
            low.text = say!(
                lang,
                "Earliest · {a}\nCheapest · {b}",
                "Vroegst · {a}\nGoedkoopst · {b}",
                "Vroegste · {a}\nGoedkoopste · {b}"
            );
            return Ok(low);
        }
        self.ranked(query, l, id, lang)
    }

    fn ranked(mut self, query: Ranking, l: &ledger::Ledger, id: i64, lang: Language) -> Result<Answer> {
        self.ranking = Some(query.clone());
        let mut candidates = Vec::new();
        for (i, v) in self.versions().into_iter().enumerate() {
            let Some(cost) = total(v) else {
                return Ok(unknown(lang));
            };
            if query.affordable
                && (!l.purchase(cost, None).is_ok_and(|p| p.fits == Some(true))
                    || self.ceiling().is_some_and(|max| cost > max))
            {
                continue;
            }
            let arrival = self.arrivals.get(i).and_then(Option::as_deref).unwrap_or_default();
            if (!query.cheap || query.deadline.is_some()) && !intake::valid_time(arrival) {
                return missing_arrivals(lang).remember(self.context(id, l, lang));
            }
            if let Some((t, strict)) = query.deadline.as_ref()
                && (arrival > t.as_str() || arrival == t && *strict)
            {
                continue;
            }
            candidates.push((if query.cheap { "" } else { arrival }, cost, i, arrival, v));
        }
        candidates.sort_by_key(|&(t, c, ..)| (t, c));
        let Some(&(best, amount, _, _, _)) = candidates.first() else {
            return Ok(plain(lang.pick(
                "I can’t confirm any option meets those conditions.",
                "Ik kan geen optie bevestigen die aan die voorwaarden voldoet.",
                "Ek kan geen opsie bevestig wat daaraan voldoen nie.",
            )));
        };
        let mut replies = vec![];
        for (t, c, i, arrival, v) in candidates {
            if best != t || query.cheap && amount != c {
                break;
            }
            let Some(name) = v.first().and_then(|i| i.name.as_deref()) else {
                return Ok(unknown(lang));
            };
            let reply = if self.ceilings.is_empty() && v.len() == 1 {
                purchase(
                    l,
                    id,
                    name,
                    c,
                    "",
                    &mut Discussion {
                        language: lang,
                        ..Default::default()
                    },
                )
                .text
            } else {
                let option = Self {
                    items: v.to_vec(),
                    ceilings: self.ceilings.clone(),
                    ..Self::default()
                };
                let check = together(l, id, option, lang, false)?;
                format!("{name} · {}", check.text)
            };
            let when = if arrival.is_empty() {
                String::new()
            } else {
                format!("{arrival} · ")
            };
            replies.push(format!("{} · {when}{reply}", i + 1));
        }
        plain(replies.join("\n")).remember(self.context(id, l, lang))
    }
}
