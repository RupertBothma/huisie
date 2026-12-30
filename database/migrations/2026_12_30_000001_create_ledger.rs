use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    for statement in [
        "CREATE TABLE budgets (
            chat_id INTEGER NOT NULL REFERENCES household(chat_id),
            period TEXT NOT NULL,
            category TEXT NOT NULL,
            limit_cents INTEGER CHECK(limit_cents >= 0),
            revision INTEGER NOT NULL CHECK(revision > 0),
            PRIMARY KEY(chat_id,period,category)
        ) STRICT",
        "CREATE TABLE expenses (
            id INTEGER PRIMARY KEY,
            chat_id INTEGER NOT NULL,
            period TEXT NOT NULL,
            category TEXT NOT NULL,
            amount INTEGER NOT NULL CHECK(amount > 0),
            on_date TEXT NOT NULL CHECK(substr(on_date,1,7) = period),
            shop TEXT,
            actor_id INTEGER NOT NULL,
            recorded_at INTEGER NOT NULL,
            draft_id INTEGER NOT NULL,
            version INTEGER NOT NULL,
            action TEXT NOT NULL,
            UNIQUE(chat_id,id),
            UNIQUE(chat_id,draft_id,version,action),
            FOREIGN KEY(chat_id,period,category) REFERENCES budgets(chat_id,period,category),
            FOREIGN KEY(chat_id,draft_id,version,action) REFERENCES confirmations(chat_id,draft_id,version,action)
                DEFERRABLE INITIALLY DEFERRED
        ) STRICT",
        "CREATE INDEX expenses_period ON expenses(chat_id,period,category,on_date,id)",
        "CREATE TABLE reversals (
            chat_id INTEGER NOT NULL,
            expense_id INTEGER NOT NULL,
            actor_id INTEGER NOT NULL,
            recorded_at INTEGER NOT NULL,
            draft_id INTEGER NOT NULL,
            version INTEGER NOT NULL,
            action TEXT NOT NULL,
            PRIMARY KEY(chat_id,expense_id),
            UNIQUE(chat_id,draft_id,version,action),
            FOREIGN KEY(chat_id,expense_id) REFERENCES expenses(chat_id,id),
            FOREIGN KEY(chat_id,draft_id,version,action) REFERENCES confirmations(chat_id,draft_id,version,action)
                DEFERRABLE INITIALLY DEFERRED
        ) STRICT",
        "CREATE TABLE reservations (
            id INTEGER PRIMARY KEY,
            chat_id INTEGER NOT NULL,
            period TEXT NOT NULL,
            category TEXT NOT NULL,
            amount INTEGER NOT NULL CHECK(amount > 0),
            purpose TEXT NOT NULL,
            decision_id INTEGER NOT NULL,
            UNIQUE(chat_id,id),
            UNIQUE(chat_id,decision_id),
            FOREIGN KEY(chat_id,period,category) REFERENCES budgets(chat_id,period,category)
        ) STRICT",
        "CREATE INDEX reservations_period ON reservations(chat_id,period,category)",
        "CREATE TABLE draws (
            chat_id INTEGER NOT NULL,
            expense_id INTEGER NOT NULL,
            reservation_id INTEGER NOT NULL,
            amount INTEGER NOT NULL CHECK(amount > 0),
            PRIMARY KEY(chat_id,expense_id),
            FOREIGN KEY(chat_id,expense_id) REFERENCES expenses(chat_id,id),
            FOREIGN KEY(chat_id,reservation_id) REFERENCES reservations(chat_id,id)
        ) STRICT",
        "CREATE INDEX draws_reservation ON draws(chat_id,reservation_id)",
        "CREATE VIEW confirmed_expenses AS
            SELECT e.* FROM expenses e WHERE NOT EXISTS (
                SELECT 1 FROM reversals r WHERE r.chat_id=e.chat_id AND r.expense_id=e.id
            )",
        "CREATE VIEW unspent_reservations AS
            SELECT r.*,r.amount - coalesce((
                SELECT sum(d.amount) FROM draws d JOIN confirmed_expenses e
                    ON e.chat_id=d.chat_id AND e.id=d.expense_id
                WHERE d.chat_id=r.chat_id AND d.reservation_id=r.id
            ),0) AS outstanding FROM reservations r",
        "ALTER TABLE drafts ADD COLUMN expense_id INTEGER",
    ] {
        tx.query(statement).statement().await?;
    }
    Ok(())
}
