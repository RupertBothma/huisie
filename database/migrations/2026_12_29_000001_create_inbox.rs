use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.query(
        "CREATE TABLE household (
            chat_id INTEGER PRIMARY KEY,
            partner_a INTEGER NOT NULL,
            partner_b INTEGER NOT NULL,
            bot_id INTEGER NOT NULL,
            access_epoch INTEGER NOT NULL DEFAULT 1,
            proof_a INTEGER NOT NULL DEFAULT 0,
            proof_b INTEGER NOT NULL DEFAULT 0,
            opt_in_a INTEGER NOT NULL DEFAULT 0,
            opt_in_b INTEGER NOT NULL DEFAULT 0,
            challenge_id INTEGER,
            challenge_until INTEGER,
            last_update_id INTEGER,
            last_update_at INTEGER
        )",
    )
    .statement()
    .await?;
    tx.query(
        "CREATE TABLE inbox (
            id INTEGER PRIMARY KEY,
            chat_id INTEGER NOT NULL REFERENCES household(chat_id),
            bot_id INTEGER NOT NULL,
            update_id INTEGER NOT NULL,
            actor_id INTEGER,
            source_message_id INTEGER,
            access_epoch INTEGER NOT NULL,
            payload TEXT,
            state TEXT NOT NULL,
            lease_until INTEGER,
            attempts INTEGER NOT NULL DEFAULT 0,
            expires_at INTEGER NOT NULL,
            UNIQUE (chat_id, bot_id, update_id)
        )",
    )
    .statement()
    .await?;
    Ok(())
}
