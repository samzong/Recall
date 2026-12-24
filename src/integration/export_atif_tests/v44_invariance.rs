use serde_json::json;

use super::fixtures::export_to_string;
use crate::db::store::Store;
use crate::export::ExportFormat;
use crate::types::{ParentLink, ParentRelation, RawSessionEvent, Role, ThreadRole};

#[test]
fn v44_semantic_columns_do_not_alter_recall_v7_export_or_remote_sync_sha256() {
    let build_store = |populated: bool| -> (Store, String) {
        let store = Store::open_in_memory().unwrap();
        let session_id = "019a0000-0000-7000-8000-000000000044".to_owned();
        let session = crate::types::Session {
            id: session_id.clone(),
            source: "codex".into(),
            source_id: "v44-invariant-session".into(),
            title: "V44 invariance check".into(),
            directory: Some("/work/acme/api".into()),
            started_at: 1_760_300_000_000,
            updated_at: Some(1_760_300_010_000),
            message_count: 2,
            ..crate::types::test_support::session(&session_id)
        };
        let mut assistant_msg = crate::types::Message::new(
            &session_id,
            Role::Assistant,
            "Checked build output.",
            Some(1_760_300_005_000),
            1,
        );
        if populated {
            assistant_msg = assistant_msg
                .with_turn_meta(Some("resp_v44_invariant".into()), Some("gpt-5.4".into()))
                .with_truncation(Some(16_384))
                .with_compaction();
        }
        let messages = vec![
            crate::types::Message::new(
                &session_id,
                Role::User,
                "Run cargo check",
                Some(1_760_300_000_000),
                0,
            ),
            assistant_msg,
        ];
        let mut event = RawSessionEvent {
            event_seq: 0,
            timestamp: Some(1_760_300_002_000),
            kind: "command".into(),
            actor: "assistant".into(),
            name: Some("Bash".into()),
            status: Some("error".into()),
            target: Some("cargo check".into()),
            message_seq: Some(1),
            summary: Some("exit 101".into()),
            tool_call_id: Some("call-v44-1".into()),
            attrs_json: Some(json!({"command": "cargo check"}).to_string()),
            parser_version: 1,
            ..Default::default()
        };
        if populated {
            event = event
                .with_exit_code(Some(101))
                .with_timing(Some(1_760_300_002_000), Some(1_760_300_004_500))
                .with_error_message(Some("compilation failed".into()))
                .with_truncation(Some(65_536));
        }
        let mut parent = ParentLink::new(ParentRelation::Spawn, "codex", "parent-v44-invariant");
        if populated {
            parent = parent.with_parent_action_id(Some("call-parent-spawn-1".into()));
        }
        store
            .persist_session_with_usage_and_events_with_topology(
                &session,
                &messages,
                &[],
                None,
                &[event],
                Some(1),
                &crate::db::store::SessionTopologyWrite {
                    thread_role: Some(ThreadRole::Subagent),
                    parents: &[parent],
                    parser_version: Some(1),
                },
            )
            .unwrap();
        let sync_id = "019a0000-0000-7000-8000-000000000099";
        store
            .conn
            .execute(
                "INSERT INTO session_sync(session_id, sync_id) VALUES (?1, ?2)",
                rusqlite::params![&session_id, sync_id],
            )
            .unwrap();
        store
            .conn
            .execute(
                "INSERT INTO sync_aliases(sync_id, session_id) VALUES (?1, ?2)",
                rusqlite::params![sync_id, &session_id],
            )
            .unwrap();
        store
            .prepare_remote(&crate::project_scope::ProjectScope::Global, &[], &mut |_, _| {})
            .unwrap();
        (store, session_id)
    };

    let (plain_store, session_id) = build_store(false);
    let (rich_store, _) = build_store(true);

    let rich_messages = rich_store.get_messages(&session_id).unwrap();
    assert_eq!(rich_messages[1].response_id.as_deref(), Some("resp_v44_invariant"));
    assert_eq!(rich_messages[1].model.as_deref(), Some("gpt-5.4"));
    assert!(rich_messages[1].truncated);
    assert_eq!(rich_messages[1].original_bytes, Some(16_384));
    assert!(rich_messages[1].is_compaction);
    let rich_events = rich_store.list_session_events_for_session(&session_id).unwrap();
    assert_eq!(rich_events[0].exit_code, Some(101));
    assert_eq!(rich_events[0].started_at, Some(1_760_300_002_000));
    assert_eq!(rich_events[0].ended_at, Some(1_760_300_004_500));
    assert_eq!(rich_events[0].error_message.as_deref(), Some("compilation failed"));
    assert!(rich_events[0].truncated);
    assert_eq!(rich_events[0].original_bytes, Some(65_536));
    let rich_topology = rich_store.session_topology(&session_id).unwrap();
    assert_eq!(rich_topology.parents[0].parent_action_id.as_deref(), Some("call-parent-spawn-1"));

    let plain_v7 =
        export_to_string(&plain_store, ExportFormat::RecallV7, None, false, Default::default())
            .unwrap();
    let rich_v7 =
        export_to_string(&rich_store, ExportFormat::RecallV7, None, false, Default::default())
            .unwrap();
    assert_eq!(plain_v7, rich_v7);
    for forbidden in [
        "parent_action_id",
        "response_id",
        "exit_code",
        "error_message",
        "original_bytes",
        "is_compaction",
    ] {
        assert!(!rich_v7.contains(forbidden), "Schema v7 leaked v44 field {forbidden}: {rich_v7}");
    }

    let plain_rev: String = plain_store
        .conn
        .query_row(
            "SELECT current_revision FROM session_sync WHERE session_id = ?1",
            [&session_id],
            |row| row.get(0),
        )
        .unwrap();
    let rich_rev: String = rich_store
        .conn
        .query_row(
            "SELECT current_revision FROM session_sync WHERE session_id = ?1",
            [&session_id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(plain_rev, rich_rev);
    let plain_body = plain_store.cached_remote(&format!("v1/revisions/{plain_rev}.json")).unwrap();
    let rich_body = rich_store.cached_remote(&format!("v1/revisions/{rich_rev}.json")).unwrap();
    assert_eq!(plain_body, rich_body);
}
