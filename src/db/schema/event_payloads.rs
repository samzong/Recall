use rusqlite::Connection;

pub(super) fn migrate_v29(conn: &Connection) -> anyhow::Result<()> {
    let tx = conn.unchecked_transaction()?;
    super::add_column_if_missing(
        &tx,
        "ALTER TABLE session_events ADD COLUMN payload_state INTEGER NOT NULL DEFAULT 0",
    )?;
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS session_event_payloads (
             event_id INTEGER PRIMARY KEY REFERENCES session_events(id) ON DELETE CASCADE,
             codec_version INTEGER NOT NULL,
             raw_bytes INTEGER NOT NULL CHECK(raw_bytes >= 0),
             raw_digest BLOB NOT NULL,
             body BLOB NOT NULL
         );
         CREATE INDEX IF NOT EXISTS idx_session_events_inline_payload
             ON session_events(id) WHERE payload_state = 0;
         INSERT INTO background_job_state(job, phase, detail, updated_at)
         SELECT 'event_payload_compression',
                CASE WHEN EXISTS(SELECT 1 FROM session_events WHERE payload_state = 0)
                     THEN 'backfill' ELSE 'done' END,
                '{\"cursor\":0}', unixepoch() * 1000
         ON CONFLICT(job) DO NOTHING;",
    )?;
    super::remote_pending::install_event_payload_triggers(&tx)?;
    tx.execute_batch("PRAGMA user_version=29;")?;
    tx.commit()?;
    Ok(())
}
