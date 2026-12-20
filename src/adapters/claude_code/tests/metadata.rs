use super::*;

#[test]
fn parse_claude_session_file_extracts_title_summary_and_duration() {
    let root = temp_claude_root("metadata");
    let project = root.join("projects").join("-tmp-meta");
    fs::create_dir_all(&project).unwrap();
    let path = project.join("meta-session.jsonl");
    let lines = [
        serde_json::json!({
            "type": "user",
            "message": {"content": "start"},
            "timestamp": "2026-04-13T10:00:00Z"
        }),
        serde_json::json!({
            "type": "custom-title",
            "customTitle": "First title"
        }),
        serde_json::json!({
            "type": "custom-title",
            "customTitle": "Final title"
        }),
        serde_json::json!({
            "type": "custom-title",
            "customTitle": "   "
        }),
        serde_json::json!({
            "type": "summary",
            "summary": "   "
        }),
        serde_json::json!({
            "type": "summary",
            "summary": "First summary"
        }),
        serde_json::json!({
            "type": "summary",
            "summary": "Second summary"
        }),
        serde_json::json!({
            "type": "assistant",
            "message": {"content": "done"},
            "timestamp": "2026-04-13T10:02:00Z"
        }),
    ];
    let mut f = fs::File::create(&path).unwrap();
    for line in lines {
        writeln!(f, "{line}").unwrap();
    }
    let mtime = file_scan::stat_mtime_ms(&path).unwrap();

    let entry = FileScanEntry {
        session_id: "meta-session".to_string(),
        stat_target: path,
        directory: Some("/tmp/meta".to_string()),
    };
    let indexes = SessionIndexes::default();
    let raw = parse_claude_session_file(entry, mtime, &indexes, true).unwrap().unwrap();

    assert_eq!(raw.custom_title.as_deref(), Some("Final title"));
    assert_eq!(raw.summary.as_deref(), Some("First summary"));
    assert_eq!(raw.duration_minutes, Some(2));

    fs::remove_dir_all(&root).unwrap();
}
#[test]
fn scan_for_sync_uses_project_sessions_index_summary() {
    let root = temp_claude_root("project-summary");
    let project = root.join("projects").join("-tmp-index");
    let _path = write_user_jsonl(&project, "index-session", "hello");
    let index = serde_json::json!({
        "version": 1,
        "entries": [
            {
                "sessionId": "index-session",
                "summary": "Project index summary"
            }
        ]
    });
    fs::write(project.join("sessions-index.json"), index.to_string()).unwrap();

    let store = setup_store();
    let result = scan_for_sync_impl(
        &root,
        &AdapterSyncContext::from_store_for_test(&store, "claude-code").unwrap(),
        None,
        true,
    )
    .unwrap();

    assert_eq!(result.sessions.len(), 1);
    assert_eq!(result.sessions[0].summary.as_deref(), Some("Project index summary"));
    assert_eq!(result.sessions[0].started_at, 1_776_074_400_000);

    fs::remove_dir_all(&root).unwrap();
}
#[test]
fn parse_claude_session_file_extracts_deduped_usage() {
    let root = temp_claude_root("usage");
    let project = root.join("projects").join("-tmp-foo");
    let path = write_usage_jsonl(&project, "usage-session");
    let mtime = file_scan::stat_mtime_ms(&path).unwrap();

    let entry = FileScanEntry {
        session_id: "usage-session".to_string(),
        stat_target: path,
        directory: Some("/tmp/foo".to_string()),
    };
    let indexes = SessionIndexes::default();
    let raw = parse_claude_session_file(entry, mtime, &indexes, true).unwrap().unwrap();

    assert_eq!(raw.usage_events.len(), 1);
    let event = &raw.usage_events[0];
    assert_eq!(event.event_key, "assistant:req-1:msg-1");
    assert_eq!(event.model, "claude-sonnet-4-5");
    assert_eq!(event.provider, "anthropic");
    assert_eq!(event.input_tokens, 100);
    assert_eq!(event.output_tokens, 30);
    assert_eq!(event.cache_read_tokens, 50);
    assert_eq!(event.cache_write_tokens, 5);
    assert_eq!(event.token_source, crate::types::TokenSource::Observed);

    fs::remove_dir_all(&root).unwrap();
}
