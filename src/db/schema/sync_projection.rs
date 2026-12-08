use rusqlite::Connection;

pub(super) fn migrate_v30(conn: &Connection) -> anyhow::Result<()> {
    let tx = conn.unchecked_transaction()?;
    for column in [
        "kind TEXT",
        "sync_id TEXT",
        "left_digest TEXT",
        "right_digest TEXT",
        "metadata_format INTEGER",
    ] {
        super::add_column_if_missing(
            &tx,
            &format!("ALTER TABLE sync_objects ADD COLUMN {column}"),
        )?;
    }
    for column in [
        "parent TEXT",
        "parent_sessions_json TEXT",
        "record_fingerprint TEXT",
        "source TEXT",
        "source_id TEXT",
        "message_count INTEGER",
        "updated_at INTEGER",
        "raw_size INTEGER",
        "payload_state TEXT NOT NULL DEFAULT 'UNKNOWN'",
    ] {
        super::add_column_if_missing(
            &tx,
            &format!("ALTER TABLE sync_revisions ADD COLUMN {column}"),
        )?;
    }
    tx.execute_batch(
        "CREATE INDEX IF NOT EXISTS idx_sync_objects_owner ON sync_objects(kind,sync_id,digest);
         CREATE INDEX IF NOT EXISTS idx_sync_objects_left ON sync_objects(left_digest,digest) WHERE kind='association';
         CREATE INDEX IF NOT EXISTS idx_sync_objects_right ON sync_objects(right_digest,digest) WHERE kind='association';
         CREATE INDEX IF NOT EXISTS idx_sync_objects_unprojected ON sync_objects(digest) WHERE kind IS NULL;
         CREATE INDEX IF NOT EXISTS idx_sync_revisions_unprojected ON sync_revisions(digest) WHERE record_fingerprint IS NULL;
         CREATE TABLE IF NOT EXISTS sync_pending_metadata(digest TEXT PRIMARY KEY,reason TEXT NOT NULL);
         CREATE TABLE IF NOT EXISTS remote_presence(
             remote_epoch TEXT NOT NULL,canonical_key TEXT NOT NULL,physical_key TEXT NOT NULL,
             size INTEGER NOT NULL,base_digest TEXT,confirmed_generation INTEGER NOT NULL,
             PRIMARY KEY(remote_epoch,canonical_key));
         CREATE TABLE IF NOT EXISTS remote_outbox(
             remote_epoch TEXT NOT NULL,canonical_key TEXT NOT NULL,
             PRIMARY KEY(remote_epoch,canonical_key));
         INSERT INTO background_job_state(job,phase,detail,updated_at)
         SELECT 'sync_projection',CASE WHEN EXISTS(SELECT 1 FROM sync_objects WHERE kind IS NULL)
             OR EXISTS(SELECT 1 FROM sync_revisions WHERE record_fingerprint IS NULL)
             THEN 'backfill' ELSE 'done' END,'{}',unixepoch()*1000
         ON CONFLICT(job) DO NOTHING;"
    )?;
    for event in ["INSERT", "UPDATE OF session_id"] {
        let name = if event == "INSERT" { "insert" } else { "update" };
        tx.execute_batch(&format!(
            "CREATE TRIGGER IF NOT EXISTS sync_metadata_alias_{name} AFTER {event} ON sync_aliases BEGIN
             INSERT INTO sync_pending_metadata SELECT digest,'alias' FROM sync_objects
                 WHERE kind='locations' AND sync_id=NEW.sync_id ON CONFLICT DO NOTHING;
             INSERT INTO sync_pending_metadata SELECT o.digest,'alias' FROM sync_revisions r
                 JOIN sync_objects o ON o.left_digest=r.digest AND o.kind='association'
                 WHERE r.sync_id=NEW.sync_id ON CONFLICT DO NOTHING;
             INSERT INTO sync_pending_metadata SELECT o.digest,'alias' FROM sync_revisions r
                 JOIN sync_objects o ON o.right_digest=r.digest AND o.kind='association'
                 WHERE r.sync_id=NEW.sync_id ON CONFLICT DO NOTHING;
             END;"
        ))?;
    }
    tx.execute_batch(
        "CREATE TRIGGER IF NOT EXISTS sync_metadata_revision_insert AFTER INSERT ON sync_revisions BEGIN
         INSERT INTO sync_pending_metadata SELECT digest,'revision' FROM sync_objects
             WHERE kind='association' AND left_digest=NEW.digest ON CONFLICT DO NOTHING;
         INSERT INTO sync_pending_metadata SELECT digest,'revision' FROM sync_objects
             WHERE kind='association' AND right_digest=NEW.digest ON CONFLICT DO NOTHING;
         END;
         PRAGMA user_version=30;"
    )?;
    tx.commit()?;
    Ok(())
}
