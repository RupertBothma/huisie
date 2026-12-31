//! Shared household facts, projections and proposed changes. Money is always in euro cents.
pub(crate) mod assistant;
pub(crate) mod board;
pub mod chat;
pub(crate) mod demo;
mod entries;
pub mod forecast;
mod ledger;
pub(super) mod payday;
use entries::Entry;
mod review;

use super::{Scope, amsterdam_now, budget, decisions, domain_now, goals, turn, wall_now};
use laravel::db;

fn unavailable() -> laravel::Error {
    laravel::Error::msg("Household plan unavailable")
}

pub(super) use review::Impact;

use super::intake::{euros, valid_date};
use laravel::time::{ToSpan, civil::Date};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

const HORIZON: i64 = 60;
pub(super) const MAX_AMOUNT: i64 = 10_000_000_000;
const MAX_GOALS: usize = 40;
type Check<T> = Result<T, String>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Frequency {
    Once,
    Monthly,
    Yearly,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Bill {
    pub name: String,
    pub date: String,
    pub amount: i64,
    pub repeat: Frequency,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Income {
    pub name: String,
    pub date: String,
    pub amount: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    pub as_of: String,
    pub balance: Option<i64>,
    pub next_pay: Option<String>,
    pub check_time: Option<String>,
    pub income: i64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub incomes: Vec<Income>,
    pub essentials: i64,
    pub floor: i64,
    pub cushion: i64,
    #[serde(default)]
    pub cushion_exceptions: BTreeMap<String, i64>,
    pub limit: Option<i64>,
    pub spent: i64,
    pub bills: Vec<Bill>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    #[default]
    Idea,
    Active,
    Paused,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    pub id: i64,
    pub name: String,
    pub status: Stage,
    pub target: Option<i64>,
    pub deadline: Option<String>,
    pub fixed: bool,
    pub monthly: i64,
    pub minimum: i64,
    pub cap: Option<i64>,
    pub after: Option<i64>,
    pub deposit: Option<i64>,
    pub deposit_by: Option<String>,
    pub travel_start: Option<String>,
    pub travel_end: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Card {
    pub rule: Rule,
    /// Confirmed contributions include the portion already used to pay a supplier.
    pub actual: i64,
    pub paid: i64,
    /// A reported amount replaces this month’s projected contribution. Zero means skipped.
    pub confirmed: Option<i64>,
    pub overrides: BTreeMap<String, i64>,
    pub task: Option<String>,
    pub owner: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Snapshot {
    pub today: String,
    pub profile: Option<Profile>,
    pub cash: Option<i64>,
    pub spent: i64,
    pub held: i64,
    pub grocery_held: i64,
    pub pending: i64,
    pub cards: Vec<Card>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Edit {
    Setup { profile: Profile },
    Fund { rule: Rule },
    Order { ids: Vec<i64> },
    Holiday { rule: Rule, cushion: Option<i64> },
    Hold { name: String, amount: i64 },
    Release { reservation: i64, amount: i64 },
    Replan,
}

fn name_ok(name: &str) -> bool {
    !name.is_empty() && name == name.trim() && name.chars().count() <= 80 && !name.contains(char::is_control)
}

fn money(v: i64) -> bool {
    (0..=MAX_AMOUNT).contains(&v)
}

fn price(v: i64) -> bool {
    v > 0 && money(v)
}

fn day(s: &str) -> Check<Date> {
    s.parse::<Date>()
        .ok()
        .filter(|d| d.to_string() == s && (1900..=9900).contains(&d.year()))
        .ok_or_else(|| "Enter a valid calendar date.".to_string())
}

impl Profile {
    fn check(&self, today: &str) -> Check<()> {
        if self.as_of != today || !valid_date(today) {
            return Err("Confirm today’s balance and the current month’s spending.".into());
        }
        if ![self.income, self.essentials, self.floor, self.cushion, self.spent]
            .into_iter()
            .all(money)
            || self.balance.is_some_and(|v| !(-MAX_AMOUNT..=MAX_AMOUNT).contains(&v))
            || self.limit.is_some_and(|v| !money(v))
        {
            return Err("Check the amounts in the household snapshot.".into());
        }
        if self.check_time.as_deref().is_some_and(|time| {
            !super::intake::valid_time(time) || !("07:00".."22:00").contains(&time) || self.next_pay.is_none()
        }) {
            return Err("Choose a payday and a check-in time between 07:00 and 21:59 in Amsterdam.".into());
        }
        if let Some(pay) = &self.next_pay {
            if day(pay)? < day(today)? || !price(self.income) {
                return Err("Enter the next expected payday and your net monthly pay.".into());
            }
        } else if self.income > 0 {
            return Err("When is the next payday?".into());
        }
        if self.incomes.len() > 8 || (!self.incomes.is_empty() && self.next_pay.is_none()) {
            return Err("Set a monthly funding payday and up to eight additional incomes.".into());
        }
        for pay in &self.incomes {
            if !name_ok(&pay.name) || !price(pay.amount) || day(&pay.date)? < day(today)? {
                return Err("Enter a name, positive amount and next unpaid date for each income.".into());
            }
        }
        if self.income + self.incomes.iter().map(|p| p.amount).sum::<i64>() > MAX_AMOUNT {
            return Err("Check total monthly income.".into());
        }
        if self.bills.len() > 80 {
            return Err("Enter at most 80 scheduled bills.".into());
        }
        for b in &self.bills {
            if !name_ok(&b.name) || !price(b.amount) || day(&b.date)? < day(today)? {
                return Err("Include a name, positive amount and next due date for each unpaid bill.".into());
            }
        }
        Ok(())
    }
}

impl Rule {
    fn check(&self, today: &str) -> Check<()> {
        if self.id < 0
            || !name_ok(&self.name)
            || self.status == Stage::Idea
            || self.target.is_some_and(|v| !price(v))
            || !money(self.monthly)
            || self.minimum < 0
            || self.minimum > self.monthly
            || self.cap.is_some_and(|v| !price(v) || v < self.monthly)
        {
            return Err("Check the goal name, target and amounts. Use minimum ≤ monthly ≤ cap.".into());
        }
        if self.status == Stage::Paused && self.minimum > 0 {
            return Err("Review the protected contribution together before pausing this goal.".into());
        }
        if self.status == Stage::Active && self.target.is_none() && self.monthly == 0 {
            return Err("Enter a target or a monthly contribution for an ongoing goal.".into());
        }
        if self.fixed && (self.deadline.is_none() || self.target.is_none()) {
            return Err("A fixed date needs a target and a payment deadline.".into());
        }
        if let Some(end) = &self.deadline {
            day(end)?;
        }
        match (&self.deposit, &self.deposit_by, &self.deadline) {
            (None, None, _) => (),
            (Some(cents), Some(due), Some(end))
                if price(*cents) && self.target.is_some_and(|v| v >= *cents) && day(due)? <= day(end)? => {}
            _ => return Err("Check the deposit, its due date and the final amount and date.".into()),
        }
        match (&self.travel_start, &self.travel_end) {
            (None, None) => (),
            (Some(from), Some(to))
                if day(from)? <= day(to)?
                    && day(from)? >= day(today)?
                    && self.deadline.as_ref().is_none_or(|d| d <= from) => {}
            _ => return Err("Check travel dates and when the balance must be paid.".into()),
        }
        Ok(())
    }
}

impl Snapshot {
    pub fn available(&self) -> Option<i64> {
        Some(self.profile.as_ref()?.limit? - self.spent - self.held)
    }

    fn set_rule(&mut self, rule: Rule) -> Check<()> {
        rule.check(&self.today)?;
        let name = rule.name.to_lowercase();
        if self
            .cards
            .iter()
            .any(|c| c.rule.id != rule.id && c.rule.name.to_lowercase() == name)
        {
            return Err("Open the existing goal with that name.".into());
        }
        if rule.id == 0 {
            if self.cards.len() >= MAX_GOALS {
                return Err("Finish or review existing goals before adding another.".into());
            }
            self.cards.push(Card {
                rule,
                ..Card::default()
            });
        } else {
            let card = self
                .cards
                .iter_mut()
                .find(|c| c.rule.id == rule.id)
                .ok_or_else(|| "That goal has changed. Open the board again.".to_string())?;
            if rule.status == Stage::Paused && card.rule.minimum > 0 {
                return Err("Agree on changing the protected contribution before pausing.".into());
            }
            if rule.target.is_some_and(|n| n < card.actual) {
                return Err("The goal already has more saved than that target.".into());
            }
            card.rule = rule;
            card.overrides.clear();
        }
        for card in &self.cards {
            let mut cursor = card.rule.after;
            for _ in 0..self.cards.len() {
                let Some(id) = cursor else { break };
                let other = self
                    .cards
                    .iter()
                    .find(|c| c.rule.id == id && id > 0 && c.rule.target.is_some())
                    .ok_or_else(|| "Choose a prerequisite with a target.".to_string())?;
                cursor = other.rule.after;
            }
            if cursor.is_some() {
                return Err("Two goals cannot wait for each other.".into());
            }
        }
        Ok(())
    }

    fn amended(&self, edit: &Edit) -> Check<Self> {
        let mut next = self.clone();
        match edit {
            Edit::Setup { profile } => {
                profile.check(&self.today)?;
                next.profile = Some(profile.clone());
                next.cash = profile.balance;
                next.spent = profile.spent;
            }
            Edit::Fund { rule } => next.set_rule(rule.clone())?,
            Edit::Order { ids } => {
                let active: Vec<_> = next
                    .cards
                    .iter()
                    .filter(|c| c.rule.status == Stage::Active)
                    .map(|c| c.rule.id)
                    .collect();
                if ids.len() != active.len() || !active.iter().all(|id| ids.contains(id)) {
                    return Err("Use each active goal exactly once.".into());
                }
                next.cards
                    .sort_by_key(|c| ids.iter().position(|id| *id == c.rule.id).unwrap_or(ids.len()));
            }
            Edit::Holiday { rule, cushion } => {
                if rule.status != Stage::Active
                    || !rule.fixed
                    || rule.target.is_none()
                    || rule.deadline.is_none()
                    || rule.minimum != 0
                    || rule.monthly != 0
                {
                    return Err("Enter the full trip cost and final payment date.".into());
                }
                if let Some(value) = *cushion {
                    if !money(value) {
                        return Err("Check the monthly cushion.".into());
                    }
                    let profile = next.profile.as_mut().ok_or("Set up the household snapshot first.")?;
                    profile.cushion = value;
                    profile.cushion_exceptions.clear();
                }
                next.set_rule(rule.clone())?;
            }
            Edit::Hold { name, amount } => {
                if !name_ok(name) || !price(*amount) || self.available().is_none_or(|v| v < *amount) {
                    return Err("This reservation needs a purpose and room in the monthly budget.".into());
                }
                next.held += amount;
            }
            Edit::Release { reservation, amount } => {
                if *reservation <= 0 || !price(*amount) || next.held < *amount {
                    return Err("This reservation has changed.".into());
                }
                next.held -= amount;
            }
            Edit::Replan => (),
        }
        Ok(next)
    }
}
