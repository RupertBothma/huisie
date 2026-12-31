//! Only the public holiday feed is shared. No request contains a visitor's dates or identity.
use super::{Google, Window, ZONE, instant, local, unavailable};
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

async fn note(first: Date, last: Option<Date>) -> String {
    let Ok(dates) = holidays().await else {
        return "\nGoogle Calendar holidays unavailable. Checked sample events only.".to_owned();
    };
    let Some((date, name)) = dates
        .iter()
        .find(|(date, _)| *date >= first && last.is_none_or(|end| *date <= end))
    else {
        return String::new();
    };
    let label = if last.is_none() {
        "Google Calendar holiday"
    } else {
        "Google Calendar"
    };
    format!("\n{label} · {name}, {} (all day).", date.strftime("%-d %b"))
}

fn events() -> Result<Vec<(i64, Value)>> {
    let today = amsterdam_now()?.date();
    let friday = today.checked_add((4 - today.weekday().to_monday_zero_offset()).rem_euclid(7).days())?;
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
        (friday.checked_add(2.days())?, "11:00", "Sunday brunch"),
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
    Ok(list)
}

pub(super) async fn next(now: i64) -> Result<(Value, String)> {
    let (_, event) = events()?
        .into_iter()
        .find(|(start, _)| *start + 7200 > now)
        .ok_or_else(unavailable)?;
    Ok((event, note(local(now)?.date(), None).await))
}

pub(super) async fn check(windows: &[Window], start: Date, end: Date) -> Result<(Vec<Option<i64>>, String)> {
    let events = events()?.into_iter().map(|(_, e)| e).collect::<Vec<_>>();
    let conflicts = Google::conflicts(windows, Some(ZONE), &events)?;
    let mut detail = String::new();
    if let Some(at) = conflicts[0] {
        let at = local(at)?;
        if let Some(title) = events
            .iter()
            .find(|e| e["start"]["dateTime"] == at.timestamp().to_string())
            .and_then(|e| e["summary"].as_str())
        {
            detail = format!(
                " {title}, {}–{} (Amsterdam).",
                at.strftime("%H:%M"),
                local(at.timestamp().as_second() + 7200)?.strftime("%H:%M")
            );
        }
    }
    detail.push_str(&note(start, Some(end)).await);
    Ok((conflicts, detail))
}
