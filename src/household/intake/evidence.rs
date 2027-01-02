use super::{Field, Word, valid_time};
use laravel::time::{ToSpan, civil::Date};

pub(in crate::household) fn cardinal(whole: &str) -> Option<i64> {
    Some(if whole.bytes().all(|c| c.is_ascii_digit()) {
        whole.parse::<i64>().ok()?
    } else {
        let numbers = [
            "zero one two three four five six seven eight nine ten eleven twelve thirteen fourteen fifteen sixteen seventeen eighteen nineteen twenty thirty forty fifty sixty seventy eighty ninety",
            "nul een twee drie vier vijf zes zeven acht negen tien elf twaalf dertien veertien vijftien zestien zeventien achttien negentien twintig dertig veertig vijftig zestig zeventig tachtig negentig",
            "nul een twee drie vier vyf ses sewe agt nege tien elf twaalf dertien veertien vyftien sestien sewentien agtien negentien twintig dertig veertig vyftig sestig sewentig tagtig negentig",
        ];
        let i = numbers
            .iter()
            .find_map(|words| words.split_whitespace().position(|word| word == whole))? as i64;
        if i <= 20 { i } else { 20 + (i - 20) * 10 }
    })
}

pub(in crate::household) fn amount(text: &str) -> Option<i64> {
    let lower = text.trim().to_lowercase();
    let value = lower
        .strip_prefix("eur ")
        .unwrap_or(&lower)
        .trim_end_matches('€')
        .trim_start_matches('€')
        .trim_start()
        .trim_end_matches("euros")
        .trim_end_matches("euro")
        .trim_end_matches("eur")
        .trim();
    // Require a currency marker for grouped thousands. Unlabelled three-place numbers are ambiguous.
    let grouped;
    let value = if value != lower
        && let Some((lead, separator, rest)) = value
            .find(['.', ','])
            .map(|i| (&value[..i], &value[i..i + 1], &value[i + 1..]))
        && (1..=3).contains(&lead.len())
        && lead.bytes().all(|v| v.is_ascii_digit())
        && !lead.starts_with('0')
        && rest.bytes().take_while(u8::is_ascii_digit).count() == 3
    {
        let split = if separator == "," { '.' } else { ',' };
        let integer = value.split(split).next()?;
        if integer
            .split(separator)
            .skip(1)
            .any(|s| s.len() != 3 || !s.bytes().all(|v| v.is_ascii_digit()))
        {
            return None;
        }
        grouped = integer.replace(separator, "") + &value[integer.len()..];
        grouped.as_str()
    } else {
        value
    };
    let (whole, cents) = value.split_once(['.', ',']).unwrap_or((value, ""));
    let whole = cardinal(whole)?;
    let fraction = match cents.as_bytes() {
        [] if !value.contains(['.', ',']) => 0,
        [a @ b'0'..=b'9'] => i64::from(a - b'0') * 10,
        [a @ b'0'..=b'9', b @ b'0'..=b'9'] => i64::from(a - b'0') * 10 + i64::from(b - b'0'),
        _ => return None,
    };
    whole.checked_mul(100)?.checked_add(fraction).filter(|n| *n > 0)
}

fn trip_noun(word: &str) -> bool {
    matches!(word, "trip" | "holiday" | "vacation" | "reis" | "vakantie" | "vakansie")
}

pub(in crate::household) fn trip_label(name: &str) -> bool {
    let lower = name.trim().to_lowercase();
    trip_noun(match lower.split_once(' ') {
        Some(("the" | "our" | "this" | "that" | "die" | "ons" | "de" | "onze" | "deze", noun)) => noun,
        _ => &lower,
    })
}

pub(super) fn price_reference(text: &str, cents: i64) -> bool {
    let lower = text.trim_end_matches(['?', '!', '.']).to_lowercase();
    amount(&lower) == Some(cents)
        || lower
            .split_whitespace()
            .any(|word| trip_noun(word) || matches!(word, "it" | "instead" | "dit" | "eerder" | "daarvan"))
}

pub(super) fn replacement_total(text: &str) -> Option<i64> {
    let lower = text.to_lowercase();
    if not_euro_total(&lower) || options(&lower).is_some() {
        return None;
    }
    let (before, price) = lower.trim_end_matches(['?', '!', '.']).split_once('€')?;
    if before.contains(|c: char| c.is_ascii_digit())
        || before
            .split_whitespace()
            .any(|w| matches!(w, "deposit" | "cushion" | "aanbetaling" | "deposito" | "buffer"))
    {
        return None;
    }
    let price = if let Some(price) = price.strip_suffix(" instead") {
        price
    } else if ["price to ", "price up to ", "price down to ", "prijs naar ", "prys na "]
        .iter()
        .any(|s| before.ends_with(s))
    {
        price
    } else {
        return None;
    };
    amount(&format!("€{price}"))
}

pub(super) fn separate_trip(text: &str) -> bool {
    let lower = text.to_lowercase();
    let mut words = lower.split_whitespace().peekable();
    while let Some(word) = words.next() {
        if !matches!(
            word,
            "a" | "een"
                | "’n"
                | "'n"
                | "another"
                | "new"
                | "separate"
                | "different"
                | "ander"
                | "andere"
                | "nieuwe"
                | "nuwe"
        ) {
            continue;
        }
        words.next_if(|word| amount(word).is_some());
        if words
            .peek()
            .is_some_and(|noun| trip_noun(noun.trim_end_matches(|c: char| !c.is_alphabetic())))
        {
            return true;
        }
    }
    false
}

pub(super) fn not_euro_total(s: &str) -> bool {
    s.contains(['$', '£', '¥'])
        || [
            "usd",
            "gbp",
            "per night",
            "/night",
            "per person",
            "per head",
            "per nacht",
            "per nag",
            "per persoon",
            "p.p.",
        ]
        .iter()
        .any(|label| s.contains(label))
        || locate(s, "a head").is_some()
        || s.split_whitespace().any(|word| matches!(token(word), "each" | "elk"))
}

pub(super) fn quote_amount(span: &str) -> Option<i64> {
    let s = span.trim().to_lowercase().replace("eur ", "€").replace(" euro", "€");
    if not_euro_total(&s) {
        return None;
    }
    let (label, value) = s.split_once('€')?;
    if value.contains('€') {
        return None;
    }
    let digits = if value.trim().is_empty() {
        label.split_whitespace().last()?
    } else {
        value.trim()
    };
    amount(&format!("€{digits}"))
}

pub(super) fn receipt_total(text: &str) -> Option<i64> {
    let line = text.trim().to_ascii_lowercase();
    let value = line
        .strip_prefix("total ")
        .or_else(|| line.strip_prefix("totaal "))
        .unwrap_or(&line)
        .trim_start();
    amount(value.strip_prefix("eur ").unwrap_or(value))
}

fn money_marker(word: &str) -> bool {
    word.contains('€') || currency(word)
}

fn has_spoken_cents(text: &str) -> bool {
    let words = text.split_whitespace();
    words
        .clone()
        .zip(words.skip(1))
        .any(|(number, unit)| match token(unit).to_lowercase().as_str() {
            "cent" | "cents" => true,
            "sent" => cardinal(&token(number).to_lowercase()).is_some(),
            _ => false,
        })
}

// A mixed request can have money on only one side of the conjunction.
// For a single request, keep noun lists together unless a second euro marker arrives.
fn joined_clauses(text: &str, single_request: bool) -> Vec<&str> {
    let mut clauses = vec![];
    let mut start = 0;
    let mut offset = 0;
    let mut join = None;
    let mut has_money = false;
    for part in text.split_inclusive(char::is_whitespace) {
        let word = part.trim();
        let conjunction = matches!(word.to_lowercase().as_str(), "and" | "en" | "then" | "dan" | "daarna");
        let money = money_marker(word);
        if (money || (conjunction && !single_request))
            && let Some((end, next)) = join.take()
            && !has_spoken_cents(&text[next..offset])
        {
            clauses.push(&text[start..end]);
            start = next;
        }
        if conjunction && (has_money || !single_request) {
            join = Some((offset, offset + part.len()));
        }
        has_money |= money;
        offset += part.len();
    }
    if !single_request
        && let Some((end, next)) = join
        && !has_spoken_cents(&text[next..])
    {
        clauses.push(&text[start..end]);
        start = next;
    }
    clauses.push(&text[start..]);
    clauses
}

pub(super) fn money_context<'a>(
    text: &'a str,
    words: Option<&'a [Word]>,
    topic: Option<&str>,
    single_request: bool,
) -> (&'a str, Option<&'a [Word]>) {
    let mut clauses: Vec<_> = text
        .split(". ")
        .flat_map(|s| s.split(", "))
        .flat_map(|s| s.split(['?', '!', ';', '\n']))
        .flat_map(|s| joined_clauses(s, single_request))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    // A standalone address before a comma cannot establish a second request.
    if !single_request
        && let [lead, _] = clauses.as_slice()
        && !lead.contains(char::is_whitespace)
        && !money_marker(lead)
    {
        return ("", words);
    }
    if let [clause] = clauses.as_slice() {
        return (if single_request { clause } else { "" }, words);
    }
    let topic = topic.unwrap_or_default().to_lowercase();
    let names_topic = |s: &&str| {
        let clause = s.to_lowercase();
        if topic == "groceries" {
            ["groceries", "boodschappen", "kruideniersware", "inkopies"]
                .iter()
                .any(|name| locate(&clause, name).is_some())
        } else {
            locate(&clause, &topic).is_some()
        }
    };
    // A sibling reminder or note can also contain an amount.
    if single_request && !clauses.iter().any(names_topic) {
        clauses.retain(|s| s.split_whitespace().any(money_marker));
    } else {
        clauses.retain(names_topic);
    }
    let [clause] = clauses.as_slice() else {
        return ("", words);
    };
    let selected = words.map(|all| {
        let count = clause.split_whitespace().count();
        locate(text, clause)
            .and_then(|start| all.get(start..start + count))
            .unwrap_or_default()
    });
    (clause, selected)
}

pub(super) fn options(text: &str) -> Option<Vec<i64>> {
    // A clipped whole-euro reading cannot represent the unsupported cents phrase.
    if has_spoken_cents(text) {
        return Some(vec![]);
    }
    let tokens: Vec<_> = text.split_whitespace().collect();
    let mut markers = tokens.iter().enumerate().filter(|(_, word)| money_marker(word));
    let mut pairs = tokens.windows(3).enumerate().filter_map(|(index, words)| {
        if !matches!(words[1].to_lowercase().as_str(), "or" | "of") {
            return None;
        }
        if !tokens.get(index + 3).is_some_and(|s| currency(s))
            && !words[0].starts_with('€')
            && !words[2].starts_with('€')
        {
            return None;
        }
        let first = amount(words[0])?;
        let second = amount(words[2].trim_end_matches(['?', '.', ',']))?;
        (first != second).then_some((index, vec![first, second]))
    });
    let Some((start, pair)) = pairs.next() else {
        return markers.nth(1).is_some().then(Vec::new);
    };
    let isolated = markers.all(|(i, word)| (start..start + 3).contains(&i) || (i == start + 3 && currency(word)));
    Some(if isolated && pairs.next().is_none() {
        pair
    } else {
        vec![]
    })
}

fn token(s: &str) -> &str {
    s.trim_matches(['.', ',', '?', '!', '(', ')', '"'])
}

fn currency(s: &str) -> bool {
    matches!(token(s).to_lowercase().as_str(), "eur" | "euro" | "euros")
}

pub(in crate::household) fn locate(text: &str, span: &str) -> Option<usize> {
    let tokens: Vec<_> = text.split_whitespace().collect();
    let target: Vec<_> = span.split_whitespace().collect();
    if target.is_empty() {
        return None;
    }
    let mut matches = tokens
        .windows(target.len())
        .enumerate()
        .filter(|(_, part)| part.iter().zip(&target).all(|(a, b)| token(a) == token(b)));
    let (index, _) = matches.next()?;
    matches.next().is_none().then_some(index)
}

fn time_marker(word: &str, field: Field) -> bool {
    let word = token(word).to_lowercase();
    match field {
        Field::Time => matches!(word.as_str(), "at" | "from" | "om" | "vanaf" | "naar" | "na"),
        Field::EndTime => matches!(word.as_str(), "until" | "till" | "to" | "tot"),
        _ => false,
    }
}

pub(super) fn clear_span(text: &str, words: &[Word], span: &str, field: Field) -> bool {
    let Some(index) = locate(text, span) else {
        return false;
    };
    let tokens: Vec<_> = text.split_whitespace().collect();
    if tokens.len() != words.len() {
        return false;
    }
    let mut end = index + span.split_whitespace().count();
    if field == Field::Amount && tokens.get(end).is_some_and(|s| currency(s)) {
        end += 1;
    }
    // The model can quote either "until nine" or "nine". Verify confidence on both words.
    let first = index + usize::from(time_marker(tokens[index], field));
    if first >= end || !complete(field, &tokens, first, end) {
        return false;
    }
    let mut start = index;
    if matches!(field, Field::Time | Field::EndTime)
        && end == index + 1
        && cardinal(&token(span).to_lowercase()).is_some()
    {
        let Some(marker) = index.checked_sub(1) else {
            return false;
        };
        if !time_marker(tokens[marker], field) {
            return false;
        }
        start = marker;
    }
    reliable(&words[start..end], &tokens[start..end], |_| false)
}

pub(super) fn reliable(words: &[Word], tokens: &[&str], skip: impl Fn(usize) -> bool) -> bool {
    tokens.len() == words.len()
        && words.iter().zip(tokens).enumerate().all(|(i, (word, part))| {
            token(&word.word).eq_ignore_ascii_case(token(part))
                && !token(part).is_empty()
                && matches!((word.start, word.end), (Some(start), Some(end)) if start >= 0.0 && end > start)
                && (skip(i) || word.confidence.is_some_and(|score| (0.85..=1.0).contains(&score)))
        })
        && words.windows(2).all(|pair| pair[0].end <= pair[1].start)
}

// A matching substring may leave out the least certain part of a number or time.
pub(super) fn complete(field: Field, words: &[&str], start: usize, end: usize) -> bool {
    let at = |i: usize| words.get(i).map(|w| token(w).to_lowercase()).unwrap_or_default();
    let before = at(start.wrapping_sub(1));
    let after = at(end);
    let numeric = |s: &str| {
        cardinal(s).is_some()
            || matches!(
                s,
                "hundred"
                    | "honderd"
                    | "thousand"
                    | "duisend"
                    | "duizend"
                    | "point"
                    | "comma"
                    | "komma"
                    | "cent"
                    | "cents"
                    | "sent"
            )
    };
    match field {
        Field::Amount => {
            !numeric(&before)
                && !numeric(&after)
                && !(matches!(after.as_str(), "and" | "en") && numeric(&at(end + 1)))
                && !(matches!(before.as_str(), "eur" | "euro" | "euros" | "and" | "en")
                    && numeric(&at(start.wrapping_sub(2))))
        }
        Field::Time | Field::EndTime => {
            !matches!(before.as_str(), "half" | "past" | "quarter" | "kwart" | "over" | "voor")
                && !matches!(
                    after.as_str(),
                    "am" | "pm" | "’s" | "'s" | "vanaand" | "tonight" | "uur" | "morning" | "afternoon" | "evening"
                )
                && !(after == "in" && matches!(at(end + 1).as_str(), "the" | "de" | "die"))
                && !numeric(&before)
                && !numeric(&after)
        }
        Field::Date => {
            !numeric(&after)
                && !matches!(
                    before.as_str(),
                    "next" | "last" | "volgende" | "vorige" | "after" | "before" | "na" | "voor"
                )
        }
        _ => true,
    }
}

pub(super) fn spoken_time(phrase: &str, value: &str, source: &str, field: Field) -> bool {
    let lower = token(phrase).to_lowercase().replace('’', "'");
    let time = lower
        .split_once(char::is_whitespace)
        .filter(|(word, _)| time_marker(word, field))
        .map_or(lower.as_str(), |(_, rest)| rest.trim_start());
    if valid_time(time) {
        return value == time;
    }
    let words: Vec<_> = time.split_whitespace().collect();
    let (hour, minutes, qualifier) = match words.as_slice() {
        ["half", "past", hour, rest @ ..] => (*hour, 30, rest),
        ["half", hour, rest @ ..] => (*hour, -30, rest),
        [hour, rest @ ..] => (*hour, 0, rest),
        _ => return false,
    };
    let Some(hour) = cardinal(hour.trim_end_matches("-uur")).filter(|h| (1..=12).contains(h)) else {
        return false;
    };
    let pm = match qualifier {
        ["in", "de", "middag"]
        | ["in", "the", "afternoon" | "evening"]
        | ["'s", "avonds" | "middags"]
        | ["pm" | "vanaand" | "tonight"] => true,
        ["in", "de", "ochtend"] | ["in", "the", "morning"] | ["'s", "ochtends"] | ["am"] => false,
        [] => source.split(['.', '?', '!']).any(|sentence| {
            locate(sentence, phrase).is_some()
                && sentence
                    .split_whitespace()
                    .any(|w| matches!(token(w).to_lowercase().as_str(), "dinner" | "ete" | "avondeten"))
        }),
        _ => return false,
    };
    let total = (hour * 60 + minutes).rem_euclid(720) + if pm { 720 } else { 0 };
    value == format!("{:02}:{:02}", total / 60, total % 60)
}

fn name_index(names: &[&str], name: &str) -> Option<i8> {
    names
        .iter()
        .position(|set| set.split_whitespace().any(|item| item == name))
        .map(|n| n as i8)
}

fn weekday(name: &str) -> Option<i8> {
    name_index(
        &[
            "monday maandag",
            "tuesday dinsdag",
            "wednesday woensdag",
            "thursday donderdag",
            "friday vrijdag vrydag",
            "saturday zaterdag saterdag",
            "sunday zondag sondag",
        ],
        name,
    )
}

pub(in crate::household) fn relative_day(name: &str, today: Date) -> Option<Date> {
    let days = match name {
        "today" | "tonight" | "vandaag" | "vandag" | "vanaand" | "vanavond" => 0,
        "tomorrow" | "morgen" | "môre" => 1,
        "yesterday" | "gisteren" | "gister" => -1,
        _ => (weekday(name)? - today.weekday().to_monday_zero_offset()).rem_euclid(7),
    };
    today.checked_add(days.days()).ok()
}

// Only complete, single-clock questions. Ranges, prices and ambiguous hours go through the agent.
pub(super) fn availability(question: &str, today: Date) -> Option<(Date, String)> {
    let words: Vec<_> = question.split_whitespace().collect();
    let rest = match words.as_slice() {
        ["are", "we", "free" | "available", rest @ ..] => rest.strip_prefix(&["on"]).unwrap_or(rest),
        ["zijn" | "kunnen", "we" | "wij", rest @ ..] | ["is" | "kan", "ons", rest @ ..] => rest,
        _ => return None,
    };
    let [day, "at" | "om", clock, tail @ ..] = rest else {
        return None;
    };
    let day = relative_day(day, today)?;
    let tail = tail.strip_prefix(&["uur"]).unwrap_or(tail);
    let tail = match tail {
        ["vrij" | "vry", rest @ ..] => rest,
        _ => tail,
    };
    let lunch = matches!(
        tail,
        ["for" | "voor" | "vir", "lunch" | "middagete"] | ["samen", "lunchen"] | ["lunchen"]
    );
    if !tail.is_empty() && !lunch {
        return None;
    }
    let time = match *clock {
        value if valid_time(value) => value.to_owned(),
        "noon" => "12:00".to_owned(),
        value => match cardinal(value)? {
            12 if lunch => "12:00".to_owned(),
            hour @ 13..=23 => format!("{hour}:00"),
            _ => return None,
        },
    };
    Some((day, time))
}

pub(in crate::household) fn calendar_period(text: &str, today: Date) -> Option<(String, Date, Date)> {
    let tokens: Vec<_> = text.split_whitespace().collect();
    let mut found = None;
    if text.contains(|c: char| c.is_ascii_digit()) {
        return None;
    }
    for (i, word) in tokens.iter().enumerate() {
        let word = token(word).to_lowercase();
        let before = i
            .checked_sub(1)
            .map(|p| token(tokens[p]).to_lowercase())
            .unwrap_or_default();
        let (start, end, size) = match word.as_str() {
            "week" | "weekend" | "naweek" => {
                let weekend = word != "week";
                let rest = !weekend && i >= 3 && tokens[i - 3..i].join(" ").eq_ignore_ascii_case("rest of the");
                let next = match before.as_str() {
                    "this" | "deze" | "dit" | "hierdie" | "coming" => false,
                    "the" if rest => false,
                    "the" | "het" | "die" if weekend => false,
                    "next" | "volgende" => true,
                    _ => return None,
                };
                let (first, last) = super::calendar::week(today, next).ok()?;
                let start = if weekend {
                    first.max(last.yesterday().ok()?)
                } else {
                    first
                };
                (start, last, if rest { 4 } else { 2 })
            }
            _ => {
                let Some(mut day) = relative_day(&word, today) else {
                    continue;
                };
                let next = matches!(before.as_str(), "next" | "volgende") && weekday(&word).is_some();
                if next {
                    day = super::calendar::week(today, true)
                        .ok()?
                        .0
                        .checked_add(weekday(&word)?.days())
                        .ok()?;
                } else if matches!(before.as_str(), "last" | "vorige" | "after" | "before" | "na" | "voor") {
                    return None;
                }
                let this = matches!(before.as_str(), "this" | "deze" | "hierdie") && weekday(&word).is_some();
                (day, day, 1 + usize::from(next || this))
            }
        };
        // Two independent dates need the agent to interpret the range or ask a question.
        if found.is_some() {
            return None;
        }
        found = Some((tokens[i + 1 - size..=i].join(" "), start, end));
    }
    found
}

pub(in crate::household) fn date_span(phrase: &str, value: &str, today: Date) -> bool {
    let phrase = token(phrase);
    if spoken_date(phrase, value, today) {
        return true;
    }
    let Ok(date) = value.parse::<Date>() else { return false };
    if calendar_period(phrase, today)
        .is_some_and(|(span, first, last)| span == phrase && (date == first || date == last))
    {
        return true;
    }
    let (phrase, base) = match phrase.rsplit_once(' ') {
        Some((phrase, year)) if year.len() == 4 && year.chars().all(|c| c.is_ascii_digit()) => {
            if year.parse::<i16>().ok() != Some(date.year()) {
                return false;
            }
            (phrase, date)
        }
        _ => (phrase, today),
    };
    if spoken_date(phrase, value, base) {
        return true;
    }
    let lower = phrase.to_lowercase().replace(['–', '—', '-'], " ");
    let mut words = lower
        .split_whitespace()
        .filter(|w| !matches!(*w, "to" | "tot" | "through"));
    let Some(a) = words.next() else { return false };
    let Some(b) = words.next() else { return false };
    let c = words.next();
    if words.next().is_some() {
        return false;
    }
    let (month, first, last) = if cardinal(a).is_some() {
        (c.unwrap_or(b), a, b)
    } else {
        (a, b, c.unwrap_or(b))
    };
    [first, last]
        .iter()
        .any(|d| spoken_date(&format!("{d} {month}"), value, base))
}

pub(super) fn mentioned_date(text: &str, date: &str, today: Date) -> bool {
    let tokens: Vec<_> = text.split_whitespace().collect();
    (1..=5).any(|n| tokens.windows(n).any(|part| date_span(&part.join(" "), date, today)))
}

pub(super) fn spoken_date(phrase: &str, value: &str, today: Date) -> bool {
    let phrase = token(phrase).to_lowercase();
    if phrase == value {
        return true;
    }
    let period = value.len() == 7;
    let Ok(day) = (if period {
        format!("{value}-01")
    } else {
        value.to_string()
    })
    .parse::<Date>() else {
        return false;
    };
    if period && matches!(phrase.as_str(), "this month" | "deze maand" | "hierdie maand") {
        return day.year() == today.year() && day.month() == today.month();
    }
    if !period
        && matches!(
            phrase.as_str(),
            "the day after tomorrow" | "day after tomorrow" | "overmorgen" | "oormôre"
        )
    {
        return today.checked_add(2.days()).ok() == Some(day);
    }
    let terms: Vec<_> = phrase.split_whitespace().collect();
    let Some(first) = terms.first() else {
        return false;
    };
    if terms.len() == 1 && !period {
        return relative_day(first, today) == Some(day);
    }
    let weekday = weekday(first);
    if weekday.is_some_and(|n| n != day.weekday().to_monday_zero_offset()) {
        return false;
    }
    let terms = &terms[usize::from(weekday.is_some())..];
    let (month, day_matches) = match terms {
        [month] if period => (*month, true),
        ["end", "of", month] | ["einde", "van", month] if !period => (*month, day == day.last_of_month()),
        [number, month] if !period => (*month, cardinal(number) == Some(i64::from(day.day()))),
        _ => return false,
    };
    day_matches
        && name_index(&MONTHS, month) == Some(day.month() - 1)
        && day.year() == today.year() + i16::from(day.month() < today.month())
}

const MONTHS: [&str; 12] = [
    "january januari januarie jan",
    "february februari februarie feb",
    "march maart mar mrt",
    "april apr",
    "may mei",
    "june juni junie jun",
    "july juli julie jul",
    "august augustus aug",
    "september sep sept",
    "october oktober oct okt",
    "november nov",
    "december desember dec des",
];

// Resolve one unambiguous date in a payment clause. Reject incompatible date references.
pub(in crate::household) fn payment_day(phrase: &str, today: Date) -> Option<Date> {
    let words: Vec<_> = phrase.split_whitespace().map(|w| token(w).trim_matches(':')).collect();
    let mut result = None;
    for (i, &word) in words.iter().enumerate() {
        let before = i.checked_sub(1).and_then(|i| words.get(i)).copied().unwrap_or("");
        let date = if let Some(month) = name_index(&MONTHS, word) {
            let (day, after) = if let Some(d) = cardinal(before) {
                (d, i + 1)
            } else {
                (cardinal(words.get(i + 1)?)?, i + 2)
            };
            let year = words
                .get(after)
                .filter(|s| s.len() == 4)
                .and_then(|s| s.parse::<i16>().ok())
                .unwrap_or(today.year() + i16::from(month + 1 < today.month()));
            Date::new(year, month + 1, i8::try_from(day).ok()?).ok()?
        } else if matches!(word, "now" | "nu" | "nou") {
            today
        } else if let Some(date) = relative_day(word, today) {
            if matches!(before, "next" | "volgende" | "after" | "before" | "na" | "voor") {
                return None;
            }
            date
        } else if super::valid_date(word) {
            word.parse::<Date>().ok()?
        } else {
            continue;
        };
        if date < today || result.is_some_and(|d| d != date) {
            return None;
        }
        result = Some(date);
    }
    result
}
