use super::read_schema_version;
use rusqlite::Connection;

pub(super) fn recover_existing_rollout_column(conn: &Connection) -> anyhow::Result<()> {
    let tx = rusqlite::Transaction::new_unchecked(conn, rusqlite::TransactionBehavior::Immediate)?;
    if read_schema_version(&tx)? == 40
        && tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('event_prefixes')
         WHERE name='rollout' AND type='BLOB' AND [notnull]=0)",
            [],
            |row| row.get::<_, bool>(0),
        )?
    {
        tx.execute_batch("PRAGMA user_version=41;")?;
    }
    tx.commit()?;
    Ok(())
}

pub(super) fn migrate_v41(conn: &Connection) -> anyhow::Result<()> {
    let tx = rusqlite::Transaction::new_unchecked(conn, rusqlite::TransactionBehavior::Immediate)?;
    if read_schema_version(&tx)? < 41 {
        tx.execute_batch(
            "ALTER TABLE event_prefixes ADD COLUMN rollout BLOB;
            PRAGMA user_version=41;",
        )?;
    }
    tx.commit()?;
    Ok(())
}

pub(super) fn migrate_v40(conn: &Connection) -> anyhow::Result<()> {
    let tx = rusqlite::Transaction::new_unchecked(conn, rusqlite::TransactionBehavior::Immediate)?;
    if read_schema_version(&tx)? >= 40 {
        return Ok(());
    }
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS event_prefixes (
            session_id TEXT PRIMARY KEY REFERENCES sessions(id) ON DELETE CASCADE,
            event_count INTEGER NOT NULL, digest BLOB NOT NULL
        ) WITHOUT ROWID;",
    )?;
    for table in ["session_events", "session_event_payloads", "event_files"] {
        for (op, rows) in
            [("insert", &["new"][..]), ("update", &["old", "new"][..]), ("delete", &["old"][..])]
        {
            let ids = rows
                .iter()
                .map(|row| {
                    if table == "session_events" {
                        format!("{row}.session_id")
                    } else {
                        format!("(SELECT session_id FROM session_events WHERE id={row}.event_id)")
                    }
                })
                .collect::<Vec<_>>()
                .join(",");
            tx.execute_batch(&format!(
                "CREATE TRIGGER IF NOT EXISTS invalidate_event_prefix_{table}_{op}
                AFTER {op} ON {table} BEGIN
                    DELETE FROM event_prefixes WHERE session_id IN ({ids});
                END;"
            ))?;
        }
    }
    tx.execute_batch("PRAGMA user_version=40;")?;
    tx.commit()?;
    Ok(())
}

pub(super) fn migrate_v39(conn: &Connection) -> anyhow::Result<()> {
    let tx = rusqlite::Transaction::new_unchecked(conn, rusqlite::TransactionBehavior::Immediate)?;
    if read_schema_version(&tx)? >= 39 {
        return Ok(());
    }
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS sync_snapshots (
            source TEXT PRIMARY KEY, clean INTEGER NOT NULL, inventory BLOB NOT NULL
         );
         CREATE TABLE IF NOT EXISTS sync_targets (
            source TEXT NOT NULL, source_id TEXT NOT NULL, files BLOB,
            PRIMARY KEY(source,source_id),
            FOREIGN KEY(source,source_id) REFERENCES native_bindings(source,source_id) ON DELETE CASCADE
         );
         CREATE TRIGGER IF NOT EXISTS invalidate_sync_target
         AFTER UPDATE OF source,source_id,updated_at,message_count,source_file_path ON sessions BEGIN
            INSERT INTO sync_targets(source, source_id, files)
                SELECT source, source_id, NULL FROM native_bindings
                WHERE session_id=old.id AND (EXISTS (SELECT 1 FROM sync_snapshots WHERE source=old.source)
                    OR EXISTS (SELECT 1 FROM sync_targets WHERE source=old.source AND source_id=old.source_id))
                ON CONFLICT(source,source_id) DO UPDATE SET files=NULL;
         END;",
    )?;
    for table in [
        "native_bindings",
        "sessions",
        "ignored_native_sessions",
        "session_locations",
        "event_session_state",
        "usage_session_state",
        "hosts",
        "scan_roots",
    ] {
        for (operation, records) in
            [("insert", &["new"][..]), ("update", &["old", "new"][..]), ("delete", &["old"][..])]
        {
            let filter = match table {
                "hosts" => "1".to_owned(),
                _ => records.iter().map(|record| match table {
                    "session_locations" | "event_session_state" | "usage_session_state" =>
                        format!("source = (SELECT source FROM native_bindings WHERE session_id = {record}.session_id)"),
                    _ => format!("source = {record}.source"),
                }).collect::<Vec<_>>().join(" OR "),
            };
            tx.execute_batch(&format!(
                "CREATE TRIGGER IF NOT EXISTS invalidate_snapshot_{table}_{operation}
                 AFTER {operation} ON {table} BEGIN
                    UPDATE sync_snapshots SET clean = 0 WHERE clean = 1 AND ({filter});
                 END;"
            ))?;
        }
    }
    tx.execute_batch("PRAGMA user_version = 39;")?;
    tx.commit()?;
    Ok(())
}
