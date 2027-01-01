//! A shared preview for an empty Home. The household ledger never receives sample entries or votes.
use super::super::home;
use super::*;
use laravel::Result;

pub(crate) async fn seed_room(name: &str, expires: i64) -> Result<()> {
    let scope = Scope {
        chat_id: 0,
        actor_id: 1,
        access_epoch: 1,
        update_id: 0,
        inbox_attempt: None,
    };
    db::transaction(async |tx| {
        if !super::super::playground::enabled()
            || db::query!(tx, "SELECT fictional FROM huisie_installation WHERE id=1").scalar::<i64>().await? != Some(1)
            || db::query!(tx, "SELECT 1 FROM goals LIMIT 1").scalar::<i64>().await?.is_some()
        {
            return Err(unavailable());
        }
        tx.query("CREATE TABLE guest_room (name TEXT PRIMARY KEY, expires INTEGER NOT NULL,
            actor INTEGER NOT NULL CHECK(actor IN (1,2)), turns INTEGER NOT NULL DEFAULT 0) STRICT").statement().await?;
        tx.query("CREATE TABLE guest_chat (id INTEGER PRIMARY KEY, body TEXT NOT NULL, context TEXT, topic TEXT, expires INTEGER NOT NULL) STRICT")
            .statement().await?;
        db::query!(tx, "INSERT INTO guest_room(name,expires,actor) VALUES({name},{expires},1)").insert().await?;
        let state = figures(amsterdam_now()?.date())?;
        for card in &state.cards {
            let r = &card.rule;
            let status = if r.status == Stage::Active { "active" } else { "idea" };
            db::query!(tx,"INSERT INTO goals(id,chat_id,name,priority,status,monthly,protected,target,deadline,next_task)
                VALUES({r.id},0,{r.name},{r.id},{status},{r.monthly},{r.minimum},{r.target},{r.deadline},{card.task})")
                .insert().await?;
            ledger::save_terms(&scope, r.id, r).await?;
            if card.actual > 0 {
                db::query!(tx,"INSERT INTO goal_deposits(chat_id,goal_id,amount,deposit_date,opening)
                    VALUES(0,{r.id},{card.actual},{state.today},1)").insert().await?;
            }
        }
        ledger::save_profile(&scope, state.profile.as_ref().ok_or_else(unavailable)?).await
    }).await
}

pub(crate) async fn active() -> Result<bool> {
    Ok(home::enabled()
        && db::query!("SELECT finance_demo FROM huisie_installation WHERE id=1")
            .scalar::<i64>()
            .await?
            .ok_or_else(unavailable)?
            == 1)
}

// Called inside the same transaction as the board action or operator command.
pub(crate) async fn switch(enabled: bool) -> Result<bool> {
    if !home::enabled() {
        return Ok(false);
    }
    let changed = db::query!(
        "UPDATE huisie_installation SET finance_demo={enabled} WHERE id=1 AND fictional=0
         AND finance_demo!={enabled} AND (finance_demo=1 OR (
            NOT EXISTS(SELECT 1 FROM financial_profiles) AND NOT EXISTS(SELECT 1 FROM goals)
            AND NOT EXISTS(SELECT 1 FROM budgets) AND NOT EXISTS(SELECT 1 FROM expenses)
            AND NOT EXISTS(SELECT 1 FROM receipts) AND NOT EXISTS(SELECT 1 FROM reservations)
            AND NOT EXISTS(SELECT 1 FROM proposals)))"
    )
    .update()
    .await?;
    if changed == 1 {
        // A pending answer, save button or purchase link must never cross the boundary.
        db::query!(
            "UPDATE home_notices SET claimed=1, payload=NULL, cancel_token=NULL, topic=NULL, answer_id=NULL, expires_at=0
                    WHERE (kind='link' AND token LIKE 'command:%') OR check_after IS NOT NULL"
        )
        .update()
        .await?;
    }
    Ok(changed == 1)
}

pub(in crate::household) fn figures(today: Date) -> Result<Snapshot> {
    let next = |day: i8| -> Result<Date> {
        let date = Date::new(today.year(), today.month(), day)?;
        Ok(if date < today {
            date.checked_add(1.months())?
        } else {
            date
        })
    };
    let first = next(25)?;
    let payday = first.to_string();
    let mut bills = Vec::new();
    for (name, day, euros) in [
        ("Rent", 1, 1625),
        ("Gas and electricity", 4, 170),
        ("Health insurance for two", 6, 320),
        ("Internet and phones", 8, 85),
        ("Public transport", 12, 140),
        ("Water and local taxes", 15, 95),
        ("Car and home insurance", 20, 115),
    ] {
        bills.push(Bill {
            name: name.into(),
            date: next(day)?.to_string(),
            amount: euros * 100,
            repeat: Frequency::Monthly,
        });
    }
    bills.sort_by(|a, b| a.date.cmp(&b.date));
    // The sample account reaches €500 after the remaining bills, whatever day the demo runs.
    let unpaid = bills.iter().filter(|b| b.date < payday).map(|b| b.amount).sum::<i64>();
    let profile = Profile {
        as_of: today.to_string(),
        balance: Some(50_000 + unpaid),
        next_pay: Some(payday.clone()),
        income: 295_000,
        incomes: vec![Income {
            name: "Second salary".into(),
            amount: 225_000,
            date: payday,
        }],
        essentials: 175_000,
        floor: 40_000,
        cushion: 10_000,
        limit: Some(30_000),
        spent: 16_000,
        bills,
        ..Default::default()
    };
    let mut state = Snapshot {
        today: today.to_string(),
        cash: profile.balance,
        spent: profile.spent,
        profile: Some(profile),
        ..Default::default()
    };
    for (id, name, saved, target, monthly, minimum) in [
        (1, "Emergency fund", 2850, None, 150, 150),
        (2, "Replacement car", 4500, Some(6000), 250, 50),
        (3, "Home deposit", 20200, Some(25000), 400, 200),
        (4, "Washing machine", 650, Some(650), 0, 0),
    ] {
        state.cards.push(Card {
            rule: Rule {
                id,
                name: name.into(),
                status: Stage::Active,
                target: target.map(|n| n * 100),
                monthly: monthly * 100,
                minimum: minimum * 100,
                ..Default::default()
            },
            actual: saved * 100,
            ..Default::default()
        });
    }
    let start = first.checked_add(4.months())?.with().day(8).build()?;
    state.cards.push(Card {
        rule: Rule {
            id: 5,
            name: "Porto".into(),
            status: Stage::Idea,
            target: Some(120_000),
            deposit: Some(30_000),
            deposit_by: Some(first.checked_add(1.months())?.with().day(10).build()?.to_string()),
            deadline: Some(first.checked_add(3.months())?.last_of_month().to_string()),
            travel_start: Some(start.to_string()),
            travel_end: Some(start.checked_add(7.days())?.to_string()),
            ..Default::default()
        },
        task: Some("Compare €1,200 and €1,500 for a week away.".into()),
        ..Default::default()
    });
    Ok(state)
}
