use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    for statement in [
        "CREATE UNIQUE INDEX inbox_local ON inbox(chat_id, id)",
        "CREATE INDEX inbox_ready ON inbox(chat_id, bot_id, state, lease_until)",
        "ALTER TABLE household ADD COLUMN preference_version INTEGER NOT NULL DEFAULT 1",
        "ALTER TABLE inbox ADD COLUMN failures INTEGER NOT NULL DEFAULT 0",
        "CREATE TABLE drafts (
            id INTEGER PRIMARY KEY,
            chat_id INTEGER NOT NULL,
            update_id INTEGER NOT NULL,
            request_index INTEGER NOT NULL,
            actor_id INTEGER NOT NULL,
            access_epoch INTEGER NOT NULL,
            purpose TEXT NOT NULL,
            payload TEXT,
            reply_message_id INTEGER,
            version INTEGER NOT NULL DEFAULT 1,
            expires_at INTEGER NOT NULL,
            status TEXT NOT NULL DEFAULT 'pending',
            UNIQUE(chat_id, id),
            UNIQUE(chat_id, update_id, request_index),
            FOREIGN KEY(chat_id, update_id) REFERENCES inbox(chat_id, id)
        )",
        "CREATE INDEX drafts_expiry ON drafts(chat_id, status, expires_at)",
        "CREATE TABLE confirmations (
            chat_id INTEGER NOT NULL,
            draft_id INTEGER NOT NULL,
            version INTEGER NOT NULL,
            action TEXT NOT NULL,
            actor_id INTEGER NOT NULL,
            result_id INTEGER NOT NULL,
            PRIMARY KEY(chat_id, draft_id, version, action),
            UNIQUE(chat_id, draft_id, version),
            FOREIGN KEY(chat_id, draft_id) REFERENCES drafts(chat_id, id)
        )",
        "CREATE TABLE effects (
            id INTEGER PRIMARY KEY,
            chat_id INTEGER NOT NULL,
            bot_id INTEGER NOT NULL,
            actor_id INTEGER NOT NULL,
            update_id INTEGER NOT NULL,
            access_epoch INTEGER NOT NULL,
            operation_key TEXT NOT NULL,
            spec TEXT NOT NULL,
            setup INTEGER NOT NULL,
            state TEXT NOT NULL DEFAULT 'new',
            attempts INTEGER NOT NULL DEFAULT 0,
            failures INTEGER NOT NULL DEFAULT 0,
            lease_until INTEGER,
            provider_ref INTEGER,
            UNIQUE(chat_id,bot_id,operation_key),
            FOREIGN KEY(chat_id,update_id) REFERENCES inbox(chat_id, id)
        )",
        "CREATE INDEX effects_ready ON effects(chat_id,bot_id,state,lease_until)",
        "CREATE TABLE buttons (
            token TEXT PRIMARY KEY NOT NULL,
            chat_id INTEGER NOT NULL,
            access_epoch INTEGER NOT NULL,
            message_id INTEGER NOT NULL,
            action TEXT NOT NULL,
            permitted_a INTEGER NOT NULL,
            permitted_b INTEGER NOT NULL,
            draft_id INTEGER NOT NULL,
            version INTEGER NOT NULL,
            FOREIGN KEY(chat_id,draft_id) REFERENCES drafts(chat_id,id)
        )",
        "CREATE INDEX buttons_target ON buttons(chat_id, draft_id, version)",
    ] {
        tx.query(statement).statement().await?;
    }
    Ok(())
}
