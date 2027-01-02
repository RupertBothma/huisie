use super::*;
use intake::{
    conversation::Topic,
    prices::{Line, Partial},
};

#[derive(Clone, Default, Serialize, Deserialize)]
pub(crate) struct Search {
    first: String,
    last: String,
    from: Option<i64>,
    until: Option<i64>,
    length: i64,
    #[serde(default)]
    travel: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    outward: Option<i64>,
    after: Option<String>,
    flexible: bool,
    pub(super) cost: Option<i64>,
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
    let mut at = minutes(stem).or_else(|| intake::cardinal(stem)?.checked_mul(60))?;
    // Speech recognition can separate the two parts of a clock time.
    let mut consumed = 1;
    if !stem.contains(':')
        && words
            .get(1)
            .is_some_and(|s| s.len() == 2 && s.bytes().all(|c| c.is_ascii_digit()))
    {
        at = at.checked_add(intake::cardinal(words[1]).filter(|n| *n < 60)?)?;
        consumed = 2;
    }
    let qualifier = if stem != word {
        &word[stem.len()..]
    } else {
        words.get(consumed).copied().unwrap_or("")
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

#[derive(Default)]
struct Durations {
    visit: Option<i64>,
    travel: Option<i64>,
    outward: Option<i64>,
    back: Option<i64>,
}

impl Durations {
    fn apply_travel(&self, search: &mut Search, before_event: bool) -> Option<()> {
        match (self.travel, self.outward, self.back) {
            (None, None, None) => return Some(()),
            (Some(total), None, None) => {
                search.travel = total;
                search.outward = None;
            }
            (None, a, b) => {
                let outward = a.or(search.outward).or(before_event.then_some(0))?;
                let back = b.or_else(|| search.travel.checked_sub(search.outward?))?;
                search.travel = outward + back;
                search.outward = Some(outward);
            }
            _ => return None,
        }
        Some(())
    }
}

fn durations(words: &[&str]) -> Option<Durations> {
    let mut parts = Durations::default();
    for (i, w) in words.iter().enumerate() {
        let multiplier = match *w {
            "hour" | "hours" | "uur" | "uren" | "ure" => 60,
            "minute" | "minutes" | "min" | "mins" | "minuten" => 1,
            _ => continue,
        };
        let Some(n) = i.checked_sub(1) else { continue };
        // Dutch and Afrikaans "om twee uur" is a start time.
        if *w == "uur"
            && (n > 0 && matches!(words[n - 1], "om" | "tussen" | "voor" | "tot" | "vanaf" | "en")
                || minutes(words[n]).is_some())
        {
            continue;
        }
        if *w == "hour" && n > 0 && words[n] == "the" && words[n - 1] == "keep" {
            continue;
        }
        let mut length = match words[n] {
            "an" | "a" if n > 0 && words[n - 1] == "half" => 30,
            "an" | "a" => multiplier,
            "half" => 30,
            value => {
                let mut count = intake::cardinal(value)?;
                if n > 0
                    && let Some(tens) = intake::cardinal(words[n - 1])
                {
                    if !(20..=90).contains(&tens) || tens % 10 != 0 || !(1..10).contains(&count) {
                        return None;
                    }
                    count += tens;
                }
                count.checked_mul(multiplier)?
            }
        };
        let rest = &words[i + 1..];
        if rest.starts_with(&["and", "a", "half"]) {
            length = length.checked_add(30)?
        }
        if !(1..=720).contains(&length) {
            return None;
        }
        let after = rest
            .iter()
            .take(6)
            .copied()
            .take_while(|word| intake::cardinal(word).is_none())
            .collect::<Vec<_>>()
            .join(" ");
        let before = words[n.saturating_sub(6)..n].join(" ");
        let both = [
            "each way",
            "in each direction",
            "per rit",
            "per enkele reis",
            "per rigting",
            "elke rigting",
            "heen en terug per keer",
        ]
        .iter()
        .any(|term| after.contains(term));
        let there_back = [
            "there and back",
            "heen en terug",
            "travel time",
            "retour",
            "reistijd",
            "reistyd",
        ]
        .iter()
        .any(|term| before.contains(term) || after.starts_with(term))
            || after.starts_with("combined")
            || before.contains("travel") && after.starts_with("in total");
        let target = if both {
            if parts.outward.replace(length).is_some() {
                return None;
            }
            &mut parts.back
        } else if there_back {
            &mut parts.travel
        } else if [
            "to get there",
            "to drive out",
            "to drive there",
            "getting there",
            "going there",
            "there",
            "outbound",
            "heen",
            "om daar te",
        ]
        .iter()
        .any(|t| after.starts_with(t))
        {
            // In “15 minutes there and 25 back”, the return leg shares the unit.
            if multiplier == 1
                && let Some(&[_, count, _]) = rest
                    .windows(3)
                    .take(4)
                    .find(|s| matches!(s[0], "and" | "en") && matches!(s[2], "back" | "terug" | "home"))
            {
                let minutes = intake::cardinal(count).filter(|m| (1..=720).contains(m))?;
                if parts.back.replace(minutes).is_some() {
                    return None;
                }
            }
            &mut parts.outward
        } else if [
            "back",
            "to get home",
            "to get back",
            "terug",
            "to drive home",
            "home",
            "to park and walk back",
            "to walk back",
        ]
        .iter()
        .any(|t| after.starts_with(t))
            || ["drive back", "way back", "return trip", "rit terug"]
                .iter()
                .any(|t| before.contains(t))
        {
            &mut parts.back
        } else {
            &mut parts.visit
        };
        if target.replace(length).is_some() {
            return None;
        }
    }
    Some(parts)
}

fn period(text: &str, today: Date) -> Option<(Date, Date)> {
    let mut calendar_text = text.to_owned();
    for phrase in [
        "payable today",
        "paid today",
        "pay today",
        "paying today",
        "due today",
        "vandaag betalen",
        "vandag betaal",
    ] {
        calendar_text = calendar_text.replace(phrase, "");
    }
    // “Will that work now?” still refers to the previous day and time window.
    let text = calendar_text
        .trim_end_matches(" now")
        .trim_end_matches(" nu")
        .trim_end_matches(" nou");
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
        separate_cost: bool,
    ) -> Option<std::result::Result<Self, Topic>> {
        let text = line.text.replace("-hour", " hour").replace("-minute", " minute");
        let words: Vec<_> = text
            .split_whitespace()
            .map(|w| w.trim_matches([',', '?', '.', '!', ';']))
            .collect();
        let offset = words.windows(2).find(|w| {
            matches!(
                w[0],
                "minute" | "minutes" | "mins" | "hour" | "hours" | "uur" | "minuten"
            ) && matches!(w[1], "earlier" | "eerder" | "vroeër" | "later")
        });
        let shifted = offset.is_some();
        let earlier = offset.is_some_and(|w| w[1] != "later");
        // Date-only references use the verified day in Outing, including “the day before”.
        let same = line.has(&["keep the later slot", "keep that slot"])
            || (matches!(aside, Some(Aside::Search(_))) || !line.prices.is_empty())
                && line.has(&intake::conversation::SLOT_MARKERS);
        let moved_to = [
            "start at ",
            "start it at ",
            "start instead at ",
            "move it to ",
            "move that check to ",
            "move the check to ",
            "moved it to ",
            "moved to ",
            "rescheduled to ",
            "changed to ",
            "change it to ",
            "verplaatst naar ",
            "verskuif na ",
        ]
        .iter()
        .find_map(|phrase| {
            let (prefix, _) = text.rsplit_once(phrase)?;
            if line.prices.iter().any(|p| p.before.ends_with(phrase.trim_end())) {
                return None;
            }
            Some(prefix.split_whitespace().count() + phrase.split_whitespace().count())
        })
        .or_else(|| {
            if !line.has(&["same length", "same duration", "even lang", "net so lank"]) {
                return None;
            }
            let mut clocks = words.iter().enumerate().filter(|(_, w)| minutes(w).is_some());
            let (i, _) = clocks.next()?;
            clocks.next().is_none().then_some(i)
        });
        let moved = moved_to.is_some();
        let previous_slot;
        let previous = match aside {
            Some(Aside::Search(s)) => Some(s),
            Some(Aside::Slot {
                date,
                start,
                end: Some(end),
            }) if moved || shifted || same => {
                let from = minutes(start)?;
                previous_slot = Self {
                    first: date.clone(),
                    last: date.clone(),
                    from: Some(from),
                    length: minutes(end)?.checked_sub(from)?,
                    choice: Some(from),
                    ..Default::default()
                };
                Some(&previous_slot)
            }
            _ => None,
        };
        let times = durations(&words);
        let requested_length = times.as_ref().and_then(|d| d.visit);
        let before_event = line.has(&["before that", "voor die afspraak", "voor daardie afspraak"]);
        let travel = times
            .as_ref()
            .is_some_and(|t| t.travel.is_some() || t.outward.is_some() || t.back.is_some());
        let range = (|| {
            // Recover an explicit time range when the language model only recognised the date.
            if let Some(window) = words
                .windows(3)
                .find(|w| matches!(w[1], "to" | "until" | "tot") && w[0].contains(':') && w[2].contains(':'))
            {
                let start = minutes(window[0])?;
                let end = minutes(window[2])?;
                return (1..=720).contains(&(end - start)).then_some((start, end));
            }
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
            if !matches!(&rest[..j], [_] | [_, "am" | "pm"])
                && !matches!(&rest[..j],[_,v] if v.len()==2 && v.bytes().all(|c|c.is_ascii_digit()))
            {
                return None;
            }
            let start = time(
                &rest[..j],
                j == 2 && line.has(&["in the afternoon", "in the evening", "'s middags"]),
            )?;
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
        let same = previous.is_some() && same;
        let revision = previous.is_some() && (moved || shifted && requested_length.is_some());
        let change = revision
            || travel
            || same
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
        if times.is_none() && (range.is_some() || previous.is_some() || line.has(&["minute", "hour"])) {
            return Some(Err(Topic::WhichTime));
        }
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
        if !(line.clear
            || separate_cost && line.partial == Some(Partial::Calendar)
            || line.partial == Some(Partial::RoundTrip) && travel)
            || line.has(&[
                " or ",
                "less than an hour",
                "more than an hour",
                "at least an hour",
                "at most an hour",
            ])
            || !separate_cost && line.has(&["about an hour", "less than", "more than", "at least", "at most"])
        {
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
        let old_visit = search.length - search.travel;
        if travel
            && (times.as_ref()?.apply_travel(&mut search, before_event).is_none()
                || requested_length.is_none() && old_visit == 0)
        {
            return error();
        }
        let visit = if revision && shifted {
            old_visit
        } else {
            length.unwrap_or(old_visit)
        };
        search.length = visit + search.travel;
        if search.length > 1440 {
            return error();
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
        if !before_event
            && let Some(i) = words.iter().position(|w| matches!(*w, "after" | "na"))
            && words.get(i + 1) != Some(&"all")
        {
            let mut tail = &words[i + 1..];
            if tail
                .first()
                .is_some_and(|w| matches!(*w, "a" | "the" | "that" | "de" | "die" | "het"))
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
                                | "we"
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
        if before_event {
            let start = match aside {
                Some(Aside::Day(date)) => day(date)
                    .ok()
                    .and_then(|date| calendar::only_event(date, None))
                    .and_then(|at| calendar::local(at).ok())
                    .and_then(|dt| minutes(&dt.strftime("%H:%M").to_string())),
                Some(Aside::Slot { start, .. }) => minutes(start),
                _ => None,
            };
            let Some(deadline) = start.filter(|n| *n >= search.length) else {
                return error();
            };
            search.until = Some(deadline);
            search.from = Some(deadline - search.length);
            search.flexible = false;
        } else if revision {
            let start = if let Some(i) = moved_to {
                time(words.get(i..)?, afternoon)
            } else {
                let offset = requested_length?;
                search
                    .choice
                    .or(search.from)
                    .map(|from| if earlier { from - offset } else { from + offset })
            };
            let Some(new) = start.filter(|n| *n >= 0 && *n + search.length < 1440) else {
                return error();
            };
            search.from = Some(new);
            search.after = None;
            search.flexible = false;
        } else if let Some(i) = words.iter().position(|w| matches!(*w, "between" | "tussen")) {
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
            search.flexible = search.travel > 0
                || search.after.is_some()
                || search.first != search.last
                || end - start != search.length;
            search.until = (search.flexible || line.has(&["only between", "no later", "must end"])).then_some(end);
        } else if let Some((start, end)) = range {
            search.from = Some(start);
            search.flexible = search.travel > 0 || end - start != search.length;
            search.until = (search.flexible || line.has(&["only from", "no later", "must end"])).then_some(end);
        } else if let Some(i) = words.iter().enumerate().position(|(i, w)| {
            matches!(*w, "at" | "from" | "om" | "vanaf") && !matches!(words.get(i + 1), Some(&"most" | &"least"))
        }) {
            let Some(start) = time(&words[i + 1..], afternoon) else {
                return error();
            };
            search.from = Some(start);
            search.after = None;
            search.flexible = line.has(&[
                "any time from",
                "anytime from",
                "not before ",
                "op zijn vroegst",
                "op die vroegste",
            ]);
        } else if search.from.is_none() && search.after.is_none() && previous.is_some() {
            search.from = time(&words, afternoon);
        }
        if !before_event
            && let Some(i) = words
                .iter()
                .position(|w| matches!(*w, "by" | "before" | "until" | "uiterlijk" | "tot"))
        {
            let Some(end) = time(&words[i + 1..], afternoon || search.from.is_some_and(|n| n >= 720)) else {
                return error();
            };
            search.until = Some(end);
        }
        if separate_cost {
            search.cost = None;
            return Some(Ok(search));
        }
        if line.uncertain || line.prices.len() > 1 || per_person(line) {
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

    pub(super) fn activity(line: &Line, today: Date) -> Option<Self> {
        let (first, last) = period(&line.text, today)?;
        let (from, until) = if line.has(&["morning", "ochtend", "oggend"]) {
            (9, 12)
        } else if line.has(&["evening", "tonight", "avond", "vanaand"]) {
            (18, 22)
        } else if line.has(&["afternoon", "middag"]) {
            (12, 17)
        } else {
            return None;
        };
        Some(Self {
            first: first.to_string(),
            last: last.to_string(),
            from: Some(from * 60),
            until: Some(until * 60),
            length: 60,
            flexible: true,
            ..Default::default()
        })
    }

    pub(super) async fn find(&self, scope: &Scope, lang: Language) -> Result<(Answer, Option<watch::Slot>)> {
        if self.first.is_empty() {
            return Ok((which_dates(lang), None));
        }
        let mut day = day(&self.first).map_err(|_| unavailable())?;
        let last = super::day(&self.last).map_err(|_| unavailable())?;
        let latest = self.until.unwrap_or(1439);
        let mut slots = vec![];
        let mut quoted = None;
        let mut best: Option<calendar::Window> = None;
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
            if start + self.length <= latest || (self.flexible && self.travel > 0 && start < latest) {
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
                    let window = calendar::Window { start: at, end };
                    if at < end
                        && let Some(slot) = calendar::opening(scope, window, self.length * 60).await?
                    {
                        let span = slot.end - slot.start;
                        if span < self.length * 60 {
                            if best.is_none_or(|b| b.end - b.start < span) {
                                best = Some(slot);
                            }
                            day = day.tomorrow()?;
                            continue;
                        }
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
                    let (mut text, free) = calendar::check_time(
                        scope,
                        &date,
                        &from,
                        Some(&until),
                        calendar::instant(&date, &clock(latest)),
                        lang,
                    )
                    .await?;
                    if free && let Some(outward) = self.outward.filter(|&t| t < self.travel) {
                        let back = self.travel - outward;
                        let leave = clock(start + self.length - back);
                        text.push_str(&say!(
                            lang,
                            " Finish by {leave} to allow {back} minutes to get back.",
                            " Vertrek uiterlijk om {leave}. Dan heb je {back} minuten voor de terugweg.",
                            " Vertrek teen {leave}. Dan het julle {back} minute vir die terugrit."
                        ));
                    }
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
            // A daypart query asks for the longest gap. A timed visit needs the entire duration.
            if let Some(slot) = best.filter(|_| self.travel > 0 || self.from == Some(latest - n)) {
                let room = (slot.end - slot.start) / 60;
                let gap = n - room;
                let max = room - self.travel;
                let home = calendar::local(slot.start + n * 60)?.strftime("%H:%M").to_string();
                let until = calendar::local(slot.end)?.strftime("%H:%M").to_string();
                let from = calendar::local(slot.start)?.strftime("%H:%M").to_string();
                if minutes(&until)
                    .zip(minutes(&from))
                    .is_none_or(|(end, start)| end - start != room)
                {
                    return Ok((ask_time(lang), None));
                }
                if self.travel == 0 {
                    let date = lang.date(calendar::local(slot.start)?.date(), "%A %-d %b");
                    let mut answer = plain(say!(
                        lang,
                        "{date} · The longest opening is {from}–{until} ({room} minutes).",
                        "{date} · Jullie zijn het langst vrij van {from} tot {until} ({room} minuten).",
                        "{date} · Julle is die langste vry van {from} tot {until} ({room} minute)."
                    ));
                    answer.useful_warning = true;
                    return Ok((answer, None));
                }
                let text = if max > 0 {
                    say!(
                        lang,
                        "You’d need {n} minutes including travel. Starting at {from} gets you back at {home}, {gap} minutes too late. Keep the visit to {max} minutes to be back by {until}.",
                        "Met reistijd heb je {n} minuten nodig. Vertrek om {from} en je bent om {home} terug, {gap} minuten te laat. Houd het bezoek op {max} minuten om er om {until} te zijn.",
                        "Met reistyd het julle {n} minute nodig. As julle om {from} ry, is julle om {home} terug, {gap} minute te laat. Hou die besoek by {max} minute om teen {until} terug te wees."
                    )
                } else {
                    say!(
                        lang,
                        "Travel alone takes the whole opening of {room} minutes or more. Try another time?",
                        "De reistijd neemt alle {room} minuten of meer in beslag. Een ander moment?",
                        "Die reistyd neem al {room} minute of meer in beslag. ’n Ander tyd?"
                    )
                };
                let mut answer = plain(text);
                answer.useful_warning = true;
                return Ok((answer, None));
            }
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
        let mut open = slots.join("\n");
        if self.travel > 0 {
            let duration = self.length;
            let travel = self.travel;
            open.push_str(&say!(
                lang,
                " · {duration} minutes including {travel} minutes for travel",
                " · {duration} minuten waarvan {travel} reistijd",
                " · {duration} minute met {travel} vir reis"
            ));
            if let Some(deadline) = self.until
                && let Some(back) = quoted.as_ref().and_then(|s| minutes(&s.until))
                && back < deadline
            {
                let gap = deadline - back;
                let end = clock(deadline);
                open.push_str(&say!(
                    lang,
                    " · {gap} min before {end}",
                    " · {gap} min vóór {end}",
                    " · {gap} min voor {end}"
                ));
            }
        }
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

pub(super) fn paired_window(lines: &[Line]) -> Option<&Line> {
    if let [when, cost] = lines
        && when.clear
        && when.prices.is_empty()
        && !cost.prices.is_empty()
        && when.has(&[
            "are we free",
            "can we fit",
            "do we have time",
            "zijn we vrij",
            "is ons vry",
        ])
        && !cost.has(&["different", "separate", "forget", "ignore", "instead", "other question"])
        && (cost.text.starts_with("and ") || cost.text.starts_with("en "))
        && !cost.has(&["on top", "extra ", "additional "])
    {
        Some(when)
    } else {
        None
    }
}

pub(super) async fn bounded(
    scope: &Scope,
    line: &Line,
    aside: Option<&Aside>,
    lang: Language,
) -> Result<Option<Answer>> {
    let mut search = match Search::parse(line, aside, amsterdam_now()?.date(), false, true) {
        Some(Ok(s)) => s,
        Some(Err(topic)) => return Ok(Some(chat_reply(topic, false, lang))),
        None if let Some(Aside::Search(s)) = aside => s.clone(),
        None => return Ok(None),
    };
    search.cost = None;
    let (mut answer, slot) = search
        .find(scope, lang)
        .await
        .unwrap_or_else(|_| (unavailable_calendar(lang), None));
    search.choice = slot.as_ref().and_then(|s| minutes(&s.from));
    answer.aside = Some(Aside::Search(search));
    Ok(Some(answer))
}

fn either_day(line: &Line, today: Date) -> Option<([Date; 2], String, String)> {
    if !line.clear || line.uncertain || !line.prices.is_empty() {
        return None;
    }
    let (hours, days) = line.text.split_once("either ")?;
    let (a, b) = days.split_once(" or ")?;
    if b.contains(" or ") {
        return None;
    }
    let dates = [intake::payment_day(a, today)?, intake::payment_day(b, today)?];
    let (left, right) = hours.split_once(" to ")?;
    let left = left.split_whitespace().next_back()?;
    let right: Vec<_> = right.split_whitespace().collect();
    let from = time(&[left], right.get(1) == Some(&"pm"))?;
    let to = time(&right, from >= 720)?;
    let horizon = today.checked_add(90.days()).ok()?;
    (from < to && dates[0] != dates[1] && dates.iter().all(|d| *d >= today && *d <= horizon))
        .then(|| (dates, clock(from), clock(to)))
}

fn per_person(line: &Line) -> bool {
    let text = line
        .text
        .replace("each way", "")
        .replace("each direction", "")
        .replace("elke rigting", "");
    [" each", "per person", "a head", "per persoon", " elk"]
        .iter()
        .any(|w| text.contains(w))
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
    ) || per_person(line)
    {
        return Ok(None);
    }
    let lang = intake::conversation::quick_language(&line.text).unwrap_or(d.language);
    let verified_range = matches!(request, Help::Outing(q) if q.checks.uncertain.is_empty() && !q.day.is_empty() && q.start.is_some() && q.end.is_some());
    let today = amsterdam_now()?.date();
    if let Some((days, from, to)) = either_day(line, today) {
        let mut results = Vec::new();
        for day in days {
            let when = day.to_string();
            let Some(start) = calendar::instant(&when, &from).filter(|s| *s >= domain_now()) else {
                return Ok(Some(ask_time(lang)));
            };
            let Some(end) = calendar::instant(&when, &to).filter(|e| *e > start) else {
                return Ok(Some(ask_time(lang)));
            };
            let Ok((text, _)) = calendar::check_time(&scope, &when, &from, Some(&to), Some(end), lang).await else {
                return Ok(Some(unavailable_calendar(lang)));
            };
            results.push(text);
        }
        return Ok(Some(plain(results.join("\n")).calendar()));
    }
    let Some(parsed) = Search::parse(line, aside, today, verified_range, false) else {
        let question = line.text.rsplit(['.', '?', '!']).next().unwrap_or_default();
        if line.clear
            && !line.uncertain
            && line.prices.is_empty()
            && !verified_range
            && line.has(&[
                "are we free",
                "when are we free",
                "any free time",
                "zijn we vrij",
                "is ons vry",
            ])
            && !question.contains(|c: char| c.is_ascii_digit())
            && ![" at ", " om ", " after ", " before ", " vanaf ", " tot ", " or "]
                .iter()
                .any(|term| question.contains(term))
            && let Some(mut search) = Search::activity(line, today)
            && search.first == search.last
            && let Some((from, until)) = search.from.zip(search.until)
        {
            search.length = until - from;
            let (mut answer, _) = search
                .find(&scope, lang)
                .await
                .unwrap_or_else(|_| (unavailable_calendar(lang), None));
            answer.useful_warning = false;
            answer.aside = Some(Aside::Day(search.first));
            return Ok(Some(answer));
        }
        return Ok(None);
    };
    let mut search = match parsed {
        Ok(search) => search,
        Err(topic) => return Ok(Some(chat_reply(topic, false, lang))),
    };
    if search.cost.is_none()
        && line.prices.is_empty()
        && line.has(&["keep the price", "same price", "dezelfde prijs", "dieselfde prys"])
        && let (Some(Aside::Slot { date, start, end }), Some(slot)) = (aside, &d.slot)
        && date == &slot.day
        && start == &slot.from
        && end.as_ref() == Some(&slot.until)
        && let Some(Inquiry::Buy {
            amount,
            reservation: None,
            ..
        }) = &d.current
    {
        search.cost = Some(*amount);
    }
    let (mut answer, slot) = search
        .find(&scope, lang)
        .await
        .unwrap_or_else(|_| (unavailable_calendar(lang), None));
    if line.partial == Some(Partial::RoundTrip) {
        let travel = search.travel;
        let condition = say!(
            lang,
            "If the round trip takes {travel} minutes, here’s how it looks.",
            "Als de rit heen en terug {travel} minuten duurt, dan ziet het er zo uit.",
            "As die rit heen en terug {travel} minute duur, lyk dit so."
        );
        return Ok(Some(plain(format!("{condition}\n{}", answer.text))));
    }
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
