use super::{conversation::Prompt, *};

type Source = (String, Option<Vec<Word>>, bool);
pub(super) const UNIT_LABELS: [&str; 6] = ["each", "a head", "per person", "per head", "per persoon", "elk"];

// Keep the amount verbatim when the model includes a neighbouring price label in its span.
pub(super) fn price_span(span: &mut Span, messages: &[Source], source: usize, each: bool) {
    let Some((line, _, false)) = messages.get(span.source.unwrap_or(source)) else {
        return;
    };
    if span.field != Field::Amount || locate(line, &span.text).is_none() {
        return;
    }
    let labels: &[&str] = if each { &UNIT_LABELS } else { &["total", "totaal"] };
    for label in labels {
        if let Some(price) = span.text.strip_suffix(label).and_then(|s| s.strip_suffix(' '))
            && amount(price).is_some()
        {
            span.text.truncate(price.len());
            break;
        }
    }
}

// The model can return either “trip to Seville” or just “Seville” as the purchase name.
fn destination<'a>(line: &str, name: &'a str) -> Option<&'a str> {
    let text = line.to_lowercase();
    let at = locate(&text, &name.to_lowercase())?;
    for separator in [" to ", " naar ", " na ", " in "] {
        if let Some((noun, place)) = name.split_once(separator)
            && trip_label(noun.trim_start_matches("a "))
            && !place.is_empty()
        {
            return Some(place);
        }
    }
    let mut before = text.split_whitespace().skip(at.checked_sub(2)?);
    let noun = before.next()?;
    (trip_label(noun) && matches!(before.next()?, "to" | "naar" | "na" | "in")).then_some(name)
}

pub(super) fn check_plan(
    q: &mut chat::Question,
    checks: &mut Checks,
    messages: &[Source],
    source: usize,
    today: Date,
    active: bool,
) -> bool {
    use chat::Ask;
    let (text, words, photo) = &messages[source];
    let speech = words.as_deref();
    if checks
        .uncertain
        .iter()
        .any(|f| !matches!(f, Field::Amount | Field::Date | Field::Currency))
        || checks
            .evidence
            .iter()
            .any(|s| matches!(s.field, Field::Time | Field::EndTime))
    {
        return false;
    }
    if !*photo {
        if matches!(q.ask, Ask::Afford | Ask::Holiday | Ask::FollowUp)
            && let Some(name) = q.name.as_deref()
            && let Some(place) = destination(text, name)
        {
            q.name = Some(place.to_owned());
            q.ask = Ask::Holiday;
        }
        checks.separate_trip = active
            && (matches!(q.ask, Ask::Holiday | Ask::FollowUp)
                || q.ask == Ask::Afford && q.name.as_deref().is_none_or(trip_label))
            && evidence::separate_trip(text);
        if active
            && matches!(q.ask, Ask::FollowUp | Ask::Holiday)
            && let Some(span) = [
                "following weekend",
                "next weekend",
                "volgende naweek",
                "volgende weekend",
                "volgend weekend",
                "week later",
            ]
            .into_iter()
            .find(|s| text.to_lowercase().contains(s))
        {
            q.travel_start = None;
            q.travel_end = None;
            if speech.is_none_or(|words| clear_span(text, words, span, Field::Date)) {
                checks.next_week = true;
            } else {
                checks.missing.push(Prompt::Start);
            }
        }
    }
    if *photo && !matches!(q.ask, Ask::Afford | Ask::Holiday) {
        return false;
    }
    for span in &mut checks.evidence {
        price_span(span, messages, source, false);
    }
    check_amounts(q, checks, messages, source);
    // A purchase tonight is an immediate expense, not a trip with a payment deadline.
    if !*photo
        && q.ask == Ask::Afford
        && q.deposit.is_none()
        && q.travel_start.is_none()
        && let Some(due) = &q.deadline
        && checks.evidence.iter().any(|s| {
            s.field == Field::Date
                && s.source.unwrap_or(source) == source
                && matches!(
                    s.text.to_lowercase().as_str(),
                    "today" | "tonight" | "vandaag" | "vandag" | "vanavond" | "vanaand"
                )
                && (due == &s.text || *due == today.to_string())
                && clear_phrase(text, speech, &s.text.to_lowercase(), Field::Date)
        })
    {
        q.deadline = None;
    }
    let unclear = checks.uncertain.contains(&Field::Date);
    let mut supplied = false;
    for (term, value) in [
        (Prompt::DepositBy, &mut q.deposit_by),
        (Prompt::Deadline, &mut q.deadline),
        (Prompt::Start, &mut q.travel_start),
        (Prompt::End, &mut q.travel_end),
    ] {
        let Some(date) = value.as_deref() else { continue };
        supplied = true;
        if unclear || !supported_date(messages, source, &checks.evidence, date, today) {
            checks.missing.push(term);
            *value = None;
        }
    }
    if unclear && !supplied {
        checks.missing.push(Prompt::Start);
    }
    true
}

pub(super) fn supported_date(messages: &[Source], source: usize, spans: &[Span], date: &str, today: Date) -> bool {
    if !valid_date(date) {
        return false;
    }
    let (text, words, photo) = &messages[source];
    if *photo {
        return true;
    }
    let mut dates = spans.iter().filter(|s| s.field == Field::Date).peekable();
    if dates.peek().is_none() {
        return words.is_none() && evidence::mentioned_date(text, date, today);
    }
    dates.any(|s| {
        let Some((line, audio, false)) = messages.get(s.source.unwrap_or(source)) else {
            return false;
        };
        locate(line, &s.text).is_some()
            && audio
                .as_deref()
                .is_none_or(|w| clear_span(line, w, &s.text, Field::Date))
            && evidence::date_span(&s.text, date, today)
    })
}

// Only an explicit correction with a single final price can replace an earlier figure in one message.
fn corrected_price(text: &str, price: Option<i64>) -> bool {
    let Some(price) = price else { return false };
    let text = text.to_lowercase();
    [
        "actually ",
        "correction ",
        "i mean ",
        "ik bedoel ",
        "ek bedoel ",
        "eintlik ",
        "eigenlijk ",
    ]
    .iter()
    .any(|marker| {
        text.rsplit_once(marker).is_some_and(|(before, after)| {
            before.contains('€') && amount(after.trim_end_matches(['.', '?', '!'])) == Some(price)
        })
    })
}

fn check_amounts(q: &mut chat::Question, checks: &mut Checks, messages: &[Source], source: usize) {
    let (text, words, photo) = &messages[source];
    let speech = words.as_deref();
    let unsupported = checks.uncertain.contains(&Field::Currency) || evidence::not_euro_total(&text.to_lowercase());
    let unsure = checks.uncertain.contains(&Field::Amount) || unsupported;
    let amounts: Vec<_> = checks
        .evidence
        .iter()
        .filter(|s| s.field == Field::Amount && !s.text.is_empty())
        .collect();
    if *photo {
        // Never infer a new cushion or a currency from a screenshot.
        q.cushion = None;
        let mut values = [q.amount, q.deposit].into_iter().flatten().collect::<Vec<_>>();
        let mut spans = amounts
            .iter()
            .filter(|s| s.source.unwrap_or(source) == source)
            .map(|s| evidence::quote_amount(&s.text).unwrap_or_default())
            .collect::<Vec<_>>();
        values.sort_unstable();
        spans.sort_unstable();
        if unsure || q.amount.is_none() || values != spans || spans.len() != amounts.len() {
            checks.missing.push(Prompt::Total);
            q.amount = None;
            q.deposit = None;
        }
        return;
    }
    // A day number inside a date is not a second piece of evidence for a price.
    let in_date = |at: usize, token: &str| {
        checks
            .evidence
            .iter()
            .any(|s| s.field == Field::Date && s.source.unwrap_or(source) == at && locate(&s.text, token).is_some())
    };
    // A named trip cannot inherit the price of an unrelated item from an earlier message.
    let unrelated = source + 1 < messages.len()
        && q.amount.is_some()
        && matches!(q.ask, chat::Ask::Holiday | chat::Ask::FollowUp)
        && q.name
            .as_ref()
            .is_some_and(|name| !trip_label(name) && !text.to_lowercase().contains(&name.to_lowercase()))
        && amount(text.trim_end_matches(['.', '?', '!'])) != q.amount
        && !text.to_lowercase().split_whitespace().any(trip_label);
    if q.deposit.is_none() && q.cushion.is_none() {
        // A verbatim, unambiguous “€55” is authoritative even when the model returned 55 cents.
        if q.ask == chat::Ask::Afford
            && !unsure
            && speech.is_none()
            && let [span] = amounts.as_slice()
            && span.source.unwrap_or(source) == source
            && span.text.starts_with('€')
            && text.matches('€').count() == 1
            && let Some((before, after)) = text.split_once(&span.text)
            && !before.contains(|c: char| c.is_ascii_digit())
            && !after.contains(|c: char| c.is_ascii_digit())
            && let Some(quoted) = amount(&span.text)
        {
            q.amount = Some(quoted);
        }
        let alternatives = options(text).filter(|_| !corrected_price(text, q.amount));
        let supported = match amounts.as_slice() {
            [span] if span.source.unwrap_or(source) == source => {
                let quoted = span.text.trim_end_matches(['?', '!']);
                amount(quoted) == q.amount
                    && !in_date(source, quoted)
                    && locate(text, quoted).is_some()
                    && speech.is_none_or(|words| clear_span(text, words, quoted, Field::Amount))
            }
            [] if speech.is_none() => {
                amount(text.trim_end_matches(['.', ',', '?', '!'])) == q.amount
                    || text.split_whitespace().any(|token| {
                        token.contains('€') && amount(token.trim_end_matches(['.', ',', '?', '!'])) == q.amount
                    })
            }
            _ => false,
        };
        if unrelated || unsure || alternatives.is_some() || q.amount.is_some() && !supported {
            checks.choices = alternatives.filter(|_| !unsupported && !unrelated).unwrap_or_default();
            if !unsupported
                && !unrelated
                && speech.is_some()
                && checks.choices.is_empty()
                && let Some(cents) = q.amount
                && amounts.iter().any(|s| {
                    s.source.unwrap_or(source) == source
                        && !in_date(source, &s.text)
                        && locate(text, &s.text).is_some()
                        && (amount(&s.text) == Some(cents)
                            || !s.text.contains(|c: char| c.is_ascii_digit())
                                && s.text.split_whitespace().count() >= 2
                                && s.text.to_lowercase().contains("euro"))
                })
            {
                checks.choices.push(cents);
            }
            checks.missing.push(Prompt::Total);
            q.amount = None;
        }
    } else {
        // One span can support one figure only. A second message must name the term it supplies.
        let mut unused = amounts;
        for (term, value) in [
            (Prompt::Total, &mut q.amount),
            (Prompt::Deposit, &mut q.deposit),
            (Prompt::Cushion, &mut q.cushion),
        ] {
            let Some(cents) = *value else { continue };
            let index = unused.iter().position(|span| {
                let at = span.source.unwrap_or(source);
                let Some((line, audio, false)) = messages.get(at) else {
                    return false;
                };
                let lower = line.to_lowercase();
                let labels: &[&str] = match term {
                    Prompt::Deposit => &["deposit", "aanbetaling", "voorschot", "down payment"],
                    Prompt::Cushion => &["cushion", "buffer", "free", "left", "vry", "vrij", "oor", "over"],
                    _ => &[],
                };
                let quoted = span.text.strip_suffix(" deposit").unwrap_or(&span.text);
                !(term == Prompt::Total && unrelated)
                    && (source == at || labels.iter().any(|label| locate(&lower, label).is_some()))
                    && !evidence::not_euro_total(&lower)
                    && !in_date(at, quoted)
                    && amount(quoted) == Some(cents)
                    && locate(line, quoted).is_some()
                    && audio
                        .as_deref()
                        .is_none_or(|w| clear_span(line, w, quoted, Field::Amount))
            });
            if let Some(i) = index {
                unused.remove(i);
            } else {
                checks.missing.push(term);
                *value = None;
            }
        }
        if (unsure || !unused.is_empty()) && checks.missing.is_empty() {
            checks.missing.push(Prompt::Total);
            q.amount = None;
        }
    }
}

fn clear_phrase(text: &str, words: Option<&[Word]>, label: &str, field: Field) -> bool {
    let Some(index) = locate(&text.to_lowercase(), label) else {
        return false;
    };
    words.is_none_or(|speech| {
        let phrase = text
            .split_whitespace()
            .skip(index)
            .take(label.split_whitespace().count())
            .collect::<Vec<_>>()
            .join(" ");
        clear_span(text, speech, &phrase, field)
    })
}

pub(super) fn supported_price(messages: &[Source], source: usize, span: &Span, each: bool) -> bool {
    let Some((line, audio, false)) = messages.get(span.source.unwrap_or(source)) else {
        return false;
    };
    if span.field != Field::Amount
        || amount(&span.text).is_none()
        || !span.text.contains('€') && !span.text.to_lowercase().contains("eur")
        || locate(line, &span.text).is_none()
        || audio
            .as_deref()
            .is_some_and(|w| !clear_span(line, w, &span.text, Field::Amount))
    {
        return false;
    }
    let lower = line.to_lowercase();
    if !each {
        return !evidence::not_euro_total(&lower);
    }
    per_person_for_two(line, audio.as_deref())
}

fn per_person_for_two(line: &str, audio: Option<&[Word]>) -> bool {
    let lower = line.to_lowercase();
    let Some(label) = UNIT_LABELS
        .into_iter()
        .find(|s| clear_phrase(line, audio, s, Field::Currency))
    else {
        return false;
    };
    if evidence::not_euro_total(&lower.replace(label, ""))
        || options(line).is_some()
        || ["total", "totaal", "not", "niet", "nie"]
            .iter()
            .any(|s| locate(&lower, s).is_some())
    {
        return false;
    }
    party_of_two(line, audio)
}

pub(super) fn party_of_two(line: &str, audio: Option<&[Word]>) -> bool {
    let lower = line.to_lowercase();
    let mut counts = line.split_whitespace().enumerate().filter(|(_, w)| {
        matches!(
            w.trim_matches(['.', ',', '?', '!']).to_lowercase().as_str(),
            "two" | "twee" | "2"
        )
    });
    let Some((index, two)) = counts.next() else {
        return false;
    };
    let word = |at| {
        lower
            .split_whitespace()
            .nth(at)
            .unwrap_or_default()
            .trim_matches(['.', ',', '?', '!'])
    };
    let people = match word(index + 1) {
        "of" => word(index + 2) == "us",
        "people" | "persons" | "diners" | "mense" | "personen" | "persone" => true,
        "" => index > 0 && matches!(word(index - 1), "for" | "voor" | "vir" | "are" | "ons"),
        _ => false,
    };
    people && counts.next().is_none() && audio.is_none_or(|speech| clear_span(line, speech, two, Field::Amount))
}

// Only a correction about the unit can reuse a price. A new item or number needs its own evidence.
pub(super) fn previous_for_two(line: &str, words: Option<&[Word]>) -> bool {
    conversation::normalized(line).split_whitespace().all(|raw| {
        let w = raw.trim_matches(['.', ',', '?', '!']);
        matches!(
            w,
            "oh" | "actually" | "sorry" | "i" | "meant" | "that's" | "that" | "was" | "is" | "it's"
        ) || matches!(
            w,
            "each" | "a" | "head" | "per" | "person" | "for" | "there" | "are" | "we're"
        ) || matches!(
            w,
            "two" | "2" | "of" | "us" | "people" | "twee" | "mense" | "personen" | "persone"
        ) || matches!(w, "dit" | "dat" | "elk" | "persoon" | "voor" | "vir" | "ons")
    }) && per_person_for_two(line, words)
}

fn hour_qualifier(words: &[&str]) -> String {
    match words {
        ["in", "the", part, ..]
            if matches!(
                part.trim_end_matches(['?', '.', ',']),
                "morning" | "afternoon" | "evening"
            ) =>
        {
            words[..3].join(" ")
        }
        [part, ..] if matches!(part.trim_end_matches(['?', '.']), "am" | "pm") => part.to_string(),
        _ => String::new(),
    }
}

// A typed range may be quoted as one phrase or split across two fields.
fn typed_range(text: &str, start: Option<&str>, end: Option<&str>) -> Option<bool> {
    let lower = text.to_lowercase();
    let words: Vec<_> = lower.split_whitespace().collect();
    let mut ranges = words
        .windows(4)
        .enumerate()
        .filter(|(_, w)| matches!((w[0], w[2]), ("between", "and") | ("from", "to")));
    let (i, range) = ranges.next()?;
    let suffix = hour_qualifier(&words[i + 4..]);
    if suffix.is_empty() || range[1] == "noon" {
        return None;
    }
    Some(
        ranges.next().is_none()
            && start < end
            && start.is_some_and(|t| spoken_time(&format!("{} {suffix}", range[1]), t, text, Field::Time))
            && end.is_some_and(|t| spoken_time(&format!("{} {suffix}", range[3]), t, text, Field::EndTime)),
    )
}

fn supported_time(messages: &[Source], source: usize, spans: &[Span], field: Field, value: &str) -> bool {
    valid_time(value)
        && spans.iter().filter(|s| s.field == field).any(|s| {
            let Some((line, audio, false)) = messages.get(s.source.unwrap_or(source)) else {
                return false;
            };
            if locate(line, &s.text).is_none() || audio.as_deref().is_some_and(|w| !clear_span(line, w, &s.text, field))
            {
                return false;
            }
            let hour = s.text.to_lowercase();
            let hour = match field {
                Field::Time => hour.trim_start_matches("between ").trim_start_matches("om "),
                Field::EndTime => hour.trim_start_matches("and "),
                _ => &hour,
            }
            .trim_end_matches(" uur");
            // For speech verify the full span, including the qualifier.
            if audio.is_none()
                && hour != "noon"
                && hour.split_whitespace().count() == 1
                && !valid_time(hour)
                && let Some(at) = locate(&line.to_lowercase(), hour)
            {
                let lower = line.to_lowercase();
                let words = lower.split_whitespace().collect::<Vec<_>>();
                let rest = match &words[at + 1..] {
                    ["and" | "to", _, rest @ ..] if field == Field::Time => rest,
                    rest => rest,
                };
                let suffix = hour_qualifier(rest);
                if !suffix.is_empty() {
                    return spoken_time(&format!("{hour} {suffix}"), value, line, field);
                }
            }
            let noon = value == "12:00"
                && (hour == "noon"
                    || matches!(hour, "12" | "twelve" | "twaalf")
                        && ["lunch", "afternoon", "middag"]
                            .iter()
                            .any(|label| line.to_lowercase().contains(label)));
            noon || spoken_time(hour, value, line, field)
        })
}

pub(super) fn check_outing(
    outing: &mut conversation::Outing,
    messages: &[Source],
    source: usize,
    today: Date,
    slot_day: Option<&str>,
) {
    let (text, words, _) = &messages[source];
    let checks = &mut outing.checks;
    // A single span can include both the day and the hour, e.g. “zondag om twaalf uur”.
    for span in &mut checks.evidence {
        if words.is_none()
            && span.source.unwrap_or(source) == source
            && matches!(span.field, Field::Date | Field::Time)
            && let Some((date, hour)) = span.text.split_once(" om ").or_else(|| span.text.split_once(" at "))
            && evidence::date_span(date, &outing.day, today)
            && locate(text, &span.text).is_some()
        {
            let time = Span {
                field: Field::Time,
                text: hour.into(),
                source: span.source,
            };
            span.field = Field::Date;
            span.text = date.into();
            checks.evidence.push(time);
            break;
        }
    }
    let stated = |label: &str| clear_phrase(text, words.as_deref(), label, Field::Date);
    let question = text.trim_end_matches(['?', '.', '!']).to_lowercase();
    let reference = conversation::SLOT_MARKERS
        .into_iter()
        .find(|marker| stated(marker))
        .and_then(|marker| question.split_once(marker));
    let previous_day = if outing.same_time && stated("day before") && matches!(reference, Some((_, " the day before")))
    {
        slot_day
            .and_then(|s| s.parse::<Date>().ok())
            .and_then(|date| date.yesterday().ok())
    } else {
        None
    };
    if let Some(date) = previous_day {
        outing.day = date.to_string();
    } else if !supported_date(messages, source, &checks.evidence, &outing.day, today) {
        checks.flag(Field::Date);
    }
    if outing.same_time {
        if slot_day.is_none() || reference.is_none() {
            checks.flag(Field::Time);
        }
    } else if words.is_none()
        && let Some(verified) = typed_range(text, outing.start.as_deref(), outing.end.as_deref())
    {
        if !verified {
            checks.flag(Field::Time);
        }
    } else if outing
        .start
        .as_ref()
        .is_some_and(|t| !supported_time(messages, source, &checks.evidence, Field::Time, t))
        || outing.end.as_ref().is_some_and(|t| {
            outing.start.as_ref().is_none_or(|a| a >= t)
                || !supported_time(messages, source, &checks.evidence, Field::EndTime, t)
        })
        || outing.start.is_none() && outing.price.is_none()
    {
        checks.flag(Field::Time);
    }
    if let Some(price) = &mut outing.price {
        price_span(price, messages, source, false);
        if !supported_price(messages, source, price, false) {
            price_span(price, messages, source, true);
            if supported_price(messages, source, price, true) {
                outing.per_person = true;
            } else {
                checks.flag(Field::Amount);
            }
        }
    }
}
