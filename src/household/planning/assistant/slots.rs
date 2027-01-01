use super::*;
use intake::{conversation::Topic, prices::Line};

#[derive(Clone, Default, Serialize, Deserialize)]
pub(crate) struct Search {
    first: String,
    last: String,
    from: Option<i64>,
    until: Option<i64>,
    length: i64,
    after: Option<String>,
    flexible: bool,
    cost: Option<i64>,
    choice: Option<i64>,
}

fn clock(minutes: i64) -> String {
    format!("{:02}:{:02}", minutes / 60, minutes % 60)
}

fn minutes(value: &str) -> Option<i64> {
    let (hour, min) = value.split_once(':')?;
    if min.len() != 2 {
        return None;
    }
    let h = hour.parse::<i64>().ok().filter(|n| (0..24).contains(n))?;
    let m = min.parse::<i64>().ok().filter(|n| (0..60).contains(n))?;
    Some(h * 60 + m)
}

fn time(words: &[&str], afternoon: bool) -> Option<i64> {
    let word = *words.first()?;
    if word == "noon" || word == "middag" {
        return Some(720);
    }
    let stem = word
        .strip_suffix("am")
        .or_else(|| word.strip_suffix("pm"))
        .unwrap_or(word);
    let at = minutes(stem).or_else(|| intake::cardinal(stem)?.checked_mul(60))?;
    let qualifier = if stem != word {
        &word[stem.len()..]
    } else {
        words.get(1).copied().unwrap_or("")
    };
    match qualifier {
        "pm" if (60..780).contains(&at) => Some(720 + at % 720),
        "am" if (60..780).contains(&at) => Some(at % 720),
        "am" | "pm" => None,
        _ if at < 720 && afternoon && !stem.starts_with('0') => Some(at + 720),
        _ if (720..1440).contains(&at) || stem.contains(':') => Some(at),
        _ => None,
    }
}

// Dutch and Afrikaans "om twee uur" is a start time, not a duration.
fn duration(words: &[&str]) -> Option<i64> {
    let mut result = None;
    for (i, w) in words.iter().enumerate() {
        let multiplier = match *w {
            "hour" | "hours" | "uur" | "uren" | "ure" => 60,
            "minute" | "minutes" | "min" | "mins" | "minuten" | "minute." => 1,
            _ => continue,
        };
        let Some(n) = i.checked_sub(1) else { continue };
        if *w == "uur"
            && (n > 0 && matches!(words[n - 1], "om" | "tussen" | "voor" | "tot" | "vanaf")
                || minutes(words[n]).is_some())
        {
            continue;
        }
        let mut length = match words[n] {
            "an" | "a" if n > 0 && words[n - 1] == "half" => 30,
            "an" | "a" => multiplier,
            "half" => 30,
            value => intake::cardinal(value)?.checked_mul(multiplier)?,
        };
        if words[i + 1..].starts_with(&["and", "a", "half"]) {
            length = length.checked_add(30)?
        }
        if !(1..=720).contains(&length) || result.is_some() {
            return None;
        }
        result = Some(length)
    }
    result
}

fn period(text: &str, today: Date) -> Option<(Date, Date)> {
    let words = text
        .split_whitespace()
        .filter(|w| !w.contains(|c: char| c.is_ascii_digit()))
        .collect::<Vec<_>>()
        .join(" ");
    intake::calendar_period(&words, today)
        .map(|(_, a, b)| (a, b))
        .or_else(|| intake::payment_day(text, today).map(|day| (day, day)))
}

fn ask_time(lang: Language) -> Answer {
    chat_reply(Topic::WhichTime, false, lang)
}

impl Search {
    pub(super) fn window(&self) -> Value {
        json!({"first":self.first, "last":self.last, "from":self.from.map(clock), "until":self.until.map(clock),
               "minutes":self.length, "chosen_time":self.choice.map(clock)})
    }

    fn parse(
        line: &Line,
        aside: Option<&Aside>,
        today: Date,
        verified_range: bool,
    ) -> Option<std::result::Result<Self, Topic>> {
        let text = line.text.replace("-hour", " hour").replace("-minute", " minute");
        let words: Vec<_> = text
            .split_whitespace()
            .map(|w| w.trim_matches([',', '?', '.', '!', ';']))
            .collect();
        let previous = match aside {
            Some(Aside::Search(s)) => Some(s),
            _ => None,
        };
        let requested_length = duration(&words);
        let range = (|| {
            // Recover an explicit time range when the language model only recognised the date.
            let i = words
                .iter()
                .position(|w| matches!(*w, "from" | "vanaf" | "between" | "tussen"))?;
            let between = matches!(words[i], "between" | "tussen");
            // A new window on a follow-up keeps the duration already requested.
            if between && previous.is_some() {
                return None;
            }
            let rest = &words[i + 1..];
            let j = rest.iter().position(|w| {
                if between {
                    matches!(*w, "and" | "en")
                } else {
                    matches!(*w, "to" | "until" | "tot")
                }
            })?;
            if !matches!(&rest[..j], [_] | [_, "am" | "pm"]) {
                return None;
            }
            let start = time(&rest[..j], false)?;
            let end = time(&rest[j + 1..], start >= 720)?;
            (1..=720).contains(&(end - start)).then_some((start, end))
        })();
        let length = requested_length.or_else(|| range.map(|(start, end)| end - start));
        let after_event = previous.is_some_and(|s| s.after.is_some())
            && line.has(&[
                "ends at ",
                "finishes at ",
                "over at ",
                "eindigt om ",
                "eindig om ",
                "klaar om ",
            ]);
        let dates = period(&line.text, today);
        let same = previous.is_some() && line.has(&["same time", "same slot", "dezelfde tijd", "dieselfde tyd"]);
        let change = same
            || after_event
            || previous.is_some_and(|s| {
                s.first.is_empty() && dates.is_some()
                    || s.from.is_none()
                        && s.after.is_none()
                        && (line.has(&["at ", "from ", "om ", "vanaf ", "between "]) || time(&words, false).is_some())
            })
            || previous.is_some()
                && (line.has(&[
                    "between ",
                    "tussen ",
                    "done by ",
                    "finish by ",
                    "finishing by ",
                    "end by ",
                    "home by ",
                    "until ",
                    "only,",
                    "only.",
                    "uiterlijk ",
                    "klaar ",
                    "klaar om ",
                ]) || line.text.ends_with(" only"));
        if verified_range
            && requested_length.is_none()
            && !change
            && !line.has(&[" hour", "-hour", " minute", "-minute", " mins"])
        {
            return None;
        }
        if length.is_none() && !change {
            return (line.has(&[" hour", "-hour", " minute", "-minute"])
                && line.has(&["free", "fit ", "calendar", "starting at", "between ", "available"]))
            .then_some(Err(Topic::WhichTime));
        }
        let error = || Some(Err(Topic::WhichTime));
        if !line.clear || line.has(&[" or ", "about an hour", "less than", "more than", "at least", "at most"]) {
            return error();
        }
        let requested = dates.map(|(a, b)| (a.to_string(), b.to_string()));
        let mut search = if let Some(s) = previous.filter(|_| change || dates.is_none()) {
            s.clone()
        } else {
            let mut s = Self::default();
            if dates.is_none() {
                match aside {
                    Some(Aside::Slot { date, start, .. }) => {
                        s.first = date.clone();
                        s.from = minutes(start);
                    }
                    Some(Aside::Day(date)) => s.first = date.clone(),
                    _ => (),
                }
                s.last = s.first.clone();
            }
            s
        };
        if let Some((a, b)) = requested {
            search.first = a;
            search.last = b
        }
        if same {
            let Some(chosen) = search.choice else { return error() };
            search.from = Some(chosen);
            search.after = None;
            search.flexible = false;
        }
        if let Some(length) = length {
            search.length = length
        }
        let afternoon = line.has(&[
            "lunch",
            "brunch",
            "afternoon",
            "middag",
            "dinner",
            "evening",
            "avond",
            "vanaand",
        ]) || search.from.is_some_and(|t| t >= 720);
        if let Some(i) = words.iter().position(|w| matches!(*w, "after" | "na"))
            && words.get(i + 1) != Some(&"all")
        {
            let mut tail = &words[i + 1..];
            if tail
                .first()
                .is_some_and(|w| matches!(*w, "a" | "the" | "de" | "die" | "het"))
            {
                tail = &tail[1..]
            }
            if let Some(start) = time(tail, afternoon) {
                search.from = Some(start);
                search.after = None;
                search.flexible = true;
            } else {
                let name = tail
                    .iter()
                    .take_while(|w| {
                        !matches!(
                            **w,
                            "for"
                                | "on"
                                | "this"
                                | "een"
                                | "an"
                                | "a"
                                | "to"
                                | "before"
                                | "by"
                                | "om"
                                | "op"
                                | "van"
                                | "voor"
                                | "vir"
                                | "finishing"
                                | "until"
                                | "and"
                        )
                    })
                    .copied()
                    .take(4)
                    .collect::<Vec<_>>()
                    .join(" ");
                if !name_ok(&name) {
                    return error();
                }
                search.after = Some(name);
                search.from = None;
                search.flexible = !line.has(&["straight after", "direct na", "immediately after", "direk na"]);
            }
        }
        if let Some(i) = words.iter().position(|w| matches!(*w, "between" | "tussen")) {
            let Some(j) = (i + 1..words.len()).find(|j| matches!(words[*j], "and" | "en")) else {
                return error();
            };
            let Some(start) = time(&words[i + 1..j], afternoon || words[i + 1..].contains(&"pm")) else {
                return error();
            };
            let Some(end) = time(&words[j + 1..], afternoon || start >= 720) else {
                return error();
            };
            search.from = Some(start);
            // A fixed appointment can have a later alternative. A window for a shorter visit is a hard limit.
            search.flexible = search.after.is_some() || search.first != search.last || end - start != search.length;
            search.until = (search.flexible || line.has(&["only between", "no later", "must end"])).then_some(end);
        } else if let Some((start, end)) = range {
            search.from = Some(start);
            search.flexible = end - start != search.length;
            search.until = (search.flexible || line.has(&["only from", "no later", "must end"])).then_some(end);
        } else if let Some(i) = words.iter().position(|w| matches!(*w, "at" | "from" | "om" | "vanaf")) {
            let Some(start) = time(&words[i + 1..], afternoon) else {
                return error();
            };
            search.from = Some(start);
            search.after = None;
            search.flexible = false;
        } else if search.from.is_none() && search.after.is_none() && previous.is_some() {
            search.from = time(&words, afternoon);
        }
        if let Some(i) = words
            .iter()
            .position(|w| matches!(*w, "by" | "before" | "until" | "uiterlijk" | "tot"))
        {
            let Some(end) = time(&words[i + 1..], afternoon || search.from.is_some_and(|n| n >= 720)) else {
                return error();
            };
            search.until = Some(end);
        }
        if line.uncertain
            || line.prices.len() > 1
            || line.has(&[" each", "per person", "a head", "per persoon", " elk"])
        {
            return Some(Err(Topic::FinalTotal));
        }
        if let [v] = line.prices.as_slice() {
            if !price(v.cents) {
                return Some(Err(Topic::FinalTotal));
            }
            search.cost = Some(v.cents);
        }
        Some(Ok(search))
    }

    async fn find(&self, scope: &Scope, lang: Language) -> Result<(Answer, Option<watch::Slot>)> {
        if self.first.is_empty() {
            return Ok((which_dates(lang), None));
        }
        let mut day = day(&self.first).map_err(|_| unavailable())?;
        let last = super::day(&self.last).map_err(|_| unavailable())?;
        let latest = self.until.unwrap_or(1439);
        let mut slots = vec![];
        let mut quoted = None;
        if day < amsterdam_now()?.date() || day > last || last > day.checked_add(6.days())? {
            return Ok((which_dates(lang), None));
        }
        let now = domain_now();
        while day <= last {
            let date = day.to_string();
            let start = if let Some(name) = &self.after {
                let Some(hour) = calendar::event_end(day, name) else {
                    let reply = plain(lang.pick(
                        "What time does that event finish? I can check the whole visit from then.",
                        "Hoe laat eindigt die afspraak? Dan check ik de hele periode.",
                        "Hoe laat eindig daardie afspraak? Dan kyk ek of daar genoeg tyd is.",
                    ));
                    return Ok((reply, None));
                };
                minutes(&hour).map(|t| t.max(self.from.unwrap_or(0)))
            } else {
                self.from
            };
            let Some(start) = start else {
                return Ok((ask_time(lang), None));
            };
            if start + self.length <= latest {
                let Some(mut at) = calendar::instant(&date, &clock(start)) else {
                    return Ok((ask_time(lang), None));
                };
                let Some(finish) = calendar::instant(&date, &clock(start + self.length)) else {
                    return Ok((ask_time(lang), None));
                };
                if finish - at != self.length * 60 {
                    return Ok((ask_time(lang), None));
                }
                if self.flexible {
                    let Some(end) = calendar::instant(&date, &clock(latest)) else {
                        return Ok((ask_time(lang), None));
                    };
                    at = at.max((now + 59).div_euclid(60) * 60);
                    let window = calendar::Window {
                        start: at,
                        end: at + self.length * 60,
                    };
                    if let Some(slot) = calendar::opening(scope, window, end).await? {
                        let from = calendar::local(slot.start)?.strftime("%H:%M").to_string();
                        let until = calendar::local(slot.end)?.strftime("%H:%M").to_string();
                        if calendar::instant(&date, &from) != Some(slot.start)
                            || calendar::instant(&date, &until) != Some(slot.end)
                            || minutes(&until)
                                .zip(minutes(&from))
                                .is_none_or(|(b, a)| b - a != self.length)
                        {
                            return Ok((ask_time(lang), None));
                        }
                        slots.push(format!("{} · {from}–{until}", lang.date(day, "%A %-d %b")));
                        quoted = Some(watch::Slot {
                            day: date,
                            from,
                            until,
                            free: true,
                        });
                    }
                } else if at >= now {
                    let from = clock(start);
                    let until = clock(start + self.length);
                    let (text, free) = calendar::check_time(
                        scope,
                        &date,
                        &from,
                        Some(&until),
                        calendar::instant(&date, &clock(latest)),
                        lang,
                    )
                    .await?;
                    return Ok((
                        plain(text),
                        Some(watch::Slot {
                            day: date,
                            from,
                            until,
                            free,
                        }),
                    ));
                } else {
                    return Ok((which_dates(lang), None));
                }
            }
            day = day.tomorrow()?;
        }
        if slots.is_empty() {
            let end = clock(latest);
            let n = self.length;
            return Ok((
                plain(say!(
                    lang,
                    "There isn’t a full {n}-minute opening in that window by {end}. Could you finish later?",
                    "Er is geen plek voor {n} minuten vóór {end}. Kan het later?",
                    "Daar is nie {n} minute oop voor {end} nie. Kan dit later?"
                )),
                None,
            ));
        }
        if slots.len() != 1 {
            quoted = None
        }
        let open = slots.join("\n");
        Ok((
            plain(say!(
                lang,
                "Shared calendar looks clear (Amsterdam)\n{open}",
                "Jullie zijn vrij in de gezinsagenda (Amsterdam)\n{open}",
                "Oop op die gesinskalender (Amsterdam)\n{open}"
            )),
            quoted,
        ))
    }
}

pub(super) async fn preview(
    scope: Scope,
    id: i64,
    line: &Line,
    d: &Discussion,
    aside: Option<&Aside>,
    request: &Help,
) -> Result<Option<Answer>> {
    if matches!(
        request,
        Help::Chat {
            topic: Topic::CalendarChange
        } | Help::Follow {
            action: Follow::Dismiss | Follow::StartOver | Follow::Bought
        }
    ) || line.has(&[" each", "per person", "a head", "per persoon", " elk"])
    {
        return Ok(None);
    }
    let lang = intake::conversation::quick_language(&line.text).unwrap_or(d.language);
    let verified_range = matches!(request, Help::Outing(q) if q.checks.uncertain.is_empty() && !q.day.is_empty() && q.start.is_some() && q.end.is_some());
    let Some(parsed) = Search::parse(line, aside, amsterdam_now()?.date(), verified_range) else {
        return Ok(None);
    };
    let mut search = match parsed {
        Ok(search) => search,
        Err(topic) => return Ok(Some(chat_reply(topic, false, lang))),
    };
    let (mut answer, slot) = search
        .find(&scope, lang)
        .await
        .unwrap_or_else(|_| (unavailable_calendar(lang), None));
    search.choice = slot.as_ref().and_then(|s| minutes(&s.from));
    let exact = slot
        .as_ref()
        .filter(|_| !search.flexible && search.after.is_none() && search.cost.is_none())
        .map(|s| Aside::Slot {
            date: s.day.clone(),
            start: s.from.clone(),
            end: Some(s.until.clone()),
        });
    if let Some(amount) = search.cost {
        let ledger = ledger::read(&scope).await?;
        if slot.is_none() {
            let check = ledger.purchase(amount, None).ok();
            let text = if let Some(left) = check
                .filter(|p| p.fits == Some(true) && !p.at_risk)
                .and_then(|p| p.left)
            {
                let (amount, left) = (lang.amount(amount), lang.amount(left));
                say!(
                    lang,
                    "Budget alone · pay {amount} today and you’d have {left} left this month.",
                    "Alleen het budget · met {amount} vandaag houden jullie deze maand {left} over.",
                    "Net die begroting · ná {amount} vandag het julle dié maand {left} oor."
                )
            } else {
                purchase(
                    &ledger,
                    id,
                    "Purchase",
                    amount,
                    "",
                    &mut Discussion {
                        language: lang,
                        ..Default::default()
                    },
                )
                .text
            };
            answer.text = format!("{}\n{text}", answer.text);
            answer.aside = Some(Aside::Search(search));
            return Ok(Some(answer));
        }
        let mut context = Discussion {
            language: lang,
            paused: d.pause_for(false),
            slot,
            ..Default::default()
        };
        context.replace(buy(amount, lang.pick("Outing", "Uitje", "Uitstappie").into()));
        let mut budget = render(&scope, &ledger, id, context, "").await?;
        budget.text = format!(
            "{}\n{} {}",
            answer.text,
            lang.pick("If paid today,", "Bij betaling vandaag,", "As julle vandag betaal,"),
            budget.text
        );
        answer = budget;
    }
    answer.aside = Some(exact.unwrap_or(Aside::Search(search)));
    Ok(Some(answer))
}
