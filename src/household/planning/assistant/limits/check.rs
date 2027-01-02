//! Check both endpoints against the ledger and the partners’ limits without writing to the plan.
use super::*;

impl Term {
    fn describe(self, subtotal: i64, lang: Language) -> String {
        let term = self;
        let cap = lang.amount(term.amount);
        let kind = match term.subject {
            Subject::Food => lang.pick("meal", "maaltijd", "ete"),
            Subject::Admission => lang.pick("tickets", "kaartjes", "kaartjies"),
            Subject::Transport => lang.pick("transport", "vervoer", "vervoer"),
            _ => lang.pick("total", "totaal", "totaal"),
        };
        let limit = term.amount - i64::from(term.role == Below);
        let label = if term.role == Target {
            lang.pick("target", "streefbedrag", "mikpunt")
        } else {
            lang.pick("limit", "grens", "perk")
        };
        let delta = lang.amount((term.amount - subtotal).abs());
        let note = if term.role == Below && subtotal >= term.amount {
            let bound = lang.amount(limit);
            if subtotal == term.amount {
                say!(
                    lang,
                    "Needs to be below {cap}. {bound} at most.",
                    "Moet onder {cap} blijven. Maximaal {bound}.",
                    "Moet onder {cap} bly. Hoogstens {bound}."
                )
            } else {
                say!(
                    lang,
                    "{delta} over {cap}. To stay below it, spend at most {bound}.",
                    "{delta} boven {cap}. Blijf eronder met maximaal {bound}.",
                    "{delta} bo {cap}. Bly daaronder met hoogstens {bound}."
                )
            }
        } else if subtotal > term.amount {
            say!(
                lang,
                "{delta} over the {cap} {label}.",
                "{delta} boven de {label} van {cap}.",
                "{delta} bo die {label} van {cap}."
            )
        } else if subtotal < term.amount {
            say!(
                lang,
                "{delta} under the {cap} {label}.",
                "{delta} onder de {label} van {cap}.",
                "{delta} onder die {label} van {cap}."
            )
        } else {
            say!(
                lang,
                "Exactly at the {cap} {label}.",
                "Precies op de {label} van {cap}.",
                "Presies op die {label} van {cap}."
            )
        };
        let amount = lang.amount(subtotal);
        format!("{amount} {kind} · {note}")
    }
    fn cushion(self, room: i64, safe: i64, lang: Language) -> String {
        let term = self;
        let cap = lang.amount(term.amount);
        let remaining = lang.amount(room.abs());
        let position = if room < 0 {
            lang.pick("below", "onder", "onder")
        } else {
            lang.pick("above", "boven", "bo")
        };
        let limit = lang.amount(safe);
        let relative = if room < term.amount {
            let gap = lang.amount(term.amount - room);
            say!(
                lang,
                "{gap} short of the extra {cap}. Keep it to {limit} today.",
                "{gap} te weinig voor de extra {cap}. Houd het vandaag bij {limit}.",
                "{gap} te min vir die ekstra {cap}. Hou dit vandag by {limit}."
            )
        } else {
            say!(
                lang,
                "That covers the extra {cap}.",
                "De extra {cap} is gedekt.",
                "Die ekstra {cap} is gedek."
            )
        };
        say!(
            lang,
            "{remaining} {position} your usual minimum. {relative}",
            "{remaining} {position} jullie minimum. {relative}",
            "{remaining} {position} julle minimum. {relative}"
        )
    }
}
impl Plan {
    pub(super) fn quoted_total(&self) -> Option<i64> {
        let (low, high) = self.bounds(Subject::Whole)?;
        (low == high && self.unit.is_none() && self.missing_rate.is_none() && self.missing.is_none() && !self.inclusion)
            .then_some(low)
    }

    pub(super) fn bounds(&self, subject: Subject) -> Option<(i64, i64)> {
        let mut low = 0i64;
        let mut high = 0i64;
        let mut range = (0, 0);
        for term in self
            .terms
            .iter()
            .filter(|t| subject == Subject::Whole || t.subject == subject)
        {
            match term.role {
                Cost => {
                    low = low.checked_add(term.amount)?;
                    high = high.checked_add(term.amount)?;
                }
                Conditional => high = high.checked_add(term.amount)?,
                Low => {
                    range.0 += 1;
                    low = low.checked_add(term.amount)?;
                }
                High => {
                    range.1 += 1;
                    high = high.checked_add(term.amount)?;
                }
                _ => (),
            }
        }
        (matches!(range, (0, 0) | (1, 1)) && low <= high && price(high)).then_some((low, high))
    }

    fn meal_room(&self, limits: &[&Term], max: i64, high: i64, room: i64, lang: Language) -> Option<Answer> {
        let mut meal = max - high;
        for term in limits {
            let cap = term.amount - i64::from(term.role == Below);
            meal = match (term.role, term.subject) {
                (ExtraBuffer, _) => meal.min(room - cap),
                (Maximum | Below, Subject::Food) => meal.min(cap),
                (Maximum | Below, Subject::Whole) => meal.min(cap - high),
                (Maximum | Below, _) if self.bounds(term.subject).is_none_or(|(_, cost)| cost > cap) => 0,
                _ => meal,
            };
        }
        if meal > 0 {
            let (meal, other) = (lang.amount(meal), lang.amount(high));
            return Some(plain(say!(
                lang,
                "Allow up to {meal} for the meal, with {other} for the other costs today.",
                "Maximaal {meal} voor de maaltijd, met {other} voor de andere kosten vandaag.",
                "Hoogstens {meal} vir die ete, met {other} vir die ander uitgawes vandag."
            )));
        }
        None
    }
    pub(in crate::household::planning::assistant) async fn check(
        &self,
        scope: &Scope,
        lang: Language,
        ask_max: bool,
    ) -> Result<Answer> {
        if let Some(unit) = self.unit {
            let each = lang.amount(unit.amount);
            let group = match unit.rate.map(|rate| rate.group) {
                Some(Group::Adults) => Some(lang.pick("adults", "volwassenen", "volwassenes")),
                Some(Group::Children) => Some(lang.pick("children", "kinderen", "kinders")),
                _ => None,
            };
            if let Some(group) = group {
                return Ok(plain(say!(
                    lang,
                    "How many {group} need tickets at {each} each?",
                    "Hoeveel {group} hebben een kaartje van {each} nodig?",
                    "Hoeveel {group} het ’n kaartjie van {each} nodig?"
                )));
            }
            return Ok(plain(say!(
                lang,
                "How many people at {each} each, or what’s the full price?",
                "Voor hoeveel personen à {each}, of wat is het totaal?",
                "Vir hoeveel mense teen {each} elk, of wat is die totaal?"
            )));
        }
        if self.needs_limit {
            return Ok(plain(lang.pick(
                "What limit should I use in euros?",
                "Welke limiet in euro’s moet ik gebruiken?",
                "Watter perk in euro moet ek gebruik?",
            )));
        }
        let limits: Vec<_> = self.terms.iter().filter(|t| is_limit(t.role)).collect();
        let Some((low, high)) = self.bounds(Subject::Whole) else {
            if !self.terms.iter().any(|t| is_quote(t.role))
                && let Some(bound) = limits.last()
            {
                let cap = lang.amount(bound.amount);
                let kind = match bound.role {
                    Below => lang.pick("Below", "Onder", "Onder"),
                    Target => lang.pick("Aiming for", "Streefbedrag", "Mik vir"),
                    ExtraBuffer => lang.pick("Extra cushion", "Extra buffer", "Ekstra buffer"),
                    _ => lang.pick("At most", "Maximaal", "Hoogstens"),
                };
                return Ok(plain(say!(
                    lang,
                    "{kind} {cap}. What’s the actual price for everyone together?",
                    "{kind} {cap}. Wat is de prijs voor iedereen samen?",
                    "{kind} {cap}. Wat is die prys vir almal saam?"
                )));
            }
            return Ok(costs::unknown(lang));
        };
        let ledger = ledger::read(scope).await?;
        let Ok(check) = ledger.purchase(high, None) else {
            return Ok(costs::unknown(lang));
        };
        let (Some(max), Some(left), Some(room)) = (check.maximum, check.left, check.headroom) else {
            return Ok(plain(check.message));
        };
        if let Some((group, count)) = self.missing_rate {
            let label = match group {
                Group::Adults => lang.pick("adult", "volwassene", "volwassene"),
                _ => lang.pick("child", "kind", "kind"),
            };
            let ceiling = limits
                .iter()
                .filter(|t| {
                    matches!(t.role, Maximum | Below) && matches!(t.subject, Subject::Whole | Subject::Admission)
                })
                .map(|t| t.amount - i64::from(t.role == Below))
                .fold(max, i64::min);
            let spare = lang.amount((ceiling - high).max(0));
            return Ok(plain(say!(
                lang,
                "What’s the price per {label}? For {count} together there’s up to {spare} left today.",
                "Wat kost het per {label}? Voor {count} samen is er vandaag nog maximaal {spare}.",
                "Wat kos dit per {label}? Vir {count} saam is daar vandag hoogstens {spare} oor."
            )));
        }
        let names = scope.names().await?;
        let shared = limits.iter().any(|t| t.actor != limits[0].actor);
        let mut parts = vec![];
        let mut blocked = false;
        let mut ceiling = max;
        if ask_max
            && self.missing.is_none()
            && !check.at_risk
            && self.bounds(Subject::Food).is_none()
            && self.bounds(Subject::Transport).is_some()
            && let Some(answer) = self.meal_room(&limits, max, high, room, lang)
        {
            return Ok(answer);
        }
        for term in &limits {
            let cap = lang.amount(term.amount);
            let name = if shared {
                format!("{} · ", names.actor(term.actor, home::PARTNERS))
            } else {
                String::new()
            };
            if term.role == ExtraBuffer {
                let safe = max.min(high + room - term.amount).max(0);
                ceiling = ceiling.min(safe);
                blocked |= room < term.amount;
                parts.push(format!("{name}{}", term.cushion(room, safe, lang)));
                continue;
            }
            let Some((_, subtotal)) = self.bounds(term.subject) else {
                return Ok(plain(say!(
                    lang,
                    "How much of the total does the {cap} limit cover?",
                    "Voor welk deel van het totaal geldt de grens van {cap}?",
                    "Vir watter deel van die totaal geld die perk van {cap}?"
                )));
            };
            let limit = term.amount - i64::from(term.role == Below);
            if term.role != Target {
                blocked |= subtotal > limit;
                if term.subject == Subject::Whole {
                    ceiling = ceiling.min(limit);
                }
            }
            parts.push(format!("{name}{}", term.describe(subtotal, lang)));
        }
        let (total, available) = (lang.amount(high), lang.amount(left));
        let mut answer = plain("");
        if high > max
            && matches!(limits.as_slice(), [t] if t.subject==Subject::Whole && t.amount==max && t.role!=ExtraBuffer && t.role!=Target)
        {
            let when = lang.pick("Today", "Vandaag", "Vandag");
            if let Some(first) = parts.first_mut() {
                first.insert_str(0, &format!("{when} · "));
            }
        } else if high > max {
            let (limit, short) = (lang.amount(max), lang.amount(high - max));
            parts.push(say!(
                lang,
                "{total} is {short} over what you can spend today ({limit}).",
                "{total} is {short} boven wat vandaag kan ({limit}).",
                "{total} is {short} bo wat vandag moontlik is ({limit})."
            ));
        } else if !check.at_risk {
            let cost = if low != high
                || limits.is_empty()
                || limits
                    .iter()
                    .any(|term| self.bounds(term.subject).is_none_or(|(_, cost)| cost != high))
            {
                format!("{total} · ")
            } else {
                String::new()
            };
            parts.push(say!(
                lang,
                "{cost}{available} left this month if paid today.",
                "{cost}Bij betaling vandaag blijft deze maand {available} over.",
                "{cost}As julle vandag betaal, bly {available} hierdie maand oor."
            ));
        }
        if check.at_risk {
            parts.push(
                lang.pick(
                    "Your existing plan is already at risk.",
                    "Jullie huidige plan loopt al risico.",
                    "Julle huidige plan is reeds in gevaar.",
                )
                .into(),
            );
        }
        if low != high && !check.at_risk {
            let lower = lang.amount(low);
            if low <= max {
                let spare = lang.amount(max - low);
                parts.insert(
                    0,
                    say!(
                        lang,
                        "At {lower} you have {spare} to spare today.",
                        "Bij {lower} is er vandaag nog {spare} ruimte.",
                        "Met {lower} bly daar vandag {spare} oor."
                    ),
                );
            } else {
                parts.insert(
                    0,
                    say!(
                        lang,
                        "Even {lower} is too much today.",
                        "Ook {lower} is vandaag te veel.",
                        "Selfs {lower} is vandag te veel."
                    ),
                );
            }
        }
        if self.inclusion && low <= ceiling && high > ceiling {
            let item = lang.amount(high - low);
            parts.push(say!(
                lang,
                "Is the {item} already included, or extra?",
                "Is de {item} inbegrepen of komt dat erbij?",
                "Is die {item} ingesluit of is dit ekstra?"
            ));
        }
        if let Some(fare) = self.missing
            && high <= ceiling
            && !check.at_risk
        {
            let item = match fare {
                Fare::Taxi => "taxi",
                Fare::Parking => lang.pick("parking", "parkeren", "parkering"),
            };
            let spare = lang.amount(ceiling - high);
            parts.insert(
                0,
                say!(
                    lang,
                    "Allow up to {spare} for {item} on top of {total}.",
                    "Voor {item} is er bovenop {total} nog {spare}.",
                    "Vir {item} is daar bo en behalwe {total} nog {spare}."
                ),
            );
        }
        if let Some(math) = self.breakdown(lang) {
            parts.insert(0, math);
        }
        answer.text = parts.join("\n");
        answer.useful_warning = blocked || low > max;
        Ok(answer)
    }
}
