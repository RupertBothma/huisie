use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    for statement in [
        "ALTER TABLE goal_deposits ADD COLUMN opening INTEGER NOT NULL DEFAULT 0 CHECK(opening IN (0,1))",
        "CREATE TABLE financial_profiles (
            chat_id INTEGER PRIMARY KEY REFERENCES household(chat_id),
            profile TEXT NOT NULL CHECK(json_valid(profile)),
            ledger_at_check INTEGER NOT NULL,
            spent_at_check INTEGER NOT NULL,
            checked_by INTEGER NOT NULL,
            checked_at INTEGER NOT NULL,
            revision INTEGER NOT NULL DEFAULT 1
        ) STRICT",
        "CREATE TABLE goal_terms (
            chat_id INTEGER NOT NULL,
            goal_id INTEGER NOT NULL,
            terms TEXT NOT NULL CHECK(json_valid(terms)),
            PRIMARY KEY(chat_id,goal_id),
            FOREIGN KEY(chat_id,goal_id) REFERENCES goals(chat_id,id)
        ) STRICT",
        "CREATE TABLE plan_options (
            id INTEGER PRIMARY KEY,
            chat_id INTEGER NOT NULL,
            goal_id INTEGER NOT NULL,
            label TEXT NOT NULL,
            proposed TEXT NOT NULL CHECK(json_valid(proposed)),
            author INTEGER NOT NULL,
            created_at INTEGER NOT NULL,
            FOREIGN KEY(chat_id,goal_id) REFERENCES goals(chat_id,id)
        ) STRICT",
        "CREATE INDEX options_for_card ON plan_options(chat_id,goal_id,id)",
        "CREATE TABLE skipped_deposits (
            chat_id INTEGER NOT NULL,
            goal_id INTEGER NOT NULL,
            period TEXT NOT NULL,
            actor_id INTEGER NOT NULL,
            PRIMARY KEY(chat_id,goal_id,period),
            FOREIGN KEY(chat_id,goal_id) REFERENCES goals(chat_id,id)
        ) STRICT",
        "CREATE TABLE goal_payments (
            id INTEGER PRIMARY KEY,
            chat_id INTEGER NOT NULL,
            goal_id INTEGER NOT NULL,
            amount INTEGER NOT NULL CHECK(amount<>0),
            on_date TEXT NOT NULL,
            actor_id INTEGER NOT NULL,
            draft_id INTEGER NOT NULL,
            UNIQUE(chat_id,draft_id),
            FOREIGN KEY(chat_id,draft_id) REFERENCES drafts(chat_id,id),
            FOREIGN KEY(chat_id,goal_id) REFERENCES goals(chat_id,id)
        ) STRICT",
        "CREATE TABLE released_holds (
            chat_id INTEGER NOT NULL,
            reservation_id INTEGER NOT NULL,
            decision_id INTEGER NOT NULL,
            PRIMARY KEY(chat_id,reservation_id),
            FOREIGN KEY(chat_id,reservation_id) REFERENCES reservations(chat_id,id),
            FOREIGN KEY(chat_id,decision_id) REFERENCES decisions(chat_id,proposal_id) DEFERRABLE INITIALLY DEFERRED
        ) STRICT",
        "CREATE TABLE board_devices (
            code TEXT PRIMARY KEY NOT NULL,
            expires_at INTEGER NOT NULL,
            actor_id INTEGER,
            chat_id INTEGER REFERENCES household(chat_id),
            access_epoch INTEGER
        ) STRICT",
        "CREATE INDEX board_expiry ON board_devices(expires_at)",
        "CREATE TABLE board_requests (
            chat_id INTEGER NOT NULL,
            actor_id INTEGER NOT NULL,
            request_id TEXT NOT NULL,
            inbox_id INTEGER NOT NULL,
            PRIMARY KEY(chat_id,actor_id,request_id),
            UNIQUE(chat_id,inbox_id),
            FOREIGN KEY(chat_id,inbox_id) REFERENCES inbox(chat_id,id)
        ) STRICT",
    ] {
        tx.query(statement).statement().await?;
    }
    Ok(())
}
