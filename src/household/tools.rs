use super::{
    Scope, amsterdam_now, budget,
    calendar::{self, Availability, Window},
    decisions::{Change, Impact, Kind, Origin},
    goals,
    intake::{self, Intent},
    memory, reminders, telegram,
};
use crate::config::services::Huisie;
use laravel::Result;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

pub struct Turn<'a> {
    scope: Scope,
    requests: &'a [Intent],
    period: String,
    offer: Option<Offer>,
    calls: HashSet<String>,
    evidence: HashMap<String, Evidence>,
    candidates: HashMap<String, Candidate>,
}

pub enum Evidence {
    Notes {
        index: usize,
        hits: Vec<memory::Evidence>,
    },
    Budget(budget::Balance),
    Goals(Vec<goals::Goal>),
    Slot {
        index: usize,
        requested: Window,
        availability: Availability,
    },
    Hold {
        base: String,
        change: Change,
        impact: Impact,
    },
    Trip {
        base: String,
        cents: i64,
        months: u8,
        scenario: goals::Scenario,
    },
}

pub enum Candidate {
    Hold { simulation: String },
    Allocation { simulation: String },
    Meeting { slot: String },
    Prep { note: String, slot: String },
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Offer {
    kind: Kind,
    purpose: String,
    period: String,
    category: String,
    cents: i64,
    origin: Origin,
}

fn demo_offer(requests: &[Intent], current: &str) -> Option<Offer> {
    let config = laravel::config();
    if !config.section::<Huisie>().fictional
        || requests
            .iter()
            .any(|r| !matches!(r, Intent::Search { .. } | Intent::Budget { .. }))
    {
        return None;
    }
    let file = config.app.base_path.join(super::DEMO_CASES);
    let mut cases: Value = serde_json::from_slice(&std::fs::read(file).ok()?).ok()?;
    let offer: Offer = serde_json::from_value(cases["seed"]["demo_offer"].take()).ok()?;
    let matches = requests.iter().any(|r| matches!(r, Intent::Budget {
        purpose:Some(purpose), period, category:Some(category), ..
    } if purpose == &offer.purpose && period.as_deref().unwrap_or(current) == offer.period && category == &offer.category));
    (matches
        && offer.kind == Kind::Hold
        && offer.origin == Origin::Suggested
        && offer.category == "groceries"
        && offer.cents > 0)
        .then_some(offer)
}

pub(super) fn unavailable() -> laravel::Error {
    laravel::Error::msg("Household planning unavailable")
}

impl<'a> Turn<'a> {
    pub fn new(scope: Scope, requests: &'a [Intent]) -> Result<Self> {
        if requests.is_empty() || requests.len() > 10 || requests.iter().any(|r| !r.checks().uncertain.is_empty()) {
            return Err(unavailable());
        }
        let period = amsterdam_now()?.strftime("%Y-%m").to_string();
        Ok(Self {
            scope,
            requests,
            offer: demo_offer(requests, &period),
            period,
            calls: HashSet::new(),
            evidence: HashMap::new(),
            candidates: HashMap::new(),
        })
    }

    pub fn scope(&self) -> Scope {
        self.scope
    }

    pub fn requests(&self) -> &[Intent] {
        self.requests
    }

    pub fn evidence(&self, handle: &str) -> Option<&Evidence> {
        self.evidence.get(handle)
    }

    pub fn candidate(&self, handle: &str) -> Option<&Candidate> {
        self.candidates.get(handle)
    }

    pub(super) async fn input(&self, requests: &[Intent]) -> Result<String> {
        if !std::ptr::eq(self.requests, requests)
            || !self.calls.is_empty()
            || !self.scope.is_current().await?
            || telegram::verify_group().await? != Some(self.scope.access_epoch)
        {
            return Err(unavailable());
        }
        // Never forward intake evidence, free-form event details, owners or the original conversation.
        let mut parts = Vec::new();
        for r in requests {
            parts.push(match r {
                Intent::Search { terms, .. } => json!({"search":{"terms":terms}}),
                Intent::Budget { category, period, purpose, .. } => json!({"budget":{
                    "category":category.as_deref().unwrap_or("groceries"), "period":period.as_ref().unwrap_or(&self.period), "purpose":purpose
                }}),
                Intent::Hold { purpose, amount, category, period, .. } => json!({"hold":{
                    "purpose":purpose,"amount":amount,"category":category.as_deref().unwrap_or("groceries"),"period":period.as_ref().unwrap_or(&self.period)
                }}),
                Intent::Event { change: None | Some(intake::Change::Add), date, local_time, end_time, .. } => {
                    json!({"event":{"date":date,"local_time":local_time,"end_time":end_time}})
                }
                Intent::Scenario { purpose, amount, date, .. }
                | Intent::Goal { name:purpose, operation:None | Some(goals::Operation::Show), amount, date, .. } => {
                    let mut data = json!({"purpose":purpose,"amount":amount,"date":date,"period":self.period});
                    if let Some((_, months)) = self.trip(r) {
                        data["months"] = json!([months,months + 1]);
                    }
                    json!({"scenario":data})
                }
                _ => return Err(unavailable()),
            });
        }
        let mut input = json!({"requests":parts});
        if let Some(offer) = &self.offer {
            input["demo_offer"] = json!(offer);
        }
        Ok(input.to_string())
    }

    pub(super) fn trip(&self, intent: &Intent) -> Option<(Option<i64>, u8)> {
        let (Intent::Scenario {
            purpose,
            amount,
            date: Some(date),
            ..
        }
        | Intent::Goal {
            name: purpose,
            operation: None,
            amount,
            date: Some(date),
            ..
        }) = intent
        else {
            return None;
        };
        if !purpose.eq_ignore_ascii_case("Efteling") || !intake::valid_date(date) {
            return None;
        }
        let months = goals::duration(&self.period, &date[..7]).ok()?;
        (months <= 12).then_some((*amount, months))
    }

    fn grocery_month(&self, period: &str) -> bool {
        self.requests.iter().any(|r| matches!(r,
            Intent::Budget { period:month, category, .. } | Intent::Hold { period:month, category, .. }
            if month.as_deref().unwrap_or(&self.period) == period && category.as_deref().unwrap_or("groceries") == "groceries"))
    }

    pub(super) fn hold(&self, period: &str, cents: i64) -> Result<Change> {
        let mut explicit = self.requests.iter().filter_map(|r| match r {
            Intent::Hold {
                purpose,
                amount: Some(amount),
                category,
                period: month,
                ..
            } if month.as_deref().unwrap_or(&self.period) == period
                && category.as_deref().unwrap_or("groceries") == "groceries" =>
            {
                Some((purpose, *amount))
            }
            Intent::Scenario {
                purpose,
                amount: Some(amount),
                date,
                ..
            } if date.as_ref().is_none_or(|d| d.get(..7) == Some(period))
                && self.requests.iter().any(|b| {
                    matches!(b, Intent::Budget {purpose:Some(p), period:month, category:Some(c), ..}
                    if c == "groceries" && p == purpose && month.as_deref().unwrap_or(&self.period) == period)
                }) =>
            {
                Some((purpose, *amount))
            }
            _ => None,
        });
        let (purpose, origin) = match (explicit.next(), explicit.next(), &self.offer) {
            (Some((purpose, amount)), None, _) if amount == cents => (purpose, Origin::Explicit),
            (None, None, Some(offer)) if offer.period == period && offer.cents == cents => {
                (&offer.purpose, offer.origin)
            }
            _ => return Err(unavailable()),
        };
        Ok(Change {
            kind: Kind::Hold,
            amount: cents,
            origin,
            period: period.into(),
            purpose: budget::merchant(Some(purpose.clone())).ok_or_else(unavailable)?,
        })
    }

    fn issue(&mut self, prefix: &str, evidence: Evidence, mut reply: Value) -> Value {
        let number = self.evidence.keys().filter(|s| s.starts_with(prefix)).count() + 1;
        let handle = format!("{prefix}{number}");
        reply["ref"] = json!(handle);
        self.evidence.insert(handle, evidence);
        reply
    }
}

#[derive(Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ToolRequest {
    #[serde(rename = "toolCallId")]
    id: String,
    name: String,
    params: Params,
}

#[derive(Deserialize, PartialEq)]
#[serde(untagged, deny_unknown_fields)]
enum Params {
    Notes {
        terms: Vec<String>,
    },
    Budget {
        period: String,
        category: String,
    },
    Goals {
        period: String,
    },
    Slots {
        day: String,
        minutes: i64,
    },
    Simulate {
        base: String,
        kind: String,
        cents: i64,
        months: Option<u8>,
    },
    Propose {
        kind: String,
        basis: Vec<String>,
    },
}

pub type ToolReply = Value;

pub async fn call(turn: &mut Turn<'_>, request: ToolRequest) -> Result<ToolReply> {
    if request.id.is_empty()
        || turn.calls.len() >= 8
        || !turn.calls.insert(request.id)
        || !turn.scope.is_current().await?
    {
        return Err(unavailable());
    }
    let scope = &turn.scope;
    let reply = match (request.name.as_str(), request.params) {
        ("find_notes", Params::Notes { terms }) if !terms.is_empty() && terms.len() <= 12 => {
            let (index, topic) = turn
                .requests
                .iter()
                .enumerate()
                .find_map(|(index, r)| {
                    let Intent::Search { terms: allowed, .. } = r else {
                        return None;
                    };
                    terms.iter().all(|t| allowed.contains(t)).then_some((index, allowed))
                })
                .ok_or_else(unavailable)?;
            // Dropping a specific term such as bread must not turn a linked query into a general hosting search.
            let hits = memory::find_notes(scope, topic).await?;
            let [a, b] = super::turn::ReplySpec::new(vec![])?.recipients;
            let notes = hits
                .iter()
                .map(|n| {
                    json!({
                        "author": if n.author == a {"a"} else if n.author == b {"b"} else {"unknown"},
                        "on":n.on_date, "excerpt":n.wording.chars().take(350).collect::<String>(),
                        "source": if n.source_message_id.is_some() {"available"} else {"missing"},
                        "revision":n.version, "approved_decision":n.approved_decision_id.is_some(),
                        "quantity":n.quantity,"unit":n.unit,"serves":n.serves
                    })
                })
                .collect::<Vec<_>>();
            turn.issue("n", Evidence::Notes { index, hits }, json!({"notes":notes}))
        }
        ("read_budget", Params::Budget { period, category })
            if category == "groceries" && turn.grocery_month(&period) =>
        {
            let balance = budget::read_budget(scope, &period).await?;
            let reply = json!(balance);
            turn.issue("b", Evidence::Budget(balance), reply)
        }
        ("read_goals", Params::Goals { period }) if period == turn.period => {
            let list = turn.requests.iter().any(|r| {
                matches!(
                    r,
                    Intent::Goal {
                        operation: Some(goals::Operation::Show),
                        ..
                    }
                )
            });
            if !list && !turn.requests.iter().any(|r| turn.trip(r).is_some()) {
                return Err(unavailable());
            }
            let mut goals = goals::read_goals(scope, &period).await?;
            goals.retain(|g| g.status == "active");
            // Other funded plans affect capacity but their names and balances need not leave Rust.
            let visible = if list {
                goals.iter().collect()
            } else {
                goals::trip(&goals)?.to_vec()
            };
            let projection = visible
                .into_iter()
                .map(|g| {
                    json!({
                        "name":g.name,"actual":g.actual,"target":g.target,"monthly":g.monthly,
                        "protected":g.protected,"base":g.base,"revision":g.revision
                    })
                })
                .collect::<Vec<_>>();
            let reply = json!({"goals":projection,"period":period,"capacity":goals.first().map(|g|g.capacity)});
            turn.issue("g", Evidence::Goals(goals), reply)
        }
        ("find_slots", Params::Slots { day, minutes }) if (1..=1440).contains(&minutes) => {
            let mut matching = turn.requests.iter().enumerate().filter_map(|(index, r)| {
                let Intent::Event {
                    change: None | Some(intake::Change::Add),
                    date: Some(date),
                    local_time: Some(start),
                    end_time: Some(end),
                    ..
                } = r
                else {
                    return None;
                };
                let window = Window {
                    start: calendar::instant(date, start)?,
                    end: calendar::instant(date, end)?,
                };
                (date == &day && window.end - window.start == minutes * 60).then_some((index, window))
            });
            let (index, requested) = matching.next().ok_or_else(unavailable)?;
            if matching.next().is_some() {
                return Err(unavailable());
            }
            let availability = calendar::find_slots(scope, requested).await?;
            let window = match availability {
                Availability::Free => Some(requested),
                Availability::Busy(other) => other,
                Availability::Unknown => None,
            };
            let mut intervals = vec![];
            if let Some(w) = window {
                intervals.push(json!({"start":calendar::local(w.start)?.strftime("%H:%M").to_string(),
                    "end":calendar::local(w.end)?.strftime("%H:%M").to_string()}));
            }
            turn.issue(
                "t",
                Evidence::Slot {
                    index,
                    requested,
                    availability,
                },
                json!({
                    "day":day,"unknown":availability == Availability::Unknown,"intervals":intervals
                }),
            )
        }
        (
            "simulate",
            Params::Simulate {
                base,
                kind,
                cents,
                months,
            },
        ) if cents > 0 => simulate(turn, base, &kind, cents, months).await?,
        ("propose", Params::Propose { kind, basis }) => propose(turn, &kind, &basis).await?,
        _ => return Err(unavailable()),
    };
    if !turn.scope.is_current().await? {
        return Err(unavailable());
    }
    Ok(reply)
}

async fn simulate(turn: &mut Turn<'_>, base: String, kind: &str, cents: i64, months: Option<u8>) -> Result<Value> {
    match (kind, turn.evidence(&base), months) {
        ("hold", Some(Evidence::Budget(balance)), None) => {
            let change = turn.hold(&balance.period, cents)?;
            let impact = change.simulate(balance)?;
            if impact.after.is_none()
                || impact != change.simulate(&budget::read_budget(&turn.scope, &balance.period).await?)?
            {
                return Err(unavailable());
            }
            let reply = json!(impact);
            Ok(turn.issue("s", Evidence::Hold { base, change, impact }, reply))
        }
        ("trip", Some(Evidence::Goals(goals)), Some(months)) => {
            let [goal, ..] = goals::trip(goals)?;
            let allowed = turn
                .requests
                .iter()
                .filter_map(|r| turn.trip(r))
                .any(|(amount, count)| amount.or(goal.target) == Some(cents) && [count, count + 1].contains(&months));
            if !allowed {
                return Err(unavailable());
            }
            let scenario = goals::simulate(goals, cents, months, goal.capacity)?;
            let mut reply = json!(scenario);
            reply["before"] = json!(goal.actual);
            reply["after"] = json!(scenario.projected);
            Ok(turn.issue(
                "s",
                Evidence::Trip {
                    base,
                    cents,
                    months,
                    scenario,
                },
                reply,
            ))
        }
        _ => Err(unavailable()),
    }
}

async fn propose(turn: &mut Turn<'_>, kind: &str, basis: &[String]) -> Result<Value> {
    let source = basis.first().ok_or_else(unavailable)?;
    let mut reply = json!({"kind":kind});
    let candidate = match (kind, turn.evidence(source), basis.len()) {
        ("hold", Some(Evidence::Hold { change, impact, .. }), 1) if impact.after.is_some_and(|n| n >= 0) => {
            let current = budget::read_budget(&turn.scope, &change.period).await?;
            if *impact != change.simulate(&current)? {
                return Err(unavailable());
            }
            reply["cents"] = json!(change.amount);
            reply["origin"] = json!(change.origin);
            Candidate::Hold {
                simulation: source.clone(),
            }
        }
        ("allocation", Some(Evidence::Trip { base, scenario, .. }), 1) if scenario.shortfall == 0 => {
            let Some(Evidence::Goals(goals)) = turn.evidence(base) else {
                return Err(unavailable());
            };
            let mut current = goals::read_goals(&turn.scope, &turn.period).await?;
            current.retain(|g| g.status == "active");
            if goals != &current {
                return Err(unavailable());
            }
            Candidate::Allocation {
                simulation: source.clone(),
            }
        }
        (
            "meeting",
            Some(Evidence::Slot {
                availability: Availability::Free | Availability::Busy(Some(_)),
                ..
            }),
            1,
        ) => Candidate::Meeting { slot: source.clone() },
        ("prep", _, 2) => {
            let (note, slot) = if matches!(turn.evidence(source), Some(Evidence::Notes { .. })) {
                (source, &basis[1])
            } else {
                (&basis[1], source)
            };
            let (
                Some(Evidence::Notes { hits, .. }),
                Some(Evidence::Slot {
                    index,
                    availability: Availability::Free | Availability::Busy(Some(_)),
                    ..
                }),
            ) = (turn.evidence(note), turn.evidence(slot))
            else {
                return Err(unavailable());
            };
            let Intent::Event { title, guests, .. } = &turn.requests[*index] else {
                return Err(unavailable());
            };
            let current = reminders::source(&turn.scope, title, *guests)
                .await?
                .ok_or_else(unavailable)?;
            if !matches!(hits.as_slice(),[n] if n.id == current.id && n.version == current.version) {
                return Err(unavailable());
            }
            Candidate::Prep {
                note: note.clone(),
                slot: slot.clone(),
            }
        }
        _ => return Err(unavailable()),
    };
    let handle = format!("p{}", turn.candidates.len() + 1);
    reply["ref"] = json!(handle);
    turn.candidates.insert(handle, candidate);
    Ok(reply)
}
