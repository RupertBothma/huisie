use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    for statement in [
        "CREATE TABLE goal_plans (
            chat_id INTEGER PRIMARY KEY REFERENCES household(chat_id),
            capacity INTEGER NOT NULL CHECK(capacity>=0),
            revision INTEGER NOT NULL DEFAULT 1 CHECK(revision>0)
        ) STRICT",
        "CREATE TABLE goals (
            id INTEGER PRIMARY KEY,
            chat_id INTEGER NOT NULL REFERENCES household(chat_id),
            name TEXT NOT NULL COLLATE NOCASE,
            target INTEGER CHECK(target>0),
            deadline TEXT,
            priority INTEGER NOT NULL DEFAULT 1 CHECK(priority>0),
            owner TEXT CHECK(owner IN ('Partner A','Partner B','Both')),
            next_task TEXT,
            review_date TEXT,
            status TEXT NOT NULL DEFAULT 'idea' CHECK(status IN ('idea','active','paused')),
            monthly INTEGER NOT NULL DEFAULT 0 CHECK(monthly>=0),
            protected INTEGER NOT NULL DEFAULT 0 CHECK(protected BETWEEN 0 AND monthly),
            CHECK(status='active' OR protected=0),
            CHECK(status!='idea' OR monthly=0),
            UNIQUE(chat_id,id),
            UNIQUE(chat_id,name)
        ) STRICT",
        "CREATE TABLE goal_deposits (
            id INTEGER PRIMARY KEY,
            chat_id INTEGER NOT NULL,
            goal_id INTEGER NOT NULL,
            amount INTEGER NOT NULL CHECK(amount>0),
            deposit_date TEXT NOT NULL,
            draft_id INTEGER,
            version INTEGER,
            action TEXT,
            CHECK((draft_id IS NULL AND version IS NULL AND action IS NULL)
               OR (draft_id IS NOT NULL AND version IS NOT NULL AND action IS NOT NULL)),
            UNIQUE(chat_id,draft_id,version),
            FOREIGN KEY(chat_id,goal_id) REFERENCES goals(chat_id,id),
            FOREIGN KEY(chat_id,draft_id,version,action) REFERENCES confirmations(chat_id,draft_id,version,action)
                DEFERRABLE INITIALLY DEFERRED
        ) STRICT",
        "CREATE INDEX deposits_by_goal ON goal_deposits(chat_id,goal_id,deposit_date)",
        "CREATE TABLE goal_rates (
            chat_id INTEGER NOT NULL,
            goal_id INTEGER NOT NULL,
            period TEXT NOT NULL,
            monthly INTEGER NOT NULL CHECK(monthly>=0),
            priority INTEGER NOT NULL CHECK(priority>0),
            status TEXT NOT NULL CHECK(status IN ('active','paused')),
            proposal_id INTEGER NOT NULL,
            PRIMARY KEY(chat_id,goal_id,period),
            FOREIGN KEY(chat_id,goal_id) REFERENCES goals(chat_id,id),
            FOREIGN KEY(chat_id,proposal_id) REFERENCES decisions(chat_id,proposal_id)
                DEFERRABLE INITIALLY DEFERRED
        ) STRICT",
        "CREATE TABLE goal_overrides (
            chat_id INTEGER NOT NULL,
            goal_id INTEGER NOT NULL,
            period TEXT NOT NULL,
            monthly INTEGER NOT NULL CHECK(monthly>=0),
            proposal_id INTEGER NOT NULL,
            PRIMARY KEY(chat_id,goal_id,period),
            FOREIGN KEY(chat_id,goal_id) REFERENCES goals(chat_id,id),
            FOREIGN KEY(chat_id,proposal_id) REFERENCES decisions(chat_id,proposal_id)
                DEFERRABLE INITIALLY DEFERRED
        ) STRICT",
    ] {
        tx.query(statement).statement().await?;
    }
    Ok(())
}
