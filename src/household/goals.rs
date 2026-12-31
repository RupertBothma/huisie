mod cards;
use super::{
    Scope, amsterdam_now, budget,
    decisions::{Change, Kind},
    intake::{euros, valid_date},
    telegram,
    turn::DraftRef,
};
pub use cards::{Action, Operation, Reply};
pub(super) use cards::{
    actuals, after_meeting, callback, continuation, continue_inquiry, link, preview, project, resolve,
};
use laravel::{
    Result, db,
    time::{ToSpan, civil::Date},
};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize, db::FromRow)]
pub struct Goal {
    pub id: i64,
    pub name: String,
    pub status: String,
    pub target: Option<i64>,
    pub deadline: Option<String>,
    pub priority: i64,
    pub owner: Option<String>,
    pub next_task: Option<String>,
    pub review_date: Option<String>,
    pub period: String,
    pub actual: i64,
    pub monthly: i64,
    pub base: i64,
    pub protected: i64,
    pub capacity: i64,
    pub revision: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Scenario {
    /// Efteling, Cape Town and the emergency fund in the first month.
    pub monthly: [i64; 3],
    pub allocations: Vec<[i64; 3]>,
    pub cape_town_gap: i64,
    pub projected: i64,
    pub funded_by: Option<String>,
    pub shortfall: i64,
}

fn unavailable() -> laravel::Error {
    laravel::Error::msg("Savings plan unavailable")
}

pub async fn read_goals(scope: &Scope, period: &str) -> Result<Vec<Goal>> {
    if !scope.is_current().await? || telegram::verify_group().await? != Some(scope.access_epoch) {
        return Err(unavailable());
    }
    snapshot(scope, period).await
}

pub(super) async fn snapshot(scope: &Scope, period: &str) -> Result<Vec<Goal>> {
    if !valid_date(&format!("{period}-01")) {
        return Err(unavailable());
    }
    db::query!("SELECT g.id,g.name,coalesce(r.status,g.status) AS status,g.target,g.deadline,
          coalesce(r.priority,g.priority) AS priority,g.owner,g.next_task,g.review_date,
          {period} AS period, coalesce(r.monthly,g.monthly) AS base,g.protected,
          coalesce(o.monthly,CASE WHEN coalesce(r.status,g.status)='active' THEN coalesce(r.monthly,g.monthly) ELSE 0 END) AS monthly,
          coalesce(p.capacity,0) AS capacity,coalesce(p.revision,0) AS revision,
          (SELECT coalesce(sum(d.amount),0) FROM goal_deposits d WHERE d.chat_id=g.chat_id AND d.goal_id=g.id) AS actual
        FROM goals g JOIN household h ON h.chat_id=g.chat_id
        LEFT JOIN goal_plans p ON p.chat_id=g.chat_id
        LEFT JOIN goal_rates r ON r.chat_id=g.chat_id AND r.goal_id=g.id
            AND r.period=(SELECT max(period) FROM goal_rates WHERE chat_id=g.chat_id AND goal_id=g.id AND period<={period})
        LEFT JOIN goal_overrides o ON o.chat_id=g.chat_id AND o.goal_id=g.id AND o.period={period}
        WHERE g.chat_id={scope.chat_id} AND h.access_epoch={scope.access_epoch} AND h.proof_a AND h.proof_b
        ORDER BY priority,g.id")
        .select_as().await
}

fn month(period: &str, offset: i64) -> Result<Date> {
    Ok(format!("{period}-01").parse::<Date>()?.checked_add(offset.months())?)
}

pub(super) fn trip(goals: &[Goal]) -> Result<[&Goal; 3]> {
    let get = |name: &str| {
        goals
            .iter()
            .find(|g| g.status == "active" && g.name.eq_ignore_ascii_case(name))
            .ok_or_else(unavailable)
    };
    Ok([
        get("Efteling")?,
        get("Cape Town")?,
        get("Emergency fund").or_else(|_| get("Emergency"))?,
    ])
}

pub fn simulate(goals: &[Goal], target: i64, months: u8, capacity: i64) -> Result<Scenario> {
    let [holiday, cape, emergency] = trip(goals)?;
    if months == 0
        || target <= 0
        || capacity < 0
        || holiday.actual < 0
        || goals
            .iter()
            .any(|g| g.period != holiday.period || g.protected < 0 || g.monthly < g.protected)
    {
        return Err(unavailable());
    }
    let fixed = goals
        .iter()
        .filter(|g| g.id != holiday.id && g.id != cape.id)
        .try_fold(0i64, |sum, g| sum.checked_add(g.monthly))
        .ok_or_else(unavailable)?;
    let free = capacity
        .checked_sub(fixed)
        .filter(|n| *n >= cape.protected)
        .ok_or_else(unavailable)?;
    let gap = (target - holiday.actual).max(0);
    let count = i64::from(months);
    let mut allocations = Vec::new();
    let mut projected = holiday.actual;
    let mut cape_town_gap = 0i64;
    let mut funded_by = None;
    for offset in 0..count {
        let share = gap / count + i64::from(offset < gap % count);
        let saving = share.min(free - cape.protected);
        if saving < holiday.protected {
            return Err(unavailable());
        }
        let other = free - saving;
        cape_town_gap = cape_town_gap
            .checked_add((cape.base - other).max(0))
            .ok_or_else(unavailable)?;
        allocations.push([saving, other, emergency.monthly]);
        projected += saving;
        if funded_by.is_none() && projected >= target && gap > 0 {
            funded_by = Some(month(&holiday.period, offset)?.last_of_month().to_string());
        }
    }
    Ok(Scenario {
        monthly: allocations[0],
        allocations,
        cape_town_gap,
        projected,
        funded_by,
        shortfall: (target - projected).max(0),
    })
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Funding {
    goal_id: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    new: Option<Box<NewGoal>>,
    pub(super) through: String,
    plan: Plan,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct NewGoal {
    name: String,
    deadline: Option<String>,
    priority: i64,
    owner: Option<String>,
    next_task: Option<String>,
    review_date: Option<String>,
}

impl NewGoal {
    async fn save(&self, scope: &Scope, target: Option<i64>) -> Result<Option<i64>> {
        db::query!("INSERT INTO goals(chat_id,name,target,deadline,priority,owner,next_task,review_date)
                    VALUES({scope.chat_id},{self.name},{target},{self.deadline},{self.priority},{self.owner},{self.next_task},{self.review_date})
                    ON CONFLICT(chat_id,name) DO NOTHING RETURNING id")
            .insert_returning_id().await
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Plan {
    Trip,
    Add,
    Pause,
    Resume,
    Reprioritise(i64),
    Redirect(i64),
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Impact {
    revision: i64,
    capacity: i64,
    inputs: Vec<Goal>,
    scenario: Option<Scenario>,
    rates: Vec<Rate>,
    pub(super) blocked: Option<String>,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Rate {
    id: i64,
    monthly: i64,
    priority: i64,
    status: String,
}

impl Rate {
    fn from_goal(g: &Goal) -> Self {
        Self {
            id: g.id,
            monthly: g.base,
            priority: g.priority,
            status: g.status.clone(),
        }
    }

    fn amount(&self) -> i64 {
        if self.status == "active" { self.monthly } else { 0 }
    }
}

fn period_today() -> Result<String> {
    Ok(amsterdam_now()?.strftime("%Y-%m").to_string())
}

fn shift(period: &str, offset: i64) -> Result<String> {
    Ok(month(period, offset)?.strftime("%Y-%m").to_string())
}

pub(super) fn duration(start: &str, end: &str) -> Result<u8> {
    let a = month(start, 0)?;
    let b = month(end, 0)?;
    let months = (i32::from(b.year()) - i32::from(a.year())) * 12 + i32::from(b.month() - a.month()) + 1;
    u8::try_from(months).ok().filter(|n| *n > 0).ok_or_else(unavailable)
}

impl Funding {
    pub(super) fn editable(&self) -> bool {
        matches!(self.plan, Plan::Trip | Plan::Add)
    }

    pub(super) async fn impact(&self, scope: &Scope, change: &Change) -> Result<Impact> {
        let period = change.period.clone().max(period_today()?);
        let mut inputs = snapshot(scope, &period).await?;
        inputs.retain(|g| {
            g.status != "idea"
                || Some(g.id) == self.goal_id
                || self
                    .new
                    .as_ref()
                    .is_some_and(|new| g.name.eq_ignore_ascii_case(&new.name))
        });
        let settings = db::query!("SELECT revision,capacity FROM goal_plans WHERE chat_id={scope.chat_id}")
            .select_one()
            .await?;
        let mut impact = Impact {
            revision: settings
                .as_ref()
                .map(|r| r.try_get("revision"))
                .transpose()?
                .unwrap_or(0),
            capacity: settings
                .as_ref()
                .map(|r| r.try_get("capacity"))
                .transpose()?
                .unwrap_or(0),
            inputs,
            scenario: None,
            rates: vec![],
            blocked: None,
        };
        let selected = impact.inputs.iter().find(|g| Some(g.id) == self.goal_id);
        let later = db::query!("SELECT 1 FROM goal_rates WHERE chat_id={scope.chat_id} AND period>{period} LIMIT 1")
            .scalar::<i64>()
            .await?
            .is_some();
        let bounded =
            db::query!("SELECT 1 FROM goal_overrides WHERE chat_id={scope.chat_id} AND period>={period} LIMIT 1")
                .scalar::<i64>()
                .await?
                .is_some();
        if db::query!("SELECT 1 FROM financial_profiles WHERE chat_id={scope.chat_id}")
            .scalar::<i64>()
            .await?
            .is_some()
        {
            impact.blocked = Some("Use /board to compare the change with your household plan.".into());
        } else if impact.revision == 0 {
            impact.blocked = Some("There’s no monthly savings capacity on record.".into());
        } else if later || bounded {
            impact.blocked = Some("An approved schedule already covers this period. Review its dates first.".into());
        } else if let Some(new) = &self.new {
            if self.plan != Plan::Add
                || self.goal_id.is_some()
                || impact.inputs.iter().any(|g| g.name.eq_ignore_ascii_case(&new.name))
            {
                impact.blocked = Some("A goal with this name already exists.".into());
            }
        } else if selected.is_none() {
            impact.blocked = Some("The selected goal is no longer available.".into());
        } else if self.plan == Plan::Trip {
            let goal = selected.ok_or_else(unavailable)?;
            let count = duration(&period, &self.through)?;
            match simulate(&impact.inputs, change.amount, count, goal.capacity) {
                Ok(plan) if change.amount > goal.actual && trip(&impact.inputs)?[0].id == goal.id => {
                    if plan.shortfall > 0 {
                        impact.blocked = Some(format!("{} shortfall.", euros(plan.shortfall)));
                    }
                    impact.scenario = Some(plan);
                }
                Ok(_) => impact.blocked = Some("The target is already funded by actual deposits.".into()),
                Err(_) => impact.blocked = Some("I can’t fit this trip around the protected savings.".into()),
            }
        } else if let Some(goal) = selected {
            if goal.protected > 0 {
                impact.blocked = Some(format!("{} is protected.", goal.name));
                return Ok(impact);
            }
            let mut rate = Rate::from_goal(goal);
            match self.plan {
                Plan::Add if goal.status == "idea" => {
                    rate.monthly = change.amount;
                    rate.status = "active".into();
                }
                Plan::Pause if goal.status == "active" => rate.status = "paused".into(),
                Plan::Resume if goal.status == "paused" => rate.status = "active".into(),
                Plan::Reprioritise(priority) if priority > 0 && goal.status != "idea" => rate.priority = priority,
                Plan::Redirect(to)
                    if goal.status == "active"
                        && goal.base == change.amount
                        && goal.target.is_some_and(|target| goal.actual >= target)
                        && to != goal.id =>
                {
                    if let Some(other) = impact
                        .inputs
                        .iter()
                        .find(|g| g.id == to && g.status == "active" && g.protected == 0)
                        && let Some(monthly) = other.base.checked_add(change.amount)
                    {
                        let mut destination = Rate::from_goal(other);
                        destination.monthly = monthly;
                        impact.rates.push(destination);
                        rate.status = "paused".into();
                    } else {
                        impact.blocked = Some("That destination is no longer available.".into());
                    }
                }
                _ => impact.blocked = Some("This change no longer fits the current schedule.".into()),
            }
            impact.rates.push(rate);
        }
        if self.plan != Plan::Trip && impact.blocked.is_none() {
            let extra = if self.new.is_some() { change.amount } else { 0 };
            let total = impact.inputs.iter().map(|g| i128::from(impact.after(g))).sum::<i128>() + i128::from(extra);
            if total > i128::from(impact.capacity) {
                let gap = total - i128::from(impact.capacity);
                impact.blocked = Some(format!(
                    "{} monthly shortfall. Protect the fixed contributions first.",
                    euros(i64::try_from(gap).unwrap_or(i64::MAX))
                ));
            }
        }
        Ok(impact)
    }
}

fn ranges(period: &str, months: u8) -> Result<String> {
    let first = month(period, 0)?;
    if months == 1 {
        return budget::month(period);
    }
    let last = month(period, i64::from(months) - 1)?;
    let start = if first.year() == last.year() { "%B" } else { "%B %Y" };
    Ok(format!("{}–{}", first.strftime(start), last.strftime("%B %Y")))
}

fn trip_description(goals: &[Goal], plan: &Scenario) -> Result<String> {
    let [holiday, cape, emergency] = trip(goals)?;
    let count = plan.allocations.len() as u8;
    let resume = month(&holiday.period, i64::from(count))?;
    let mut text = format!(
        "{} trip · {} · {} projected",
        resume.strftime("%B"),
        ranges(&holiday.period, count)?,
        euros(plan.projected)
    );
    if let Some(day) = &plan.funded_by {
        text.push_str(&format!(" by {}.", day.parse::<Date>()?.strftime("%-d %B %Y")));
    }
    if plan.shortfall > 0 {
        text.push_str(&format!(" · {} shortfall.", euros(plan.shortfall)));
    }
    let [save, other, fixed] = plan.monthly;
    if plan.allocations.iter().all(|row| *row == plan.monthly) {
        text.push_str(&format!(
            "\n{} {} · {} {} · {} {} per month.",
            holiday.name,
            euros(save),
            cape.name,
            euros(other),
            emergency.name,
            euros(fixed)
        ));
        if other < cape.base {
            text.push_str(&format!(
                " {} savings slow by {} per month ({} total) to fund {}. Back to {} in {}.",
                cape.name,
                euros(cape.base - other),
                euros(plan.cape_town_gap),
                holiday.name,
                euros(cape.base),
                resume.strftime("%B %Y")
            ));
        } else if other == cape.base {
            text.push_str(&format!(" {} stays on schedule.", cape.name));
        }
    } else {
        for (i, [a, b, c]) in plan.allocations.iter().enumerate() {
            text.push_str(&format!(
                "\n{} · {} {} · {} {} · {} {}",
                month(&holiday.period, i as i64)?.strftime("%B"),
                holiday.name,
                euros(*a),
                cape.name,
                euros(*b),
                emergency.name,
                euros(*c)
            ));
        }
        text.push_str(&format!(
            "\n{} gap {}. Back to {} in {}.",
            cape.name,
            euros(plan.cape_town_gap),
            euros(cape.base),
            resume.strftime("%B %Y")
        ));
    }
    Ok(text)
}

impl Impact {
    fn after(&self, goal: &Goal) -> i64 {
        self.rates
            .iter()
            .find(|rate| rate.id == goal.id)
            .map_or(goal.monthly, Rate::amount)
    }

    pub(super) fn describe(&self, change: &Change, names: Option<&super::PartnerNames>) -> Result<String> {
        let mut text = format!("{} · {} monthly capacity", change.purpose, euros(self.capacity));
        if let Some(plan) = &self.scenario {
            let [holiday, ..] = trip(&self.inputs)?;
            text.push_str(&format!("\n{} actual deposits · {} target\n{}\nAssumes all planned deposits are made. The emergency allocation stays fixed.",
                euros(holiday.actual),euros(change.amount),trip_description(&self.inputs,plan)?));
        } else {
            text.push_str(&format!("\nFrom {}", budget::month(&change.period)?));
            if let Kind::Allocation(funding) = &change.kind
                && let Some(new) = &funding.new
            {
                text.push_str(&format!(
                    "\n{} · new → active · {} monthly\n{}",
                    new.name,
                    euros(change.amount),
                    cards::metadata(
                        None,
                        new.deadline.as_deref(),
                        new.priority,
                        new.owner.as_deref().map(|role| names.map_or(role, |n| n.label(role))),
                        new.next_task.as_deref(),
                        new.review_date.as_deref()
                    )
                ));
            }
            for goal in &self.inputs {
                let fixed = if goal.protected > 0 { " protected" } else { "" };
                text.push_str(&format!(
                    "\n{} · {} → {}{fixed}",
                    goal.name,
                    euros(goal.monthly),
                    euros(self.after(goal))
                ));
                if let Some(rate) = self.rates.iter().find(|rate| rate.id == goal.id) {
                    if rate.status != goal.status {
                        text.push_str(&format!(" · {} → {}", goal.status, rate.status));
                    }
                    if rate.priority != goal.priority {
                        text.push_str(&format!(" · priority {} → {}", goal.priority, rate.priority));
                    }
                }
            }
        }
        if let Some(reason) = &self.blocked {
            text.push_str(&format!("\n{reason}"));
        }
        Ok(text)
    }

    pub(super) async fn apply(&self, scope: &Scope, target: DraftRef, change: &Change) -> Result<()> {
        let advanced = db::query!(
            "UPDATE goal_plans SET revision=revision+1 WHERE chat_id={scope.chat_id}
           AND revision={self.revision} AND capacity={self.capacity}"
        )
        .update()
        .await?;
        if advanced != 1 || self.blocked.is_some() {
            return Err(unavailable());
        }
        if let Some(plan) = &self.scenario {
            let [holiday, cape, ..] = trip(&self.inputs)?;
            let deadline = month(&change.period, plan.allocations.len() as i64 - 1)?
                .last_of_month()
                .to_string();
            db::query!("UPDATE goals SET target={change.amount},deadline={deadline} WHERE chat_id={scope.chat_id} AND id={holiday.id}").update().await?;
            for (offset, [a, b, _]) in plan.allocations.iter().enumerate() {
                let period = shift(&change.period, offset as i64)?;
                db::query!("INSERT INTO goal_overrides(chat_id,goal_id,period,monthly,proposal_id)
                    VALUES({scope.chat_id},{holiday.id},{period},{a},{target.id}),({scope.chat_id},{cape.id},{period},{b},{target.id})").insert().await?;
            }
        }
        let mut added = None;
        if let Kind::Allocation(funding) = &change.kind
            && let Some(new) = &funding.new
        {
            let id = new.save(scope, None).await?.ok_or_else(unavailable)?;
            added = Some(Rate {
                id,
                monthly: change.amount,
                priority: new.priority,
                status: "active".into(),
            });
        }
        for rate in self.rates.iter().chain(added.iter()) {
            db::query!("INSERT INTO goal_rates(chat_id,goal_id,period,monthly,priority,status,proposal_id)
                VALUES({scope.chat_id},{rate.id},{change.period},{rate.monthly},{rate.priority},{rate.status},{target.id})
                ON CONFLICT(chat_id,goal_id,period) DO UPDATE SET monthly=excluded.monthly,priority=excluded.priority,
                    status=excluded.status,proposal_id=excluded.proposal_id").insert().await?;
        }
        Ok(())
    }
}
