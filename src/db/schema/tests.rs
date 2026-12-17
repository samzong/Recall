use super::*;
use crate::db::store::Store;

fn seed_v12_schema(conn: &Connection) -> anyhow::Result<()> {
    conn.execute_batch(
        "ALTER TABLE messages ADD COLUMN trigram_indexed INTEGER
             CHECK (trigram_indexed IN (0, 1));
         CREATE VIRTUAL TABLE messages_fts_trigram USING fts5(
             content,
             content=messages,
             content_rowid=id,
             tokenize='trigram remove_diacritics 1'
         );
         CREATE TRIGGER messages_trigram_ai AFTER INSERT ON messages
         WHEN new.trigram_indexed = 1
           OR new.trigram_indexed IS NULL BEGIN
             INSERT INTO messages_fts_trigram(rowid, content) VALUES (new.id, new.content);
         END;
         CREATE TRIGGER messages_trigram_ad AFTER DELETE ON messages
         WHEN old.trigram_indexed = 1
           OR old.trigram_indexed IS NULL BEGIN
             INSERT INTO messages_fts_trigram(messages_fts_trigram, rowid, content)
             VALUES('delete', old.id, old.content);
         END;
         PRAGMA user_version = 12;",
    )?;
    Ok(())
}

#[test]
fn future_schema_is_rejected_without_changing_the_database() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("future.db");
    let conn = Connection::open(&path).unwrap();
    conn.execute_batch(
        "CREATE TABLE future_data(value TEXT); INSERT INTO future_data VALUES ('keep');",
    )
    .unwrap();
    conn.pragma_update(None, "user_version", SCHEMA_VERSION + 1).unwrap();
    assert!(init(&conn).is_err());
    drop(conn);
    let before = std::fs::read(&path).unwrap();
    assert!(Store::open_at(&path).is_err());
    assert!(Store::open_read_only_at(&path).is_err());
    assert_eq!(std::fs::read(&path).unwrap(), before);
    let conn = Connection::open(&path).unwrap();
    assert_eq!(schema_version(&conn).unwrap(), SCHEMA_VERSION + 1);
    assert_eq!(
        conn.query_row("SELECT value FROM future_data", [], |row| row.get::<_, String>(0)).unwrap(),
        "keep"
    );
    assert_eq!(
        conn.query_row("PRAGMA journal_mode", [], |row| row.get::<_, String>(0)).unwrap(),
        "delete"
    );
}

#[test]
fn remote_identity_migration_preserves_v16_data_and_a_restorable_backup() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("recall.db");
    let conn = Connection::open(&path).unwrap();
    conn.execute_batch("PRAGMA foreign_keys = ON; PRAGMA journal_mode = WAL;").unwrap();
    for migrate in [
        migrate_v1,
        migrate_v2,
        migrate_v3,
        migrate_v4,
        migrate_v5,
        migrate_v6,
        migrate_v7,
        migrate_v8,
        migrate_v9,
        migrate_v10,
        migrate_v11,
        seed_v12_schema,
        migrate_v13,
        migrate_v14,
        migrate_v15,
        migrate_v16,
    ] {
        migrate(&conn).unwrap();
    }
    conn.execute_batch(
        "INSERT INTO sessions(id, source, source_id, title, started_at) VALUES ('native', 'codex', 'raw', 'Original', 1);
         INSERT INTO sessions(id, source, source_id, title, started_at, is_import) VALUES ('legacy', 'codex', 'old', 'Imported', 1, 1);
         INSERT INTO messages(id, session_id, role, content, seq) VALUES (1, 'native', 'user', 'migrationpreserved', 0);
         INSERT INTO usage_events(session_id, source, source_id, event_key, event_seq, timestamp, input_tokens, token_source, created_at)
             VALUES ('native', 'codex', 'raw', 'u1', 0, 1, 37, 'observed', 1);
         INSERT INTO usage_session_state(session_id, source, source_id, parser_version, synced_at) VALUES ('native', 'codex', 'raw', 4, 1);
         INSERT INTO session_events(id, session_id, source, source_id, event_seq, kind, actor, attrs_json, created_at)
             VALUES (1, 'native', 'codex', 'raw', 0, 'tool_call', 'assistant', '{\"kept\":true}', 1);
         INSERT INTO event_session_state(session_id, source, source_id, parser_version, synced_at) VALUES ('native', 'codex', 'raw', 5, 1);
         INSERT INTO event_files(event_id, position, path, evidence_json) VALUES (1, 0, '/work/file', '{}');
         INSERT INTO session_parent_links VALUES ('native', 'fork', 'codex', 'old');",
    ).unwrap();
    seed_legacy_semantic_artifacts(&conn, "native").unwrap();
    drop(conn);
    let store = Store::open_at(&path).unwrap();
    assert_eq!(schema_version(&store.conn).unwrap(), SCHEMA_VERSION);
    assert_eq!(
        store.conn.query_row("PRAGMA integrity_check", [], |row| row.get::<_, String>(0)).unwrap(),
        "ok"
    );
    assert_eq!(
        store
            .conn
            .prepare("PRAGMA foreign_key_check")
            .unwrap()
            .query_map([], |_| Ok(()))
            .unwrap()
            .count(),
        0
    );
    assert_no_semantic_tables(&store.conn);
    assert_eq!(store.get_messages("native").unwrap()[0].content, "migrationpreserved");
    assert_eq!(store.list_usage_events_for_session("native").unwrap()[0].input_tokens, 37);
    assert_eq!(store.session_topology("native").unwrap().parents[0].source_id, "old");
    for table in ["usage_session_state", "event_session_state", "session_events", "event_files"] {
        assert_eq!(
            store
                .conn
                .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| row.get::<_, i64>(0))
                .unwrap(),
            1
        );
    }
    assert!(store.has_native_binding("native").unwrap());
    assert!(!store.has_native_binding("legacy").unwrap());
    assert!(store.get_session_by_id("native").unwrap().unwrap().locations.is_empty());
    assert!(store.get_session_by_id("legacy").unwrap().unwrap().locations.is_empty());
    assert_eq!(
        store
            .conn
            .query_row(
                "SELECT COUNT(*) FROM messages_fts WHERE messages_fts MATCH 'migrationpreserved'",
                [],
                |row| row.get::<_, i64>(0)
            )
            .unwrap(),
        1
    );
    let backups = std::fs::read_dir(root.path())
        .unwrap()
        .filter_map(|entry| {
            let path = entry.unwrap().path();
            path.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("recall-before-remote-")
                .then_some(path)
        })
        .collect::<Vec<_>>();
    assert_eq!(backups.len(), 1);
    let backup = Connection::open(&backups[0]).unwrap();
    let restored = root.path().join("restored.db");
    backup.backup(rusqlite::MAIN_DB, &restored, None::<fn(rusqlite::backup::Progress)>).unwrap();
    let restored = Connection::open(restored).unwrap();
    assert_eq!(schema_version(&restored).unwrap(), 16);
    assert_eq!(
        restored
            .query_row("SELECT content FROM messages WHERE session_id = 'native'", [], |row| {
                row.get::<_, String>(0)
            })
            .unwrap(),
        "migrationpreserved"
    );
    assert!(restored.execute("INSERT INTO sessions(id, source, source_id, title, started_at) VALUES ('collision', 'codex', 'raw', 'Duplicate', 1)", []).is_err());
}

#[test]
fn v14_preserves_existing_events_and_is_idempotent() {
    let store = Store::open_in_memory().unwrap();
    crate::db::short_index::remove_for_legacy_fixture(&store.conn);
    store.conn.execute_batch(
        r#"DROP TRIGGER export_mark_bind;
         DROP TRIGGER export_mark_unbind;
         DROP TRIGGER sync_snapshot_session_events_update;
         DROP TRIGGER session_events_skill_au;
         ALTER TABLE session_events DROP COLUMN command_evidence_status;
         DROP TABLE event_files;
         PRAGMA user_version = 13;
         INSERT INTO sessions(id, source, source_id, title, started_at) VALUES ('history', 'codex', 'native', 'History', 1);
         INSERT INTO session_events(session_id, source, source_id, event_seq, kind, actor, attrs_json, created_at)
         VALUES ('history', 'codex', 'native', 0, 'tool_call', 'assistant', '{"input":"preserved"}', 1);"#,
    ).unwrap();
    let legacy = store.list_session_events_for_session("history").unwrap();
    assert_eq!(legacy.len(), 1);
    assert!(legacy[0].files.is_empty());
    assert_eq!(legacy[0].command_evidence_status, None);
    migrate_v14(&store.conn).unwrap();
    assert_eq!(
        store.list_session_events_for_session("history").unwrap()[0].command_evidence_status,
        None
    );
    init(&store.conn).unwrap();
    init(&store.conn).unwrap();
    let payload: String = store
        .conn
        .query_row(
            "SELECT attrs_json FROM session_events WHERE session_id = 'history'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(payload, r#"{"input":"preserved"}"#);
    assert_eq!(
        store.list_session_events_for_session("history").unwrap()[0].command_evidence_status,
        None
    );
    assert!(store.list_session_events_for_session("history").unwrap()[0].files.is_empty());
}

#[test]
fn migrate_v13_adds_structured_event_columns_to_existing_v12_db() {
    type EventRow = (
        i64,
        Option<i64>,
        String,
        String,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<i64>,
        Option<String>,
        Option<String>,
        Option<String>,
        i64,
    );

    let conn = Connection::open_in_memory().unwrap();
    migrate_v1(&conn).unwrap();
    migrate_v2(&conn).unwrap();
    migrate_v3(&conn).unwrap();
    migrate_v4(&conn).unwrap();
    migrate_v5(&conn).unwrap();
    migrate_v6(&conn).unwrap();
    migrate_v7(&conn).unwrap();
    migrate_v8(&conn).unwrap();
    migrate_v9(&conn).unwrap();
    migrate_v10(&conn).unwrap();
    migrate_v11(&conn).unwrap();
    seed_v12_schema(&conn).unwrap();
    conn.execute_batch(
        "INSERT INTO sessions (id, source, source_id, title, started_at)
         VALUES ('s1', 'codex', 'source-1', 'existing', 1000);
         INSERT INTO session_events (
            session_id, source, source_id, event_seq, timestamp, kind, actor,
            name, status, target, message_seq, summary, source_path,
            source_event_id, attrs_json, parser_version, created_at
         ) VALUES (
            's1', 'codex', 'source-1', 7, 1234, 'file_write', 'assistant',
            'apply_patch', 'completed', 'src/lib.rs', 3, 'updated file',
            '/tmp/session.jsonl', 'line:7', '{\"path\":\"src/lib.rs\"}', 4, 2000
         );",
    )
    .unwrap();
    let before: EventRow = conn
        .query_row(
            "SELECT event_seq, timestamp, kind, actor, name, status, target,
                    message_seq, summary, source_path, source_event_id, parser_version
             FROM session_events WHERE session_id = 's1'",
            [],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                    row.get(6)?,
                    row.get(7)?,
                    row.get(8)?,
                    row.get(9)?,
                    row.get(10)?,
                    row.get(11)?,
                ))
            },
        )
        .unwrap();

    init(&conn).unwrap();

    assert_eq!(schema_version(&conn).unwrap(), SCHEMA_VERSION);
    let after: EventRow = conn
        .query_row(
            "SELECT event_seq, timestamp, kind, actor, name, status, target,
                    message_seq, summary, source_path, source_event_id, parser_version
             FROM session_events WHERE session_id = 's1'",
            [],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                    row.get(6)?,
                    row.get(7)?,
                    row.get(8)?,
                    row.get(9)?,
                    row.get(10)?,
                    row.get(11)?,
                ))
            },
        )
        .unwrap();
    assert_eq!(after, before);
    let structured: (Option<String>, Option<bool>, Option<String>) = conn
        .query_row(
            "SELECT tool_call_id, is_meta, visibility FROM session_events WHERE session_id = 's1'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    assert_eq!(structured, (None, None, None));
    assert!(conn.execute("UPDATE session_events SET is_meta = 2", []).is_err());
    assert!(conn.execute("UPDATE session_events SET visibility = 'unknown'", []).is_err());

    init(&conn).unwrap();
    assert_eq!(schema_version(&conn).unwrap(), SCHEMA_VERSION);
}

fn seed_legacy_semantic_artifacts(conn: &Connection, session_id: &str) -> anyhow::Result<()> {
    conn.execute_batch(
        "CREATE TABLE message_vec_info (key TEXT PRIMARY KEY, value ANY);
         CREATE TABLE message_vec_chunks (chunk_id INTEGER PRIMARY KEY AUTOINCREMENT, size INTEGER NOT NULL, validity BLOB NOT NULL, rowids BLOB NOT NULL);
         CREATE TABLE message_vec_rowids (rowid INTEGER PRIMARY KEY AUTOINCREMENT, id INTEGER UNIQUE, chunk_id INTEGER, chunk_offset INTEGER);
         CREATE TABLE message_vec_vector_chunks00 (rowid PRIMARY KEY, vectors BLOB NOT NULL);
         INSERT INTO message_vec_info VALUES ('version', '0.1.6');
         INSERT INTO message_vec_chunks (size, validity, rowids) VALUES (1, X'01', X'0100000000000000');
         INSERT INTO message_vec_rowids (id, chunk_id, chunk_offset) VALUES (1, 1, 0);
         INSERT INTO message_vec_vector_chunks00 (rowid, vectors) VALUES (1, zeroblob(1536));
         CREATE TABLE session_embedding_state (
             session_id TEXT PRIMARY KEY REFERENCES sessions(id) ON DELETE CASCADE,
             status TEXT NOT NULL DEFAULT 'pending',
             units_total INTEGER NOT NULL DEFAULT 0,
             units_done INTEGER NOT NULL DEFAULT 0,
             error TEXT,
             updated_at INTEGER NOT NULL DEFAULT 0
         );
         CREATE INDEX idx_session_embedding_status ON session_embedding_state(status, updated_at);
         INSERT INTO background_job_state (job, phase, detail, updated_at)
         VALUES ('pipeline', 'embedding', 'legacy', 1)
         ON CONFLICT(job) DO UPDATE SET phase = excluded.phase, detail = excluded.detail, updated_at = excluded.updated_at;",
    )?;
    conn.execute(
        "INSERT INTO session_embedding_state (session_id, status, units_total, units_done, updated_at)
         VALUES (?1, 'done', 1, 1, 1)",
        [session_id],
    )?;
    let schema_ver: i64 = conn.query_row("PRAGMA schema_version", [], |row| row.get(0))?;
    conn.execute_batch(&format!(
        "PRAGMA writable_schema = ON;
         INSERT INTO sqlite_master (type, name, tbl_name, rootpage, sql)
         VALUES (
             'table',
             'message_vec',
             'message_vec',
             0,
             'CREATE VIRTUAL TABLE message_vec USING vec0(message_id INTEGER PRIMARY KEY, embedding float[384])'
         );
         PRAGMA schema_version = {};
         PRAGMA writable_schema = RESET;",
        schema_ver + 1
    ))?;
    Ok(())
}

fn assert_no_semantic_tables(conn: &Connection) {
    let remaining: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master
             WHERE name = 'message_vec'
                OR name LIKE 'message_vec\\_%' ESCAPE '\\'
                OR name = 'session_embedding_state'
                OR name = 'idx_session_embedding_status'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(remaining, 0);
    let pipeline_rows: i64 = conn
        .query_row("SELECT COUNT(*) FROM background_job_state WHERE job = 'pipeline'", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(pipeline_rows, 0);
}

#[test]
fn fresh_v25_database_contains_no_semantic_tables() {
    let store = Store::open_in_memory().unwrap();
    assert_eq!(schema_version(&store.conn).unwrap(), SCHEMA_VERSION);
    assert_no_semantic_tables(&store.conn);
}

#[test]
fn v25_removes_vec0_shadow_tables_and_preserves_v24_data() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("v24.db");
    let store = Store::open_at(&path).unwrap();
    crate::db::short_index::remove_for_legacy_fixture(&store.conn);
    store
        .conn
        .execute_batch(
            "INSERT INTO sessions(id, source, source_id, title, started_at)
             VALUES ('s1', 'codex', 'raw-1', 'Keep me', 1000);
             INSERT INTO messages(id, session_id, role, content, seq)
             VALUES (1, 's1', 'user', 'v24preservedtoken', 0);
             INSERT INTO background_job_state(job, phase, detail, updated_at)
             VALUES ('trigram', 'done', '{}', 1)
             ON CONFLICT(job) DO UPDATE SET phase = excluded.phase;
             PRAGMA user_version = 24;",
        )
        .unwrap();
    seed_legacy_semantic_artifacts(&store.conn, "s1").unwrap();
    drop(store);

    let upgraded = Store::open_at(&path).unwrap();
    assert_eq!(schema_version(&upgraded.conn).unwrap(), SCHEMA_VERSION);
    assert_eq!(
        upgraded
            .conn
            .query_row("PRAGMA integrity_check", [], |row| row.get::<_, String>(0))
            .unwrap(),
        "ok"
    );
    assert_eq!(
        upgraded
            .conn
            .prepare("PRAGMA foreign_key_check")
            .unwrap()
            .query_map([], |_| Ok(()))
            .unwrap()
            .count(),
        0
    );
    assert_no_semantic_tables(&upgraded.conn);
    assert_eq!(upgraded.get_messages("s1").unwrap()[0].content, "v24preservedtoken");
    assert_eq!(
        upgraded
            .conn
            .query_row(
                "SELECT COUNT(*) FROM messages_fts WHERE messages_fts MATCH 'v24preservedtoken'",
                [],
                |row| row.get::<_, i64>(0)
            )
            .unwrap(),
        1
    );
    let trigram_rows: i64 = upgraded
        .conn
        .query_row("SELECT COUNT(*) FROM background_job_state WHERE job = 'trigram'", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(trigram_rows, 1);

    init(&upgraded.conn).unwrap();
    assert_eq!(schema_version(&upgraded.conn).unwrap(), SCHEMA_VERSION);
}

#[test]
fn sync_projection_migration_is_idempotent_and_fresh_state_is_done() {
    let store = Store::open_in_memory().unwrap();
    super::sync_projection::migrate_v30(&store.conn).unwrap();
    init(&store.conn).unwrap();
    assert_eq!(schema_version(&store.conn).unwrap(), SCHEMA_VERSION);
    let phase: String = store
        .conn
        .query_row(
            "SELECT phase FROM background_job_state WHERE job='sync_projection'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(phase, "done");
    for table in ["sync_pending_metadata", "remote_presence", "remote_outbox"] {
        assert_eq!(
            store
                .conn
                .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| row.get::<_, i64>(0))
                .unwrap(),
            0
        );
    }
}
