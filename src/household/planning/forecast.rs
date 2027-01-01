use super::*;
use std::cmp::max;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Payday {
    pub date: String,
    pub capacity: i64,
    pub amounts: BTreeMap<i64, i64>,
    pub free: i64,
    pub cushion: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Outcome {
    pub id: i64,
    pub next: i64,
    pub funded: Option<String>,
    pub remaining: i64,
    pub due_gap: i64,
    pub deposit_gap: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Forecast {
    pub low: Option<i64>,
    pub low_date: String,
    pub missing: Option<String>,
    pub blocked: Option<String>,
    pub warning: Option<String>,
    pub schedule: Vec<Payday>,
    pub goals: Vec<Outcome>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Comparison {
    pub before: Forecast,
    pub after: Forecast,
    pub cards: Vec<Card>,
    pub unchanged_trip: Option<Outcome>,
    pub suggested_price: Option<i64>,
    pub suggested_cushion: Option<i64>,
    pub allowed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Purchase {
    pub amount: i64,
    pub left: Option<i64>,
    pub low: Option<i64>,
    pub low_date: String,
    pub headroom: Option<i64>,
    pub maximum: Option<i64>,
    pub fits: Option<bool>,
    #[serde(skip)]
    pub(crate) at_risk: bool,
    pub message: String,
}

struct Cycle {
    pay: String,
    capacity: i64,
    lowest_change: i64,
    low_date: String,
}

struct Calendar {
    cash: Option<i64>,
    low: Option<i64>,
    low_date: String,
    missing: Option<String>,
    cycles: Vec<Cycle>,
}

fn add_months(date: Date, count: i64) -> Check<Date> {
    date.checked_add(count.months())
        .map_err(|_| "Date outside the forecast range.".into())
}

fn calendar(state: &Snapshot) -> Check<Calendar> {
    let cash = state.cash.map(|cash| cash - state.held - state.grocery_held);
    let mut calendar = Calendar {
        cash,
        low: cash,
        low_date: state.today.clone(),
        missing: None,
        cycles: vec![],
    };
    let Some(profile) = &state.profile else {
        calendar.missing = Some("Set up the household snapshot first.".into());
        return Ok(calendar);
    };
    let Some(first) = profile.next_pay.as_deref() else {
        calendar.missing = Some("Confirm the next payday and net pay.".into());
        return Ok(calendar);
    };
    let today = day(&state.today)?;
    let age = today.since(day(&profile.as_of)?).map_err(|e| e.to_string())?.get_days();
    if first < state.today.as_str() || profile.incomes.iter().any(|pay| pay.date < state.today) || age > 35 {
        calendar.missing =
            Some("A payday or monthly check has passed. Confirm the balance, deposits and next payday.".into());
        if age > 35 {
            return Ok(calendar);
        }
    }
    if state.cash.is_none() {
        calendar.missing = Some("Confirm your spendable balance to check cash flow.".into());
    }
    if state.pending > 0 && calendar.missing.is_none() {
        calendar.missing = Some("Check the pending receipt in Telegram before deciding.".into());
    }
    let anchor = day(first)?;
    // A missed payday cannot finance a deadline. Projections stay provisional until check-in.
    let mut skip = 0;
    while add_months(anchor, skip)? < today {
        skip += 1;
    }
    let dates: Vec<_> = (skip..=skip + HORIZON)
        .map(|i| add_months(anchor, i))
        .collect::<Check<_>>()?;
    let mut movements = BTreeMap::<Date, i64>::new();
    for pay in &profile.incomes {
        let start = day(&pay.date)?;
        for n in 0.. {
            let when = add_months(start, n)?;
            if when >= dates[HORIZON as usize] {
                break;
            }
            if when >= today {
                *movements.entry(when).or_default() += pay.amount;
            }
        }
    }
    for b in &profile.bills {
        let start = day(&b.date)?;
        let interval = match b.repeat {
            Frequency::Once => 0,
            Frequency::Monthly => 1,
            Frequency::Yearly => 12,
        };
        for n in 0.. {
            let when = add_months(start, n * interval)?;
            if when >= dates[HORIZON as usize] {
                break;
            }
            *movements.entry(when).or_default() -= b.amount;
            if interval == 0 {
                break;
            }
        }
    }
    for (date, change) in movements.range(..dates[0]) {
        if let Some(balance) = &mut calendar.cash {
            *balance += change;
            if calendar.low.is_none_or(|low| *balance < low) {
                calendar.low = Some(*balance);
                calendar.low_date = max(*date, today).to_string();
            }
        }
    }
    // A second salary can cover later bills, but cannot fund an earlier transfer.
    for pair in dates.windows(2) {
        let mut capacity = profile.income - profile.essentials + movements.get(&pair[0]).copied().unwrap_or_default();
        let mut lowest_change = capacity;
        let mut low_date = pair[0];
        for (date, change) in movements.range(pair[0].tomorrow().map_err(|e| e.to_string())?..pair[1]) {
            capacity += change;
            if capacity < lowest_change {
                lowest_change = capacity;
                low_date = *date;
            }
        }
        calendar.cycles.push(Cycle {
            pay: pair[0].to_string(),
            capacity,
            lowest_change,
            low_date: low_date.to_string(),
        });
    }
    Ok(calendar)
}

impl Forecast {
    pub fn goal(&self, id: i64) -> Option<&Outcome> {
        self.goals.iter().find(|g| g.id == id)
    }

    fn problem(&mut self, fixed: bool, issue: String) {
        if fixed {
            self.blocked.get_or_insert(issue);
        } else {
            self.warning.get_or_insert(issue);
        }
    }

    pub(super) fn on_time(&self, before: &Self, trip: i64) -> bool {
        self.blocked.is_none()
            && self.missing.is_none()
            && before.goals.iter().all(|goal| {
                goal.id == trip
                    || goal.funded.as_ref().is_none_or(|date| {
                        self.goal(goal.id)
                            .and_then(|g| g.funded.as_ref())
                            .is_some_and(|new| new <= date)
                    })
            })
    }
}

fn installment(amount: i64, paydays: usize) -> i64 {
    let n = paydays.max(1) as i64;
    (amount.max(0) + n - 1) / n
}

fn through(cycles: &[Cycle], due: &str) -> usize {
    cycles.partition_point(|c| c.pay.as_str() <= due)
}

fn required(rule: &Rule, credited: i64, cycles: &[Cycle], end: Option<&str>) -> i64 {
    let final_rate = rule.target.zip(end).map_or(0, |(target, date)| {
        installment(target - credited, through(cycles, date))
    });
    let deposit = rule
        .deposit
        .zip(rule.deposit_by.as_deref())
        .map_or(0, |(value, date)| installment(value - credited, through(cycles, date)));
    final_rate.max(deposit)
}

#[derive(Clone, Copy)]
enum Strategy<'a> {
    Agreed,
    Ranked,
    Recover { trip: Option<i64>, before: &'a Forecast },
    Spare(i64),
}

fn schedule(state: &Snapshot, calendar: &Calendar, strategy: Strategy<'_>) -> Forecast {
    let mut result = Forecast {
        low: calendar.low,
        low_date: calendar.low_date.clone(),
        missing: calendar.missing.clone(),
        ..Forecast::default()
    };
    let Some(profile) = &state.profile else { return result };
    let mut cash = calendar.cash;
    if let Some(low) = calendar.low
        && low < profile.floor
    {
        result.problem(
            true,
            format!(
                "{} below the cash minimum on {}.",
                euros(profile.floor - low),
                calendar.low_date
            ),
        );
    }
    let cards: Vec<_> = state.cards.iter().filter(|c| c.rule.status == Stage::Active).collect();
    let mut credited: Vec<_> = cards.iter().map(|g| g.actual).collect();
    let dates: Vec<_> = cards
        .iter()
        .map(|card| {
            let r = &card.rule;
            let desired = if let Strategy::Recover { before, .. } = strategy {
                before.goal(r.id).and_then(|goal| goal.funded.as_deref())
            } else {
                None
            };
            r.deadline.as_deref().or(desired)
        })
        .collect();
    let mut order: Vec<_> = (0..cards.len()).collect();
    match strategy {
        Strategy::Recover { trip, .. } => order.sort_by_key(|&i| {
            (
                Some(cards[i].rule.id) != trip,
                !cards[i].rule.fixed,
                dates[i].unwrap_or("9999"),
            )
        }),
        Strategy::Ranked => order.sort_by_key(|&i| !cards[i].rule.fixed),
        Strategy::Spare(id) => order.sort_by_key(|&i| cards[i].rule.id == id),
        Strategy::Agreed => (),
    }
    let single_deadline = cards.iter().filter(|c| c.rule.fixed).count() == 1;
    let mut outcomes: Vec<_> = cards
        .iter()
        .map(|c| Outcome {
            id: c.rule.id,
            next: 0,
            funded: c.rule.target.filter(|t| c.actual >= *t).map(|_| state.today.clone()),
            remaining: 0,
            due_gap: 0,
            deposit_gap: 0,
        })
        .collect();
    let cycles = &calendar.cycles;
    for (p, cycle) in cycles.iter().enumerate() {
        let mut free = cycle.capacity;
        let mut amounts = vec![0; cards.len()];
        let mut limits = vec![0; cards.len()];
        for (i, c) in cards.iter().enumerate() {
            let r = &c.rule;
            if c.confirmed.is_some() && cycle.pay[..7] == state.today[..7] {
                continue;
            }
            if let Some(id) = r.after
                && !outcomes.iter().any(|o| o.id == id && o.funded.is_some())
            {
                continue;
            }
            let remaining = r.target.map_or(r.monthly, |target| (target - credited[i]).max(0));
            limits[i] = remaining.min(r.cap.unwrap_or(MAX_AMOUNT));
            amounts[i] = r.minimum.min(limits[i]);
            free -= amounts[i];
        }
        let spare = match strategy {
            Strategy::Spare(_) => 0,
            _ => profile
                .cushion_exceptions
                .get(&cycle.pay[..7])
                .copied()
                .unwrap_or(profile.cushion),
        };
        for &i in &order {
            let c = cards[i];
            let r = &c.rule;
            let agreed = c.overrides.get(&cycle.pay[..7]).copied().unwrap_or(r.monthly);
            let desired = match strategy {
                Strategy::Spare(id) if r.id == id => limits[i],
                Strategy::Agreed | Strategy::Spare(_) => agreed,
                Strategy::Ranked if !r.fixed => limits[i],
                Strategy::Ranked => {
                    let rate = required(r, credited[i], &cycles[p..], dates[i]);
                    let n = through(&cycles[p..], dates[i].unwrap_or_default());
                    if single_deadline && n > 1 && r.deposit.is_none() {
                        // Reserve the final instalment first. Split the rest evenly so earlier
                        // paydays can still favour the goal the couple moved to the top.
                        let protected: i64 = cards
                            .iter()
                            .filter(|other| other.rule.id != r.id)
                            .map(|other| other.rule.minimum)
                            .sum();
                        let final_room = (cycles[p + n - 1].capacity - protected - spare).clamp(0, limits[i]);
                        installment(r.target.unwrap_or_default() - credited[i] - final_room, n - 1)
                    } else {
                        rate
                    }
                }
                Strategy::Recover { .. } => max(r.monthly, required(r, credited[i], &cycles[p..], dates[i])),
            };
            let mut add = (desired.min(limits[i]) - amounts[i]).max(0);
            if !matches!(strategy, Strategy::Agreed) && !matches!(strategy, Strategy::Spare(id) if r.id != id) {
                add = add.min((free - spare).max(0));
                if let Some(balance) = cash {
                    let already_planned = cycle.capacity - free;
                    let headroom = balance + cycle.lowest_change - profile.floor - already_planned;
                    add = add.min(headroom.max(0));
                }
            }
            free -= add;
            amounts[i] += add;
        }
        if free < spare {
            result.problem(
                true,
                format!(
                    "{} short on {} after bills, savings and the monthly cushion.",
                    euros(spare - free),
                    cycle.pay
                ),
            );
        }
        if let Some(balance) = &mut cash {
            let low = *balance + cycle.lowest_change - (cycle.capacity - free);
            *balance += free;
            if result.low.is_none_or(|previous| low < previous) {
                result.low = Some(low);
                result.low_date.clone_from(&cycle.low_date);
            }
            if low < profile.floor {
                result.problem(
                    true,
                    format!(
                        "{} below the cash minimum on {}.",
                        euros(profile.floor - low),
                        cycle.low_date
                    ),
                );
            }
        }
        let mut row = Payday {
            date: cycle.pay.clone(),
            capacity: cycle.capacity,
            amounts: BTreeMap::new(),
            free,
            cushion: spare,
        };
        for (i, card) in cards.iter().enumerate() {
            credited[i] += amounts[i];
            row.amounts.insert(card.rule.id, amounts[i]);
            if p == 0 {
                outcomes[i].next = amounts[i];
            }
            if card.rule.target.is_some_and(|t| credited[i] >= t) && outcomes[i].funded.is_none() {
                outcomes[i].funded = Some(cycle.pay.clone());
            }
        }
        result.schedule.push(row);
    }
    let mut risks = vec![];
    if let Some(last) = cycles.last() {
        for (i, c) in cards.iter().enumerate() {
            let r = &c.rule;
            let o = &mut outcomes[i];
            o.remaining = r.target.map_or(0, |t| (t - credited[i]).max(0));
            for (deposit, amount, deadline) in [(true, r.deposit, &r.deposit_by), (false, r.target, &r.deadline)] {
                let (Some(amount), Some(date)) = (amount, deadline) else {
                    continue;
                };
                let n = through(cycles, date);
                let covered = c.actual + result.schedule[..n].iter().map(|pay| pay.amounts[&r.id]).sum::<i64>();
                let gap = (amount - covered).max(0);
                if deposit {
                    o.deposit_gap = gap
                } else {
                    o.due_gap = gap
                }
                if gap > 0 {
                    let why = if n == 0 {
                        format!(
                            "{} · {} short for the {} on {}. The next payday on {} is too late. Check current savings or ask for a later date.",
                            r.name,
                            euros(gap),
                            if deposit { "deposit" } else { "target" },
                            date,
                            cycles[0].pay
                        )
                    } else if date > &last.pay {
                        format!(
                            "{} still needs {} at the forecast horizon, {}.",
                            r.name,
                            euros(gap),
                            last.pay
                        )
                    } else {
                        format!(
                            "{} · {} short for the {} on {}.",
                            r.name,
                            euros(gap),
                            if deposit { "deposit" } else { "target" },
                            date
                        )
                    };
                    risks.push((date, deposit || r.fixed, why));
                }
            }
        }
    }
    risks.sort_by_key(|p| p.0);
    for (_, hard, issue) in risks {
        result.problem(hard, issue);
    }
    result.goals = outcomes;
    result
}

pub fn baseline(state: &Snapshot) -> Check<Forecast> {
    Ok(schedule(state, &calendar(state)?, Strategy::Agreed))
}

/// Trial extra debits against today's actual balance, including any spending since setup.
/// Do not reapply the opening balance as a profile edit would.
pub(super) fn payments(state: &Snapshot, bills: &[Bill], less_spending: i64) -> Check<Forecast> {
    let mut trial = state.clone();
    let p = trial.profile.as_mut().ok_or("Check the household figures first.")?;
    let end = add_months(day(p.next_pay.as_deref().ok_or("Confirm the next payday.")?)?, HORIZON)?;
    if bills.is_empty() || bills.len() > 24 || !money(less_spending) || p.essentials < less_spending {
        return Err("Check the payment terms.".into());
    }
    for bill in bills {
        if !price(bill.amount) || bill.date < state.today || day(&bill.date)? >= end {
            return Err("Check each amount and due date within the forecast.".into());
        }
    }
    p.essentials -= less_spending;
    p.bills.extend_from_slice(bills);
    baseline(&trial)
}

pub fn purchase(state: &Snapshot, amount: i64) -> Check<Purchase> {
    if !price(amount) {
        return Err("Enter a positive price in euros.".into());
    }
    let current = baseline(state)?;
    let left = state.available().map(|limit| limit - amount);
    let low = current.low.map(|v| v - amount);
    let headroom = low.zip(state.profile.as_ref()).map(|(low, p)| low - p.floor);
    let maximum = state
        .available()
        .zip(headroom)
        .map(|(limit, room)| limit.min(room + amount).max(0));
    let mut fits = maximum.map(|v| amount <= v);
    let message = if let Some(detail) = &current.missing {
        fits = None;
        detail.clone()
    } else if left.is_none() {
        fits = None;
        "Confirm a monthly spending limit first.".to_string()
    } else if let Some(detail) = &current.blocked {
        fits = Some(false);
        format!("Wait. {detail}")
    } else if let Some(gap) = headroom.filter(|v| *v < 0) {
        format!(
            "Wait. {} below the cash minimum on {}. Recheck after payday.",
            euros(gap),
            current.low_date
        )
    } else if let Some(gap) = left.filter(|v| *v < 0) {
        format!("Wait. That exceeds this month’s budget by {}.", euros(gap))
    } else if let Some(warning) = current.warning.as_deref() {
        format!("This purchase fits. The existing plan is already at risk. {warning}")
    } else {
        "Fits on the figures logged. Agreed savings dates hold.".to_string()
    };
    Ok(Purchase {
        amount,
        left,
        low,
        low_date: current.low_date,
        headroom,
        maximum: maximum.filter(|_| fits.is_some() && current.blocked.is_none()),
        fits,
        at_risk: current.warning.is_some(),
        message,
    })
}

pub(super) fn highest(mut lo: i64, mut hi: i64, mut feasible: impl FnMut(i64) -> bool) -> Option<i64> {
    let mut found = None;
    while lo <= hi {
        let mid = lo + (hi - lo) / 2;
        if feasible(mid) {
            found = Some(mid);
            lo = mid + 1;
        } else {
            hi = mid - 1;
        }
    }
    found
}

/// Test an upper bound without inventing a quote. Use the same allocation rules as a priced trip.
pub fn holiday_ceiling(state: &Snapshot, rule: &Rule, cushion: Option<i64>) -> Check<Option<i64>> {
    let before = baseline(state)?;
    if let Some(reason) = &before.missing {
        return Err(reason.clone());
    }
    let mut candidate = rule.clone();
    candidate.target = Some(MAX_AMOUNT);
    let mut next = state.amended(&Edit::Holiday {
        rule: candidate,
        cushion,
    })?;
    let calendar = calendar(&next)?;
    let i = next
        .cards
        .iter()
        .position(|c| c.rule.id == rule.id)
        .ok_or("Choose a holiday.")?;
    let from = rule.deposit.unwrap_or(1).max(next.cards[i].actual);
    Ok(highest(from, MAX_AMOUNT, |price| {
        next.cards[i].rule.target = Some(price);
        schedule(
            &next,
            &calendar,
            Strategy::Recover {
                trip: Some(rule.id),
                before: &before,
            },
        )
        .on_time(&before, rule.id)
    }))
}

pub fn compare(state: &Snapshot, edit: &Edit) -> Check<Comparison> {
    let before = baseline(state)?;
    let mut next = state.amended(edit)?;
    let calendar = calendar(&next)?;
    let strategy = match edit {
        Edit::Order { .. } => Strategy::Ranked,
        Edit::Replan => Strategy::Recover {
            trip: None,
            before: &before,
        },
        Edit::Holiday { rule, .. } => Strategy::Recover {
            trip: Some(rule.id),
            before: &before,
        },
        _ => Strategy::Agreed,
    };
    let mut after = schedule(&next, &calendar, strategy);
    let mut unchanged_trip = None;
    let mut suggested_price = None;
    let mut suggested_cushion = None;
    if let Edit::Holiday { rule, .. } = edit {
        let id = rule.id;
        let price = rule.target.ok_or("Give the total price.")?;
        let i = next.cards.iter().position(|c| c.rule.id == id).ok_or("Unknown goal.")?;
        unchanged_trip = schedule(&next, &calendar, Strategy::Spare(id)).goal(id).cloned();
        if after.missing.is_none() && !after.on_time(&before, id) {
            let from = rule.deposit.unwrap_or(1).max(next.cards[i].actual);
            suggested_price = highest(from, price - 1, |v| {
                next.cards[i].rule.target = Some(v);
                schedule(&next, &calendar, strategy).on_time(&before, id)
            });
            next.cards[i].rule.target = Some(price);
            let spare = next.profile.as_ref().map_or(0, |p| p.cushion);
            if let Some(p) = next.profile.as_mut() {
                p.cushion_exceptions.clear();
            }
            suggested_cushion = highest(0, spare - 1, |v| {
                if let Some(p) = next.profile.as_mut() {
                    p.cushion = v;
                }
                schedule(&next, &calendar, strategy).on_time(&before, id)
            });
        }
        // Keep the usual cushion on paydays that do not need a temporary reduction.
        if let Edit::Holiday { cushion: Some(_), .. } = edit
            && let Some(p) = &state.profile
        {
            for row in &mut after.schedule {
                if row.free >= p.cushion {
                    row.cushion = row.cushion.max(p.cushion);
                }
            }
        }
    }
    if matches!(edit, Edit::Order { .. } | Edit::Replan) && after.goals.is_empty() {
        after.blocked = Some("Activate a goal to plan its contributions.".into());
    }
    if matches!(edit, Edit::Hold { .. }) && next.pending > 0 {
        after.blocked = Some("Check pending receipts before reserving money.".into());
    }
    // Recording a starting position or releasing a hold is useful even if the existing plan is short.
    let allowed = matches!(edit, Edit::Setup { .. } | Edit::Release { .. })
        || (after.blocked.is_none() && after.missing.is_none());
    Ok(Comparison {
        before,
        after,
        cards: next.cards,
        unchanged_trip,
        suggested_price,
        suggested_cushion,
        allowed,
    })
}
