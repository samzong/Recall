use super::*;
use crate::db::store::Store;

fn legacy(store: &Store, seq: i64, attrs: Option<&str>, summary: Option<&str>) -> i64 {
    store.conn.execute(
        "INSERT INTO session_events(session_id,source,source_id,event_seq,kind,actor,attrs_json,summary,created_at)
         VALUES ('payload-session','codex','payload-source',?1,'tool_call','assistant',?2,?3,0)",
        params![seq,attrs,summary],
    ).unwrap();
    store.conn.last_insert_rowid()
}

fn setup() -> Store {
    let store = Store::open_in_memory().unwrap();
    assert!(!store.event_payload_compression_pending().unwrap());
    store.insert_session(&crate::types::test_support::session("payload-session")).unwrap();
    store
        .conn
        .execute(
            "UPDATE background_job_state SET phase='backfill',detail='{\"cursor\":0}' WHERE job=?1",
            [JOB],
        )
        .unwrap();
    store
}

fn pending(store: &Store) -> i64 {
    store
        .conn
        .query_row("SELECT COUNT(*) FROM sync_pending_snapshots", [], |row| row.get(0))
        .unwrap()
}

#[test]
fn mixed_payloads_preserve_null_empty_and_unicode_without_dirtying_remote_snapshots() {
    let store = setup();
    let cases = [
        (None, None),
        (Some(""), Some("")),
        (None, Some("")),
        (Some(""), None),
        (Some("{\"text\":\"中文🙂\\n\"}"), Some("摘要\0")),
    ];
    for seq in 0..260 {
        let (attrs, summary) = cases[seq % cases.len()];
        legacy(&store, i64::try_from(seq).unwrap(), attrs, summary);
    }
    let before = store.list_session_events_for_session("payload-session").unwrap();
    let incoming: Vec<crate::types::RawSessionEvent> =
        serde_json::from_value(serde_json::to_value(&before).unwrap()).unwrap();
    let unchanged_write = || {
        store
            .conn
            .execute_batch("DELETE FROM sync_pending_snapshots; DELETE FROM skill_dirty_sessions;")
            .unwrap();
        let changes = store.conn.total_changes();
        let tx = store.conn.unchecked_transaction().unwrap();
        crate::db::event_store::replace_session_events(
            &tx,
            "payload-session",
            "codex",
            "payload-source",
            &incoming,
            None,
            None,
        )
        .unwrap();
        tx.commit().unwrap();
        assert_eq!(store.conn.total_changes(), changes);
    };
    unchanged_write();
    store.conn.execute("DELETE FROM sync_pending_snapshots", []).unwrap();
    assert!(store.backfill_event_payload_compression_batch().unwrap());
    let cold: i64 = store
        .conn
        .query_row("SELECT COUNT(*) FROM session_events WHERE payload_state=1", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(cold, 128);
    unchanged_write();
    assert_eq!(
        serde_json::to_vec(&before).unwrap(),
        serde_json::to_vec(&store.list_session_events_for_session("payload-session").unwrap())
            .unwrap()
    );
    while store.backfill_event_payload_compression_batch().unwrap() {}
    assert_eq!(pending(&store), 0);
    unchanged_write();
    assert_eq!(
        serde_json::to_vec(&before).unwrap(),
        serde_json::to_vec(&store.list_session_events_for_session("payload-session").unwrap())
            .unwrap()
    );
    assert!(!store.event_payload_compression_pending().unwrap());
    assert_eq!(
        store
            .conn
            .query_row("SELECT COUNT(*) FROM pragma_foreign_key_check", [], |row| row
                .get::<_, i64>(0))
            .unwrap(),
        0
    );
    assert!(store.compaction_plan().unwrap().is_none());
    let id =
        store.conn.query_row("SELECT MIN(id) FROM session_events", [], |row| row.get(0)).unwrap();
    store
        .conn
        .execute("UPDATE session_event_payloads SET body=body WHERE event_id=?1", [id])
        .unwrap();
    assert_eq!(pending(&store), 1);
    store.conn.execute("DELETE FROM sync_pending_snapshots", []).unwrap();
    store.conn.execute("DELETE FROM session_event_payloads WHERE event_id=?1", [id]).unwrap();
    assert_eq!(pending(&store), 1);
    assert!(read(&store.conn, id).is_err());
}

#[test]
fn cold_payload_corruption_is_an_error_instead_of_empty_content() {
    let store = setup();
    let id = legacy(&store, 0, Some("content"), None);
    store.backfill_event_payload_compression_batch().unwrap();
    for sql in [
        "UPDATE session_event_payloads SET codec_version=2",
        "UPDATE session_event_payloads SET raw_bytes=raw_bytes+1",
        "UPDATE session_event_payloads SET raw_digest=zeroblob(32)",
        "UPDATE session_event_payloads SET body=X'00000000'",
        "DELETE FROM session_event_payloads",
    ] {
        let tx = store.conn.unchecked_transaction().unwrap();
        tx.execute(sql, []).unwrap();
        assert!(read(&tx, id).is_err(), "{sql}");
    }
    assert_eq!(read(&store.conn, id).unwrap().0.as_deref(), Some("content"));
}

#[test]
fn oversized_first_payload_progresses_and_reopens_without_payload_loss() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("index.db");
    let store = Store::open_at(&path).unwrap();
    store.insert_session(&crate::types::test_support::session("payload-session")).unwrap();
    store
        .conn
        .execute(
            "UPDATE background_job_state SET phase='backfill',detail='{\"cursor\":0}' WHERE job=?1",
            [JOB],
        )
        .unwrap();
    let attrs = "中".repeat(6_500_000);
    let id = legacy(&store, 0, Some(&attrs), Some(""));
    for seq in 1..260 {
        legacy(&store, seq, None, Some("tail"));
    }
    assert!(store.backfill_event_payload_compression_batch().unwrap());
    assert_eq!(
        store
            .conn
            .query_row("SELECT COUNT(*) FROM session_events WHERE payload_state=1", [], |row| row
                .get::<_, i64>(
                0
            ))
            .unwrap(),
        1
    );
    drop(store);
    let store = Store::open_at(&path).unwrap();
    assert!(store.event_payload_compression_pending().unwrap());
    while store.backfill_event_payload_compression_batch().unwrap() {}
    let readonly = Store::open_read_only_at(&path).unwrap();
    assert_eq!(read(&readonly.conn, id).unwrap(), (Some(attrs), Some("".into())));
    assert_eq!(readonly.list_session_events_for_session("payload-session").unwrap().len(), 260);
    assert_eq!(
        readonly
            .conn
            .query_row("SELECT COUNT(*) FROM session_event_payloads", [], |row| row
                .get::<_, i64>(0))
            .unwrap(),
        260
    );
    assert!(readonly.conn.execute("DELETE FROM session_events", []).is_err());
}

#[test]
fn evidence_checks_cold_length_budget_before_decoding_a_corrupt_frame() {
    let store = setup();
    let id = legacy(&store, 0, Some("{}"), Some("summary"));
    store.backfill_event_payload_compression_batch().unwrap();
    let reference = {
        let tx = store.conn.unchecked_transaction().unwrap();
        serde_json::to_string(&crate::db::event_store::event_reference(&tx, id).unwrap()).unwrap()
    };
    store
        .conn
        .execute("UPDATE session_event_payloads SET raw_bytes=67108865,body=X'00000000'", [])
        .unwrap();
    for part in [
        crate::event_evidence::EvidencePart::Payload,
        crate::event_evidence::EvidencePart::Before,
        crate::event_evidence::EvidencePart::After,
    ] {
        let error =
            crate::event_evidence::read(&store, "payload-session", &reference, part, None, None)
                .unwrap_err();
        assert_eq!(error.to_string(), "evidence_budget_exceeded");
    }
}
