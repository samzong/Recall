use rusqlite::Connection;

pub(super) fn migrate_v31(conn: &Connection) -> anyhow::Result<()> {
    let tx = conn.unchecked_transaction()?;
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS remote_writer_state(
             remote_epoch TEXT PRIMARY KEY,writer_epoch TEXT NOT NULL,next_seq INTEGER NOT NULL,
             prev_digest TEXT,writer_registered INTEGER NOT NULL DEFAULT 0,
             pending_seq INTEGER,pending_journal_json BLOB);
         CREATE TABLE IF NOT EXISTS remote_reader_state(
             remote_epoch TEXT NOT NULL,writer_epoch TEXT NOT NULL,next_seq INTEGER NOT NULL,
             last_digest TEXT,updated_at INTEGER NOT NULL,
             PRIMARY KEY(remote_epoch,writer_epoch));
         CREATE TABLE IF NOT EXISTS remote_journal_outbox(
             remote_epoch TEXT NOT NULL,canonical_key TEXT NOT NULL,entry_json TEXT,
             PRIMARY KEY(remote_epoch,canonical_key));
         CREATE TABLE IF NOT EXISTS scan_roots(
             id INTEGER PRIMARY KEY,source TEXT NOT NULL,root_path TEXT NOT NULL,
             device_uuid TEXT NOT NULL,root_ino INTEGER NOT NULL,cache_version INTEGER NOT NULL,
             parser_signature TEXT NOT NULL,fsevents_since_id INTEGER NOT NULL,
             last_full_scan_ms INTEGER NOT NULL,UNIQUE(source,root_path));
         CREATE TABLE IF NOT EXISTS scan_files(
             root_id INTEGER NOT NULL REFERENCES scan_roots(id) ON DELETE CASCADE,
             rel_or_abs_path TEXT NOT NULL,parent_dir TEXT NOT NULL,mtime_ns INTEGER NOT NULL,
             size INTEGER NOT NULL,ino INTEGER NOT NULL,PRIMARY KEY(root_id,rel_or_abs_path));
         CREATE INDEX IF NOT EXISTS idx_scan_files_parent ON scan_files(root_id,parent_dir);
         CREATE TABLE IF NOT EXISTS scan_file_sessions(
             root_id INTEGER NOT NULL REFERENCES scan_roots(id) ON DELETE CASCADE,
             rel_or_abs_path TEXT NOT NULL,source_id TEXT NOT NULL,
             PRIMARY KEY(root_id,rel_or_abs_path,source_id));
         PRAGMA user_version=31;",
    )?;
    tx.commit()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::init;
    use crate::db::store::Store;

    #[test]
    fn discovery_cache_migration_preserves_schema_30_data_and_foreign_keys() {
        let store = Store::open_in_memory().unwrap();
        store.conn.execute_batch("DROP TABLE scan_file_sessions; DROP TABLE scan_files; DROP TABLE scan_roots; DROP TABLE remote_journal_outbox; DROP TABLE remote_reader_state; DROP TABLE remote_writer_state; PRAGMA user_version=30;").unwrap();
        init(&store.conn).unwrap();
        super::migrate_v31(&store.conn).unwrap();
        assert_eq!(super::super::read_schema_version(&store.conn).unwrap(), 31);
        for table in [
            "remote_writer_state",
            "remote_reader_state",
            "remote_journal_outbox",
            "scan_roots",
            "scan_files",
            "scan_file_sessions",
        ] {
            assert_eq!(
                store
                    .conn
                    .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| row
                        .get::<_, i64>(0))
                    .unwrap(),
                0
            );
        }
        assert!(
            store.conn.execute("INSERT INTO scan_files VALUES (999,'p','d',1,1,1)", []).is_err()
        );
        assert!(
            store.conn.execute("INSERT INTO scan_file_sessions VALUES (999,'p','s')", []).is_err()
        );
    }
}
