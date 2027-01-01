use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.query("ALTER TABLE home_notices ADD COLUMN check_after INTEGER")
        .statement()
        .await?;
    tx.query("ALTER TABLE home_notices ADD COLUMN cancel_token TEXT")
        .statement()
        .await?;
    Ok(())
}
