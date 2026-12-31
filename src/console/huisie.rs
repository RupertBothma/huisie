use crate::config::services::Huisie;
use crate::household::{DEMO_CASES, domain_now, reminders, worker::work_once};
use laravel::{console::command, db};
use serde::Deserialize;
use std::time::Duration;

/// Process Telegram updates and deliver pending replies.
#[command("huisie:work")]
async fn work(
    /// Run at most two steps so a single /start can queue and send its prompt.
    #[arg(long)]
    once: bool,
) -> laravel::Result<()> {
    if once {
        if work_once().await? {
            work_once().await?;
        }
        return Ok(());
    }

    let mut last_minute = None;
    loop {
        let config = laravel::config();
        let settings = config.section::<Huisie>();
        if settings.home.is_some()
            && let Some(tg) = &settings.telegram
        {
            let now = domain_now();
            if last_minute != Some(now / 60) {
                crate::household::alerts::payday(tg, now).await?;
                last_minute = Some(now / 60);
            }
        }
        if !work_once().await? {
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    }
}

/// Show read-only financial examples on an empty private board and in its Telegram group.
#[command("huisie:finance-demo")]
async fn finance_demo() -> laravel::Result<()> {
    use crate::household::planning::demo;
    if !db::transaction(async |_| demo::switch(true).await).await? && !demo::active().await? {
        return Err(laravel::Error::msg("Demo figures require an empty private board."));
    }
    println!("Fictional figures enabled. End the demo from the board to enter real finances.");
    Ok(())
}

/// Reconcile the household calendar and deliver eligible reminders once.
#[command("huisie:tick")]
async fn tick() -> laravel::Result<()> {
    let delivered = reminders::tick(domain_now()).await?;
    println!("delivered={delivered}");
    Ok(())
}

#[derive(Deserialize)]
struct Cases {
    seed: Seed,
}

#[derive(Deserialize)]
struct Seed {
    period: String,
    category: String,
    limit: i64,
    confirmed: [Opening; 1],
    monthly_capacity: i64,
    goal_order: [String; 3],
    monthly_plan: [i64; 3],
    protected: Protected,
    efteling: Trip,
}

#[derive(Deserialize)]
struct Opening {
    r#ref: String,
    date: String,
    amount: i64,
}

#[derive(Deserialize)]
struct Protected {
    emergency: i64,
}

#[derive(Deserialize)]
struct Trip {
    deposited: i64,
    target: i64,
}

/// Import fictional opening balances into a new designated rehearsal database.
#[command("huisie:demo-seed")]
async fn demo_seed() -> laravel::Result<()> {
    let config = laravel::config();
    let settings = config.section::<Huisie>();
    let Some(tg) = settings.telegram.as_ref().filter(|_| settings.fictional) else {
        return Err(laravel::Error::msg(
            "A designated fictional database and two test identities are required",
        ));
    };
    let Cases { seed } = serde_json::from_slice(&std::fs::read(config.app.base_path.join(DEMO_CASES))?)?;
    let [opening] = seed.confirmed;
    let [trip, cape, emergency] = seed.monthly_plan;
    if seed.category != "groceries"
        || opening.r#ref != "opening"
        || opening.date.parse::<laravel::time::civil::Date>().is_err()
        || seed.goal_order != ["efteling", "cape_town", "emergency"]
        || trip.checked_add(cape).and_then(|n| n.checked_add(emergency)) != Some(seed.monthly_capacity)
    {
        return Err(laravel::Error::msg("Invalid fictional opening facts"));
    }
    db::transaction(async |tx| {
        let empty_required = || laravel::Error::msg("An empty designated fictional database is required");
        if db::query!(tx, "SELECT fictional FROM huisie_installation WHERE id=1")
            .scalar::<i64>()
            .await?
            != Some(1)
        {
            return Err(empty_required());
        }
        let tables = db::query!(
            tx,
            "SELECT name FROM pragma_table_list WHERE schema='main' AND type='table'
             AND name NOT GLOB 'sqlite_*' AND name NOT IN ('migrations','huisie_installation')"
        )
        .select()
        .await?;
        for table in tables {
            if db::table(table.try_get::<String>("name")?).exists().await? {
                return Err(empty_required());
            }
        }
        db::query!(
            tx,
            "INSERT INTO household(chat_id,partner_a,partner_b,bot_id)
            VALUES({tg.chat_id},{tg.a},{tg.b},{tg.bot_id})"
        )
        .insert()
        .await?;
        db::query!(
            tx,
            "INSERT INTO budgets(chat_id,period,category,limit_cents,revision,opening_cents,opening_date)
            VALUES({tg.chat_id},{seed.period},{seed.category},{seed.limit},1,{opening.amount},{opening.date})"
        )
        .insert()
        .await?;
        db::query!(
            tx,
            "INSERT INTO goal_plans(chat_id,capacity) VALUES({tg.chat_id},{seed.monthly_capacity})"
        )
        .insert()
        .await?;
        db::query!(
            tx,
            "INSERT INTO goals(chat_id,name,target,monthly,protected,priority,status) VALUES
            ({tg.chat_id},'Efteling',{seed.efteling.target},{trip},0,1,'active'),
            ({tg.chat_id},'Cape Town',NULL,{cape},0,2,'active'),
            ({tg.chat_id},'Emergency fund',NULL,{emergency},{seed.protected.emergency},3,'active')"
        )
        .insert()
        .await?;
        db::query!(
            tx,
            "INSERT INTO goal_deposits(chat_id,goal_id,amount,deposit_date)
            SELECT chat_id,id,{seed.efteling.deposited},{opening.date} FROM goals
            WHERE chat_id={tg.chat_id} AND name='Efteling'"
        )
        .insert()
        .await?;
        Ok(())
    })
    .await
}
