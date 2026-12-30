use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    for statement in [
        "CREATE TABLE receipts (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            chat_id INTEGER NOT NULL,
            digest BLOB NOT NULL CHECK(length(digest)=32),
            filename TEXT UNIQUE,
            inbox_id INTEGER NOT NULL,
            attempt INTEGER,
            claim_until INTEGER NOT NULL,
            draft_id INTEGER,
            expense_id INTEGER,
            version INTEGER,
            action TEXT,
            shop TEXT,
            items TEXT,
            removed INTEGER NOT NULL DEFAULT 0 CHECK(removed IN (0,1)),
            UNIQUE(chat_id,digest),
            UNIQUE(chat_id,draft_id),
            CHECK(filename IS NOT NULL OR removed=1),
            CHECK(expense_id IS NULL OR (draft_id IS NOT NULL AND version IS NOT NULL AND action IS NOT NULL
                  AND shop IS NOT NULL AND json_type(items)='array')),
            FOREIGN KEY(chat_id,inbox_id) REFERENCES inbox(chat_id,id),
            FOREIGN KEY(chat_id,draft_id) REFERENCES drafts(chat_id,id),
            FOREIGN KEY(chat_id,draft_id,version,action) REFERENCES confirmations(chat_id,draft_id,version,action)
                DEFERRABLE INITIALLY DEFERRED,
            FOREIGN KEY(chat_id,expense_id) REFERENCES expenses(chat_id,id)
        ) STRICT",
        "CREATE UNIQUE INDEX receipt_expense ON receipts(chat_id,expense_id) WHERE removed=0",
    ] {
        tx.query(statement).statement().await?;
    }
    Ok(())
}
