use super::{DraftRef, Part, ReplySpec};
use crate::household::{
    Scope, amsterdam_now, budget, calendar, goals,
    intake::{self, Intent},
    memory,
    pi::{self, Plan},
    tools::{Candidate, Evidence, Turn, unavailable},
};
use laravel::{Result, db};

/// Translate turn-local handles into typed, refreshable sources. Never retain the planner's text.
pub fn prepare(plan: &Plan, turn: &Turn<'_>) -> Result<Vec<ReplySpec>> {
    if let Some((amount, months)) = turn.requests().iter().find_map(|request| turn.trip(request)) {
        let (base, goals) = plan
            .sources(turn)
            .find_map(|(handle, evidence)| match evidence {
                Evidence::Goals(goals) => Some((handle, goals)),
                _ => None,
            })
            .ok_or_else(unavailable)?;
        let amount = amount.or(goals::trip(goals)?[0].target).ok_or_else(unavailable)?;
        for expected in [months, months + 1] {
            if !plan.sources(turn).any(|(_, evidence)| {
                matches!(evidence, Evidence::Trip { base: source, months, cents, .. }
                    if source == base && *months == expected && *cents == amount)
            }) {
                return Err(unavailable());
            }
        }
        let mut slot = None;
        for (index, request) in turn.requests().iter().enumerate() {
            if turn.trip(request).is_some() {
                continue;
            }
            if !matches!(request, Intent::Event { .. }) || slot.is_some() {
                return Err(unavailable());
            }
            slot = Some(
                plan.sources(turn)
                    .find_map(|(_, evidence)| match evidence {
                        Evidence::Slot {
                            index: i, requested, ..
                        } if index == *i => Some(*requested),
                        _ => None,
                    })
                    .ok_or_else(unavailable)?,
            );
        }
        return Ok(vec![goals::project(&turn.scope(), goals, amount, months, slot)?]);
    }
    let mut parts = vec![];
    let mut budget = None;
    for (index, request) in turn.requests().iter().enumerate() {
        match request {
            Intent::Search { terms, .. } => {
                let hits = plan
                    .sources(turn)
                    .find_map(|(_, evidence)| match evidence {
                        Evidence::Notes { index: i, hits } if *i == index => Some(hits.as_slice()),
                        _ => None,
                    })
                    .ok_or_else(unavailable)?;
                parts.push(Part::Memory(memory::references(terms, hits)));
            }
            Intent::Budget { period, purpose, .. } => {
                let (base, balance) = plan
                    .sources(turn)
                    .find_map(|(handle, evidence)| match evidence {
                        Evidence::Budget(b) if period.as_ref().is_none_or(|month| *month == b.period) => {
                            Some((handle, b))
                        }
                        _ => None,
                    })
                    .ok_or_else(unavailable)?;
                let mut simulation = plan.proposals.iter().find_map(|handle| {
                    let Candidate::Hold { simulation } = turn.candidate(handle)? else {
                        return None;
                    };
                    let Evidence::Hold {
                        base: source,
                        change,
                        impact,
                    } = turn.evidence(simulation)?
                    else {
                        return None;
                    };
                    (base == source
                        && purpose.as_ref() == Some(&change.purpose)
                        && change.simulate(balance).ok().as_ref() == Some(impact)
                        && impact.after.is_some_and(|after| after >= 0))
                    .then(|| budget::Simulation {
                        change: change.clone(),
                        revision: balance.revision,
                        proposed: true,
                        target: None,
                    })
                });
                if simulation.is_none()
                    && let Some(cents) = amount(turn.requests())
                {
                    let change = turn.hold(&balance.period, cents)?;
                    if !plan.sources(turn).any(|(_, evidence)| {
                        matches!(evidence, Evidence::Hold { base: source, change: actual, .. }
                            if source == base && *actual == change)
                    }) {
                        return Err(unavailable());
                    }
                    simulation = Some(budget::Simulation {
                        change,
                        revision: balance.revision,
                        proposed: false,
                        target: None,
                    });
                }
                if budget
                    .replace(budget::inquiry(balance, purpose.clone(), simulation))
                    .is_some()
                {
                    return Err(unavailable());
                }
            }
            Intent::Scenario { amount: Some(_), .. } => {}
            _ => return Err(unavailable()),
        }
    }
    parts.push(Part::Budget(budget.ok_or_else(unavailable)?));
    Ok(vec![ReplySpec::new(parts)?])
}

async fn planned(scope: &Scope, requests: &[Intent]) -> Result<Vec<ReplySpec>> {
    if scope.inbox_attempt != Some(1) {
        return Err(unavailable());
    }
    let mut turn = Turn::new(*scope, requests)?;
    if !requests
        .iter()
        .any(|r| matches!(r, Intent::Budget { .. }) || turn.trip(r).is_some())
    {
        return Err(unavailable());
    }
    let plan = pi::plan(&mut turn, requests).await?;
    prepare(&plan, &turn)
}

fn amount(requests: &[Intent]) -> Option<i64> {
    requests.iter().find_map(|r| match r {
        Intent::Scenario { amount, .. } => *amount,
        _ => None,
    })
}

fn linked_groceries(scope: &Scope, requests: &[Intent]) -> Result<bool> {
    let mut search = false;
    let mut budget = None;
    let mut cents = None;
    for request in requests {
        match request {
            Intent::Search { .. } if !search => search = true,
            Intent::Budget { period, .. } if budget.is_none() => budget = Some(period),
            Intent::Scenario {
                amount: Some(value), ..
            } if cents.is_none() => cents = Some(*value),
            _ => return Ok(false),
        }
    }
    let Some(period) = budget else { return Ok(false) };
    let Some(cents) = cents else { return Ok(search) };
    let current = amsterdam_now()?.strftime("%Y-%m").to_string();
    Ok(Turn::new(*scope, requests)?
        .hold(period.as_deref().unwrap_or(&current), cents)
        .is_ok())
}

fn named_trip(requests: &[Intent]) -> bool {
    let comparison = match requests {
        [request] => request,
        [
            request,
            event @ Intent::Event {
                change: None | Some(intake::Change::Add),
                ..
            },
        ]
        | [
            event @ Intent::Event {
                change: None | Some(intake::Change::Add),
                ..
            },
            request,
        ] if calendar::valid_fields(event) => request,
        _ => return false,
    };
    matches!(comparison,
        Intent::Scenario { purpose: name, date: Some(_), .. }
        | Intent::Goal { name, operation: None, date: Some(_), .. }
        if name.eq_ignore_ascii_case("Efteling"))
}

async fn groceries(scope: &Scope, requests: &[Intent], source: Option<(i64, DraftRef)>) -> Result<Vec<ReplySpec>> {
    let result = Box::pin(planned(scope, requests)).await;
    db::transaction(async |_| {
        if !scope.is_current().await? {
            return Ok(vec![]);
        }
        if let Some((message, target)) = source
            && budget::link(scope, message).await?.map(|(draft, _)| draft) != Some(target)
        {
            return Ok(vec![ReplySpec::new(vec![Part::WhichPlan])?]);
        }
        let replies = if let Ok(mut replies) = result {
            for (index, part) in replies[0].parts.iter_mut().enumerate() {
                match part {
                    Part::Memory(reply) => memory::bind(scope, index as i64, reply).await?,
                    Part::Budget(reply) => budget::bind(scope, index as i64, reply).await?,
                    _ => return Err(unavailable()),
                }
            }
            replies
        } else {
            let mut parts = vec![];
            if let Some(Intent::Search { terms, .. }) = requests.iter().find(|r| matches!(r, Intent::Search { .. })) {
                parts = memory::lookup(scope, 0, terms).await?.parts;
            }
            let Some(Intent::Budget { period, purpose, .. }) =
                requests.iter().find(|r| matches!(r, Intent::Budget { .. }))
            else {
                return Err(unavailable());
            };
            let period = period.clone().unwrap_or(amsterdam_now()?.strftime("%Y-%m").to_string());
            let balance = budget::snapshot(scope, &period).await?;
            let simulation = amount(requests).and_then(|cents| {
                let change = Turn::new(*scope, requests).ok()?.hold(&period, cents).ok()?;
                Some(budget::Simulation {
                    change,
                    revision: balance.revision,
                    proposed: false,
                    target: None,
                })
            });
            let mut reply = budget::inquiry(&balance, purpose.clone(), simulation);
            budget::bind(scope, 1, &mut reply).await?;
            parts.push(Part::Budget(reply));
            vec![ReplySpec::new(parts)?]
        };
        intake::prepared(scope, &replies).await?;
        Ok(replies)
    })
    .await
}

pub(in crate::household) async fn answer(
    scope: &Scope,
    message: Option<i64>,
    requests: &mut Vec<Intent>,
) -> Result<Option<Vec<ReplySpec>>> {
    if requests.iter().any(|r| !r.checks().uncertain.is_empty()) {
        return Ok(None);
    }
    let named_trip = named_trip(requests);
    let mut source = None;
    if let [
        Intent::Scenario {
            purpose,
            amount: Some(_),
            date,
            ..
        },
    ] = requests.as_mut_slice()
        && !named_trip
        && let Some(message) = message
    {
        if let Some((draft, budget @ Intent::Budget { .. })) = budget::link(scope, message).await? {
            let Intent::Budget {
                purpose: Some(name),
                period: Some(period),
                ..
            } = &budget
            else {
                return Err(unavailable());
            };
            if date.as_ref().is_some_and(|date| !date.starts_with(period))
                || !(purpose.eq_ignore_ascii_case(name)
                    || purpose.eq_ignore_ascii_case("dinner") && budget::dinner(name)
                    || matches!(purpose.trim().to_lowercase().as_str(), "" | "groceries" | "hold"))
            {
                return Ok(Some(vec![ReplySpec::new(vec![Part::WhichPlan])?]));
            }
            *purpose = name.clone();
            source = Some((message, draft));
            requests.push(budget);
        } else if purpose.trim().is_empty() && goals::link(scope, message).await?.is_none() {
            return Ok(Some(vec![ReplySpec::new(vec![Part::WhichPlan])?]));
        }
    }
    if linked_groceries(scope, requests)? {
        return Ok(Some(Box::pin(groceries(scope, requests, source)).await?));
    }
    if !requests.iter().any(|r| {
        matches!(
            r,
            Intent::Scenario { .. } | Intent::Goal { operation: None, .. } | Intent::Event { .. }
        )
    }) {
        return Ok(None);
    }
    let Some(message) = message else { return Ok(None) };
    let previous = goals::continuation(scope, message, requests).await?;
    if previous.is_none() && !named_trip {
        return Ok(None);
    }
    let projection = Box::pin(planned(scope, requests)).await.ok();
    if projection.is_none() && previous.is_none() {
        return Ok(None);
    }
    let mut plans = Box::pin(calendar::prepare(scope, requests)).await?;
    db::transaction(async |_| {
        if !scope.is_current().await? {
            return Ok(Some(vec![]));
        }
        let replies = Box::pin(goals::continue_inquiry(
            scope, message, previous, projection, &mut plans,
        ))
        .await?;
        intake::prepared(scope, &replies).await?;
        Ok(Some(replies))
    })
    .await
}
