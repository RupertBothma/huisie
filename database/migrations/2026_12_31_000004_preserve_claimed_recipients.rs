use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    // Earlier releases always addressed a claimed reminder to the task owner.
    tx.query(
        "UPDATE reminders SET recipient_id=owner_id
         WHERE owner_id IS NOT NULL AND recipient_id IS NOT owner_id
           AND status IN ('pending','review','sending','sent')",
    )
    .update()
    .await?;
    Ok(())
}
