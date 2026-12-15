use rusqlite::{Connection, Transaction, TransactionBehavior};

pub(super) fn migrate_v35(conn: &Connection) -> anyhow::Result<()> {
    let tx = Transaction::new_unchecked(conn, TransactionBehavior::Immediate)?;
    if super::read_schema_version(&tx)? >= 35 {
        return Ok(());
    }
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS ignored_native_sessions (
             source TEXT NOT NULL,
             source_id TEXT NOT NULL,
             original_session_id TEXT,
             primary_sync_id TEXT,
             team_retracted INTEGER NOT NULL DEFAULT 0 CHECK (team_retracted IN (0, 1)),
             ignored_at INTEGER NOT NULL,
             PRIMARY KEY (source, source_id)
         );
         CREATE TABLE IF NOT EXISTS ignored_sync_ids (
             sync_id TEXT PRIMARY KEY,
             original_session_id TEXT,
             source TEXT,
             source_id TEXT,
             team_retracted INTEGER NOT NULL DEFAULT 0 CHECK (team_retracted IN (0, 1)),
             ignored_at INTEGER NOT NULL
         );
         CREATE INDEX IF NOT EXISTS idx_ignored_sync_ids_source
             ON ignored_sync_ids(source, source_id);
         PRAGMA user_version = 35;",
    )?;
    tx.commit()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::{SCHEMA_VERSION, init, read_schema_version};
    use crate::db::store::Store;

    #[test]
    fn migration_upgrades_schema_34_to_35_and_is_idempotent() {
        let store = Store::open_in_memory().unwrap();
        store
            .conn
            .execute_batch(
                "DROP INDEX IF EXISTS idx_ignored_sync_ids_source;
                 DROP TABLE IF EXISTS ignored_sync_ids;
                 DROP TABLE IF EXISTS ignored_native_sessions;
                 PRAGMA user_version = 34;",
            )
            .unwrap();
        assert_eq!(read_schema_version(&store.conn).unwrap(), 34);
        init(&store.conn).unwrap();
        assert_eq!(read_schema_version(&store.conn).unwrap(), SCHEMA_VERSION);
        super::migrate_v35(&store.conn).unwrap();
        assert_eq!(read_schema_version(&store.conn).unwrap(), SCHEMA_VERSION);
        for table in ["ignored_native_sessions", "ignored_sync_ids"] {
            let exists: bool = store
                .conn
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1)",
                    [table],
                    |row| row.get(0),
                )
                .unwrap();
            assert!(exists, "{table}");
        }
    }
}
