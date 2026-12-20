use super::*;

#[test]
fn parse_claude_session_file_keeps_usage_without_searchable_messages() {
    let root = temp_claude_root("usage-only");
    let project = root.join("projects").join("-tmp-foo");
    let path = write_usage_only_jsonl(&project, "usage-only-session");
    let mtime = file_scan::stat_mtime_ms(&path).unwrap();

    let entry = FileScanEntry {
        session_id: "usage-only-session".to_string(),
        stat_target: path,
        directory: Some("/tmp/foo".to_string()),
    };
    let indexes = SessionIndexes::default();
    let raw = parse_claude_session_file(entry, mtime, &indexes, true).unwrap().unwrap();

    assert!(raw.messages.is_empty());
    assert_eq!(raw.started_at, 1_776_074_400_000);
    assert_eq!(raw.usage_events.len(), 1);

    fs::remove_dir_all(&root).unwrap();
}
#[test]
fn scan_for_sync_reparses_unchanged_session_for_ai_title_backfill() {
    let root = temp_claude_root("ai-title-backfill");
    let project = root.join("projects").join("-tmp-proj");
    let path = write_user_jsonl(&project, "sess-ai-title", "hello");
    let mut file = fs::OpenOptions::new().append(true).open(&path).unwrap();
    writeln!(file, "{}", serde_json::json!({"type":"ai-title","title":"Named by Claude"})).unwrap();
    drop(file);
    let mtime = file_scan::stat_mtime_ms(&path).unwrap();

    let store = setup_store();
    store.insert_session(&existing_session("claude-code", "sess-ai-title", mtime, 1)).unwrap();
    seed_empty_usage_state(
        &store,
        "claude-code",
        "sess-ai-title",
        USAGE_PARSER_VERSION,
        Some(mtime),
    );
    seed_empty_event_state(
        &store,
        "claude-code",
        "sess-ai-title",
        EVENT_PARSER_VERSION,
        Some(mtime),
    );
    seed_empty_metadata_state(&store, "claude-code", "sess-ai-title", 1);

    let result = scan_for_sync_impl(
        &root,
        &AdapterSyncContext::from_store_for_test(&store, "claude-code").unwrap(),
        None,
        true,
    )
    .unwrap();
    assert_eq!(result.sessions.len(), 1);
    assert_eq!(result.sessions[0].custom_title.as_deref(), Some("Named by Claude"));

    fs::remove_dir_all(&root).unwrap();
}
#[test]
fn scan_for_sync_reparses_unchanged_session_with_stale_event_parser() {
    let root = temp_claude_root("event-parser-backfill");
    let project = root.join("projects").join("-tmp-proj");
    let path = write_user_jsonl(&project, "sess-event-backfill", "hello");
    let mtime = file_scan::stat_mtime_ms(&path).unwrap();

    let store = setup_store();
    store
        .insert_session(&existing_session("claude-code", "sess-event-backfill", mtime, 1))
        .unwrap();
    seed_empty_usage_state(
        &store,
        "claude-code",
        "sess-event-backfill",
        USAGE_PARSER_VERSION,
        Some(mtime),
    );
    seed_empty_event_state(
        &store,
        "claude-code",
        "sess-event-backfill",
        EVENT_PARSER_VERSION - 1,
        Some(mtime),
    );
    seed_empty_metadata_state(
        &store,
        "claude-code",
        "sess-event-backfill",
        METADATA_PARSER_VERSION,
    );

    let result = scan_for_sync_impl(
        &root,
        &AdapterSyncContext::from_store_for_test(&store, "claude-code").unwrap(),
        None,
        true,
    )
    .unwrap();

    assert_eq!(result.sessions.len(), 1);
    assert_eq!(result.stats.skipped_sessions, 0);
    assert_eq!(result.sessions[0].event_parser_version, Some(EVENT_PARSER_VERSION));
    assert_eq!(result.sessions[0].messages.len(), 1);
    assert_eq!(result.sessions[0].messages[0].content, "hello");
    assert!(result.sessions[0].usage_events.is_empty());

    fs::remove_dir_all(&root).unwrap();
}
