use super::*;

#[test]
fn excluded_native_purge_removes_recovery_state_without_changing_missing_file_semantics() {
    let store = setup();
    let session = make_session("excluded-native", "codex", "purged-id", "purged");
    let messages = [make_message(&session.id, Role::User, "excluded transcript", 0)];
    let mut usage = make_usage_event("excluded-usage", session.started_at, "synthetic");
    usage.message_seq = Some(0);
    store
        .persist_session_with_usage_and_events(
            &session,
            &messages,
            &[usage],
            None,
            &[make_session_event("skill", Some("excluded-skill"), None)],
            None,
        )
        .unwrap();
    store.prepare_remote(&ProjectScope::Global, &[], &mut |_, _| {}).unwrap();
    assert!(count_rows(&store, "SELECT COUNT(*) FROM sync_revisions") > 0);
    store.delete_session_data("codex", "purged-id").unwrap();
    assert!(store.get_session_by_id(&session.id).unwrap().unwrap().is_import);
    store.conn.execute("INSERT INTO native_bindings(source, source_id, session_id, confirmed) VALUES ('codex', 'purged-id', ?1, 1)", [&session.id]).unwrap();
    store.purge_excluded_session_data("codex", "purged-id").unwrap();
    for table in [
        "sessions",
        "messages",
        "usage_events",
        "session_events",
        "usage_dirty_sessions",
        "usage_dirty_groups",
        "skill_dirty_sessions",
        "native_bindings",
        "sync_aliases",
        "session_sync",
        "sync_revisions",
        "sync_pending_snapshots",
        "sync_pending_heads",
    ] {
        assert_eq!(count_rows(&store, &format!("SELECT COUNT(*) FROM {table}")), 0, "{table}");
    }
    store.merge_remote().unwrap();
    assert_eq!(store.stats().unwrap(), (0, 0));
}

#[test]
fn excluded_replica_purge_preserves_other_session_and_referenced_revisions() {
    let store = setup();
    let session = make_session("excluded-replica", "codex", "same-native-id", "excluded");
    store
        .persist_session_with_usage(
            &session,
            &[make_message(&session.id, Role::User, "excluded", 0)],
            &[],
            None,
        )
        .unwrap();
    store.prepare_remote(&ProjectScope::Global, &[], &mut |_, _| {}).unwrap();
    let other = make_session("retained-replica", "codex", "different-native-id", "retained");
    store
        .persist_session_with_usage(
            &other,
            &[make_message(&other.id, Role::User, "retained", 0)],
            &[],
            None,
        )
        .unwrap();
    let sync_id: String = store
        .conn
        .query_row("SELECT sync_id FROM session_sync WHERE session_id = ?1", [&session.id], |row| {
            row.get(0)
        })
        .unwrap();
    store
        .conn
        .execute(
            "UPDATE sync_aliases SET session_id = ?1 WHERE sync_id = ?2",
            rusqlite::params![other.id, sync_id],
        )
        .unwrap();
    store.purge_excluded_session_id(&session.id).unwrap();
    assert!(store.get_session_by_id(&session.id).unwrap().is_none());
    assert_eq!(store.get_messages(&other.id).unwrap()[0].content, "retained");
    assert_eq!(count_rows(&store, "SELECT COUNT(*) FROM sync_revisions"), 1);
    assert_eq!(count_rows(&store, "SELECT COUNT(*) FROM sync_aliases"), 1);
}

#[test]
fn remote_snapshot_retries_after_concurrent_session_change() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("recall.db");
    let store = Store::open_at(&path).unwrap();
    let other = Store::open_at(&path).unwrap();
    store
        .persist_session_with_usage(
            &make_session("s1", "test", "raw1", "Original"),
            &[make_message("s1", Role::User, "original content", 0)],
            &[],
            None,
        )
        .unwrap();
    other.conn.busy_timeout(std::time::Duration::from_millis(30)).unwrap();
    let mut changed = false;
    store
        .prepare_remote(&ProjectScope::Global, &[], &mut |_, _| {
            if !changed {
                other
                    .conn
                    .execute("UPDATE sessions SET title = 'Concurrent' WHERE id = 's1'", [])
                    .unwrap();
                changed = true;
            }
        })
        .unwrap();
    let hash: String = store
        .conn
        .query_row("SELECT current_revision FROM session_sync WHERE session_id = 's1'", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(
        store.remote_revision(&hash).unwrap().unwrap().record["session"]["title"],
        "Concurrent"
    );
}
