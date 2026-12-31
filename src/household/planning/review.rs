use super::forecast::Comparison;
use super::*;
use laravel::Result;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Impact {
    pub basis: String,
    pub message: String,
    pub allowed: bool,
    pub board_only: bool,
}

fn signed(amount: i64) -> String {
    if amount < 0 {
        format!("−{}", euros(amount))
    } else {
        euros(amount)
    }
}

impl Edit {
    pub(in crate::household) fn expires_today(&self, today: &str) -> bool {
        match self {
            Edit::Setup { .. } => true,
            Edit::Holiday { rule, .. } | Edit::Fund { rule } => {
                rule.deposit_by.as_deref() == Some(today) || (rule.fixed && rule.deadline.as_deref() == Some(today))
            }
            _ => false,
        }
    }

    pub(super) fn title(&self) -> String {
        match self {
            Edit::Setup { .. } => "Set the shared financial picture".into(),
            Edit::Order { .. } => "Change the funding order".into(),
            Edit::Fund { rule } => format!(
                "{} · {}",
                match rule.status {
                    Stage::Paused => "Pause",
                    _ => "Fund",
                },
                rule.name
            ),
            Edit::Holiday { rule, .. } => format!("{} · holiday", rule.name),
            Edit::Replan => "Replan from confirmed savings".into(),
            Edit::Hold { name, .. } => format!("Set aside money for {name}"),
            Edit::Release { .. } => "Release unused spending money".into(),
        }
    }

    pub(in crate::household) fn change(&self, today: &str) -> decisions::Change {
        decisions::Change {
            period: today[..7].to_string(),
            purpose: self.title(),
            origin: decisions::Origin::Explicit,
            amount: match self {
                Edit::Fund { rule } | Edit::Holiday { rule, .. } => rule.target.unwrap_or(rule.monthly),
                Edit::Hold { amount, .. } | Edit::Release { amount, .. } => *amount,
                _ => 0,
            },
            kind: decisions::Kind::Household(Box::new(self.clone())),
        }
    }

    fn detail(&self, state: &Snapshot, trial: &Comparison) -> String {
        let mut lines = vec![self.title()];
        match self {
            Edit::Setup { profile: p } => {
                lines.push(format!(
                    "As of {} · cash {} · net pay {} on {} each month · regular costs {}",
                    p.as_of,
                    p.balance.map_or("unknown".into(), signed),
                    euros(p.income),
                    p.next_pay.as_deref().unwrap_or("unknown"),
                    euros(p.essentials)
                ));
                lines.push(format!(
                    "Cash minimum {} · leave {} free · spending limit {} · spent {}",
                    euros(p.floor),
                    euros(p.cushion),
                    p.limit.map_or("unset".into(), euros),
                    euros(p.spent)
                ));
                lines.push(p.check_time.as_ref().map_or_else(
                    || "Payday check-in off".into(),
                    |time| format!("One payday check-in at {time} Amsterdam if both opt in on /notifications"),
                ));
                for pay in &p.incomes {
                    lines.push(format!(
                        "Additional net income · {} · {} on {} each month",
                        pay.name,
                        euros(pay.amount),
                        pay.date
                    ));
                }
                for b in &p.bills {
                    lines.push(format!(
                        "{} · {} on {} · {:?}",
                        b.name,
                        euros(b.amount),
                        b.date,
                        b.repeat
                    ));
                }
            }
            Edit::Hold { amount, .. } | Edit::Release { amount, .. } => {
                let delta = if matches!(self, Edit::Release { .. }) {
                    *amount
                } else {
                    -*amount
                };
                lines.push(format!(
                    "{} · {} left this month",
                    euros(*amount),
                    signed(state.available().unwrap_or(0) + delta)
                ));
            }
            Edit::Fund { rule: r } | Edit::Holiday { rule: r, .. } => {
                if let Some(target) = r.target {
                    lines.push(format!(
                        "{} target · {}{}",
                        euros(target),
                        r.deadline.as_deref().unwrap_or("no deadline"),
                        if r.fixed { " fixed" } else { "" }
                    ));
                }
                if let (Some(amount), Some(date)) = (r.deposit, &r.deposit_by) {
                    lines.push(format!("{} deposit by {date} · included in total", euros(amount)));
                }
                if let (Some(start), Some(end)) = (&r.travel_start, &r.travel_end) {
                    lines.push(format!("Travel {start} to {end} · dates and booking separate"));
                }
                if let Edit::Holiday {
                    cushion: Some(spare), ..
                } = self
                {
                    if let Some(p) = &state.profile
                        && *spare < p.cushion
                    {
                        lines.push(format!(
                            "Use {} only when needed on the paydays below. Otherwise protect {}.",
                            euros(*spare),
                            euros(p.cushion)
                        ));
                    } else {
                        lines.push(format!("Set the monthly cushion to {}.", euros(*spare)));
                    }
                }
                if matches!(self, Edit::Fund { .. }) {
                    lines.push(format!(
                        "Monthly {} · minimum {} · cap {}",
                        euros(r.monthly),
                        euros(r.minimum),
                        r.cap.map_or("none".into(), euros)
                    ));
                }
                if let Some(goal) = state.cards.iter().find(|c| Some(c.rule.id) == r.after) {
                    lines.push(format!("Starts after {}", goal.rule.name));
                }
            }
            Edit::Order { .. } => lines.push(
                trial
                    .cards
                    .iter()
                    .filter(|c| c.rule.status == Stage::Active)
                    .map(|c| c.rule.name.as_str())
                    .collect::<Vec<_>>()
                    .join(" → "),
            ),
            Edit::Replan => (),
        }
        if !matches!(self, Edit::Hold { .. } | Edit::Release { .. }) {
            lines.extend(summary(trial));
        }
        for detail in [&trial.after.missing, &trial.after.blocked, &trial.after.warning]
            .into_iter()
            .flatten()
        {
            lines.push(detail.clone());
        }
        lines.join("\n")
    }

    pub(in crate::household) async fn impact(&self, scope: &Scope) -> Result<Impact> {
        let ledger = ledger::read(scope).await?;
        let trial = ledger.trial(self);
        let (allowed, message) = match trial {
            Ok(trial) => (trial.allowed, self.detail(&ledger.state, &trial)),
            Err(reason) => (false, format!("{} · {reason}", self.title())),
        };
        let message = if let (Some(time), Some(person)) = (ledger.checked_at, ledger.checked_by) {
            let when = super::super::calendar::local(time)?.strftime("%Y-%m-%d %H:%M");
            format!("{message}\nLast check · {person} · {when} Amsterdam")
        } else {
            message
        };
        Ok(Impact {
            basis: ledger.revision,
            allowed,
            board_only: message.encode_utf16().count() > 3300,
            message,
        })
    }

    pub(in crate::household) async fn apply(&self, scope: &Scope, decision: i64, impact: &Impact) -> Result<()> {
        let ledger = ledger::read(scope).await?;
        let trial = ledger.trial(self).map_err(|_| unavailable())?;
        if !trial.allowed || ledger.revision != impact.basis || !impact.allowed {
            return Err(unavailable());
        }
        ledger::apply(scope, self, &trial, decision, &ledger.state).await
    }
}

impl ledger::Ledger {
    pub(super) fn trial(&self, edit: &Edit) -> Check<Comparison> {
        if let Edit::Setup { profile } = edit {
            self.check_profile(profile)?;
        }
        if let Edit::Release { reservation, amount } = edit
            && !self
                .holds
                .iter()
                .any(|h| h.id == *reservation && h.outstanding == *amount)
        {
            return Err("That reservation is no longer available.".into());
        }
        forecast::compare(&self.state, edit)
    }
}

fn summary(trial: &Comparison) -> Vec<String> {
    let mut lines = vec![];
    for card in &trial.cards {
        let r = &card.rule;
        let Some(next) = trial.after.goal(r.id) else { continue };
        let old = trial.before.goal(r.id);
        let mut text = format!(
            "{} · {} → {} next payday",
            r.name,
            euros(old.map_or(0, |v| v.next)),
            euros(next.next)
        );
        if r.target.is_some() {
            if let Some(prior) = old.and_then(|g| g.funded.as_ref())
                && Some(prior) != next.funded.as_ref()
            {
                text.push_str(&format!(" · {prior} →"));
            }
            if let Some(date) = &next.funded {
                text.push_str(&format!(" · funded {date}"))
            } else {
                text.push_str(&format!(" · {} left at horizon", euros(next.remaining)))
            }
        }
        lines.push(text);
    }
    let schedule = &trial.after.schedule;
    let mut i = 0;
    while i < schedule.len() {
        let row = &schedule[i];
        let mut j = i + 1;
        while j < schedule.len()
            && row.amounts == schedule[j].amounts
            && row.free == schedule[j].free
            && row.cushion == schedule[j].cushion
        {
            j += 1;
        }
        if !row.amounts.is_empty() && (i == 0 || row.amounts.values().any(|&v| v > 0)) {
            let when = if j == i + 1 {
                row.date.clone()
            } else {
                format!("{} to {}", row.date, schedule[j - 1].date)
            };
            let amounts = trial
                .cards
                .iter()
                .filter_map(|card| {
                    let v = *row.amounts.get(&card.rule.id)?;
                    (v > 0).then(|| format!("{} {}", card.rule.name, euros(v)))
                })
                .collect::<Vec<_>>();
            lines.push(format!(
                "{when} · {} · {} free per payday · {} protected",
                amounts.join(", "),
                signed(row.free),
                euros(row.cushion)
            ));
        }
        i = j;
    }
    lines
}

impl Impact {
    pub(in crate::household) fn telegram(&self, names: &super::super::PartnerNames) -> String {
        if self.board_only {
            "Open /board to review every change and vote. This plan is too long to show safely in one message.".into()
        } else {
            names.review(&self.message)
        }
    }
}
