use super::*;
use crate::adapters::test_support::{seed_empty_usage_state, store as setup_store};
use crate::types::Session;

#[test]
fn extracts_request_and_metadata_usage_with_reasoning_and_resolved_model() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("sess-usage.jsonl");
    let lines = [
        r#"{"kind":0,"v":{"version":3,"creationDate":1700000000000,"responderUsername":"GitHub Copilot","sessionId":"sess-usage","requests":[]}}"#,
        r#"{"kind":1,"k":["requests",0],"v":{"requestId":"req-1","timestamp":1700000001000,"modelId":"copilot/claude-3.5-sonnet","promptTokens":120,"completionTokens":45,"message":{"text":"q1"},"response":[{"value":"a1"}]}}"#,
        r#"{"kind":2,"k":["requests"],"v":[{"requestId":"req-2","timestamp":1700000002000,"modelId":"copilot/auto","message":{"text":"q2"},"response":[{"value":"a2"}],"result":{"metadata":{"resolvedModel":"gpt-4o","promptTokens":200,"outputTokens":80,"toolCallRounds":[{"thinking":{"tokens":15}},{"thinking":{"tokens":10}}]}}}]}"#,
    ];
    fs::write(&path, lines.join("\n") + "\n").unwrap();

    let session = parse_chat_session_for_entry(
        FileScanEntry {
            session_id: "sess-usage".to_string(),
            stat_target: path,
            directory: Some("/work/repo".to_string()),
        },
        1_700_000_009_000,
    )
    .unwrap()
    .unwrap();

    assert_eq!(session.usage_parser_version, Some(USAGE_PARSER_VERSION));
    assert_eq!(session.usage_events.len(), 2);
    assert_eq!(session.usage_events[0].model, "claude-3.5-sonnet");
    assert_eq!(session.usage_events[0].provider, "anthropic");
    assert_eq!(session.usage_events[0].input_tokens, 120);
    assert_eq!(session.usage_events[0].output_tokens, 45);
    assert_eq!(session.usage_events[0].reasoning_tokens, 0);
    assert_eq!(session.usage_events[0].message_seq, Some(1));

    assert_eq!(session.usage_events[1].model, "gpt-4o");
    assert_eq!(session.usage_events[1].provider, "openai");
    assert_eq!(session.usage_events[1].input_tokens, 200);
    assert_eq!(session.usage_events[1].output_tokens, 80);
    assert_eq!(session.usage_events[1].reasoning_tokens, 25);
    assert_eq!(session.usage_events[1].message_seq, Some(3));
}

#[test]
fn rejects_zero_negative_fractional_and_out_of_range_counts() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("bad-usage.json");
    let doc = serde_json::json!({
        "responderUsername": "GitHub Copilot",
        "requests": [
            {"requestId": "zero", "promptTokens": 0, "completionTokens": 0, "message": {"text": "z"}, "response": [{"value": "z"}]},
            {"requestId": "neg", "promptTokens": -5, "completionTokens": 10, "message": {"text": "n"}, "response": [{"value": "n"}]},
            {"requestId": "frac", "promptTokens": 1.5, "completionTokens": 10, "message": {"text": "f"}, "response": [{"value": "f"}]},
            {"requestId": "huge", "result": {"metadata": {"promptTokens": 9223372036854775808_u64, "outputTokens": 1}}, "message": {"text": "h"}, "response": [{"value": "h"}]},
            {"requestId": "ok", "modelId": "copilot/gemini-2.5-pro", "promptTokens": 10, "completionTokens": 5, "message": {"text": "o"}, "response": [{"value": "o"}]}
        ]
    });
    fs::write(&path, doc.to_string()).unwrap();

    let session = parse_chat_session_for_entry(
        FileScanEntry { session_id: "bad-usage".to_string(), stat_target: path, directory: None },
        500,
    )
    .unwrap()
    .unwrap();

    assert_eq!(session.usage_events.len(), 1);
    assert_eq!(session.usage_events[0].event_key, "request:ok");
    assert_eq!(session.usage_events[0].provider, "google");
    assert_eq!(session.usage_events[0].input_tokens, 10);
    assert_eq!(session.usage_events[0].output_tokens, 5);
}

#[test]
fn workspace_copy_and_newer_mtime_win_and_usage_only_backfills() {
    let root = tempfile::tempdir().unwrap();
    let user = root.path().join("User");
    let empty_dir = user.join("globalStorage").join("emptyWindowChatSessions");
    let ws1 = user.join("workspaceStorage").join("old-ws").join("chatSessions");
    let ws2 = user.join("workspaceStorage").join("new-ws").join("chatSessions");
    fs::create_dir_all(&empty_dir).unwrap();
    fs::create_dir_all(&ws1).unwrap();
    fs::create_dir_all(&ws2).unwrap();
    fs::write(user.join("workspaceStorage/old-ws/workspace.json"), r#"{"folder":"file:///old"}"#)
        .unwrap();
    fs::write(user.join("workspaceStorage/new-ws/workspace.json"), r#"{"folder":"file:///new"}"#)
        .unwrap();

    let body = serde_json::json!({
        "responderUsername": "GitHub Copilot",
        "requests": [{"requestId": "r1", "timestamp": 100, "modelId": "copilot/gpt-4o", "promptTokens": 50, "completionTokens": 20, "message": {"text": "hi"}, "response": [{"value": "ok"}]}]
    })
    .to_string();
    let empty_file = empty_dir.join("dup.json");
    let ws1_file = ws1.join("dup.json");
    let ws2_file = ws2.join("dup.json");
    fs::write(&empty_file, &body).unwrap();
    fs::write(&ws1_file, &body).unwrap();
    fs::write(&ws2_file, &body).unwrap();

    let t_new = std::time::UNIX_EPOCH + std::time::Duration::from_secs(3_000_000);
    let t_old = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000);
    fs::File::options().write(true).open(&empty_file).unwrap().set_modified(t_new).unwrap();
    fs::File::options().write(true).open(&ws1_file).unwrap().set_modified(t_old).unwrap();
    fs::File::options().write(true).open(&ws2_file).unwrap().set_modified(t_new).unwrap();

    let entries = collect_chat_entries(std::slice::from_ref(&user));
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].directory.as_deref(), Some("/new"));

    let store = setup_store();
    store
        .insert_session(&Session {
            source: "copilot-chat".to_string(),
            source_id: "dup".to_string(),
            title: "existing".to_string(),
            updated_at: file_scan::stat_mtime_ms(&ws2_file),
            message_count: 2,
            ..crate::types::test_support::session("internal-dup")
        })
        .unwrap();
    let context = AdapterSyncContext::from_store_for_test(&store, "copilot-chat")
        .unwrap()
        .with_usage_only(true);
    let backfill =
        scan_chat_entries_for_sync(entries.clone(), &context, Some(i64::MAX), false, false)
            .unwrap();
    assert_eq!(backfill.scan.sessions.len(), 1);
    assert_eq!(backfill.scan.sessions[0].usage_events.len(), 1);

    seed_empty_usage_state(
        &store,
        "copilot-chat",
        "dup",
        USAGE_PARSER_VERSION,
        file_scan::stat_mtime_ms(&ws2_file),
    );
    let done_ctx = AdapterSyncContext::from_store_for_test(&store, "copilot-chat")
        .unwrap()
        .with_usage_only(true);
    let skipped = scan_chat_entries_for_sync(entries, &done_ctx, None, false, false).unwrap();
    assert_eq!(skipped.scan.stats.parsed, 0);
    assert_eq!(skipped.scan.stats.skipped_sessions, 1);
}

#[test]
fn scan_for_sync_skips_unchanged_and_reparses_grown_response() {
    use std::time::{Duration, UNIX_EPOCH};

    let root = tempfile::tempdir().unwrap();
    let user = root.path().join("User");
    let path = user.join("globalStorage").join("emptyWindowChatSessions").join("sess-1.jsonl");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let lines = [
        r#"{"kind":0,"v":{"version":3,"creationDate":1700000000000,"sessionId":"sess-1","requests":[]}}"#,
        r#"{"kind":1,"k":["requests",0],"v":{"requestId":"r1","timestamp":1700000001000,"message":{"text":"hello"},"response":[]}}"#,
        r#"{"kind":1,"k":["requests",0,"response"],"v":[{"kind":"thinking","value":"plan"},{"value":"Hi there."}]}"#,
        r#"{"kind":1,"k":["responderUsername"],"v":"GitHub Copilot"}"#,
    ];
    fs::write(&path, lines.join("\n") + "\n").unwrap();
    let mtime = file_scan::stat_mtime_ms(&path).unwrap();

    let mut old = parse_chat_session_for_entry(
        FileScanEntry {
            session_id: "sess-1".to_string(),
            stat_target: path.clone(),
            directory: None,
        },
        mtime,
    )
    .unwrap()
    .unwrap();
    old.event_parser_version = Some(EVENT_PARSER_VERSION - 1);
    let store =
        crate::sync::persist_raw_session_for_conformance(setup_store(), "copilot-chat", old)
            .unwrap();
    let entries = collect_chat_entries(std::slice::from_ref(&user));
    let context = AdapterSyncContext::from_store_for_test(&store, "copilot-chat").unwrap();
    let unchanged =
        scan_chat_entries_for_sync(entries.clone(), &context, None, false, false).unwrap();
    assert!(unchanged.scan.sessions.is_empty());
    assert_eq!(unchanged.scan.stats.skipped_sessions, 1);

    let backfill =
        scan_chat_entries_for_sync(entries.clone(), &context, Some(i64::MAX), true, false).unwrap();
    assert_eq!(backfill.scan.sessions.len(), 1);
    let fresh = backfill.scan.sessions.into_iter().next().unwrap();
    let store =
        crate::sync::persist_raw_session_for_conformance(store, "copilot-chat", fresh).unwrap();
    let context = AdapterSyncContext::from_store_for_test(&store, "copilot-chat").unwrap();
    let unchanged =
        scan_chat_entries_for_sync(entries.clone(), &context, None, true, false).unwrap();
    assert!(unchanged.scan.sessions.is_empty());
    assert_eq!(unchanged.scan.stats.skipped_sessions, 1);

    let later_mtime = mtime + 5_000;
    let grown = [
        lines[0],
        lines[1],
        r#"{"kind":1,"k":["requests",0,"response"],"v":[{"kind":"thinking","value":"plan"},{"value":"Hi there. Full answer."}]}"#,
        lines[3],
    ];
    fs::write(&path, grown.join("\n") + "\n").unwrap();
    fs::File::open(&path)
        .unwrap()
        .set_modified(UNIX_EPOCH + Duration::from_millis(later_mtime as u64))
        .unwrap();
    let result = file_scan::run_file_scan_with_options(
        &AdapterSyncContext::from_store_for_test(&store, "copilot-chat").unwrap(),
        None,
        Default::default(),
        entries,
        parse_chat_session_for_entry,
    )
    .unwrap();
    assert_eq!(result.sessions.len(), 1);
    assert_eq!(result.sessions[0].updated_at, Some(later_mtime));
    assert_eq!(result.sessions[0].messages[1].content, "Hi there. Full answer.");
}
