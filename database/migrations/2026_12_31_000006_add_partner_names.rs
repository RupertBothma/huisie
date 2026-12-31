use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    for sql in [
        "ALTER TABLE household ADD COLUMN name_a TEXT NOT NULL DEFAULT 'Partner A' CHECK(length(name_a) BETWEEN 1 AND 32)",
        "ALTER TABLE household ADD COLUMN name_b TEXT NOT NULL DEFAULT 'Partner B' CHECK(length(name_b) BETWEEN 1 AND 32)",
        "ALTER TABLE household ADD COLUMN names_version INTEGER NOT NULL DEFAULT 0",
    ] {
        tx.query(sql).statement().await?;
    }
    Ok(())
}
