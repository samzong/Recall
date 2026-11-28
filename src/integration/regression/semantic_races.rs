use super::*;

#[test]
fn stale_embedding_cannot_recreate_a_deleted_message_vector() {
    let store = setup();
    let session = make_session("s1", "test", "raw1", "Original");
    store
        .persist_session_with_usage(
            &session,
            &[make_message("s1", Role::User, "original content", 0)],
            &[],
            None,
        )
        .unwrap();
    let pending = store.pending_embeddable_messages("s1").unwrap();
    store.delete_session_data("test", "raw1").unwrap();
    assert_eq!(
        store
            .upsert_session_embeddings(
                "s1",
                &session.title,
                &[(pending[0].0, &pending[0].1, &vec![0.1; 384])]
            )
            .unwrap(),
        0
    );
    let count: i64 =
        store.conn.query_row("SELECT COUNT(*) FROM message_vec", [], |r| r.get(0)).unwrap();
    assert_eq!(count, 0);
}

#[test]
fn embedding_completion_requires_vectors_for_current_messages() {
    let store = setup();
    let session = make_session("s1", "test", "raw1", "Original");
    store
        .persist_session_with_usage(
            &session,
            &[make_message("s1", Role::User, "original content", 0)],
            &[],
            None,
        )
        .unwrap();
    store.claim_next_session_embedding_job().unwrap().unwrap();
    store.complete_session_embedding("s1").unwrap();
    let progress = store.semantic_progress().unwrap();
    assert_eq!(progress.done_sessions, 0);
    assert_eq!(progress.pending_sessions, 1);
}

#[test]
fn remote_snapshot_holds_write_lock_before_reading_sessions() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("recall.db");
    schema::register_sqlite_vec();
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
    let mut contention = None;
    let result = store.prepare_remote(&ProjectScope::Global, &mut |_, _| {
        contention = Some(
            other.conn.execute("UPDATE sessions SET title = 'Concurrent' WHERE id = 's1'", []),
        );
    });
    assert!(result.is_ok(), "{result:?}");
    assert!(
        matches!(contention.unwrap(), Err(rusqlite::Error::SqliteFailure(err, _)) if err.code == rusqlite::ErrorCode::DatabaseBusy)
    );
}

#[test]
fn stale_embedding_cannot_overwrite_a_reused_or_changed_message() {
    for update in [
        "UPDATE messages SET content = 'replacement content'",
        "UPDATE messages SET role = 'assistant'",
        "UPDATE messages SET session_id = 's2'",
        "UPDATE sessions SET title = 'Replacement' WHERE id = 's1'",
    ] {
        let store = setup();
        let session = make_session("s1", "test", "raw1", "Original");
        store
            .persist_session_with_usage(
                &session,
                &[make_message("s1", Role::User, "original content", 0)],
                &[],
                None,
            )
            .unwrap();
        store.insert_session(&make_session("s2", "test", "raw2", "Other")).unwrap();
        let pending = store.pending_embeddable_messages("s1").unwrap();
        let vector = vec![0.1; 384];
        store.upsert_embeddings(&[(pending[0].0, &vector)]).unwrap();
        store.conn.execute(update, []).unwrap();
        let before: Vec<u8> = store
            .conn
            .query_row(
                "SELECT embedding FROM message_vec WHERE message_id = ?1",
                [pending[0].0],
                |r| r.get(0),
            )
            .unwrap();
        let written = store
            .upsert_session_embeddings(
                "s1",
                &session.title,
                &[(pending[0].0, &pending[0].1, &vec![0.2; 384])],
            )
            .unwrap();
        assert_eq!(written, 0, "{update}");
        let after: Vec<u8> = store
            .conn
            .query_row(
                "SELECT embedding FROM message_vec WHERE message_id = ?1",
                [pending[0].0],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(before, after, "{update}");
    }
}

#[test]
fn replacement_during_embedding_leaves_new_messages_pending() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("recall.db");
    schema::register_sqlite_vec();
    let worker = Store::open_at(&path).unwrap();
    let writer = Store::open_at(&path).unwrap();
    let session = make_session("s1", "test", "raw1", "Original");
    writer
        .persist_session_with_usage(
            &session,
            &[make_message("s1", Role::User, "original content", 0)],
            &[],
            None,
        )
        .unwrap();
    let job = worker.claim_next_session_embedding_job().unwrap().unwrap();
    let pending = worker.pending_embeddable_messages("s1").unwrap();
    writer
        .replace_session_with_usage_and_events(
            "test",
            "raw1",
            &session,
            &[make_message("s1", Role::User, "replacement content", 0)],
            &[],
            None,
            &[],
            None,
        )
        .unwrap();
    assert_eq!(
        worker
            .upsert_session_embeddings(
                "s1",
                &job.title,
                &[(pending[0].0, &pending[0].1, &vec![0.1; 384])]
            )
            .unwrap(),
        0
    );
    worker.complete_session_embedding("s1").unwrap();
    let progress = worker.semantic_progress().unwrap();
    assert_eq!(progress.done_sessions, 0);
    assert_eq!(progress.pending_sessions, 1);
    let current = worker.pending_embeddable_messages("s1").unwrap();
    worker.claim_next_session_embedding_job().unwrap().unwrap();
    assert_eq!(
        worker
            .upsert_session_embeddings(
                "s1",
                &job.title,
                &[(current[0].0, &current[0].1, &vec![0.2; 384])]
            )
            .unwrap(),
        1
    );
    worker.complete_session_embedding("s1").unwrap();
    assert_eq!(worker.semantic_progress().unwrap().done_sessions, 1);
    writer.delete_session_data("test", "raw1").unwrap();
    let count: i64 =
        worker.conn.query_row("SELECT COUNT(*) FROM message_vec", [], |r| r.get(0)).unwrap();
    assert_eq!(count, 0);
}
