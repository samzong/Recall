use super::*;

fn seed(store: &Store, count: usize) {
    for n in 0..count {
        let record = serde_json::json!({
            "schema_version": 7, "record_type": "session",
            "session": {"source":"codex", "source_id":format!("batch-{n:04}"),
                "title":"Batch fixture", "started_at":100, "directory":"/synthetic/project"},
            "messages":[{"seq":0,"role":"user","timestamp":100,"content":"batch payload"}],
            "usage_events":[], "events":[]
        });
        crate::import::import_jsonl(store, false, record.to_string().as_bytes()).unwrap();
        store.clear_import_marker("codex", &format!("batch-{n:04}")).unwrap();
    }
}

#[test]
fn remote_format_state_is_independent_of_package_version() {
    let store = Store::open_in_memory().unwrap();
    seed(&store, 301);
    store.prepare_remote(&ProjectScope::Global, &[], &mut |_, _| {}).unwrap();
    store.merge_remote().unwrap();
    let states: Vec<String> = store
        .conn
        .prepare("SELECT value FROM sync_state ORDER BY key")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert_eq!(states, ["1", "1 \"global\""]);
    let mut prepared = 0;
    store.prepare_remote(&ProjectScope::Global, &[], &mut |_, _| prepared += 1).unwrap();
    assert_eq!(prepared, 0);
    store
        .conn
        .execute(
            "UPDATE sessions SET title = 'Changed' WHERE source_id IN ('batch-0000', 'batch-0300')",
            [],
        )
        .unwrap();
    store.prepare_remote(&ProjectScope::Global, &[], &mut |_, _| prepared += 1).unwrap();
    assert_eq!(prepared, 2);
}

fn count(store: &Store, table: &str) -> usize {
    store.conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0)).unwrap()
}

#[test]
fn remote_prepare_upgrade_resumes_and_rechecks_dirty_sessions() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("recall.db");
    let store = Store::open_at(&path).unwrap();
    seed(&store, 301);
    store.mark_sync_state(PREPARE_STATE, "0.9.0 legacy").unwrap();
    let interrupted = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        store
            .prepare_remote(&ProjectScope::Global, &[], &mut |done, _| {
                if done == 129 {
                    panic!("interrupted upgrade");
                }
            })
            .unwrap();
    }));
    assert!(interrupted.is_err());
    assert_eq!(count(&store, "sync_revisions"), 128);
    assert!(!store.sync_state_current(PREPARE_STATE, "1 \"global\"").unwrap());
    assert_eq!(count(&store, "sync_pending_snapshots"), 173);
    let first: String = store
        .conn
        .query_row("SELECT session_id FROM session_sync ORDER BY session_id LIMIT 1", [], |r| {
            r.get(0)
        })
        .unwrap();
    store
        .conn
        .execute("UPDATE sessions SET title = 'Dirty behind cursor' WHERE id = ?1", [&first])
        .unwrap();
    drop(store);
    let store = Store::open_at(&path).unwrap();
    let mut prepared = 0;
    store.prepare_remote(&ProjectScope::Global, &[], &mut |_, _| prepared += 1).unwrap();
    assert_eq!(prepared, 174);
    assert_eq!(count(&store, "sync_pending_snapshots"), 0);
    let current: String = store
        .conn
        .query_row(
            "SELECT current_revision FROM session_sync WHERE session_id = ?1",
            [&first],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        store.remote_revision(&current).unwrap().unwrap().record["session"]["title"],
        "Dirty behind cursor"
    );
    assert!(store.sync_state_current(PREPARE_STATE, "1 \"global\"").unwrap());
}

#[test]
fn remote_merge_upgrade_resumes_without_clearing_unprocessed_heads() {
    let store = Store::open_in_memory().unwrap();
    seed(&store, 301);
    store.prepare_remote(&ProjectScope::Global, &[], &mut |_, _| {}).unwrap();
    store.mark_sync_state(MERGE_STATE, "0.9.0").unwrap();
    store.conn.execute_batch("CREATE TABLE processed (id TEXT);
        CREATE TRIGGER interrupt_heads AFTER UPDATE OF head_count ON session_sync BEGIN
          INSERT INTO processed VALUES (NEW.session_id);
          SELECT CASE WHEN (SELECT COUNT(*) FROM processed) > 128 THEN RAISE(ABORT, 'interrupted upgrade') END;
        END;").unwrap();
    assert!(store.merge_remote().is_err());
    assert_eq!(count(&store, "processed"), 128);
    assert_eq!(count(&store, "sync_pending_heads"), 173);
    assert!(!store.sync_state_current(MERGE_STATE, "1").unwrap());
    store.conn.execute_batch("DROP TRIGGER interrupt_heads").unwrap();
    assert_eq!(store.merge_remote().unwrap(), 0);
    assert_eq!(count(&store, "sync_pending_heads"), 0);
    assert!(store.sync_state_current(MERGE_STATE, "1").unwrap());
    store.conn.execute_batch("CREATE TRIGGER reject_recompute BEFORE UPDATE OF head_count ON session_sync BEGIN SELECT RAISE(ABORT, 'unexpected recomputation'); END;").unwrap();
    assert_eq!(store.merge_remote().unwrap(), 0);
}

#[test]
fn remote_prepare_only_hydrates_pending_candidates_and_keeps_scope() {
    let store = Store::open_in_memory().unwrap();
    seed(&store, 301);
    let scope = ProjectScope::Directory("/synthetic".into());
    store.prepare_remote(&scope, &[], &mut |_, _| {}).unwrap();
    store
        .conn
        .execute_batch(
            "UPDATE sessions SET title = X'80' WHERE source_id = 'batch-0001';
        DELETE FROM sync_pending_snapshots;
        INSERT INTO sync_pending_snapshots VALUES ('orphan');
        UPDATE sessions SET title = 'Changed' WHERE source_id IN ('batch-0000', 'batch-0300');",
        )
        .unwrap();
    let mut prepared = 0;
    store
        .prepare_remote(&ProjectScope::Directory("/synthetic/".into()), &[], &mut |_, _| {
            prepared += 1;
        })
        .unwrap();
    assert_eq!(prepared, 2);
    assert_eq!(count(&store, "sync_pending_snapshots"), 0);
    store.conn.execute_batch("UPDATE sessions SET title = 'Other', directory = '/other' WHERE source_id = 'batch-0300'").unwrap();
    store.prepare_remote(&scope, &[], &mut |_, _| panic!("out of scope")).unwrap();
    assert_eq!(count(&store, "sync_pending_snapshots"), 1);
}

#[test]
fn remote_batch_read_version_rejects_concurrent_redirty() {
    use super::batches::ReadVersion;
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("recall.db");
    let store = Store::open_at(&path).unwrap();
    let other = Store::open_at(&path).unwrap();
    seed(&store, 1);
    let read = store.conn.unchecked_transaction().unwrap();
    let version = ReadVersion::read(&store).unwrap();
    store.get_session_by_source_id("codex", "batch-0000").unwrap();
    other.conn.execute("UPDATE sessions SET title = 'Concurrent'", []).unwrap();
    read.commit().unwrap();
    let write =
        rusqlite::Transaction::new_unchecked(&store.conn, rusqlite::TransactionBehavior::Immediate)
            .unwrap();
    assert!(!version.unchanged(&store).unwrap());
    write.rollback().unwrap();
    let version = ReadVersion::read(&store).unwrap();
    store.conn.execute("UPDATE sessions SET title = 'Same connection'", []).unwrap();
    assert!(!version.unchanged(&store).unwrap());
}

#[test]
fn remote_format_batches_limit_raw_payload_and_keep_oversized_sessions_atomic() {
    let store = Store::open_in_memory().unwrap();
    seed(&store, 3);
    let content = "x".repeat(9 * 1024 * 1024);
    store.conn.execute("UPDATE messages SET content = ?1", [&content]).unwrap();
    let mut observed = Vec::new();
    store
        .prepare_remote(&ProjectScope::Global, &[], &mut |_, _| {
            observed.push(count(&store, "sync_revisions"));
        })
        .unwrap();
    assert_eq!(observed, [0, 1, 2]);
    store
        .conn
        .execute_batch(
            "DELETE FROM native_bindings; UPDATE session_sync SET current_revision=NULL;",
        )
        .unwrap();
    store.conn.execute_batch("CREATE TABLE processed (id TEXT);
        CREATE TRIGGER interrupt_large_heads AFTER UPDATE OF head_count ON session_sync BEGIN
          INSERT INTO processed VALUES (NEW.session_id);
          SELECT CASE WHEN (SELECT COUNT(*) FROM processed) > 1 THEN RAISE(ABORT, 'interrupted upgrade') END;
        END;").unwrap();
    assert!(store.merge_remote().is_err());
    assert_eq!(count(&store, "processed"), 1);
    assert_eq!(count(&store, "sync_pending_heads"), 2);
    store.conn.execute_batch("DROP TRIGGER interrupt_large_heads").unwrap();
    store.merge_remote().unwrap();
    let content = "y".repeat(17 * 1024 * 1024);
    store.conn.execute("UPDATE messages SET content = ?1 WHERE session_id = (SELECT id FROM sessions ORDER BY id LIMIT 1)", [&content]).unwrap();
    store.prepare_remote(&ProjectScope::Global, &[], &mut |_, _| {}).unwrap();
    store.merge_remote().unwrap();
    assert_eq!(count(&store, "sync_pending_snapshots"), 0);
    assert_eq!(count(&store, "sync_pending_heads"), 0);
    let message: String = store
        .conn
        .query_row("SELECT content FROM messages ORDER BY LENGTH(content) DESC LIMIT 1", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(message, content);
}

#[test]
fn remote_prepare_scope_change_restarts_an_interrupted_upgrade() {
    let store = Store::open_in_memory().unwrap();
    seed(&store, 301);
    let interrupted = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        store
            .prepare_remote(&ProjectScope::Directory("/synthetic".into()), &[], &mut |done, _| {
                if done == 129 {
                    panic!("interrupted scope");
                }
            })
            .unwrap();
    }));
    assert!(interrupted.is_err());
    let first: String = store
        .conn
        .query_row("SELECT session_id FROM session_sync ORDER BY session_id LIMIT 1", [], |r| {
            r.get(0)
        })
        .unwrap();
    store.conn.execute("UPDATE sessions SET title = 'Untracked' WHERE id = ?1", [&first]).unwrap();
    store
        .conn
        .execute("DELETE FROM sync_pending_snapshots WHERE session_id = ?1", [&first])
        .unwrap();
    let mut prepared = 0;
    store.prepare_remote(&ProjectScope::Global, &[], &mut |_, _| prepared += 1).unwrap();
    assert_eq!(prepared, 301);
    let current: String = store
        .conn
        .query_row(
            "SELECT current_revision FROM session_sync WHERE session_id = ?1",
            [&first],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        store.remote_revision(&current).unwrap().unwrap().record["session"]["title"],
        "Untracked"
    );
}

#[test]
fn remote_prepare_resolves_aliases_before_clearing_child_pending() {
    let store = Store::open_in_memory().unwrap();
    seed(&store, 2);
    let mut sessions = store.list_recent_sessions(2).unwrap();
    sessions.sort_by(|a, b| a.id.cmp(&b.id));
    let child = &sessions[0];
    let parent = &sessions[1];
    let identity = uuid::Uuid::new_v4().to_string();
    store
        .conn
        .execute(
            "INSERT INTO session_sync(session_id, sync_id) VALUES (?1, ?2)",
            params![parent.id, identity],
        )
        .unwrap();
    store.conn.execute("INSERT INTO session_parent_links(session_id, relation, parent_source, parent_source_id, parent_sync_id) VALUES (?1, 'fork', ?2, ?3, ?4)", params![child.id, parent.source, parent.source_id, identity]).unwrap();
    store.prepare_remote(&ProjectScope::Global, &[], &mut |_, _| {}).unwrap();
    let hash: String = store
        .conn
        .query_row(
            "SELECT current_revision FROM session_sync WHERE session_id = ?1",
            [&child.id],
            |row| row.get(0),
        )
        .unwrap();
    let revision = store.remote_revision(&hash).unwrap().unwrap();
    assert_eq!(revision.parent_sessions, [Some(identity)]);
    assert_eq!(count(&store, "sync_pending_snapshots"), 0);
}

#[test]
fn remote_merge_clears_pending_heads_without_remote_identity() {
    let store = Store::open_in_memory().unwrap();
    seed(&store, 2);
    assert_eq!(count(&store, "sync_pending_heads"), 2);
    assert_eq!(store.merge_remote().unwrap(), 0);
    assert_eq!(count(&store, "sync_pending_heads"), 0);
    assert_eq!(count(&store, "sessions"), 2);
}

#[test]
fn maintenance_round_robin_interleaves_backfills_and_reads_projected_rows_while_pending() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("recall.db");
    let store = Store::open_at(&path).unwrap();
    seed(&store, 2);
    let host = crate::host::Host {
        id: uuid::Uuid::new_v4().to_string(),
        name: "test host".into(),
        revision: 1,
    };
    host.observe(&store.conn, "codex", "batch-0000").unwrap();
    host.observe(&store.conn, "codex", "batch-0001").unwrap();
    store.prepare_remote(&ProjectScope::Global, &[], &mut |_, _| {}).unwrap();
    let session_id: String = store
        .conn
        .query_row("SELECT id FROM sessions WHERE source_id = 'batch-0000'", [], |r| r.get(0))
        .unwrap();
    let extra_messages: Vec<crate::types::Message> = (1..=300)
        .map(|seq| crate::types::Message {
            session_id: session_id.clone(),
            role: crate::types::Role::User,
            content: format!("短词会话 {seq}"),
            timestamp: Some(100 + i64::from(seq)),
            seq,
        })
        .collect();
    store.insert_messages(&extra_messages).unwrap();
    store
        .conn
        .execute(
            "INSERT INTO session_events(session_id, source, source_id, event_seq, kind, actor, attrs_json, summary, created_at, payload_state)
             VALUES (?1, 'codex', 'batch-0000', 0, 'tool_call', 'assistant', '{\"k\":\"v\"}', 'legacy summary', 100, 0)",
            [&session_id],
        )
        .unwrap();
    store
        .conn
        .execute_batch(
            "UPDATE background_job_state SET phase='done' WHERE job='short_index';
             PRAGMA user_version=31;",
        )
        .unwrap();
    drop(store);

    let store = Store::open_at(&path).unwrap();
    assert!(store.short_index_backfill_pending().unwrap());
    while store.backfill_skill_usage_batch().unwrap() {}
    let obj_digests: Vec<String> = store
        .conn
        .prepare("SELECT digest FROM sync_objects ORDER BY digest")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert!(obj_digests.len() >= 2);
    let projected_obj = &obj_digests[0];
    let unprojected_obj = &obj_digests[1];
    let projected_rev: String = store
        .conn
        .query_row("SELECT digest FROM sync_revisions ORDER BY digest LIMIT 1", [], |r| r.get(0))
        .unwrap();

    store
        .conn
        .execute("UPDATE sync_objects SET kind = NULL WHERE digest = ?1", [unprojected_obj])
        .unwrap();
    store
        .conn
        .execute_batch(
            "INSERT OR REPLACE INTO background_job_state(job, phase, detail, updated_at)
             VALUES ('sync_projection', 'running', '{}', 0),
                    ('event_payload_compression', 'running', '{\"cursor\":0}', 0);",
        )
        .unwrap();
    assert!(store.sync_projection_pending().unwrap());
    assert!(store.event_payload_compression_pending().unwrap());

    BODY_READS.with(|reads| reads.set((0, 0)));
    let _ = store.metadata_selection(projected_obj).unwrap();
    assert!(store.revision_summary(&projected_rev).unwrap().is_some());
    assert_eq!(BODY_READS.with(std::cell::Cell::get), (0, 0));

    for _ in 0..4 {
        assert!(store.run_pending_maintenance_step_locked().unwrap());
    }
    assert!(!store.sync_projection_pending().unwrap());
    assert!(!store.event_payload_compression_pending().unwrap());
    let short_cursor: i64 = store
        .conn
        .query_row(
            "SELECT json_extract(detail, '$.cursor') FROM background_job_state WHERE job = 'short_index'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(short_cursor >= 128);
    assert!(store.short_index_backfill_pending().unwrap());
    let compressed_payloads: i64 = store
        .conn
        .query_row("SELECT COUNT(*) FROM session_event_payloads", [], |r| r.get(0))
        .unwrap();
    assert_eq!(compressed_payloads, 1);

    store.merge_remote().unwrap();
    store
        .conn
        .execute(
            "UPDATE sync_revisions SET record_fingerprint = NULL WHERE digest = ?1",
            [&projected_rev],
        )
        .unwrap();
    store
        .conn
        .execute(
            "UPDATE background_job_state SET phase = 'backfill' WHERE job = 'sync_projection'",
            [],
        )
        .unwrap();
    assert!(store.sync_projection_pending().unwrap());
    BODY_READS.with(|reads| reads.set((0, 0)));
    store.merge_remote().unwrap();
    assert_eq!(BODY_READS.with(std::cell::Cell::get), (0, 0));
}

fn seed_remote(store: &Store, source_id: &str, remote: &str) {
    let record = serde_json::json!({
        "schema_version": 7, "record_type": "session",
        "session": {"source":"codex", "source_id":source_id, "title":"Remote fixture",
            "started_at":100, "directory":"/synthetic/project", "repo_remote": remote},
        "messages":[{"seq":0,"role":"user","timestamp":100,"content":"remote payload"}],
        "usage_events":[], "events":[]
    });
    crate::import::import_jsonl(store, false, record.to_string().as_bytes()).unwrap();
    store.clear_import_marker("codex", source_id).unwrap();
}

#[test]
fn excluded_remotes_are_never_prepared_or_uploaded() {
    let store = Store::open_in_memory().unwrap();
    seed_remote(&store, "kept", "https://github.com/open/repo");
    seed_remote(&store, "secret", "git@github.com:acme/api.git");
    let excluded = vec!["github.com/acme".to_string()];

    let mut prepared = 0;
    store.prepare_remote(&ProjectScope::Global, &excluded, &mut |_, _| prepared += 1).unwrap();

    assert_eq!(prepared, 1);
    let revisions: i64 =
        store.conn.query_row("SELECT COUNT(*) FROM sync_revisions", [], |row| row.get(0)).unwrap();
    assert_eq!(revisions, 1);
    let uploads = store.remote_uploads(&ProjectScope::Global, &excluded, &HashSet::new()).unwrap();
    assert_eq!(uploads.len(), 1);

    store.prepare_remote(&ProjectScope::Global, &[], &mut |_, _| {}).unwrap();
    let all = store.remote_uploads(&ProjectScope::Global, &[], &HashSet::new()).unwrap();
    assert_eq!(all.len(), 2);
    let filtered = store.remote_uploads(&ProjectScope::Global, &excluded, &HashSet::new()).unwrap();
    assert_eq!(filtered.len(), 1);
    assert!(all.iter().any(|key| !filtered.contains(key)));
}
