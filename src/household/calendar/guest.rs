//! Only the public holiday feed is shared. No request contains a visitor's dates or identity.
use super::{Google, Window, ZONE, instant, local, unavailable};
use crate::household::language::{Language, say};
use crate::household::{amsterdam_now, planning::demo};
use laravel::{
    Result, cache,
    http::client,
    time::{ToSpan, civil::Date},
};
use serde_json::{Value, json};

const HOLIDAYS: &str =
    "https://calendar.google.com/calendar/ical/en.dutch%23holiday%40group.v.calendar.google.com/public/basic.ics";

async fn holidays() -> Result<Vec<(Date, String)>> {
    cache::remember("public-dutch-holidays", 6.hours(), async || {
        let response = client::get(HOLIDAYS).timeout(4.seconds()).await?;
        if !response.status().is_success() {
            return Err(unavailable());
        }
        let mut dates = vec![];
        // shortcut: this fixed Google feed supplies all-day dates. Use an iCal parser before accepting arbitrary calendars.
        for event in response.text().split("BEGIN:VEVENT").skip(1) {
            let field = |key: &str| event.lines().find_map(|line| line.strip_prefix(key));
            if let Some(day) = field("DTSTART;VALUE=DATE:")
                && let Some(title) = field("SUMMARY:")
                && field("STATUS:") == Some("CONFIRMED")
                && !title.is_empty()
                && title.len() <= 100
            {
                dates.push((Date::strptime("%Y%m%d", day)?, title.to_string()));
            }
        }
        if dates.is_empty() {
            return Err(unavailable());
        }
        dates.sort();
        Ok(dates)
    })
    .await
}

async fn note(first: Date, last: Date, lang: Language) -> String {
    let Ok(dates) = holidays().await else {
        return lang
            .pick(
                "\nGoogle Calendar holidays unavailable. Checked sample events only.",
                "\nFeestdagen zijn niet beschikbaar. Alleen voorbeeldafspraken zijn gecontroleerd.",
                "\nVakansiedae is nie beskikbaar nie. Net voorbeeldafsprake is nagegaan.",
            )
            .to_owned();
    };
    let days: String = dates
        .into_iter()
        .filter(|(date, _)| *date >= first && *date <= last)
        .map(|(date, name)| format!("\n{} · {name}", lang.date(date, "%-d %b")))
        .collect();
    if days.is_empty() {
        return days;
    }
    say!(
        lang,
        "\n\nAll day · Google Calendar{days}",
        "\n\nHele dag · Google Calendar{days}",
        "\n\nHeeldag · Google Calendar{days}"
    )
}

pub(super) fn events() -> Result<Vec<(i64, Value)>> {
    let today = amsterdam_now()?.date();
    let weekday = today.weekday().to_monday_zero_offset();
    let friday = today.checked_add((4 - weekday).rem_euclid(7).days())?;
    let sunday = today.checked_add((6 - weekday).days())?;
    let trip = demo::figures(today)?
        .cards
        .into_iter()
        .find(|c| c.rule.name == "Porto")
        .and_then(|c| c.rule.travel_start)
        .ok_or_else(unavailable)?
        .parse::<Date>()?;
    let mut list = vec![];
    for (date, time, title) in [
        (friday, "19:00", "Family dinner"),
        (sunday, "11:00", "Sunday brunch"),
        (trip.checked_add(1.day())?, "14:00", "Birthday picnic"),
    ] {
        let start = instant(&date.to_string(), time).ok_or_else(unavailable)?;
        list.push((
            start,
            json!({"summary":title,
                "start":{"dateTime":local(start)?.timestamp().to_string()},
                "end":{"dateTime":local(start+7200)?.timestamp().to_string()}
            }),
        ));
    }
    list.sort_by_key(|(start, _)| *start);
    Ok(list)
}

pub(super) async fn next(now: i64, lang: Language) -> Result<(Value, String)> {
    let (at, event) = events()?
        .into_iter()
        .find(|(start, _)| *start + 7200 > now)
        .ok_or_else(unavailable)?;
    let date = local(at)?.date();
    Ok((event, note(date, date, lang).await))
}

pub(super) async fn check(
    windows: &[Window],
    start: Date,
    end: Date,
    lang: Language,
) -> Result<(Vec<Option<i64>>, String)> {
    let mut list = vec![];
    let mut lines = vec![];
    for (at, event) in events()? {
        let date = local(at)?;
        if at + 7200 > windows[0].start && date.date() <= end {
            let title = event["summary"].as_str().ok_or_else(unavailable)?;
            if lines.is_empty() {
                lines.push(
                    lang.pick(
                        "Plans · Amsterdam time",
                        "Plannen · Amsterdamse tijd",
                        "Planne · Amsterdamse tyd",
                    )
                    .to_owned(),
                );
            }
            lines.push(format!(
                "{} · {}–{} · {title}",
                lang.date(date.date(), "%a %-d %b"),
                date.strftime("%H:%M"),
                local(at + 7200)?.strftime("%H:%M")
            ));
        }
        list.push(event);
    }
    let conflicts = Google::conflicts(windows, Some(ZONE), &list)?;
    Ok((conflicts, lines.join("\n") + &note(start, end, lang).await))
}
