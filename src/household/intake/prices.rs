//! Account for every currency marker independently of the agent's interpretation.
use super::{Evidence, Field, clear_span, conversation::normalized, evidence, parse_euros};

#[derive(Debug)]
pub(crate) struct Price {
    pub cents: i64,
    pub quote: String,
    pub before: String,
    pub after: String,
}

// Only read-only calculations can use independent parts of a partially heard note.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Partial {
    Money,
    Calendar,
    RoundTrip,
}

#[derive(Debug)]
pub(crate) struct Line {
    pub actor: i64,
    pub text: String,
    pub prices: Vec<Price>,
    pub uncertain: bool,
    pub unpriced_number: bool,
    pub clear: bool,
    pub partial: Option<Partial>,
    pub two: bool,
}

impl Line {
    pub(crate) fn read(actor: i64, input: &Evidence) -> Self {
        let (original, audio, photo) = input;
        let text = normalized(original);
        let mut uncertain = photo.is_some()
            || text.contains(['£', '$', '¥', '₹'])
            || [
                "usd",
                "gbp",
                "cent",
                "cents",
                "sent",
                "per night",
                "per nacht",
                "per nag",
                "per day",
                "per dag",
            ]
            .iter()
            .any(|term| evidence::locate(&text, term).is_some());
        let clear = super::conversation::clear_reference(input).is_some();
        let words: Vec<_> = text.split_whitespace().collect();
        let token = |i| {
            words
                .get(i)
                .copied()
                .unwrap_or("")
                .trim_matches(['?', '!', '.', ',', ':', ';', '(', ')'])
        };
        let currency = |word| matches!(word, "euro" | "euros" | "eur" | "€");
        let mut spans = Vec::new();
        let mut unpriced_number = false;
        let mut i = 0;
        while i < words.len() {
            let w = token(i);
            // In a bounded quote, keep both halves of "eighty two euros" as a single piece of evidence.
            let compound = if currency(token(i + 2))
                && !w.contains(|c: char| c.is_ascii_digit())
                && !token(i + 1).contains(|c: char| c.is_ascii_digit())
                && [
                    "budget",
                    "limit",
                    "maximum",
                    "at most",
                    "below",
                    "less than",
                    "under ",
                    "cap ",
                    "between",
                    "no more than",
                ]
                .iter()
                .any(|key| text.contains(key))
                && let (Some(tens), Some(ones)) = (evidence::cardinal(w), evidence::cardinal(token(i + 1)))
                && (20..=90).contains(&tens)
                && tens % 10 == 0
                && (1..=9).contains(&ones)
            {
                Some((tens + ones) * 100)
            } else {
                None
            };
            let n = if compound.is_some() {
                3
            } else if currency(w) || (currency(token(i + 1)) && parse_euros(w).is_some()) {
                2
            } else if w.contains('€') || w.ends_with("eur") && w.starts_with(|c: char| c.is_ascii_digit()) {
                1
            } else {
                unpriced_number |= w.chars().any(|c| c.is_ascii_digit());
                i += 1;
                continue;
            };
            let span = words[i..(i + n).min(words.len())].join(" ");
            let span = span.trim_matches(['?', '!', '.', ',', ':', ';', '(', ')']);
            let amount = compound.or_else(|| parse_euros(span));
            // A leading € already bounds the number on the left ("until four? €80").
            let first = if w.starts_with('€') || currency(w) { i } else { 0 };
            if amount.is_none()
                || !evidence::complete(Field::Amount, &words[first..], i - first, i + n - first)
                || audio
                    .as_ref()
                    .is_some_and(|speech| !clear_span(original, speech, span, Field::Amount))
            {
                uncertain = true;
            }
            if let Some(value) = amount {
                spans.push((i, i + n, value, span.to_owned()));
            }
            i += n;
        }
        // An unmarked number in a cost list may be another price, a count or a date.
        if !spans.is_empty()
            && words.iter().enumerate().any(|(i, _)| {
                token(i).starts_with(|c: char| c.is_ascii_digit())
                    && parse_euros(token(i)).is_some()
                    && !spans.iter().any(|&(a, b, ..)| a <= i && i < b)
                    && ["plus", "and", "en", "+"].contains(&token(i.wrapping_sub(1)))
                    && (spans.len() > 1 || ["for", "on", "voor", "vir", "extra", ""].contains(&token(i + 1)))
            })
        {
            uncertain = true;
        }
        let prices = spans
            .iter()
            .enumerate()
            .map(|(i, &(start, end, cents, ref quote))| {
                let last = i.checked_sub(1).map_or(0, |j| spans[j].1);
                let next = spans.get(i + 1).map_or(words.len(), |span| span.0);
                Price {
                    cents,
                    quote: quote.clone(),
                    before: words[last..start].join(" "),
                    after: words[end..next].join(" "),
                }
            })
            .collect();
        let partial = audio.as_ref().filter(|_| !clear && photo.is_none()).and_then(|speech| {
            if !spans.is_empty()
                && evidence::reliable(speech, &words, |i| {
                    spans.iter().any(|(start, end, ..)| (*start..*end).contains(&i))
                        || matches!(token(i + 1), "limit" | "cap")
                            && matches!(token(i), "lunch" | "launch" | "meal" | "dinner")
                })
            {
                Some(Partial::Calendar)
            } else if !uncertain
                && !spans.is_empty()
                && evidence::reliable(speech, &words, |i| {
                    i == 0 && matches!(token(i), "we" | "wij" | "ons")
                        || token(i) == "plus" && spans.len() == 2 && text.contains("only if")
                })
            {
                Some(Partial::Money)
            } else if spans.is_empty()
                && text.contains("to get there")
                && text.contains("both inside")
                && evidence::reliable(speech, &words, |i| token(i) == "back")
            {
                Some(Partial::RoundTrip)
            } else {
                None
            }
        });
        let two = super::quote::party_of_two(original, audio.as_deref());
        Self {
            actor,
            text,
            prices,
            uncertain,
            unpriced_number,
            clear,
            partial,
            two,
        }
    }

    pub(crate) fn units(&self) -> impl Iterator<Item = &'static str> + '_ {
        super::quote::UNIT_LABELS.into_iter().filter(|label| {
            self.text.match_indices(*label).any(|(i, part)| {
                !self.text[..i].ends_with(char::is_alphabetic)
                    && !self.text[i + part.len()..].starts_with(char::is_alphabetic)
            })
        })
    }

    pub(crate) fn has(&self, terms: &[&str]) -> bool {
        terms.iter().any(|term| self.text.contains(term))
    }
}
