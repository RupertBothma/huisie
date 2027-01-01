use super::*;
use laravel::Result;
use turn::{DraftRef, ReplySpec};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Entry {
    Idea {
        name: String,
        task: Option<String>,
        #[serde(skip)]
        trip: Option<Rule>,
        #[serde(skip)]
        saved_check: Option<String>,
    },
    Shortlist {
        previous: Vec<i64>,
        ids: Vec<i64>,
    },
    Option {
        label: String,
        edit: Edit,
    },
    CheckIn {
        profile: Profile,
    },
    Purchase {
        name: String,
        amount: i64,
        reservation: Option<i64>,
    },
    Refund {
        expense: i64,
        amount: i64,
    },
    Undo {
        expense: i64,
    },
    Deposit {
        goal: i64,
        amount: i64,
        opening: bool,
    },
    Payment {
        goal: i64,
        amount: i64,
        refund: bool,
    },
    Skip {
        goal: i64,
    },
}

impl Entry {
    pub(super) fn check(&self, l: &ledger::Ledger) -> Check<()> {
        let s = &l.state;
        let card = |id: i64| {
            s.cards
                .iter()
                .find(|c| c.rule.id == id && c.rule.status != Stage::Idea)
                .ok_or("Choose a funded or active goal.")
        };
        match self {
            Self::Idea { name, task, .. } => {
                if !name_ok(name) || task.as_ref().is_some_and(|s| !name_ok(s)) || s.cards.len() >= MAX_GOALS {
                    return Err("Use a short name and next step.".into());
                }
                if s.cards
                    .iter()
                    .any(|c| c.rule.name.to_lowercase() == name.to_lowercase())
                {
                    return Err("This idea is already on the board.".into());
                }
            }
            Self::Shortlist { previous, ids } => {
                let current = s
                    .cards
                    .iter()
                    .filter(|c| c.rule.status == Stage::Idea)
                    .map(|c| c.rule.id);
                if previous.len() < 2
                    || !current.eq(previous.iter().copied())
                    || ids.len() != previous.len()
                    || !previous.iter().all(|id| ids.contains(id))
                {
                    return Err("The shortlist changed. Refresh and move the idea again.".into());
                }
            }
            Self::Option { label, edit } => {
                if !name_ok(label) || !matches!(edit, Edit::Holiday { .. } | Edit::Fund { .. }) {
                    return Err("Choose a goal and name the option.".into());
                }
                s.amended(edit)?;
            }
            Self::CheckIn { profile } => {
                let old = s.profile.as_ref().ok_or("Set up the shared limits together first.")?;
                profile.check(&s.today)?;
                l.check_profile(profile)?;
                if (old.cushion, old.limit, old.floor, &old.check_time)
                    != (profile.cushion, profile.limit, profile.floor, &profile.check_time)
                {
                    return Err("Changes to shared limits need both partners’ approval.".into());
                }
            }
            Self::Purchase {
                name,
                amount,
                reservation,
            } => {
                if !name_ok(name) || !price(*amount) {
                    return Err("Enter a name and a positive amount.".into());
                }
                if let Some(id) = reservation
                    && !l.holds.iter().any(|h| h.id == *id)
                {
                    return Err("That reservation is no longer available.".into());
                }
            }
            Self::Deposit { goal, amount, .. } => {
                let c = card(*goal)?;
                if !price(*amount) || c.actual + *amount > c.rule.target.unwrap_or(MAX_AMOUNT) {
                    return Err("Enter a positive amount up to the remaining target.".into());
                }
            }
            Self::Payment { goal, amount, refund } => {
                let c = card(*goal)?;
                if !price(*amount) || *amount > if *refund { c.paid } else { c.actual - c.paid } {
                    return Err("Check what has been paid and what is still held in savings.".into());
                }
            }
            Self::Refund { expense, amount } => {
                if !price(*amount)
                    || !l
                        .expenses
                        .iter()
                        .any(|e| e.id == *expense && *amount <= e.amount - e.refunded)
                {
                    return Err("Check the amount still refundable on the original purchase.".into());
                }
            }
            Self::Undo { expense } => {
                if !l
                    .expenses
                    .iter()
                    .any(|e| e.id == *expense && e.refunded == 0 && e.date.starts_with(&s.today[..7]))
                {
                    return Err("Only purchases from this month without a refund can be undone.".into());
                }
            }
            Self::Skip { goal } if card(*goal)?.confirmed.is_some() => {
                return Err("You have already reported this month’s contribution.".into());
            }
            _ => (),
        }
        Ok(())
    }

    pub(super) fn description(&self, l: &ledger::Ledger) -> String {
        let goal = |id: &i64| {
            l.state
                .cards
                .iter()
                .find(|c| c.rule.id == *id)
                .map_or("Goal", |c| c.rule.name.as_str())
        };
        match self {
            Self::Shortlist { .. } => "Updated the ideas shortlist. Savings are unchanged.".into(),
            Self::Idea { name, .. } => format!("Idea · {name}. No money allocated."),
            Self::Option { label, edit } => format!("Option · {label} · {}. Agreed plan unchanged.", edit.title()),
            Self::CheckIn { .. } => "Balance and expected cash flow updated.".into(),
            Self::Purchase {
                name,
                amount,
                reservation,
            } => {
                let mut text = format!("{} · {name} · personal spending", euros(*amount));
                if let Some(hold) = l.holds.iter().find(|h| Some(h.id) == *reservation) {
                    text.push_str(&format!(
                        " · {} from {}",
                        euros(hold.outstanding.min(*amount)),
                        hold.purpose
                    ));
                }
                text
            }
            Self::Refund { expense, amount } => {
                format!("{} refunded to your account for purchase #{expense}", euros(*amount))
            }
            Self::Undo { expense } => format!("Reverse personal purchase #{expense}"),
            Self::Deposit {
                goal: id,
                amount,
                opening,
            } => format!(
                "{} · {} {}",
                goal(id),
                euros(*amount),
                if *opening { "already saved" } else { "deposit" }
            ),
            Self::Payment {
                goal: id,
                amount,
                refund,
            } => format!(
                "{} · {} {}",
                goal(id),
                euros(*amount),
                if *refund {
                    "refunded to savings"
                } else {
                    "paid from savings"
                }
            ),
            Self::Skip { goal: id } => format!("{} · skipped this payday", goal(id)),
        }
    }

    pub(super) async fn save(
        &self,
        scope: &Scope,
        target: DraftRef,
        action: &str,
        l: &ledger::Ledger,
    ) -> Result<(i64, Vec<ReplySpec>)> {
        self.check(l).map_err(|_| unavailable())?;
        let today = &l.state.today;
        let period = &today[..7];
        let now = domain_now();
        let id = match self {
            Self::Idea {
                name,
                task,
                trip,
                saved_check,
            } => {
                let id = idea(scope, name, task.as_deref(), l.state.cards.len()).await?;
                if let Some(payload) = saved_check {
                    db::query!("UPDATE goals SET saved_check={payload} WHERE chat_id={scope.chat_id} AND id={id} AND status='idea'").update().await?;
                }
                if let Some(rule) = trip {
                    db::query!(
                        "UPDATE goals SET target={rule.target},deadline={rule.deadline}
                        WHERE chat_id={scope.chat_id} AND id={id}"
                    )
                    .update()
                    .await?;
                    ledger::save_terms(scope, id, rule).await?;
                }
                id
            }
            Self::Shortlist { ids, .. } => {
                for (i, id) in ids.iter().enumerate() {
                    let priority = i as i64 + 1;
                    db::query!("UPDATE goals SET priority={priority} WHERE chat_id={scope.chat_id} AND id={id}")
                        .update()
                        .await?;
                }
                target.id
            }
            Self::Option { label, edit } => {
                let mut option = edit.clone();
                let rule = match &mut option {
                    Edit::Holiday { rule, .. } | Edit::Fund { rule } => rule,
                    _ => return Err(unavailable()),
                };
                if rule.id == 0 {
                    rule.id = idea(scope, &rule.name, None, l.state.cards.len()).await?;
                }
                let goal = rule.id;
                let proposed = serde_json::to_string(&option)?;
                db::query!(
                    "INSERT INTO plan_options(chat_id,goal_id,label,proposed,author,created_at)
                    VALUES({scope.chat_id},{goal},{label},{proposed},{scope.actor_id},{now}) RETURNING id"
                )
                .insert_returning_id()
                .await?
                .ok_or_else(unavailable)?
            }
            Self::CheckIn { profile } => {
                ledger::save_profile(scope, profile).await?;
                target.id
            }
            Self::Purchase {
                name,
                amount,
                reservation,
            } => {
                ledger::advance_spending(scope, period).await?;
                let id = db::query!(
                    "INSERT INTO expenses(chat_id,period,category,amount,on_date,shop,actor_id,recorded_at,draft_id,version,action)
                    VALUES({scope.chat_id},{period},'personal',{amount},{today},{name},{scope.actor_id},{now},
                        {target.id},{target.version},{action}) RETURNING id"
                ).insert_returning_id().await?.ok_or_else(unavailable)?;
                if let Some(hold) = l.holds.iter().find(|h| Some(h.id) == *reservation) {
                    let draw = hold.outstanding.min(*amount);
                    db::query!(
                        "INSERT INTO draws(chat_id,expense_id,reservation_id,amount)
                        VALUES({scope.chat_id},{id},{hold.id},{draw})"
                    )
                    .insert()
                    .await?;
                }
                id
            }
            Self::Refund { expense, amount } => {
                ledger::advance_spending(scope, period).await?;
                db::query!(
                    "INSERT INTO purchase_refunds(chat_id,expense_id,amount,on_date,actor_id,draft_id)
                     VALUES({scope.chat_id},{expense},{amount},{today},{scope.actor_id},{target.id}) RETURNING id"
                )
                .insert_returning_id()
                .await?
                .ok_or_else(unavailable)?
            }
            Self::Undo { expense } => {
                let affected = db::query!(
                    "INSERT INTO reversals(chat_id,expense_id,actor_id,recorded_at,draft_id,version,action)
                    SELECT chat_id,id,{scope.actor_id},{now},{target.id},{target.version},{action} FROM confirmed_expenses
                    WHERE chat_id={scope.chat_id} AND period={period} AND category='personal' AND id={expense} RETURNING expense_id"
                )
                    .insert_returning().await?;
                if affected.is_none() {
                    return Err(unavailable());
                }
                ledger::advance_spending(scope, period).await?;
                *expense
            }
            Self::Deposit { goal, amount, opening } => {
                let opening = i64::from(*opening);
                db::query!("INSERT INTO goal_deposits(chat_id,goal_id,amount,deposit_date,draft_id,version,action,opening)
                    VALUES({scope.chat_id},{goal},{amount},{today},{target.id},{target.version},{action},{opening}) RETURNING id")
                    .insert_returning_id().await?.ok_or_else(unavailable)?
            }
            Self::Payment { goal, amount, refund } => {
                let value = if *refund { -*amount } else { *amount };
                db::query!(
                    "INSERT INTO goal_payments(chat_id,goal_id,amount,on_date,actor_id,draft_id)
                    VALUES({scope.chat_id},{goal},{value},{today},{scope.actor_id},{target.id}) RETURNING id"
                )
                .insert_returning_id()
                .await?
                .ok_or_else(unavailable)?
            }
            Self::Skip { goal } => {
                db::query!(
                    "INSERT INTO skipped_deposits(chat_id,goal_id,period,actor_id)
                    VALUES({scope.chat_id},{goal},{period},{scope.actor_id}) ON CONFLICT DO NOTHING"
                )
                .insert()
                .await?;
                *goal
            }
        };
        let mut replies = vec![super::chat::receipt(self.description(l), self, id)?];
        replies.extend(decisions::refresh_goals(scope).await?);
        Ok((id, replies))
    }
}

async fn idea(scope: &Scope, name: &str, task: Option<&str>, count: usize) -> Result<i64> {
    let priority = count as i64 + 1;
    let owner = if turn::ReplySpec::new(vec![])?.recipients[0] == scope.actor_id {
        "Partner A"
    } else {
        "Partner B"
    };
    db::query!(
        "INSERT INTO goals(chat_id,name,priority,owner,next_task)
        VALUES({scope.chat_id},{name},{priority},{owner},{task}) RETURNING id"
    )
    .insert_returning_id()
    .await?
    .ok_or_else(unavailable)
}
