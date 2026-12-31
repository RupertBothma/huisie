use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.query("ALTER TABLE huisie_installation ADD COLUMN finance_demo INTEGER NOT NULL DEFAULT 0 CHECK(finance_demo IN (0,1) AND (finance_demo=0 OR fictional=0))")
        .statement()
        .await?;
    Ok(())
}
