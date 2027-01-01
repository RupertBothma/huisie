use super::{Availability, Change, EventRef, Operation, Proposal, Window, ZONE, local, unavailable};
use crate::{config::services::Huisie, household::home};
use gcp_auth::TokenProvider;
use laravel::{
    Result,
    http::client,
    time::{Timestamp, civil::Date},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::time::Duration;
use tracing::instrument::WithSubscriber;

pub(super) struct Google {
    pub id: String,
    endpoint: String,
    request: client::PendingRequest,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Page {
    access_role: String,
    time_zone: Option<String>,
    items: Vec<Value>,
    next_page_token: Option<String>,
    next_sync_token: Option<String>,
}

pub(super) enum Lookup {
    Active(EventRef),
    Cancelled(Option<String>),
    Missing,
}

pub(super) enum Write {
    Saved(EventRef),
    Cancelled,
    Rejected,
    Stale,
    Unknown,
}

// The existing calendar still grants its account writer access. Home always requests a read-only token.
fn home_reader(role: &str) -> bool {
    role == "reader" || (role == "writer" && home::transferred())
}

pub(crate) async fn check_access() -> Result<()> {
    let response = Google::open()
        .await?
        .request
        .query(json!({"maxResults": 1, "fields": "accessRole"}))
        .await
        .map_err(|_| unavailable())?;
    let page = response.json::<Value>().map_err(|_| unavailable())?;
    let role = page["accessRole"].as_str().ok_or_else(unavailable)?;
    let allowed = if home::enabled() {
        home_reader(role)
    } else {
        role == "writer"
    };
    if response.status() != 200 || !allowed {
        return Err(unavailable());
    }
    Ok(())
}

impl Google {
    pub async fn open() -> Result<Self> {
        let config = laravel::config();
        let calendar = config.section::<Huisie>().calendar.as_ref().ok_or_else(unavailable)?;
        let mut request = calendar.client.get(&calendar.endpoint).redact_url();
        if let Some(account) = &calendar.account {
            // gcp_auth may log OAuth response bodies on errors.
            let token = tokio::time::timeout(
                Duration::from_secs(8),
                account
                    .token(&[if home::enabled() {
                        "https://www.googleapis.com/auth/calendar.events.readonly"
                    } else {
                        "https://www.googleapis.com/auth/calendar.events"
                    }])
                    .with_subscriber(tracing::Dispatch::none()),
            )
            .await
            .map_err(|_| unavailable())?
            .map_err(|_| unavailable())?;
            request = request.token(token.as_str());
        }
        Ok(Self {
            id: calendar.id.clone(),
            endpoint: calendar.endpoint.clone(),
            request,
        })
    }

    async fn list(&self, query: Value, fields: &str, first_start: Option<i64>) -> Result<(Option<String>, Vec<Value>)> {
        // Never fetch the household's event titles, locations or notes in a collection response.
        let fields = format!("accessRole,timeZone,nextPageToken,nextSyncToken,items({fields})");
        let request = self.request.clone().query(query).query([("fields", fields)]);
        let mut result = Vec::new();
        let mut tokens = Vec::new();
        let mut zone = None;
        // An incomplete page, a repeated cursor or an oversized result must never imply absence.
        for _ in 0..20 {
            let mut next = request.clone();
            if let Some(token) = tokens.last() {
                next = next.query([("pageToken", token)]);
            }
            let response = next.await.map_err(|_| unavailable())?;
            if response.status() != 200 {
                return Err(unavailable());
            }
            let page: Page = response.json().map_err(|_| unavailable())?;
            let allowed = if home::enabled() {
                home_reader(&page.access_role)
            } else {
                matches!(page.access_role.as_str(), "writer" | "owner")
            };
            if !allowed {
                return Err(unavailable());
            }
            if tokens.is_empty() {
                zone = page.time_zone;
            } else if zone != page.time_zone {
                return Err(unavailable());
            }
            for item in page.items {
                if string(&item["id"]).is_none()
                    || !matches!(item["status"].as_str(), Some("confirmed" | "tentative" | "cancelled"))
                {
                    return Err(unavailable());
                }
                if let Some(from) = first_start {
                    // Google filters by end time. Skip ongoing instances in the start-ordered result.
                    if item["status"] == "cancelled"
                        || instant(&item["start"], zone.as_deref()).ok_or_else(unavailable)? < from
                    {
                        continue;
                    }
                    return Ok((zone, vec![item]));
                }
                result.push(item);
            }
            match (page.next_page_token, page.next_sync_token) {
                (Some(token), None) if !token.trim().is_empty() && !tokens.contains(&token) => tokens.push(token),
                (None, Some(sync)) if !sync.trim().is_empty() => return Ok((zone, result)),
                // Google omits the final sync token for orderBy=startTime. Only /next uses this order.
                (None, None) if first_start.is_some() && zone.is_some() => return Ok((zone, result)),
                _ => return Err(unavailable()),
            }
        }
        Err(unavailable())
    }

    pub(super) async fn next(&self, now: i64) -> Result<Option<Value>> {
        let query = json!({
            "singleEvents": true, "orderBy": "startTime", "maxResults": 8,
            "timeMin": Timestamp::from_second(now)?.to_string()
        });
        let (_, events) = self.list(query, "id,status,start,end,visibility", Some(now)).await?;
        let Some(mut item) = events.into_iter().next() else {
            return Ok(None);
        };
        let visible = |event: &Value| event.get("visibility").is_none_or(|v| v == "default" || v == "public");
        if visible(&item) {
            let id = string(&item["id"])
                .filter(|id| {
                    id.len() <= 1024
                        && id
                            .bytes()
                            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
                })
                .ok_or_else(unavailable)?;
            let response = self
                .request
                .get(format!("{}/{id}", self.endpoint))
                .query([("fields", "id,status,start,end,visibility,summary,htmlLink")])
                .await
                .map_err(|_| unavailable())?;
            if response.status() != 200 {
                return Err(unavailable());
            }
            let event: Value = response.json().map_err(|_| unavailable())?;
            if ["id", "start", "end", "status"]
                .iter()
                .any(|key| item[*key] != event[*key])
            {
                return Err(unavailable());
            }
            if visible(&event) {
                return Ok(Some(event));
            }
        }
        item["summary"] = json!("Private event");
        item["htmlLink"] = Value::Null;
        Ok(Some(item))
    }

    pub(super) async fn travel(&self, windows: &[Window]) -> Result<Vec<Option<i64>>> {
        let start = local(windows.first().ok_or_else(unavailable)?.start)?;
        let end = local(windows.last().ok_or_else(unavailable)?.end)?;
        let (zone, events)=self.list(
            json!({"timeMin":start.timestamp().to_string(),"timeMax":end.timestamp().to_string(),"singleEvents":true}),
            "id,status,transparency,start,end", None
        ).await?;
        Self::conflicts(windows, zone.as_deref(), &events)
    }

    pub(super) fn conflicts(windows: &[Window], zone: Option<&str>, events: &[Value]) -> Result<Vec<Option<i64>>> {
        let mut conflicts = vec![None; windows.len()];
        for event in events {
            if event["status"] == "cancelled" || event["transparency"] == "transparent" {
                continue;
            }
            let from = instant(&event["start"], zone).ok_or_else(unavailable)?;
            let to = instant(&event["end"], zone).ok_or_else(unavailable)?;
            if to <= from {
                return Err(unavailable());
            }
            for (window, conflict) in windows.iter().zip(&mut conflicts) {
                if from < window.end && to > window.start {
                    let time = from.max(window.start);
                    *conflict = Some(conflict.unwrap_or(time).min(time));
                }
            }
        }
        Ok(conflicts)
    }

    pub async fn availability(&self, window: Window, exclude: Option<&EventRef>) -> Result<Availability> {
        let busy = self.busy(window, exclude).await?;
        Self::first_gap(window, super::next_midnight(&local(window.start)?)?, busy)
    }

    pub(super) async fn busy(&self, window: Window, exclude: Option<&EventRef>) -> Result<Vec<(i64, i64)>> {
        let start = local(window.start)?;
        let limit = super::next_midnight(&start)?;
        if window.end <= window.start || window.end > limit.as_second() {
            return Err(unavailable());
        }
        // Omitting the response zone preserves the calendar's midnight for all-day events.
        let fields = if exclude.is_some() {
            "id,status,transparency,start,end,extendedProperties/private/huisieOperation"
        } else {
            "id,status,transparency,start,end"
        };
        let (zone, events) = self
            .list(
                json!({
                    "timeMin":start.timestamp().to_string(), "timeMax":limit.to_string(), "singleEvents":true
                }),
                fields,
                None,
            )
            .await?;
        Self::intervals(zone.as_deref(), events, exclude)
    }

    pub(super) fn intervals(
        zone: Option<&str>,
        events: Vec<Value>,
        exclude: Option<&EventRef>,
    ) -> Result<Vec<(i64, i64)>> {
        let mut intervals = Vec::new();
        for event in events {
            if let Some(previous) = exclude
                && event["id"] == previous.google_id
            {
                if operation(&event) != Some(previous.operation.as_str()) {
                    return Err(unavailable());
                }
                continue;
            }
            if event["status"] == "cancelled" || event["transparency"] == "transparent" {
                continue;
            }
            let from = instant(&event["start"], zone).ok_or_else(unavailable)?;
            let to = instant(&event["end"], zone).ok_or_else(unavailable)?;
            if to <= from {
                return Err(unavailable());
            }
            intervals.push((from, to));
        }
        intervals.sort_unstable();
        Ok(intervals)
    }

    pub(super) fn first_gap(window: Window, limit: Timestamp, intervals: Vec<(i64, i64)>) -> Result<Availability> {
        let mut candidate = window.start;
        let duration = window.end - window.start;
        for (from, to) in intervals {
            if from >= candidate + duration {
                break;
            }
            if to > candidate {
                candidate = (to + 59).div_euclid(60) * 60;
            }
        }
        if candidate == window.start {
            return Ok(Availability::Free);
        }
        let end = candidate + duration;
        Ok(Availability::Busy(
            (end <= limit.as_second()).then_some(Window { start: candidate, end }),
        ))
    }

    pub async fn get(&self, id: &str) -> Result<Lookup> {
        if home::enabled() {
            return Err(unavailable());
        }
        if id.len() != 32 || !id.bytes().all(|c| c.is_ascii_hexdigit()) {
            return Err(unavailable());
        }
        let request = self.request.get(format!("{}/{id}", self.endpoint));
        let mut response = request.clone().await.map_err(|_| unavailable())?;
        if response.status() == 404 {
            // Google also returns 404 for inaccessible calendars. Check all pages, including tombstones.
            let (_, items) = self
                .list(
                    json!({"showDeleted":true}),
                    "id,status,extendedProperties/private/huisieOperation",
                    None,
                )
                .await?;
            let Some(found) = items.iter().find(|item| item["id"] == id) else {
                return Ok(Lookup::Missing);
            };
            if found["status"] == "cancelled" {
                return Ok(Lookup::Cancelled(operation(found).map(str::to_owned)));
            }
            // A live item needs details from its own endpoint. An inconsistent result stays unknown.
            response = request.await.map_err(|_| unavailable())?;
        }
        if response.status() != 200 {
            return Err(unavailable());
        }
        let event: Value = response.json().map_err(|_| unavailable())?;
        if event["id"] != id {
            return Err(unavailable());
        }
        if event["status"] == "cancelled" {
            return Ok(Lookup::Cancelled(operation(&event).map(str::to_owned)));
        }
        Ok(Lookup::Active(parse(&event).ok_or_else(unavailable)?))
    }

    pub async fn write(&self, op: &Operation, plan: &Proposal, window: Window) -> Result<Write> {
        if home::enabled() {
            return Err(unavailable());
        }
        let mut body = json!({
            "start":{"dateTime":local(window.start)?.strftime("%FT%T%:z").to_string(),"timeZone":ZONE},
            "end":{"dateTime":local(window.end)?.strftime("%FT%T%:z").to_string(),"timeZone":ZONE},
            "extendedProperties":{"private":{"huisieOperation":op.operation}},
        });
        let request = if let Some(old) = &plan.previous {
            let url = format!("{}/{}", self.endpoint, old.google_id);
            let request = if plan.change == Change::Cancel {
                self.request.delete(url)
            } else {
                self.request.patch(url).json(body)
            };
            request.header("If-Match", &old.etag)
        } else {
            body["id"] = json!(op.google_id);
            body["summary"] = json!(plan.title);
            if let Some(place) = &plan.place {
                body["location"] = json!(place);
            }
            if let Some(notes) = &plan.notes {
                body["description"] = json!(notes);
            }
            if let Some(guests) = plan.guests {
                body["extendedProperties"]["private"]["huisieGuests"] = json!(guests.to_string());
            }
            body["reminders"] = json!({"useDefault":false});
            self.request.post(&self.endpoint).json(body)
        };
        let Ok(response) = request.await else {
            return Ok(Write::Unknown);
        };
        Ok(match response.status().as_u16() {
            204 if plan.change == Change::Cancel => Write::Cancelled,
            200 | 201 if plan.change != Change::Cancel => {
                match response.json::<Value>().ok().as_ref().and_then(parse) {
                    Some(event) if event.google_id == op.google_id && event.operation == op.operation => {
                        Write::Saved(event)
                    }
                    _ => Write::Unknown,
                }
            }
            412 if plan.previous.is_some() => Write::Stale,
            400 | 401 | 403 | 422 => Write::Rejected,
            _ => Write::Unknown,
        })
    }
}

fn string(value: &Value) -> Option<&str> {
    value.as_str().filter(|v| !v.trim().is_empty())
}

fn operation(event: &Value) -> Option<&str> {
    string(&event["extendedProperties"]["private"]["huisieOperation"])
}

fn instant(value: &Value, calendar_zone: Option<&str>) -> Option<i64> {
    if let Some(stamp) = value.get("dateTime") {
        return stamp.as_str()?.parse::<Timestamp>().ok().map(|t| t.as_second());
    }
    let day = value["date"].as_str()?.parse::<Date>().ok()?;
    Some(day.at(0, 0, 0, 0).in_tz(calendar_zone?).ok()?.timestamp().as_second())
}

fn parse(event: &Value) -> Option<EventRef> {
    let link = string(&event["htmlLink"])?;
    let url = client::reqwest::Url::parse(link).ok()?;
    let etag = string(&event["etag"])?;
    let start_at = string(&event["start"]["dateTime"])?
        .parse::<Timestamp>()
        .ok()?
        .as_second();
    let end_at = string(&event["end"]["dateTime"])?
        .parse::<Timestamp>()
        .ok()?
        .as_second();
    if event["status"] != "confirmed"
        || end_at <= start_at
        || event.get("recurrence").is_some()
        || event.get("recurringEventId").is_some()
        || !etag.starts_with('"')
        || !etag.ends_with('"')
        || etag.contains(char::is_control)
        || url.scheme() != "https"
        || !matches!(url.host_str(), Some("calendar.google.com" | "www.google.com"))
        || !url.username().is_empty()
        || url.password().is_some()
        || link.contains(char::is_whitespace)
    {
        return None;
    }
    Some(EventRef {
        google_id: string(&event["id"])?.into(),
        operation: operation(event)?.into(),
        html_link: link.into(),
        etag: etag.into(),
        start_at,
        end_at,
        title: string(&event["summary"])?.into(),
        place: string(&event["location"]).map(Into::into),
        notes: string(&event["description"]).map(Into::into),
        guests: string(&event["extendedProperties"]["private"]["huisieGuests"]).and_then(|n| n.parse().ok()),
    })
}
