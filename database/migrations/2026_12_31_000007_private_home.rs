use crate::config::services::Huisie;
use laravel::db::{self, Transaction};

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.query(
        "CREATE TABLE home_access (
        actor INTEGER PRIMARY KEY CHECK(actor IN (1,2)),
        generation INTEGER NOT NULL DEFAULT 1,
        alerts_for TEXT
    ) STRICT",
    )
    .statement()
    .await?;
    tx.query(
        "CREATE TABLE home_notices(
        channel TEXT NOT NULL,
        token TEXT NOT NULL,
        kind TEXT NOT NULL CHECK(kind IN ('link','review','payday','on','off')),
        expires_at INTEGER NOT NULL,
        claimed INTEGER NOT NULL DEFAULT 0 CHECK(claimed IN (0,1)),
        PRIMARY KEY(channel,token)
    ) STRICT",
    )
    .statement()
    .await?;
    tx.query(
        "CREATE TABLE purchase_refunds (
        id INTEGER PRIMARY KEY,
        chat_id INTEGER NOT NULL,
        expense_id INTEGER NOT NULL,
        amount INTEGER NOT NULL CHECK(amount>0),
        on_date TEXT NOT NULL,
        actor_id INTEGER NOT NULL,
        draft_id INTEGER NOT NULL UNIQUE REFERENCES drafts(id),
        FOREIGN KEY(chat_id,expense_id) REFERENCES expenses(chat_id,id)
    ) STRICT",
    )
    .statement()
    .await?;
    tx.query("CREATE INDEX refunds_by_purchase ON purchase_refunds(chat_id,expense_id)")
        .statement()
        .await?;
    if let Some(home) = &laravel::config().section::<Huisie>().home {
        if db::query!(tx, "SELECT 1 FROM household LIMIT 1")
            .scalar::<i64>()
            .await?
            .is_some()
        {
            return Err(laravel::Error::msg(
                "A private home requires an empty, separate household database",
            ));
        }
        let [a, b] = &home.names;
        // Internal board identities occupy the non-Telegram namespace. No live chat can have ID zero.
        db::query!(
            tx,
            "INSERT INTO household(chat_id,bot_id,partner_a,partner_b,proof_a,proof_b,name_a,name_b)
            VALUES(0,0,1,2,1,1,{a},{b})"
        )
        .insert()
        .await?;
        tx.query("INSERT INTO home_access(actor) VALUES(1),(2)")
            .statement()
            .await?;
    }
    Ok(())
}
