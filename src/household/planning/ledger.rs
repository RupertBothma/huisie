use super::*;
use laravel::Result;
use sha2::{Digest, Sha256};

#[derive(Serialize, db::FromRow)]
pub struct Hold {
    pub id: i64,
    pub purpose: String,
    pub outstanding: i64,
}

#[derive(Serialize, db::FromRow)]
pub(super) struct Expense {
    pub id: i64,
    pub name: String,
    pub date: String,
    pub amount: i64,
    pub refunded: i64,
}

#[derive(Serialize)]
pub struct Ledger {
    pub demo: bool,
    pub state: Snapshot,
    pub holds: Vec<Hold>,
    pub revision: String,
    #[serde(skip)]
    logged_personal: i64,
    #[serde(skip)]
    pub(super) expenses: Vec<Expense>,
    pub checked_at: Option<i64>,
    pub checked_by: Option<String>,
}

impl Ledger {
    pub(super) fn check_profile(&self, profile: &Profile) -> Check<()> {
        let expected = self.state.profile.as_ref().filter(|p| p.cushion == profile.cushion);
        if expected.map_or(!profile.cushion_exceptions.is_empty(), |p| {
            p.cushion_exceptions != profile.cushion_exceptions
        }) {
            return Err("Review the current cushion and any temporary changes together first.".into());
        }
        if profile.spent < self.logged_personal {
            return Err(format!(
                "You already logged {} this month. Correct any duplicate purchases before lowering the total.",
                euros(self.logged_personal)
            ));
        }
        Ok(())
    }

    pub(super) fn purchase(&self, amount: i64, reservation: Option<i64>) -> Check<forecast::Purchase> {
        let Some(id) = reservation else {
            return forecast::purchase(&self.state, amount);
        };
        let hold = self
            .holds
            .iter()
            .find(|h| h.id == id)
            .ok_or("That reservation is no longer available. Check the latest amount.")?;
        let mut state = self.state.clone();
        let used = amount.clamp(0, hold.outstanding);
        state.held -= used;
        let mut result = forecast::purchase(&state, amount)?;
        result.maximum = result.maximum.map(|v| v + hold.outstanding - used);
        result
            .message
            .push_str(&format!(" Uses {} from {}.", euros(used), hold.purpose));
        Ok(result)
    }
}

#[derive(db::FromRow)]
struct Totals {
    all_spending: i64,
    contributed: i64,
    monthly_spending: i64,
    personal_revision: i64,
    grocery_holds: i64,
}

impl Totals {
    async fn read(scope: &Scope, period: &str, as_of: &str) -> Result<Self> {
        db::query!("SELECT
            (SELECT coalesce(sum(amount),0) FROM confirmed_expenses WHERE chat_id={scope.chat_id} AND on_date>={as_of})
               - (SELECT coalesce(sum(amount),0) FROM purchase_refunds WHERE chat_id={scope.chat_id} AND on_date>={as_of}) AS all_spending,
            (SELECT coalesce(sum(amount),0) FROM goal_deposits WHERE chat_id={scope.chat_id} AND opening=0 AND deposit_date>={as_of}) AS contributed,
            (SELECT coalesce(sum(amount),0) FROM confirmed_expenses WHERE chat_id={scope.chat_id}
                AND period={period} AND category='personal')
               - (SELECT coalesce(sum(r.amount),0) FROM purchase_refunds r JOIN expenses e ON e.chat_id=r.chat_id AND e.id=r.expense_id
                  WHERE r.chat_id={scope.chat_id} AND e.period={period}) AS monthly_spending,
            coalesce((SELECT revision FROM budgets WHERE chat_id={scope.chat_id} AND period={period} AND category='personal'),0) AS personal_revision,
            (SELECT coalesce(sum(outstanding),0) FROM unspent_reservations WHERE chat_id={scope.chat_id}
                AND period={period} AND category='groceries') AS grocery_holds")
        .select_one_as().await?.ok_or_else(unavailable)
    }

    fn movement(&self) -> Result<i64> {
        self.all_spending.checked_add(self.contributed).ok_or_else(unavailable)
    }
}

pub(super) async fn save_profile(scope: &Scope, p: &Profile) -> Result<()> {
    let json = serde_json::to_string(p)?;
    let period = &p.as_of[..7];
    let totals = Totals::read(scope, period, &p.as_of).await?;
    let movement = totals.movement()?;
    let now = domain_now();
    db::query!("INSERT INTO financial_profiles(chat_id,profile,ledger_at_check,spent_at_check,checked_by,checked_at)
        VALUES({scope.chat_id},{json},{movement},{totals.monthly_spending},{scope.actor_id},{now})
        ON CONFLICT(chat_id) DO UPDATE SET profile=excluded.profile,ledger_at_check=excluded.ledger_at_check,
        spent_at_check=excluded.spent_at_check,checked_by=excluded.checked_by,checked_at=excluded.checked_at,revision=revision+1")
        .insert().await?;
    let capacity = (p.income + p.incomes.iter().map(|i| i.amount).sum::<i64>() - p.essentials - p.cushion).max(0);
    db::query!(
        "INSERT INTO goal_plans(chat_id,capacity) VALUES({scope.chat_id},{capacity})
        ON CONFLICT(chat_id) DO UPDATE SET capacity=excluded.capacity,revision=revision+1"
    )
    .insert()
    .await?;
    Ok(())
}

pub(super) async fn read(scope: &Scope) -> Result<Ledger> {
    if !scope.is_current().await? {
        return Err(unavailable());
    }
    let date = amsterdam_now()?.date();
    if demo::active().await? {
        return Ok(Ledger {
            demo: true,
            state: demo::figures(date)?,
            revision: format!("demo-{date}"),
            holds: vec![],
            logged_personal: 0,
            expenses: vec![],
            checked_at: None,
            checked_by: None,
        });
    }
    let today = date.to_string();
    let period = &today[..7];
    let row = db::query!(
        "SELECT f.*,CASE WHEN f.checked_by=h.partner_a THEN 'Partner A' ELSE 'Partner B' END AS partner
        FROM financial_profiles f JOIN household h ON f.chat_id=h.chat_id WHERE f.chat_id={scope.chat_id}"
    )
    .select_one()
    .await?;
    let mut state = Snapshot {
        today: today.clone(),
        ..Snapshot::default()
    };
    // Backdated entries before a check-in are already included in the observed balance.
    let p = row
        .as_ref()
        .map(|r| -> Result<Profile> { Ok(serde_json::from_str(&r.try_get::<String>("profile")?)?) })
        .transpose()?;
    let totals = Totals::read(scope, period, p.as_ref().map_or(&today, |p| &p.as_of)).await?;
    let mut profile_rev = 0_i64;
    let mut checked_at = None;
    let mut checked_by = None;
    state.spent = totals.monthly_spending;
    state.grocery_held = totals.grocery_holds;
    if let (Some(row), Some(p)) = (row, p) {
        let movements = totals
            .movement()?
            .checked_sub(row.try_get("ledger_at_check")?)
            .ok_or_else(unavailable)?;
        state.cash = p
            .balance
            .map(|v| v.checked_sub(movements).ok_or_else(unavailable))
            .transpose()?;
        if p.as_of.starts_with(period) {
            state.spent = state
                .spent
                .checked_sub(row.try_get("spent_at_check")?)
                .and_then(|v| v.checked_add(p.spent))
                .ok_or_else(unavailable)?;
        }
        profile_rev = row.try_get("revision")?;
        checked_at = Some(row.try_get("checked_at")?);
        checked_by = Some(row.try_get("partner")?);
        state.profile = Some(p);
    }
    let grocery = budget::snapshot_with_receipts(scope, period, true).await?;
    state.pending = grocery.pending;
    let holds = db::query!(
        "SELECT id,purpose,outstanding FROM unspent_reservations r
        WHERE chat_id={scope.chat_id} AND period={period} AND category='personal' AND outstanding>0
        AND NOT EXISTS(SELECT 1 FROM released_holds l WHERE l.chat_id=r.chat_id AND l.reservation_id=r.id)
        ORDER BY id"
    )
    .select_as::<Hold>()
    .await?;
    let expenses = db::query!(
        "SELECT e.id,e.shop AS name,e.on_date AS date,e.amount,coalesce(sum(r.amount),0) AS refunded
         FROM confirmed_expenses e LEFT JOIN purchase_refunds r ON r.chat_id=e.chat_id AND r.expense_id=e.id
         WHERE e.chat_id={scope.chat_id} AND e.category='personal'
           AND e.on_date>=date({today},'start of month','-1 month') AND e.on_date<={today}
         GROUP BY e.id ORDER BY e.id DESC"
    )
    .select_as::<Expense>()
    .await?;
    state.held = holds.iter().map(|h| h.outstanding).sum();
    let mut terms = BTreeMap::new();
    for row in db::query!("SELECT goal_id,terms FROM goal_terms WHERE chat_id={scope.chat_id}")
        .select()
        .await?
    {
        let rule: Rule = serde_json::from_str(&row.try_get::<String>("terms")?)?;
        terms.insert(row.try_get::<i64>("goal_id")?, rule);
    }
    let mut overrides = BTreeMap::<i64, BTreeMap<String, i64>>::new();
    for row in db::query!(
        "SELECT goal_id,period,monthly FROM goal_overrides
        WHERE chat_id={scope.chat_id} AND period>={period} ORDER BY period"
    )
    .select()
    .await?
    {
        overrides
            .entry(row.try_get("goal_id")?)
            .or_default()
            .insert(row.try_get("period")?, row.try_get("monthly")?);
    }
    let mut confirmed = BTreeMap::new();
    for row in db::query!(
        "SELECT goal_id, sum(value) AS amount FROM (
          SELECT goal_id, amount AS value FROM goal_deposits
          WHERE chat_id={scope.chat_id} AND substr(deposit_date,1,7)={period} AND opening=0
          UNION ALL SELECT goal_id,0 FROM skipped_deposits WHERE chat_id={scope.chat_id} AND period={period}
        ) GROUP BY goal_id"
    )
    .select()
    .await?
    {
        confirmed.insert(row.try_get::<i64>("goal_id")?, row.try_get::<i64>("amount")?);
    }
    let mut payments = BTreeMap::new();
    for row in db::query!(
        "SELECT goal_id,sum(amount) AS paid FROM goal_payments WHERE chat_id={scope.chat_id} GROUP BY goal_id"
    )
    .select()
    .await?
    {
        payments.insert(row.try_get::<i64>("goal_id")?, row.try_get::<i64>("paid")?);
    }
    let goals = goals::snapshot(scope, period).await?;
    let revision = goals.iter().find(|g| g.status != "idea").map_or(0, |g| g.revision);
    for g in goals {
        let status = match g.status.as_str() {
            "active" => Stage::Active,
            "paused" => Stage::Paused,
            _ => Stage::Idea,
        };
        let rule = Rule {
            id: g.id,
            name: g.name,
            status,
            target: g.target,
            deadline: g.deadline,
            monthly: g.base,
            minimum: g.protected,
            ..terms.remove(&g.id).unwrap_or_default()
        };
        if !money(rule.monthly) || !money(rule.minimum) || rule.target.is_some_and(|v| !price(v)) || !money(g.actual) {
            return Err(unavailable());
        }
        state.cards.push(Card {
            rule,
            actual: g.actual,
            confirmed: confirmed.remove(&g.id),
            paid: payments.remove(&g.id).unwrap_or(0),
            overrides: overrides.remove(&g.id).unwrap_or_default(),
            task: g.next_task,
            owner: g.owner,
        });
    }
    // An unrelated idea cannot invalidate a vote. Include revisions even after an undo.
    let mut figures = state.clone();
    figures.cards.retain(|c| c.rule.status != Stage::Idea);
    let bytes = serde_json::to_vec(&(
        &figures,
        &holds,
        profile_rev,
        revision,
        grocery.revision,
        totals.personal_revision,
        scope.access_epoch,
    ))?;
    use std::fmt::Write;
    let mut revision = String::with_capacity(64);
    for b in Sha256::digest(&bytes) {
        write!(revision, "{b:02x}").expect("writing to a string");
    }
    Ok(Ledger {
        demo: false,
        state,
        holds,
        revision,
        logged_personal: totals.monthly_spending,
        expenses,
        checked_at,
        checked_by,
    })
}

pub(super) async fn save_terms(scope: &Scope, id: i64, rule: &Rule) -> Result<()> {
    let terms = serde_json::to_string(rule)?;
    db::query!(
        "INSERT INTO goal_terms(chat_id,goal_id,terms) VALUES({scope.chat_id},{id},{terms})
        ON CONFLICT(chat_id,goal_id) DO UPDATE SET terms=excluded.terms"
    )
    .insert()
    .await?;
    Ok(())
}

pub(super) async fn save_rule(scope: &Scope, rule: &Rule, rank: i64, period: &str, decision: i64) -> Result<i64> {
    let status = match rule.status {
        Stage::Active => "active",
        Stage::Paused => "paused",
        _ => return Err(unavailable()),
    };
    let id = if rule.id == 0 {
        db::query!("INSERT INTO goals(chat_id,name) VALUES({scope.chat_id},{rule.name}) RETURNING id")
            .insert_returning_id()
            .await?
            .ok_or_else(unavailable)?
    } else {
        rule.id
    };
    let changed = db::query!(
        "UPDATE goals SET name={rule.name},target={rule.target},deadline={rule.deadline},
        monthly={rule.monthly},protected={rule.minimum},priority={rank},status={status},saved_check=NULL
        WHERE chat_id={scope.chat_id} AND id={id}"
    )
    .update()
    .await?;
    if changed != 1 {
        return Err(unavailable());
    }
    save_terms(scope, id, rule).await?;
    db::query!(
        "INSERT INTO goal_rates(chat_id,goal_id,period,monthly,priority,status,proposal_id)
        VALUES({scope.chat_id},{id},{period},{rule.monthly},{rank},{status},{decision})
        ON CONFLICT(chat_id,goal_id,period) DO UPDATE SET monthly=excluded.monthly,priority=excluded.priority,
        status=excluded.status,proposal_id=excluded.proposal_id"
    )
    .insert()
    .await?;
    db::query!("DELETE FROM goal_overrides WHERE chat_id={scope.chat_id} AND goal_id={id} AND period>={period}")
        .delete()
        .await?;
    Ok(id)
}

pub(super) async fn apply(
    scope: &Scope,
    edit: &Edit,
    trial: &forecast::Comparison,
    decision: i64,
    current: &Snapshot,
) -> Result<()> {
    let today = amsterdam_now()?.date().to_string();
    let period = &today[..7];
    match edit {
        Edit::Setup { profile } => {
            let author = db::query!(
                "SELECT i.actor_id FROM proposals p JOIN inbox i ON p.chat_id=i.chat_id AND p.source_update_id=i.id
                WHERE p.chat_id={scope.chat_id} AND p.proposal_id={decision} AND p.status='applied'"
            )
            .scalar::<i64>()
            .await?
            .ok_or_else(unavailable)?;
            return save_profile(
                &Scope {
                    actor_id: author,
                    ..*scope
                },
                profile,
            )
            .await;
        }
        Edit::Hold { name, amount } => {
            advance_spending(scope, period).await?;
            db::query!(
                "INSERT INTO reservations(chat_id,period,category,amount,purpose,decision_id)
                VALUES({scope.chat_id},{period},'personal',{amount},{name},{decision})"
            )
            .insert()
            .await?;
            return Ok(());
        }
        Edit::Release { reservation, .. } => {
            advance_spending(scope, period).await?;
            db::query!(
                "INSERT INTO released_holds(chat_id,reservation_id,decision_id)
                VALUES({scope.chat_id},{reservation},{decision})"
            )
            .insert()
            .await?;
            return Ok(());
        }
        Edit::Holiday {
            cushion: Some(cushion), ..
        } => {
            let usual = current.profile.as_ref().ok_or_else(unavailable)?.cushion.max(*cushion);
            let exceptions: BTreeMap<_, _> = trial
                .after
                .schedule
                .iter()
                .filter(|r| r.cushion < usual)
                .map(|r| (&r.date[..7], r.cushion))
                .collect();
            let periods = serde_json::to_string(&exceptions)?;
            db::query!(
                "UPDATE financial_profiles SET profile=json_set(profile,'$.cushion',{usual},'$.cushion_exceptions',json({periods})),revision=revision+1
                WHERE chat_id={scope.chat_id}"
            )
            .update()
            .await?;
        }
        _ => (),
    }
    for (index, card) in trial.cards.iter().enumerate() {
        let r = &card.rule;
        if matches!(edit,Edit::Fund{rule} if rule.id != r.id)
            || r.status == Stage::Idea
            || (r.status == Stage::Paused && !matches!(edit, Edit::Fund { .. }))
        {
            continue;
        }
        let id = save_rule(scope, r, index as i64 + 1, period, decision).await?;
        if matches!(edit, Edit::Fund { .. }) {
            continue;
        }
        for payday in &trial.after.schedule {
            let Some(&amount) = payday.amounts.get(&r.id) else {
                continue;
            };
            if amount == r.monthly || (card.confirmed.is_some() && payday.date.starts_with(period)) {
                continue;
            }
            let month = &payday.date[..7];
            db::query!(
                "INSERT INTO goal_overrides(chat_id,goal_id,period,monthly,proposal_id)
                VALUES({scope.chat_id},{id},{month},{amount},{decision})"
            )
            .insert()
            .await?;
        }
    }
    db::query!("UPDATE goal_plans SET revision=revision+1 WHERE chat_id={scope.chat_id}")
        .update()
        .await?;
    Ok(())
}

pub(super) async fn advance_spending(scope: &Scope, period: &str) -> Result<()> {
    db::query!(
        "INSERT INTO budgets(chat_id,period,category,revision)
        VALUES({scope.chat_id},{period},'personal',1)
        ON CONFLICT(chat_id,period,category) DO UPDATE SET revision=revision+1"
    )
    .insert()
    .await?;
    Ok(())
}
