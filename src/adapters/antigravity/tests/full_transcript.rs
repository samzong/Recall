use super::*;

pub(super) fn temp_antigravity_root(label: &str) -> PathBuf {
    let root =
        std::env::temp_dir().join(format!("recall-agy-test-{}-{}", label, uuid::Uuid::new_v4()));
    fs::create_dir_all(&root).unwrap();
    root
}

pub(super) fn write_transcript_at(
    root: &Path,
    conversation_id: &str,
    relative: &[&str],
    text: &str,
) -> PathBuf {
    let transcript =
        relative.iter().fold(root.join("brain").join(conversation_id), |acc, part| acc.join(part));
    fs::create_dir_all(transcript.parent().unwrap()).unwrap();
    fs::write(&transcript, text).unwrap();
    transcript
}

pub(super) fn write_transcript(root: &Path, conversation_id: &str, text: &str) -> PathBuf {
    write_transcript_at(root, conversation_id, TRANSCRIPT_RELATIVE_PATH, text)
}

pub(super) fn make_existing_session(
    source_id: &str,
    updated_at: i64,
    message_count: u32,
) -> Session {
    Session {
        source: "antigravity-cli".to_string(),
        source_id: source_id.to_string(),
        title: "existing".to_string(),
        updated_at: Some(updated_at),
        message_count,
        ..crate::types::test_support::session(&format!("internal-{source_id}"))
    }
}

#[test]
fn sync_prefers_full_transcript_and_refreshes_compact_indexed_session() {
    let root = temp_antigravity_root("full-refresh");
    let cid = "8a2f1e9c-44b1-4b23-9e42-111122223333";

    let compact_only = write_transcript(
        &root,
        cid,
        &[
            serde_json::json!({
                "source": "USER_EXPLICIT",
                "type": "USER_INPUT",
                "status": "DONE",
                "created_at": "2026-11-30T08:00:00Z",
                "content": "<USER_REQUEST>\nDraw architecture\n</USER_REQUEST>"
            }),
            serde_json::json!({
                "source": "MODEL",
                "type": "PLANNER_RESPONSE",
                "status": "DONE",
                "created_at": "2026-11-30T08:00:10Z",
                "content": "```mermaid\nflowchart TD\n  A --> <truncated 8192 bytes>",
                "truncated_fields": ["content", "tool_calls"],
                "tool_calls": [{
                    "name": "send_message",
                    "args": { "Recipient": "\"parent\"", "Message": "\"<truncated 4096 bytes>" }
                }]
            }),
        ]
        .into_iter()
        .map(|v| v.to_string())
        .collect::<Vec<_>>()
        .join("\n"),
    );

    write_transcript_at(&root, cid, TRANSCRIPT_FULL_RELATIVE_PATH, "");
    let empty_entries = collect_antigravity_entries(&root, AntigravityAdapter::Cli).unwrap();
    assert_eq!(empty_entries[0].stat_target, compact_only);

    let full_reply =
        "```mermaid\nflowchart TD\n  A[\"Start\"] --> B[\"End\"]\n```\n\nComplete explanation.";
    let full_path = write_transcript_at(
        &root,
        cid,
        TRANSCRIPT_FULL_RELATIVE_PATH,
        &[
            serde_json::json!({
                "source": "USER_EXPLICIT",
                "type": "USER_INPUT",
                "status": "DONE",
                "created_at": "2026-11-30T08:00:00Z",
                "content": "<USER_REQUEST>\nDraw architecture\n</USER_REQUEST>"
            }),
            serde_json::json!({
                "source": "MODEL",
                "type": "PLANNER_RESPONSE",
                "status": "DONE",
                "created_at": "2026-11-30T08:00:10Z",
                "content": full_reply,
                "tool_calls": [{
                    "name": "view_file",
                    "args": { "AbsolutePath": "/work/project/src/lib.rs" }
                }]
            }),
        ]
        .into_iter()
        .map(|v| v.to_string())
        .collect::<Vec<_>>()
        .join("\n"),
    );

    let full_entries = collect_antigravity_entries(&root, AntigravityAdapter::Cli).unwrap();
    assert_eq!(full_entries[0].stat_target, full_path);

    let conversations = root.join("conversations");
    fs::create_dir_all(&conversations).unwrap();
    let db_path = conversations.join(format!("{cid}.db"));
    Connection::open(&db_path)
        .unwrap()
        .execute_batch("CREATE TABLE gen_metadata (idx integer, data blob)")
        .unwrap();

    let mtime =
        antigravity_snapshot(&full_entries[0], Some(&db_path)).unwrap().effective_mtime_ms();
    let mut store = setup_store();
    let mut stale = make_existing_session(cid, mtime, 2);
    stale.source_file_path = compact_only.to_str().map(str::to_string);
    let original_uuid = stale.id.clone();
    store.insert_session(&stale).unwrap();
    store
        .insert_messages(&[
            crate::types::Message {
                session_id: original_uuid.clone(),
                role: Role::User,
                content: "Draw architecture".to_string(),
                timestamp: Some(1),
                seq: 0,
            },
            crate::types::Message {
                session_id: original_uuid.clone(),
                role: Role::Assistant,
                content: "```mermaid\nflowchart TD\n  A --> <truncated 8192 bytes>".to_string(),
                timestamp: Some(2),
                seq: 1,
            },
        ])
        .unwrap();
    seed_empty_usage_state(
        &store,
        "antigravity-cli",
        cid,
        usage::USAGE_PARSER_VERSION,
        Some(mtime),
    );
    seed_empty_event_state(&store, "antigravity-cli", cid, EVENT_PARSER_VERSION - 1, Some(mtime));
    seed_empty_metadata_state(&store, "antigravity-cli", cid, METADATA_PARSER_VERSION - 1);

    let rescan = scan_for_sync_impl(
        &root,
        AntigravityAdapter::Cli,
        &AdapterSyncContext::from_store_for_test(&store, "antigravity-cli").unwrap(),
        None,
        true,
    )
    .unwrap();
    assert_eq!(rescan.sessions.len(), 1);
    let raw = rescan.sessions.into_iter().next().unwrap();
    assert_eq!(raw.source_file_path.as_deref(), full_path.to_str());
    assert!(raw.refresh_session_metadata);

    store =
        crate::sync::persist_raw_session_for_conformance(store, "antigravity-cli", raw).unwrap();
    let stored = store.get_native_session("antigravity-cli", cid).unwrap().unwrap();
    assert_eq!(stored.id, original_uuid);
    assert_eq!(stored.source_file_path.as_deref(), full_path.to_str());
    let messages = store.get_messages(&stored.id).unwrap();
    assert_eq!(messages.len(), 2);
    assert_eq!(messages[1].content, full_reply);
    assert!(!messages[1].content.contains("<truncated"));

    let events = store.list_session_events_for_session(&stored.id).unwrap();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].target.as_deref(), Some("/work/project/src/lib.rs"));

    let second = scan_for_sync_impl(
        &root,
        AntigravityAdapter::Cli,
        &AdapterSyncContext::from_store_for_test(&store, "antigravity-cli").unwrap(),
        None,
        true,
    )
    .unwrap();
    assert_eq!(second.sessions.len(), 0);
    assert_eq!(second.stats.skipped_sessions, 1);

    let _ = fs::remove_dir_all(&root);
}
