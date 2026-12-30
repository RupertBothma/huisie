use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    for statement in [
        "CREATE TABLE reminders (
            id INTEGER PRIMARY KEY,
            chat_id INTEGER NOT NULL,
            event_id INTEGER,
            etag TEXT,
            update_id INTEGER NOT NULL,
            partner_a INTEGER NOT NULL,
            partner_b INTEGER NOT NULL,
            requester_id INTEGER NOT NULL CHECK(requester_id IN (partner_a,partner_b)),
            recipient_id INTEGER CHECK(recipient_id IN (partner_a,partner_b)),
            owner_id INTEGER CHECK(owner_id IN (partner_a,partner_b)),
            purpose TEXT NOT NULL,
            status TEXT NOT NULL DEFAULT 'pending' CHECK(status IN
                ('pending','review','sending','sent','done','cancelled','expired','uncertain','failed')),
            fixed_local TEXT,
            lead_minutes INTEGER CHECK(lead_minutes>0),
            due_at INTEGER NOT NULL,
            quiet_start INTEGER CHECK(quiet_start BETWEEN 0 AND 1439),
            quiet_end INTEGER CHECK(quiet_end BETWEEN 0 AND 1439),
            occurrence INTEGER NOT NULL DEFAULT 1,
            revision INTEGER NOT NULL DEFAULT 1,
            CHECK((event_id IS NULL) = (etag IS NULL)),
            CHECK(event_id IS NOT NULL OR lead_minutes IS NULL),
            CHECK((fixed_local IS NULL) != (lead_minutes IS NULL)),
            CHECK((quiet_start IS NULL) = (quiet_end IS NULL)),
            UNIQUE(chat_id,id),
            FOREIGN KEY(chat_id,event_id) REFERENCES events(chat_id,id),
            FOREIGN KEY(chat_id,update_id) REFERENCES inbox(chat_id,id)
        ) STRICT",
        "CREATE INDEX pending_reminders ON reminders(chat_id,status,due_at)",
        "CREATE INDEX event_reminders ON reminders(chat_id,event_id,status)",
        "ALTER TABLE effects ADD COLUMN reminder_id INTEGER",
        "CREATE UNIQUE INDEX one_delivery ON effects(chat_id,reminder_id,operation_key) WHERE reminder_id IS NOT NULL",
    ] {
        tx.query(statement).statement().await?;
    }
    Ok(())
}
