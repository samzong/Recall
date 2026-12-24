use super::*;
use crate::db::store::Store;

#[test]
fn migrate_v44_upgrades_v43_losslessly_enforces_checks_and_is_idempotent() {
    let store = Store::open_in_memory().unwrap();
    store
        .conn
        .execute_batch(
            "ALTER TABLE session_parent_links DROP COLUMN parent_action_id;
             ALTER TABLE messages DROP COLUMN response_id;
             ALTER TABLE messages DROP COLUMN model;
             ALTER TABLE messages DROP COLUMN truncated;
             ALTER TABLE messages DROP COLUMN original_bytes;
             ALTER TABLE messages DROP COLUMN is_compaction;
             ALTER TABLE session_events DROP COLUMN exit_code;
             ALTER TABLE session_events DROP COLUMN started_at;
             ALTER TABLE session_events DROP COLUMN ended_at;
             ALTER TABLE session_events DROP COLUMN error_message;
             ALTER TABLE session_events DROP COLUMN truncated;
             ALTER TABLE session_events DROP COLUMN original_bytes;
             PRAGMA user_version = 43;
             INSERT INTO sessions(id, source, source_id, title, started_at, message_count)
                 VALUES ('s43', 'codex', 'src-43', 'Legacy v43', 1000, 1);
             INSERT INTO messages(id, session_id, role, content, timestamp, seq, trigram_indexed)
                 VALUES (1, 's43', 'assistant', 'kept from v43', 1001, 0, 0);
             INSERT INTO session_parent_links(session_id, relation, parent_source, parent_source_id)
                 VALUES ('s43', 'spawn', 'codex', 'parent-43');
             INSERT INTO session_events(
                 id, session_id, source, source_id, event_seq, timestamp, kind, actor,
                 name, status, target, message_seq, summary, attrs_json, parser_version, created_at, payload_state
             ) VALUES (
                 1, 's43', 'codex', 'src-43', 0, 1002, 'command', 'assistant',
                 'Bash', 'ok', 'ls', 0, NULL, NULL, 1, 1002, 0
             );",
        )
        .unwrap();

    assert_eq!(schema_version(&store.conn).unwrap(), 43);
    init(&store.conn).unwrap();
    assert_eq!(schema_version(&store.conn).unwrap(), SCHEMA_VERSION);
    init(&store.conn).unwrap();
    assert_eq!(schema_version(&store.conn).unwrap(), SCHEMA_VERSION);
    assert_eq!(
        store.conn.query_row("PRAGMA integrity_check", [], |row| row.get::<_, String>(0)).unwrap(),
        "ok"
    );

    let messages = store.get_messages("s43").unwrap();
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0].content, "kept from v43");
    assert_eq!(messages[0].response_id, None);
    assert_eq!(messages[0].model, None);
    assert!(!messages[0].truncated);
    assert_eq!(messages[0].original_bytes, None);
    assert!(!messages[0].is_compaction);

    let topology = store.session_topology("s43").unwrap();
    assert_eq!(topology.parents.len(), 1);
    assert_eq!(topology.parents[0].source_id, "parent-43");
    assert_eq!(topology.parents[0].parent_action_id, None);

    let events = store.list_session_events_for_session("s43").unwrap();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].exit_code, None);
    assert_eq!(events[0].started_at, None);
    assert_eq!(events[0].ended_at, None);
    assert_eq!(events[0].error_message, None);
    assert!(!events[0].truncated);
    assert_eq!(events[0].original_bytes, None);

    assert!(store.conn.execute("UPDATE messages SET truncated = 2 WHERE id = 1", []).is_err());
    assert!(store.conn.execute("UPDATE messages SET is_compaction = 2 WHERE id = 1", []).is_err());
    assert!(
        store.conn.execute("UPDATE messages SET original_bytes = -1 WHERE id = 1", []).is_err()
    );
    assert!(
        store.conn.execute("UPDATE session_events SET truncated = 2 WHERE id = 1", []).is_err()
    );
    assert!(
        store
            .conn
            .execute("UPDATE session_events SET original_bytes = -1 WHERE id = 1", [])
            .is_err()
    );

    let refreshed_session = crate::types::Session {
        id: "s43".into(),
        source: "codex".into(),
        source_id: "src-43".into(),
        title: "Legacy v43".into(),
        started_at: 1000,
        message_count: 1,
        ..crate::types::test_support::session("s43")
    };
    let refreshed_msg = crate::types::Message::new(
        "s43",
        crate::types::Role::Assistant,
        "kept from v43",
        Some(1001),
        0,
    )
    .with_turn_meta(Some("resp-refreshed".into()), Some("gpt-5.4".into()))
    .with_truncation(Some(2048))
    .with_compaction();
    let refreshed_event = crate::types::RawSessionEvent {
        event_seq: 0,
        timestamp: Some(1002),
        kind: "command".into(),
        actor: "assistant".into(),
        name: Some("Bash".into()),
        status: Some("ok".into()),
        target: Some("ls".into()),
        message_seq: Some(0),
        parser_version: 1,
        ..Default::default()
    }
    .with_exit_code(Some(0))
    .with_timing(Some(1002), Some(1003))
    .with_error_message(Some("warn".into()))
    .with_truncation(Some(512));
    store
        .replace_native_session(&crate::db::session_store::SessionWrite {
            session: refreshed_session,
            messages: vec![refreshed_msg],
            events: vec![refreshed_event],
            event_parser_version: Some(1),
            topology: crate::types::SessionTopology {
                thread_role: None,
                parents: vec![
                    crate::types::ParentLink::new(
                        crate::types::ParentRelation::Spawn,
                        "codex",
                        "parent-43",
                    )
                    .with_parent_action_id(Some("call-spawn-43".into())),
                ],
            },
            ..Default::default()
        })
        .unwrap();
    let updated_msg = &store.get_messages("s43").unwrap()[0];
    assert_eq!(updated_msg.response_id.as_deref(), Some("resp-refreshed"));
    assert_eq!(updated_msg.model.as_deref(), Some("gpt-5.4"));
    assert!(updated_msg.truncated);
    assert_eq!(updated_msg.original_bytes, Some(2048));
    assert!(updated_msg.is_compaction);
    let updated_ev = &store.list_session_events_for_session("s43").unwrap()[0];
    assert_eq!(updated_ev.exit_code, Some(0));
    assert_eq!(updated_ev.started_at, Some(1002));
    assert_eq!(updated_ev.ended_at, Some(1003));
    assert_eq!(updated_ev.error_message.as_deref(), Some("warn"));
    assert!(updated_ev.truncated);
    assert_eq!(updated_ev.original_bytes, Some(512));
    assert_eq!(
        store.session_topology("s43").unwrap().parents[0].parent_action_id.as_deref(),
        Some("call-spawn-43")
    );
}
