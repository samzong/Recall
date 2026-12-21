use super::*;
use crate::db::session_store::SessionWrite;
use crate::types::test_support::{session, session_event};

fn write(store: &Store, events: &[RawSessionEvent]) {
    let tx = store.conn.unchecked_transaction().unwrap();
    replace_session_events(&tx, "diff", "codex", "diff", events, Some(1), Some(1)).unwrap();
    tx.commit().unwrap();
}

fn ids(store: &Store) -> Vec<i64> {
    store
        .conn
        .prepare("SELECT id FROM session_events ORDER BY event_seq")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}

#[test]
fn unchanged_events_preserve_ids_and_produce_no_writes() {
    let store = Store::open_in_memory().unwrap();
    store.insert_session(&session("diff")).unwrap();
    let mut events = vec![session_event("file_write"); 3];
    for (seq, event) in events.iter_mut().enumerate() {
        event.event_seq = u32::try_from(seq).unwrap();
    }
    write(&store, &events);
    let before = ids(&store);
    store
        .conn
        .execute_batch("DELETE FROM sync_pending_snapshots; DELETE FROM skill_dirty_sessions;")
        .unwrap();
    let changes = store.conn.total_changes();
    write(&store, &events);
    assert_eq!(ids(&store), before);
    assert_eq!(store.conn.total_changes(), changes);
    events.push(RawSessionEvent { event_seq: 3, ..session_event("file_write") });
    write(&store, &events);
    assert_eq!(&ids(&store)[..3], before);
    events.truncate(2);
    write(&store, &events);
    assert_eq!(ids(&store), before[..2]);
}

#[test]
fn invalid_payload_cannot_be_hidden_by_an_unchanged_event_prefix() {
    let store = Store::open_in_memory().unwrap();
    store.insert_session(&session("diff")).unwrap();
    let mut events = vec![RawSessionEvent { event_seq: 0, ..session_event("file_write") }];
    write(&store, &events);
    store.conn.execute("UPDATE session_event_payloads SET body=x'00'", []).unwrap();
    events.push(RawSessionEvent { event_seq: 1, ..session_event("file_write") });
    let tx = store.conn.unchecked_transaction().unwrap();
    assert!(
        replace_session_events(&tx, "diff", "codex", "diff", &events, Some(1), Some(2)).is_err()
    );
    drop(tx);
    assert_eq!(ids(&store).len(), 1);
}

#[test]
fn every_persisted_event_field_and_file_change_replaces_only_that_event() {
    let store = Store::open_in_memory().unwrap();
    store.insert_session(&session("diff")).unwrap();
    let mut events = vec![session_event("file_write"); 3];
    for (seq, event) in events.iter_mut().enumerate() {
        event.event_seq = u32::try_from(seq).unwrap();
    }
    write(&store, &events);
    let replacements = serde_json::json!({
        "timestamp": 456, "kind": "tool_result", "actor": "user", "name": "Read",
        "status": "done", "target": "a.rs", "message_seq": 12, "summary": "中文",
        "source_path": "session.jsonl", "source_event_id": "native", "tool_call_id": "call",
        "is_meta": true, "visibility": "hidden", "attrs_json": "{}", "parser_version": 2,
        "command_evidence_status": "complete", "files": [{"path": "a.rs", "operation": "read", "kind": "call"}]
    });
    for (field, value) in replacements.as_object().unwrap() {
        let before = ids(&store);
        let mut event = serde_json::to_value(&events[1]).unwrap();
        event[field] = value.clone();
        events[1] = serde_json::from_value(event).unwrap();
        store
            .conn
            .execute_batch("DELETE FROM sync_pending_snapshots; DELETE FROM skill_dirty_sessions;")
            .unwrap();
        write(&store, &events);
        let after = ids(&store);
        assert_eq!(after[0], before[0], "{field}");
        assert_eq!(after[2], before[2], "{field}");
        assert!(after[1] > *before.iter().max().unwrap(), "{field}");
        assert_eq!(
            serde_json::to_value(store.list_session_events_for_session("diff").unwrap()).unwrap(),
            serde_json::to_value(&events).unwrap()
        );
        let pending: i64 = store
            .conn
            .query_row(
                "SELECT COUNT(*) FROM sync_pending_snapshots WHERE session_id='diff'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(pending, 1, "{field}");
    }
    let before = ids(&store);
    events[1].files[0].operation = crate::types::FileOperation::Write;
    write(&store, &events);
    assert!(ids(&store)[1] > *before.iter().max().unwrap());
    let before = ids(&store);
    let duplicate = vec![events[0].clone(), events[0].clone()];
    assert!(
        store
            .conn
            .unchecked_transaction()
            .and_then(|tx| {
                replace_session_events(&tx, "diff", "codex", "diff", &duplicate, None, None)
                    .map_err(|_| rusqlite::Error::InvalidQuery)
            })
            .is_err()
    );
    assert_eq!(ids(&store), before);
}

#[test]
fn native_replacement_clears_truncated_events_and_obsolete_parser_state() {
    for parser in [None, Some(2)] {
        for empty in [false, true] {
            let store = Store::open_in_memory().unwrap();
            let session = session("diff");
            store.insert_session(&session).unwrap();
            let initial = [
                session_event("file_write"),
                RawSessionEvent { event_seq: 1, ..session_event("file_write") },
            ];
            let replace = |events: &[_], parser| {
                store
                    .replace_native_session(&SessionWrite {
                        events: events.to_vec(),
                        event_parser_version: parser,
                        ..SessionWrite::for_test(&session)
                    })
                    .unwrap();
            };
            replace(&initial, Some(1));
            let old_ids = ids(&store);
            let incoming = if empty { &initial[..0] } else { &initial[..1] };
            replace(incoming, parser);
            assert_eq!(ids(&store), old_ids[..incoming.len()]);
            assert_eq!(
                store.list_session_events_for_session("diff").unwrap().len(),
                incoming.len()
            );
            let state: Option<(u32, u32)> = store.conn.query_row(
                "SELECT parser_version, event_count FROM event_session_state WHERE session_id='diff'",
                [], |row| Ok((row.get(0)?, row.get(1)?)),
            ).optional().unwrap();
            assert_eq!(
                state,
                parser.map(|parser| (parser, u32::try_from(incoming.len()).unwrap()))
            );
        }
    }
}
