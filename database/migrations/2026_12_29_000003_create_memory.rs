use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    for statement in [
        // A forgotten ID must never resolve to a new source, even after deleting the last row.
        "CREATE TABLE notes (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            chat_id INTEGER NOT NULL REFERENCES household(chat_id),
            author INTEGER NOT NULL,
            editor INTEGER,
            source_message_id INTEGER,
            on_date TEXT NOT NULL,
            recorded_at INTEGER NOT NULL,
            review_on TEXT,
            version INTEGER NOT NULL DEFAULT 1,
            wording TEXT NOT NULL,
            labels TEXT NOT NULL,
            quantity INTEGER CHECK (quantity > 0),
            unit TEXT,
            serves INTEGER CHECK (serves > 0),
            receipt_id INTEGER,
            event_id INTEGER,
            decision_id INTEGER,
            approved_decision_id INTEGER,
            UNIQUE (chat_id,approved_decision_id)
        )",
        "CREATE VIRTUAL TABLE memory_fts USING fts5(wording,labels,content='notes',content_rowid='id')",
        "INSERT INTO memory_fts(memory_fts,rank) VALUES('secure-delete',1)",
        "CREATE TRIGGER index_note AFTER INSERT ON notes BEGIN
            INSERT INTO memory_fts(rowid,wording,labels) VALUES(new.id,new.wording,new.labels);
         END",
        "CREATE TRIGGER replace_note AFTER UPDATE OF wording,labels ON notes BEGIN
            INSERT INTO memory_fts(memory_fts,rowid,wording,labels) VALUES('delete',old.id,old.wording,old.labels);
            INSERT INTO memory_fts(rowid,wording,labels) VALUES(new.id,new.wording,new.labels);
         END",
        "CREATE TRIGGER remove_note AFTER DELETE ON notes BEGIN
            INSERT INTO memory_fts(memory_fts,rowid,wording,labels) VALUES('delete',old.id,old.wording,old.labels);
         END",
        "ALTER TABLE drafts ADD COLUMN note_id INTEGER",
        "ALTER TABLE drafts ADD COLUMN note_version INTEGER",
        "ALTER TABLE drafts ADD COLUMN note_author INTEGER",
        "CREATE INDEX draft_note ON drafts(chat_id,note_id,status)",
    ] {
        tx.query(statement).statement().await?;
    }
    Ok(())
}
