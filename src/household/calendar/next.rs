use super::{Google, domain_now, local, unavailable};
use crate::config::services::Huisie;
use laravel::{
    Result,
    http::client::reqwest::Url,
    time::{Timestamp, civil::Date},
};
use serde_json::{Value, json};

pub(in crate::household) async fn next_message() -> Result<Value> {
    let now = domain_now();
    if crate::household::playground::enabled() {
        let (event, note) = super::guest::next(now).await?;
        let mut message = preview(&event, now)?;
        message["text"] = json!(format!("{}{note}", message["text"].as_str().ok_or_else(unavailable)?));
        message.as_object_mut().unwrap().remove("url");
        return Ok(message);
    }
    let Some(event) = Google::open().await?.next(now).await? else {
        return Ok(json!({"text":"No upcoming events on the shared calendar."}));
    };
    preview(&event, now)
}

fn preview(event: &Value, now: i64) -> Result<Value> {
    let mut heading = "Up next".to_owned();
    if event["status"] == "tentative" {
        heading.push_str(" · Tentative");
    }
    let (day, when) = if let Some(date) = event["start"]["date"].as_str() {
        // All-day dates belong to the calendar. Google's last date is exclusive.
        let day = date.parse::<Date>()?;
        let last = event["end"]["date"]
            .as_str()
            .ok_or_else(unavailable)?
            .parse::<Date>()?
            .yesterday()?;
        if last < day {
            return Err(unavailable());
        }
        let dates = if last == day {
            day.strftime("%A %-d %B %Y").to_string()
        } else if day.year() == last.year() && day.month() == last.month() {
            format!("{}–{}", day.day(), last.strftime("%-d %B %Y"))
        } else {
            format!("{} – {}", day.strftime("%-d %B %Y"), last.strftime("%-d %B %Y"))
        };
        (day, format!("{dates}\nAll day"))
    } else {
        let parse = |v: &Value| {
            v["dateTime"]
                .as_str()
                .and_then(|s| s.parse::<Timestamp>().ok())
                .map(|t| t.as_second())
                .ok_or_else(unavailable)
        };
        let start = parse(&event["start"])?;
        let end = parse(&event["end"])?;
        if end <= start {
            return Err(unavailable());
        }
        let from = local(start)?;
        let to = local(end)?;
        // Telegram computes relative time against the real clock, including in an offset demo.
        if !crate::household::home::enabled()
            && laravel::config().section::<Huisie>().demo_offset_seconds.unwrap_or(0) == 0
        {
            let minutes = (start - now).max(0) / 60;
            let fallback = match minutes {
                0 => "now".into(),
                1..60 => format!("in {minutes} min"),
                60 => "in an hour".into(),
                61..1440 if minutes % 60 == 0 => format!("in {} hours", minutes / 60),
                61..1440 => format!("in {}h {}m", minutes / 60, minutes % 60),
                1440..2160 => "in about a day".into(),
                _ => format!("in about {} days", (minutes + 720) / 1440),
            };
            heading.push_str(&format!(
                " · <tg-time unix=\"{start}\" format=\"r\">{fallback}</tg-time>"
            ));
        }
        let dates = if from.date() == to.date() {
            format!(
                "{}\n{}–{} · Amsterdam",
                from.strftime("%A %-d %B %Y"),
                from.strftime("%H:%M"),
                to.strftime("%H:%M")
            )
        } else {
            format!(
                "{}\nUntil {} · Amsterdam",
                from.strftime("%a %-d %b %Y, %H:%M"),
                to.strftime("%a %-d %b %Y, %H:%M")
            )
        };
        (from.date(), dates)
    };
    let title = event["summary"]
        .as_str()
        .unwrap_or("")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let title = if title.is_empty() {
        "Calendar event".to_owned()
    } else if title.chars().count() > 80 {
        format!("{}…", title.chars().take(79).collect::<String>())
    } else {
        title
    };
    let link = event["htmlLink"]
        .as_str()
        .and_then(|s| Url::parse(s).ok())
        .filter(|url| {
            url.scheme() == "https"
                && matches!(url.host_str(), Some("calendar.google.com" | "www.google.com"))
                && url.username().is_empty()
                && url.password().is_none()
                && url.port().is_none()
                && url.path() == "/calendar/event"
                && url.fragment().is_none()
                && url.query_pairs().count() == 1
                && url.query_pairs().any(|(key, value)| key == "eid" && !value.is_empty())
        })
        .map(String::from)
        .unwrap_or_else(|| {
            format!(
                "https://calendar.google.com/calendar/r/day/{}",
                day.strftime("%Y/%-m/%-d")
            )
        });
    if crate::household::home::enabled() {
        return Ok(json!({"text":format!("{heading} · {title}\n{when}"),"url":link}));
    }
    let title = title.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    Ok(json!({
        "text":format!("{heading}\n<blockquote><b>{title}</b>\n{when}</blockquote>"),
        "parse_mode":"HTML","link_preview_options":{"is_disabled":true},"protect_content":true,
        "reply_markup":{"inline_keyboard":[[{"text":"Open in Google Calendar","url":link,"style":"primary"}]]}
    }))
}
