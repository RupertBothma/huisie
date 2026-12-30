use crate::config::services::Huisie;
use laravel::db::{self, Transaction};

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    let fictional = i64::from(laravel::config().section::<Huisie>().fictional);
    tx.query(
        "CREATE TABLE huisie_installation (
            id INTEGER PRIMARY KEY CHECK(id=1),
            fictional INTEGER NOT NULL CHECK(fictional IN (0,1))
        ) STRICT",
    )
    .statement()
    .await?;
    db::query!(tx, "INSERT INTO huisie_installation(id,fictional) VALUES(1,{fictional})")
        .insert()
        .await?;
    // An imported opening is not a purchase confirmed by either partner.
    tx.query("ALTER TABLE budgets ADD COLUMN opening_cents INTEGER CHECK(opening_cents>0)")
        .statement()
        .await?;
    tx.query(
        "ALTER TABLE budgets ADD COLUMN opening_date TEXT
         CHECK((opening_date IS NULL AND opening_cents IS NULL)
            OR (opening_date IS NOT NULL AND opening_cents IS NOT NULL AND substr(opening_date,1,7)=period))",
    )
    .statement()
    .await?;
    Ok(())
}
