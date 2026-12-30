use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    for statement in [
        "CREATE TABLE event_operations (
            id INTEGER PRIMARY KEY,
            chat_id INTEGER NOT NULL,
            draft_id INTEGER NOT NULL,
            version INTEGER NOT NULL,
            action TEXT NOT NULL,
            inbox_id INTEGER NOT NULL,
            calendar_id TEXT NOT NULL,
            google_id TEXT NOT NULL,
            operation TEXT NOT NULL UNIQUE,
            proposal TEXT,
            state TEXT NOT NULL CHECK(state IN ('pending','uncertain','saved','superseded','failed')),
            UNIQUE(chat_id,draft_id,version),
            UNIQUE(chat_id,calendar_id,google_id,operation),
            FOREIGN KEY(chat_id,inbox_id) REFERENCES inbox(chat_id,id),
            FOREIGN KEY(chat_id,draft_id,version,action) REFERENCES confirmations(chat_id,draft_id,version,action)
                DEFERRABLE INITIALLY DEFERRED
        ) STRICT",
        "CREATE UNIQUE INDEX one_event_edit ON event_operations(chat_id,calendar_id,google_id)
            WHERE state IN ('pending','uncertain')",
        "CREATE TABLE events (
            id INTEGER PRIMARY KEY,
            chat_id INTEGER NOT NULL,
            calendar_id TEXT NOT NULL,
            google_id TEXT NOT NULL,
            operation TEXT NOT NULL,
            html_link TEXT NOT NULL,
            etag TEXT NOT NULL,
            start_at INTEGER NOT NULL,
            end_at INTEGER NOT NULL CHECK(end_at>start_at),
            title TEXT NOT NULL,
            place TEXT,
            notes TEXT,
            guests INTEGER,
            status TEXT NOT NULL CHECK(status IN ('active','cancelled')),
            reminder_request TEXT,
            revision INTEGER NOT NULL DEFAULT 1,
            UNIQUE(chat_id,id),
            UNIQUE(calendar_id,google_id),
            FOREIGN KEY(chat_id,calendar_id,google_id,operation)
                REFERENCES event_operations(chat_id,calendar_id,google_id,operation)
        ) STRICT"
    ] {
        tx.query(statement).statement().await?;
    }
    Ok(())
}
