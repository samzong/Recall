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
    store
        .conn
        .execute(
            "INSERT INTO message_vec(message_id, embedding) VALUES (?1, ?2)",
            rusqlite::params![
                first_message_id(&store, &session.id),
                serde_json::to_string(&vec![0.1_f32; 384]).unwrap()
            ],
        )
        .unwrap();
    assert_eq!(count_rows(&store, "SELECT COUNT(*) FROM message_vec"), 1);
    store.prepare_remote(&ProjectScope::Global, &mut |_, _| {}).unwrap();
    assert!(count_rows(&store, "SELECT COUNT(*) FROM sync_revisions") > 0);
    store.delete_session_data("codex", "purged-id").unwrap();
    assert!(store.get_session_by_id(&session.id).unwrap().unwrap().is_import);
    store.conn.execute("INSERT INTO native_bindings(source, source_id, session_id, confirmed) VALUES ('codex', 'purged-id', ?1, 1)", [&session.id]).unwrap();
    store.purge_excluded_session_data("codex", "purged-id").unwrap();
    for table in [
        "sessions",
        "messages",
        "message_vec",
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
    store.prepare_remote(&ProjectScope::Global, &mut |_, _| {}).unwrap();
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
