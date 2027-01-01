use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.query("ALTER TABLE goals ADD COLUMN saved_check TEXT").statement().await?;
    Ok(())
}
