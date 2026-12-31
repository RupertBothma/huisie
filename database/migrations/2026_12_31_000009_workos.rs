use laravel::db::{self, Transaction};

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.query(
        "CREATE TABLE workos_accounts (
            slot INTEGER PRIMARY KEY CHECK(slot IN (1,2)),
            client_id TEXT NOT NULL,
            user_id TEXT NOT NULL UNIQUE
        ) STRICT",
    )
    .statement()
    .await?;
    tx.query("DROP TABLE board_devices").statement().await?;
    tx.query("DELETE FROM sessions").statement().await?;
    // Only retire the unused starter schema. Keep any independently seeded data untouched.
    if db::query!(tx, "SELECT 1 FROM users LIMIT 1").scalar::<i64>().await?.is_none() {
        tx.query("DROP TABLE users").statement().await?;
    }
    Ok(())
}
