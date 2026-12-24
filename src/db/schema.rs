use rusqlite::{Connection, OptionalExtension};

mod discovery_cache;
mod event_payloads;
mod export_changes;
mod export_wait;
mod ignored_sessions;
mod legacy;
mod remote_pending;
mod sync_cache;
mod sync_projection;
mod team_lineage;
mod trigram;
mod usage_index;
use legacy::*;
pub(crate) use usage_index::{REVISION_COMPRESSION_JOB, SKILL_USAGE_JOB, USAGE_INDEX_JOB};

const V12_SCHEMA_VERSION: i64 = 12;
pub(crate) const SCHEMA_VERSION: i64 = 44;

pub(crate) fn init(conn: &Connection) -> anyhow::Result<()> {
    ensure_supported_version(conn)?;
    export_changes::register_digest(conn)?;
    let version: i64 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    if version < 1 {
        migrate_v1(conn)?;
    }
    if version < 2 {
        migrate_v2(conn)?;
    }
    if version < 3 {
        migrate_v3(conn)?;
    }
    if version < 4 {
        migrate_v4(conn)?;
    }
    if version < 5 {
        migrate_v5(conn)?;
    }
    if version < 6 {
        migrate_v6(conn)?;
    }
    if version < 7 {
        migrate_v7(conn)?;
    }
    if version < 8 {
        migrate_v8(conn)?;
    }
    if version < 9 {
        migrate_v9(conn)?;
    }
    if version < 10 {
        migrate_v10(conn)?;
    }
    if version < 11 {
        migrate_v11(conn)?;
    }
    let version = read_schema_version(conn)?;
    if version < 13 {
        migrate_v13(conn)?;
    }
    if version < 14 {
        migrate_v14(conn)?;
    }
    if version < 15 {
        migrate_v15(conn)?;
    }
    if version < 16 {
        migrate_v16(conn)?;
    }
    if version < 17 {
        migrate_v17(conn)?;
    }
    if version < 18 {
        migrate_v18(conn)?;
    }
    if version < 19 {
        remote_pending::migrate_v19(conn)?;
    }
    if version < 20 {
        trigram::migrate_v20(conn)?;
    }
    if version < 21 {
        usage_index::migrate_v21(conn)?;
    }
    if version < 22 {
        usage_index::migrate_v22(conn)?;
    }
    if version < 23 {
        usage_index::migrate_v23(conn)?;
    }
    if version < 24 {
        usage_index::migrate_v24(conn)?;
    }
    if version < 25 {
        migrate_v25(conn)?;
    }
    if version < 26 {
        super::short_index::migrate_v26(conn)?;
    }
    if version < 27 {
        migrate_v27(conn)?;
    }
    if version < 28 {
        migrate_v28(conn)?;
    }
    if version < 29 {
        event_payloads::migrate_v29(conn)?;
    }
    if version < 30 {
        sync_projection::migrate_v30(conn)?;
    }
    if version < 31 {
        discovery_cache::migrate_v31(conn)?;
    }
    if version < 32 {
        super::short_index::migrate_v32(conn)?;
    }
    if version < 33 {
        team_lineage::migrate_v33(conn)?;
    }
    if version < 34 {
        usage_index::migrate_v34(conn)?;
    }
    if version < 35 {
        ignored_sessions::migrate_v35(conn)?;
    }
    if version < 36 {
        export_changes::migrate_v36(conn)?;
    }
    if version < 37 {
        export_wait::migrate_v37(conn)?;
    }
    if version < 38 {
        migrate_v38(conn)?;
    }
    if version < 39 {
        sync_cache::migrate_v39(conn)?;
    }
    if version < 40 {
        sync_cache::migrate_v40(conn)?;
    }
    if version < 41 {
        sync_cache::recover_existing_rollout_column(conn)?;
        sync_cache::migrate_v41(conn)?;
    }
    if version < 42 {
        migrate_v42(conn)?;
    }
    if version < 43 {
        migrate_v43(conn)?;
    }
    if version < 44 {
        migrate_v44(conn)?;
    }
    Ok(())
}

fn migrate_v44(conn: &Connection) -> anyhow::Result<()> {
    let tx = rusqlite::Transaction::new_unchecked(conn, rusqlite::TransactionBehavior::Immediate)?;
    if read_schema_version(&tx)? >= 44 {
        return Ok(());
    }
    for stmt in [
        "ALTER TABLE session_parent_links ADD COLUMN parent_action_id TEXT",
        "ALTER TABLE messages ADD COLUMN response_id TEXT",
        "ALTER TABLE messages ADD COLUMN model TEXT",
        "ALTER TABLE messages ADD COLUMN truncated INTEGER NOT NULL DEFAULT 0 CHECK (truncated IN (0, 1))",
        "ALTER TABLE messages ADD COLUMN original_bytes INTEGER CHECK (original_bytes IS NULL OR original_bytes >= 0)",
        "ALTER TABLE messages ADD COLUMN is_compaction INTEGER NOT NULL DEFAULT 0 CHECK (is_compaction IN (0, 1))",
        "ALTER TABLE session_events ADD COLUMN exit_code INTEGER",
        "ALTER TABLE session_events ADD COLUMN started_at INTEGER",
        "ALTER TABLE session_events ADD COLUMN ended_at INTEGER",
        "ALTER TABLE session_events ADD COLUMN error_message TEXT",
        "ALTER TABLE session_events ADD COLUMN truncated INTEGER NOT NULL DEFAULT 0 CHECK (truncated IN (0, 1))",
        "ALTER TABLE session_events ADD COLUMN original_bytes INTEGER CHECK (original_bytes IS NULL OR original_bytes >= 0)",
    ] {
        add_column_if_missing(&tx, stmt)?;
    }
    tx.execute_batch("PRAGMA user_version = 44;")?;
    tx.commit()?;
    Ok(())
}

fn migrate_v43(conn: &Connection) -> anyhow::Result<()> {
    let tx = rusqlite::Transaction::new_unchecked(conn, rusqlite::TransactionBehavior::Immediate)?;
    if read_schema_version(&tx)? >= 43 {
        return Ok(());
    }
    tx.execute_batch(
        "CREATE INDEX IF NOT EXISTS idx_session_events_errors
             ON session_events(session_id, timestamp DESC, id DESC)
             WHERE status IN ('error', 'failed');
         CREATE INDEX IF NOT EXISTS idx_session_events_tool_call
             ON session_events(session_id, tool_call_id)
             WHERE tool_call_id IS NOT NULL;
         PRAGMA user_version = 43;",
    )?;
    tx.commit()?;
    Ok(())
}

fn migrate_v42(conn: &Connection) -> anyhow::Result<()> {
    let tx = rusqlite::Transaction::new_unchecked(conn, rusqlite::TransactionBehavior::Immediate)?;
    if read_schema_version(&tx)? >= 42 {
        return Ok(());
    }
    tx.execute_batch(
        "DROP INDEX IF EXISTS idx_messages_search;
         CREATE INDEX idx_messages_search ON messages(id, session_id, seq, role, timestamp);
         DROP INDEX IF EXISTS idx_messages_session;
         CREATE INDEX idx_messages_session ON messages(session_id, seq, role, timestamp);
         PRAGMA user_version = 42;",
    )?;
    tx.commit()?;
    Ok(())
}

fn migrate_v38(conn: &Connection) -> anyhow::Result<()> {
    let tx = rusqlite::Transaction::new_unchecked(conn, rusqlite::TransactionBehavior::Immediate)?;
    if read_schema_version(&tx)? >= 38 {
        return Ok(());
    }
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS team_retractions (
             position INTEGER PRIMARY KEY,
             operation_id TEXT NOT NULL UNIQUE,
             session_key TEXT NOT NULL UNIQUE
         );
         PRAGMA user_version = 38;",
    )?;
    tx.commit()?;
    Ok(())
}

fn migrate_v28(conn: &Connection) -> anyhow::Result<()> {
    let tx = conn.unchecked_transaction()?;
    tx.execute_batch(
        "CREATE INDEX IF NOT EXISTS idx_sessions_recent ON sessions(
             COALESCE(updated_at, started_at) DESC, started_at DESC, source ASC, source_id ASC, id ASC
         );
         CREATE INDEX IF NOT EXISTS idx_sessions_source_recent ON sessions(
             source, COALESCE(updated_at, started_at) DESC, started_at DESC, source_id ASC, id ASC
         );
         CREATE INDEX IF NOT EXISTS idx_sessions_directory_recent ON sessions(
             directory, COALESCE(updated_at, started_at) DESC, started_at DESC, source ASC, source_id ASC, id ASC
         );
         PRAGMA user_version=28;",
    )?;
    tx.commit()?;
    Ok(())
}

fn migrate_v27(conn: &Connection) -> anyhow::Result<()> {
    let tx = conn.unchecked_transaction()?;
    tx.execute_batch(
        "CREATE INDEX IF NOT EXISTS idx_messages_search ON messages(id,session_id,seq);
         PRAGMA user_version=27;",
    )?;
    tx.commit()?;
    Ok(())
}

fn migrate_v25(conn: &Connection) -> anyhow::Result<()> {
    let tx = rusqlite::Transaction::new_unchecked(conn, rusqlite::TransactionBehavior::Immediate)?;
    if read_schema_version(&tx)? >= 25 {
        return Ok(());
    }
    let has_vec_vtab: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type = 'table' AND name = 'message_vec' AND rootpage = 0)",
        [],
        |row| row.get(0),
    )?;
    if has_vec_vtab {
        tx.execute_batch("PRAGMA writable_schema = ON;")?;
        tx.execute(
            "DELETE FROM sqlite_schema WHERE type = 'table' AND name = 'message_vec' AND rootpage = 0",
            [],
        )?;
        let sv: i64 = tx.query_row("PRAGMA schema_version", [], |row| row.get(0))?;
        tx.execute_batch(&format!(
            "PRAGMA schema_version = {};
             PRAGMA writable_schema = RESET;",
            sv + 1
        ))?;
    }
    let shadow_tables: Vec<String> = {
        let mut stmt = tx.prepare(
            "SELECT name FROM sqlite_schema WHERE type = 'table' AND name GLOB 'message_vec_*'",
        )?;
        stmt.query_map([], |row| row.get(0))?.collect::<Result<_, _>>()?
    };
    for table in shadow_tables {
        let escaped = table.replace('"', "\"\"");
        tx.execute_batch(&format!("DROP TABLE IF EXISTS \"{escaped}\";"))?;
    }
    tx.execute_batch(
        "DROP TABLE IF EXISTS session_embedding_state;
         DELETE FROM background_job_state WHERE job = 'pipeline';
         PRAGMA user_version = 25;",
    )?;
    tx.commit()?;
    Ok(())
}

pub(crate) fn ensure_supported_version(conn: &Connection) -> anyhow::Result<()> {
    let version = read_schema_version(conn)?;
    anyhow::ensure!(
        version <= SCHEMA_VERSION,
        "index schema {version} is newer than supported schema {SCHEMA_VERSION}; upgrade Recall before opening this index"
    );
    Ok(())
}

fn migrate_v18(conn: &Connection) -> anyhow::Result<()> {
    let tx = conn.unchecked_transaction()?;
    add_column_if_missing(&tx, "ALTER TABLE sync_revisions ADD COLUMN size INTEGER")?;
    add_column_if_missing(&tx, "ALTER TABLE sync_objects ADD COLUMN size INTEGER")?;
    if read_schema_version(&tx)? >= 17 {
        tx.execute_batch("PRAGMA user_version = 18;")?;
    }
    tx.commit()?;
    Ok(())
}

fn migrate_v17(conn: &Connection) -> anyhow::Result<()> {
    let foreign_keys: bool = conn.query_row("PRAGMA foreign_keys", [], |row| row.get(0))?;
    conn.pragma_update(None, "foreign_keys", false)?;
    let result = (|| -> anyhow::Result<()> {
        let tx = conn.unchecked_transaction()?;
        if read_schema_version(&tx)? >= 17 {
            tx.commit()?;
            return Ok(());
        }
        tx.execute_batch(
            "CREATE TABLE sessions_v17 (
                id TEXT PRIMARY KEY,
                source TEXT NOT NULL,
                source_id TEXT NOT NULL,
                title TEXT NOT NULL,
                directory TEXT,
                started_at INTEGER NOT NULL,
                updated_at INTEGER,
                message_count INTEGER NOT NULL DEFAULT 0,
                entrypoint TEXT,
                custom_title TEXT,
                summary TEXT,
                duration_minutes INTEGER,
                source_file_path TEXT,
                is_import INTEGER NOT NULL DEFAULT 0,
                repo_remote TEXT,
                repo_slug TEXT,
                repo_name TEXT,
                thread_role TEXT CHECK (thread_role IN ('primary', 'subagent')),
                metadata_parser_version INTEGER
            );
            INSERT INTO sessions_v17
            SELECT id, source, source_id, title, directory, started_at, updated_at,
                   message_count, entrypoint, custom_title, summary, duration_minutes,
                   source_file_path, is_import, repo_remote, repo_slug, repo_name,
                   thread_role, metadata_parser_version FROM sessions;
            DROP TABLE sessions;
            ALTER TABLE sessions_v17 RENAME TO sessions;
            CREATE INDEX idx_sessions_source ON sessions(source, source_id);
            CREATE INDEX idx_sessions_started_at ON sessions(started_at);
            CREATE INDEX idx_sessions_directory ON sessions(directory);
            CREATE INDEX idx_sessions_repo_remote ON sessions(repo_remote);
            CREATE INDEX idx_sessions_repo_slug ON sessions(repo_slug);
            CREATE INDEX idx_sessions_repo_name ON sessions(repo_name);",
        )?;
        for table in ["usage_session_state", "event_session_state"] {
            let exists: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1)",
                [table],
                |row| row.get(0),
            )?;
            if exists {
                tx.execute_batch(&format!(
                    "CREATE TABLE {table}_v17 (
                        session_id TEXT PRIMARY KEY REFERENCES sessions(id) ON DELETE CASCADE,
                        source TEXT NOT NULL,
                        source_id TEXT NOT NULL,
                        parser_version INTEGER NOT NULL,
                        source_updated_at INTEGER,
                        event_count INTEGER NOT NULL DEFAULT 0 CHECK (event_count >= 0),
                        synced_at INTEGER NOT NULL
                    );
                    INSERT INTO {table}_v17 SELECT * FROM {table};
                    DROP TABLE {table};
                    ALTER TABLE {table}_v17 RENAME TO {table};
                    CREATE INDEX idx_{table}_source ON {table}(source, source_id);"
                ))?;
            }
        }
        tx.execute_batch(
            "CREATE TABLE IF NOT EXISTS native_bindings (
                source TEXT NOT NULL,
                source_id TEXT NOT NULL,
                session_id TEXT NOT NULL UNIQUE REFERENCES sessions(id) ON DELETE CASCADE,
                confirmed INTEGER NOT NULL CHECK (confirmed IN (0, 1)),
                PRIMARY KEY(source, source_id)
            );
            INSERT OR IGNORE INTO native_bindings
                SELECT source, source_id, id, NOT is_import FROM sessions;
            CREATE TABLE IF NOT EXISTS session_sync (
                session_id TEXT PRIMARY KEY REFERENCES sessions(id) ON DELETE CASCADE,
                sync_id TEXT NOT NULL UNIQUE,
                current_revision TEXT,
                alternative_versions INTEGER NOT NULL DEFAULT 0
            );
            CREATE TABLE IF NOT EXISTS sync_aliases (
                sync_id TEXT PRIMARY KEY,
                session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE
            );
            CREATE INDEX IF NOT EXISTS idx_sync_aliases_session ON sync_aliases(session_id);
            CREATE TABLE IF NOT EXISTS sync_revisions (
                digest TEXT PRIMARY KEY,
                sync_id TEXT NOT NULL,
                body BLOB NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_sync_revisions_identity ON sync_revisions(sync_id);
            CREATE TABLE IF NOT EXISTS sync_objects (
                digest TEXT PRIMARY KEY,
                body BLOB NOT NULL
            );
            CREATE TABLE IF NOT EXISTS hosts (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                revision INTEGER NOT NULL CHECK (revision > 0)
            );
            CREATE TABLE IF NOT EXISTS session_locations (
                session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
                host_id TEXT NOT NULL REFERENCES hosts(id),
                directory TEXT,
                source_file_path TEXT,
                observed_at INTEGER NOT NULL,
                PRIMARY KEY(session_id, host_id)
            );
            PRAGMA user_version = 17;",
        )?;
        add_column_if_missing(
            &tx,
            "ALTER TABLE session_parent_links ADD COLUMN parent_sync_id TEXT",
        )?;
        let violation: Option<String> =
            tx.query_row("PRAGMA foreign_key_check", [], |row| row.get(0)).optional()?;
        anyhow::ensure!(violation.is_none(), "foreign key violation after identity migration");
        tx.commit()?;
        Ok(())
    })();
    let restored = conn.pragma_update(None, "foreign_keys", foreign_keys);
    result?;
    restored?;
    Ok(())
}

fn migrate_v16(conn: &Connection) -> anyhow::Result<()> {
    let tx = conn.unchecked_transaction()?;
    tx.execute_batch("
        CREATE TABLE IF NOT EXISTS file_history_state (
            id INTEGER PRIMARY KEY CHECK (id = 1),
            index_id TEXT NOT NULL
        );
        INSERT OR IGNORE INTO file_history_state VALUES (1, lower(hex(randomblob(16))));
        CREATE INDEX IF NOT EXISTS idx_event_files_remote_relative ON event_files(json_extract(evidence_json, '$.target.repo_remote'), json_extract(evidence_json, '$.target.repo_relative_path'), event_id);
        CREATE INDEX IF NOT EXISTS idx_event_files_root_relative ON event_files(json_extract(evidence_json, '$.target.repo_root'), json_extract(evidence_json, '$.target.repo_relative_path'), event_id);
        CREATE INDEX IF NOT EXISTS idx_event_files_absolute ON event_files(json_extract(evidence_json, '$.target.absolute_path'), event_id);
        ")?;
    if read_schema_version(&tx)? >= 15 {
        tx.execute_batch("PRAGMA user_version = 16;")?;
    }
    tx.commit()?;
    Ok(())
}

fn migrate_v15(conn: &Connection) -> anyhow::Result<()> {
    let tx = conn.unchecked_transaction()?;
    add_column_if_missing(
        &tx,
        "ALTER TABLE session_events ADD COLUMN command_evidence_status TEXT
         CHECK (command_evidence_status IN ('complete', 'unsupported', 'limit_exceeded')
                OR command_evidence_status IS NULL)",
    )?;
    if read_schema_version(&tx)? >= 14 {
        tx.execute_batch("PRAGMA user_version = 15;")?;
    }
    tx.commit()?;
    Ok(())
}

fn migrate_v14(conn: &Connection) -> anyhow::Result<()> {
    let version = read_schema_version(conn)?;
    let version_update = if version >= 13 { "PRAGMA user_version = 14;" } else { "" };
    conn.execute_batch(&format!(
        "BEGIN IMMEDIATE;
         CREATE TABLE IF NOT EXISTS event_files (
             event_id INTEGER NOT NULL REFERENCES session_events(id) ON DELETE CASCADE,
             position INTEGER NOT NULL,
             path TEXT NOT NULL,
             evidence_json TEXT NOT NULL,
             PRIMARY KEY(event_id, position)
         );
         CREATE INDEX IF NOT EXISTS idx_event_files_path ON event_files(path);
         {version_update}
         COMMIT;",
    ))?;
    Ok(())
}

fn migrate_v13(conn: &Connection) -> anyhow::Result<()> {
    let version = read_schema_version(conn)?;
    for stmt in [
        "ALTER TABLE session_events ADD COLUMN tool_call_id TEXT",
        "ALTER TABLE session_events ADD COLUMN is_meta INTEGER
         CHECK (is_meta IN (0, 1) OR is_meta IS NULL)",
        "ALTER TABLE session_events ADD COLUMN visibility TEXT
         CHECK (visibility IN ('visible', 'hidden', 'inactive') OR visibility IS NULL)",
    ] {
        add_column_if_missing(conn, stmt)?;
    }
    if version >= V12_SCHEMA_VERSION {
        conn.execute_batch("PRAGMA user_version = 13;")?;
    }
    Ok(())
}

pub(super) fn add_column_if_missing(conn: &Connection, stmt: &str) -> anyhow::Result<()> {
    if let Err(err) = conn.execute(stmt, []) {
        let msg = err.to_string();
        if !msg.contains("duplicate column name") {
            return Err(err.into());
        }
    }
    Ok(())
}

fn read_schema_version(conn: &Connection) -> anyhow::Result<i64> {
    conn.query_row("PRAGMA user_version", [], |row| row.get(0)).map_err(Into::into)
}

#[cfg(test)]
pub(crate) fn schema_version(conn: &Connection) -> anyhow::Result<i64> {
    read_schema_version(conn)
}

pub(crate) const fn current_schema_version() -> i64 {
    SCHEMA_VERSION
}

#[cfg(test)]
mod legacy_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod trigram_tests;
#[cfg(test)]
mod v44_tests;
