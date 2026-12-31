use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    // A question and its short-lived follow-up use the same delivery and backup boundary as board links.
    tx.query("ALTER TABLE home_notices ADD COLUMN payload TEXT")
        .statement()
        .await?;
    tx.query("ALTER TABLE home_notices ADD COLUMN answer_id INTEGER")
        .statement()
        .await?;
    tx.query("CREATE INDEX home_replies ON home_notices(channel,answer_id) WHERE answer_id IS NOT NULL")
        .statement()
        .await?;
    Ok(())
}
