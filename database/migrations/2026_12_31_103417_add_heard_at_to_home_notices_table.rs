use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.query("ALTER TABLE home_notices ADD COLUMN heard_at INTEGER")
        .statement()
        .await?;
    Ok(())
}
