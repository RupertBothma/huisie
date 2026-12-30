use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    for statement in [
        "ALTER TABLE drafts ADD COLUMN amount_update_id INTEGER",
        "CREATE TABLE proposals (
            chat_id INTEGER NOT NULL,
            proposal_id INTEGER NOT NULL,
            version INTEGER NOT NULL,
            access_epoch INTEGER NOT NULL,
            source_update_id INTEGER NOT NULL,
            details TEXT NOT NULL CHECK(json_valid(details)),
            period TEXT GENERATED ALWAYS AS (json_extract(details,'$.period')) STORED NOT NULL,
            impact TEXT NOT NULL CHECK(json_valid(impact)),
            status TEXT NOT NULL CHECK(status IN ('open','editing','expired','declined','superseded','applied')),
            created_at INTEGER NOT NULL,
            expires_at INTEGER NOT NULL,
            PRIMARY KEY(chat_id,proposal_id,version),
            FOREIGN KEY(chat_id,proposal_id) REFERENCES drafts(chat_id,id),
            FOREIGN KEY(chat_id,source_update_id) REFERENCES inbox(chat_id,id)
        ) STRICT",
        "CREATE TRIGGER immutable_proposal BEFORE UPDATE OF
            chat_id,proposal_id,version,access_epoch,source_update_id,details,impact,created_at,expires_at ON proposals
         BEGIN SELECT RAISE(ABORT,'Create a new proposal version'); END",
        "CREATE UNIQUE INDEX one_pending_proposal ON proposals(chat_id,proposal_id)
            WHERE status IN ('open','editing')",
        "CREATE INDEX proposals_period ON proposals(chat_id,status,period)",
        "CREATE TABLE votes (
            chat_id INTEGER NOT NULL,
            proposal_id INTEGER NOT NULL,
            version INTEGER NOT NULL,
            actor_id INTEGER NOT NULL,
            update_id INTEGER NOT NULL,
            voted_at INTEGER NOT NULL,
            PRIMARY KEY(chat_id,proposal_id,version,actor_id),
            UNIQUE(chat_id,update_id),
            FOREIGN KEY(chat_id,proposal_id,version) REFERENCES proposals(chat_id,proposal_id,version),
            FOREIGN KEY(chat_id,update_id) REFERENCES inbox(chat_id,id)
        ) STRICT",
        "CREATE TABLE decisions (
            chat_id INTEGER NOT NULL,
            proposal_id INTEGER NOT NULL,
            version INTEGER NOT NULL,
            approver_a INTEGER NOT NULL,
            approver_b INTEGER NOT NULL CHECK(approver_b<>approver_a),
            applied_at INTEGER NOT NULL,
            PRIMARY KEY(chat_id,proposal_id),
            FOREIGN KEY(chat_id,proposal_id,version,approver_a) REFERENCES votes(chat_id,proposal_id,version,actor_id),
            FOREIGN KEY(chat_id,proposal_id,version,approver_b) REFERENCES votes(chat_id,proposal_id,version,actor_id)
        ) STRICT",
        "CREATE TRIGGER retire_approvals AFTER UPDATE OF access_epoch ON household
         WHEN new.access_epoch<>old.access_epoch BEGIN
            UPDATE proposals SET status='superseded' WHERE chat_id=new.chat_id
                AND status IN ('open','editing') AND access_epoch<>new.access_epoch;
         END",
    ] {
        tx.query(statement).statement().await?;
    }
    Ok(())
}
