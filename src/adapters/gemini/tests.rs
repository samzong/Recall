use super::*;
use crate::adapters::test_support::{
    seed_empty_event_state, seed_empty_metadata_state, seed_empty_usage_state,
};

#[test]
fn gemini_home_precedence_and_missing_paths() {
    if let Ok(expected) = std::env::var("RECALL_TEST_GEMINI_ROOT") {
        assert_eq!(
            resolve_gemini_root().unwrap(),
            (!expected.is_empty()).then(|| PathBuf::from(expected))
        );
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("home");
    let cli_home = root.path().join("cli");
    let explicit = root.path().join("explicit");
    let default = home.join(".gemini/tmp");
    let cli_tmp = cli_home.join(".gemini/tmp");
    for path in [&default, &cli_tmp, &explicit] {
        fs::create_dir_all(path).unwrap();
    }
    let missing = root.path().join("missing");
    for (gemini_home, gemini_cli_home, expected) in [
        (Some(&explicit), Some(&cli_home), Some(&explicit)),
        (None, Some(&cli_home), Some(&cli_tmp)),
        (None, None, Some(&default)),
        (Some(&missing), Some(&cli_home), None),
        (None, Some(&missing), None),
        (Some(&cli_home), Some(&missing), Some(&cli_home)),
    ] {
        let mut command = std::process::Command::new(std::env::current_exe().unwrap());
        command
            .args([
                "--exact",
                "adapters::gemini::tests::gemini_home_precedence_and_missing_paths",
                "--nocapture",
            ])
            .env("HOME", &home)
            .env_remove("GEMINI_HOME")
            .env_remove("GEMINI_CLI_HOME")
            .env("RECALL_TEST_GEMINI_ROOT", expected.map(|p| p.as_os_str()).unwrap_or_default());
        if let Some(path) = gemini_home {
            command.env("GEMINI_HOME", path);
        }
        if let Some(path) = gemini_cli_home {
            command.env("GEMINI_CLI_HOME", path);
        }
        let output = command.output().unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stdout));
    }
}

#[test]
fn parse_gemini_session_extracts_usage_events() {
    let json = r#"{
        "sessionId": "abc-123",
        "startTime": "2025-11-13T13:48:00.000Z",
        "messages": [
            {"id": 0, "type": "user", "content": "hello", "timestamp": "2025-11-13T13:48:05.000Z"},
            {
                "id": 1,
                "type": "gemini",
                "content": "hi there",
                "timestamp": "2025-11-13T13:48:10.000Z",
                "model": "gemini-2.5-pro",
                "toolCalls": [
                    {"id":"write-1","name":"write_file","args":{"file_path":"/repo/a.rs","content":"new content"},"status":"success","timestamp":"2025-11-13T13:48:11.000Z","result":[{"text":"saved"}]},
                    {"id":"read-1","name":"read_file","args":{"absolute_path":"/repo/b.rs"},"result":[{"text":"read content"}]}
                ],
                "tokens": { "input": 100, "output": 20, "cached": 30, "thoughts": 5 }
            }
        ]
    }"#;

    let session = parse_gemini_session(json, "fallback").unwrap().unwrap();
    assert_eq!(session.usage_events.len(), 1);
    let event = &session.usage_events[0];
    assert_eq!(event.model, "gemini-2.5-pro");
    assert_eq!(event.provider, "google");
    assert_eq!(event.input_tokens, 70);
    assert_eq!(event.output_tokens, 20);
    assert_eq!(event.cache_read_tokens, 30);
    assert_eq!(event.reasoning_tokens, 5);
    assert_eq!(event.token_source, crate::types::TokenSource::Observed);
    assert_eq!(session.events.len(), 4);
    let call = &session.events[0];
    assert_eq!(call.tool_call_id.as_deref(), Some("write-1"));
    assert_eq!(call.message_seq, Some(0));
    assert_eq!(call.files[0].path, "/repo/a.rs");
    assert_eq!(call.files[0].operation, FileOperation::Write);
    assert_eq!(call.files[0].cwd, None);
    assert_eq!(call.timestamp, rfc3339_ms(Some(&Value::from("2025-11-13T13:48:11.000Z"))));
    let result = &session.events[1];
    assert_eq!(result.tool_call_id, call.tool_call_id);
    assert_eq!(result.status.as_deref(), Some("success"));
    assert!(result.files.is_empty());
    let attrs: Value = serde_json::from_str(result.attrs_json.as_deref().unwrap()).unwrap();
    assert_eq!(attrs.pointer("/toolCalls/0/args/content"), Some(&Value::from("new content")));
    assert_eq!(attrs.pointer("/toolCalls/0/result/0/text"), Some(&Value::from("saved")));
    assert_eq!(session.events[2].files[0].operation, FileOperation::Read);
    assert_eq!(session.events[3].status, None);
}

#[test]
fn parse_gemini_session_file_sets_source_path() {
    let dir = tempfile::tempdir().unwrap();
    let chats = dir.path().join("chats");
    fs::create_dir_all(&chats).unwrap();
    let path = chats.join("session-prefix.json");
    std::fs::write(
        &path,
        r#"{"sessionId":"abc-123","messages":[{"type":"user","content":"hello"}]}"#,
    )
    .unwrap();

    let session = parse_gemini_session_file(&path, true).unwrap().unwrap();

    assert_eq!(session.source_file_path.as_deref(), path.to_str());
    let store = crate::db::store::Store::open_in_memory().unwrap();
    store.conn.execute(
        "INSERT INTO sessions (id, source, source_id, title, started_at, updated_at, message_count) VALUES ('stored', 'gemini-cli', 'abc-123', 'hello', 0, ?1, 1)",
        rusqlite::params![session.updated_at],
    ).unwrap();
    store.conn.execute_batch("INSERT INTO native_bindings SELECT source, source_id, id, NOT is_import FROM sessions;").unwrap();
    seed_empty_usage_state(
        &store,
        "gemini-cli",
        "abc-123",
        USAGE_PARSER_VERSION,
        session.updated_at,
    );
    let context = || AdapterSyncContext::from_store_for_test(&store, "gemini-cli").unwrap();
    let usage_only = scan_gemini_for_sync(dir.path(), &context(), None, false).unwrap();
    assert_eq!(usage_only.stats.skipped_sessions, 1);
    for previous_version in [None, Some(EVENT_PARSER_VERSION - 1)] {
        if let Some(version) = previous_version {
            seed_empty_event_state(&store, "gemini-cli", "abc-123", version, session.updated_at);
        }
        let backfill = scan_gemini_for_sync(dir.path(), &context(), None, true).unwrap();
        assert_eq!(backfill.sessions.len(), 1);
        assert_eq!(backfill.sessions[0].source_id, "abc-123");
        assert_eq!(backfill.sessions[0].event_parser_version, Some(EVENT_PARSER_VERSION));
    }
    seed_empty_event_state(
        &store,
        "gemini-cli",
        "abc-123",
        EVENT_PARSER_VERSION,
        session.updated_at,
    );
    let refreshed = scan_gemini_for_sync(dir.path(), &context(), None, true).unwrap();
    assert_eq!(refreshed.sessions.len(), 1);
    assert!(refreshed.sessions[0].refresh_session_on_metadata_backfill);
    seed_empty_metadata_state(&store, "gemini-cli", "abc-123", METADATA_PARSER_VERSION);
    let skipped = scan_gemini_for_sync(dir.path(), &context(), None, true).unwrap();
    assert_eq!(skipped.stats.skipped_sessions, 1);
}

#[test]
fn parse_gemini_session_accepts_model_type_and_array_content() {
    let json = r#"{
        "sessionId": "model-1",
        "messages": [
            {"type":"user","content":[{"text":"hello"}]},
            {"type":"model","content":[{"text":"hi"}],"tokens":{"input":10,"output":2}}
        ]
    }"#;
    let session = parse_gemini_session(json, "fallback").unwrap().unwrap();
    assert_eq!(session.messages.len(), 2);
    assert_eq!(session.messages[0].content, "hello");
    assert_eq!(session.messages[1].role, Role::Assistant);
    assert_eq!(session.messages[1].content, "hi");
    assert_eq!(session.usage_events.len(), 1);
    assert_eq!(session.usage_parser_version, Some(USAGE_PARSER_VERSION));
}

#[test]
fn parse_gemini_jsonl_replays_set_patches_and_bare_messages() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("session-abc.jsonl");
    let records = [
        serde_json::json!({"kind":"main","sessionId":"abc"}),
        serde_json::json!({"$set":{"startTime":"2025-11-13T13:48:00.000Z"}}),
        serde_json::json!({"id":"user","type":"user","content":"hello"}),
        serde_json::json!({"id":"work","type":"gemini","content":"", "toolCalls":[{"id":"write-1","name":"write_file","args":{"file_path":"/repo/a.rs","content":"new"},"status":"executing"}]}),
        serde_json::json!({"id":"work","type":"gemini","content":"", "toolCalls":[{"id":"write-1","name":"write_file","args":{"file_path":"/repo/a.rs","content":"new"},"status":"success","result":[{"text":"saved"}]}]}),
        serde_json::json!({"id":"removed","type":"gemini","content":"", "toolCalls":[{"id":"write-2","name":"replace","args":{"file_path":"/repo/b.rs","old_string":"old","new_string":"new"},"status":"error","result":[{"text":"failed"}]}]}),
        serde_json::json!({"$rewindTo":"removed"}),
        serde_json::json!({"id":"current","type":"gemini","content":"there"}),
    ];
    fs::write(&path, records.iter().map(Value::to_string).collect::<Vec<_>>().join("\n")).unwrap();
    let session = parse_gemini_session_file(&path, true).unwrap().unwrap();
    assert_eq!(session.source_id, "abc");
    assert_eq!(session.messages.len(), 2);
    assert_eq!(session.messages[0].content, "hello");
    assert_eq!(session.messages[1].content, "there");
    assert_eq!(session.events.len(), 4);
    let active = &session.events[0];
    assert_eq!(active.source_event_id.as_deref(), Some("line:4:toolCalls:0:write-1:call"));
    assert_eq!(active.status.as_deref(), Some("success"));
    assert_eq!(active.message_seq, Some(0));
    assert_eq!(active.visibility, None);
    let inactive = &session.events[2];
    assert_eq!(inactive.source_event_id.as_deref(), Some("line:5:toolCalls:0:write-2:call"));
    assert_eq!(inactive.visibility, Some(EvidenceVisibility::Inactive));
    assert_eq!(inactive.message_seq, None);
    assert_eq!(inactive.files[0].path, "/repo/b.rs");
    assert_eq!(session.events[3].status.as_deref(), Some("error"));
    assert_eq!(
        session.started_at,
        rfc3339_ms(Some(&Value::from("2025-11-13T13:48:00.000Z"))).unwrap()
    );
    let mut wire = fs::read_to_string(&path).unwrap();
    wire.push_str("\n{\"$rewindTo\":\"unknown\"}\n");
    fs::write(&path, wire).unwrap();
    let rewound = parse_gemini_session_file(&path, true).unwrap().unwrap();
    assert!(rewound.messages.is_empty());
    assert_eq!(rewound.events.len(), 4);
    let mut invalid_utf8 = fs::read(&path).unwrap();
    invalid_utf8.extend_from_slice(b"\n\xff");
    fs::write(&path, invalid_utf8).unwrap();
    assert!(parse_gemini_session_file(&path, true).is_err());
    assert!(
        rewound.events.iter().all(|event| event.visibility == Some(EvidenceVisibility::Inactive))
    );
}

#[test]
fn collect_gemini_session_files_keeps_same_stem_in_different_projects() {
    let dir = tempfile::tempdir().unwrap();
    for project in ["proj-a", "proj-b"] {
        let chats = dir.path().join(project).join("chats");
        std::fs::create_dir_all(&chats).unwrap();
        std::fs::write(chats.join("wip.json"), "{}").unwrap();
    }
    let files = collect_gemini_session_files(dir.path());
    assert_eq!(files.len(), 2);
}

#[test]
fn collect_gemini_session_files_prefers_jsonl() {
    let dir = tempfile::tempdir().unwrap();
    let chats = dir.path().join("proj").join("chats");
    std::fs::create_dir_all(&chats).unwrap();
    std::fs::write(chats.join("session-1.json"), "{}").unwrap();
    std::fs::write(chats.join("session-1.jsonl"), "{}\n").unwrap();
    let files = collect_gemini_session_files(dir.path());
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].extension().and_then(|ext| ext.to_str()), Some("jsonl"));
}
