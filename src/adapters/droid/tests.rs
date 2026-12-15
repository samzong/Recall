use super::*;
use crate::adapters::test_support::{seed_empty_event_state, seed_empty_usage_state};
use crate::db::store::Store;
use crate::types::FileEvidenceKind;

const SESSION_ID: &str = "550e8400-e29b-41d4-a716-446655440000";

fn fixture_jsonl() -> String {
    [
        r#"{"type":"session_start","id":"550e8400-e29b-41d4-a716-446655440000","sessionTitle":"Fix auth","title":"ignored","cwd":"/Users/x/git/demo","timestamp":"2024-01-01T00:00:00.000Z"}"#,
        r#"{"type":"message","id":"user-1","parentId":null,"timestamp":"2024-01-01T00:00:01.000Z","message":{"role":"user","content":[{"type":"text","text":"fix the login"},{"type":"text","text":"<system-reminder>hide</system-reminder>"},{"type":"tool_result","text":"noise"}]}}"#,
        r#"{"type":"message","id":"assistant-1","parentId":"user-1","timestamp":"2024-01-01T00:00:05.000Z","message":{"role":"assistant","content":[{"type":"text","text":"working on it"},{"type":"tool_use","id":"read-1","name":"Read","input":{"file_path":"src/auth.rs"}},{"type":"tool_use","id":"edit-1","name":"Edit","input":{"file_path":"src/auth.rs","old_str":"old","new_str":"new","change_all":false},"thought_signature":"signature","namespace":"native","script_execution":{"run_id":"run-1","outer_tool_use_id":"outer-1"}}]}}"#,
        r#"{"type":"message","id":"result-1","parentId":"assistant-1","timestamp":"2024-01-01T00:00:06.000Z","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"read-1","is_error":false,"content":"skip"},{"type":"tool_result","tool_use_id":"edit-1","content":"result without status"}]}}"#,
    ]
    .join("\n")
}

fn fixture_settings() -> &'static str {
    r#"{"model":"claude-sonnet-4-5","autonomyMode":"medium","assistantActiveTimeMs":180000,"tokenUsage":{"inputTokens":100,"outputTokens":20,"cacheCreationTokens":10,"cacheReadTokens":5,"thinkingTokens":3}}"#
}

fn write_session(root: &Path, project: &str, jsonl: &str, settings: Option<&str>) -> PathBuf {
    let dir = root.join(project);
    fs::create_dir_all(&dir).unwrap();
    let jsonl_path = dir.join(format!("{SESSION_ID}.jsonl"));
    fs::write(&jsonl_path, jsonl).unwrap();
    if let Some(settings) = settings {
        fs::write(dir.join(format!("{SESSION_ID}.settings.json")), settings).unwrap();
    }
    jsonl_path
}

#[test]
fn parse_extracts_messages_title_cwd_and_settings_usage() {
    let session =
        parse_droid_session(&fixture_jsonl(), Some(fixture_settings()), SESSION_ID).unwrap();

    assert_eq!(session.messages.len(), 2);
    assert_eq!(session.messages[0].role, Role::User);
    assert_eq!(session.messages[0].content, "fix the login");
    assert_eq!(session.messages[1].role, Role::Assistant);
    assert_eq!(session.messages[1].content, "working on it");
    assert_eq!(session.directory.as_deref(), Some("/Users/x/git/demo"));
    assert_eq!(session.custom_title.as_deref(), Some("Fix auth"));
    assert_eq!(session.started_at, 1_704_067_200_000);
    assert_eq!(session.duration_minutes, Some(3));

    assert_eq!(session.events.len(), 5);
    let read = &session.events[1];
    assert_eq!(read.tool_call_id.as_deref(), Some("read-1"));
    assert_eq!(read.message_seq, Some(0));
    assert_eq!(read.source_event_id.as_deref(), Some("assistant-1:line:2:part:1"));
    assert_eq!(read.files[0].cwd.as_deref(), Some("/Users/x/git/demo"));
    assert_eq!(session.events[2].files[0].operation, FileOperation::Write);
    assert!(session.events[2].attrs_json.as_deref().unwrap().contains("thought_signature"));
    assert_eq!(session.events[3].status.as_deref(), Some("success"));
    assert!(session.events[4].status.is_none());
    assert!(session.events[4].files.is_empty());
    assert_eq!(session.events[4].message_seq, Some(1));
    assert_eq!(session.event_parser_version, Some(EVENT_PARSER_VERSION));
    assert_eq!(session.usage_events.len(), 1);
    let event = &session.usage_events[0];
    assert_eq!(event.event_key, format!("settings:{SESSION_ID}"));
    assert_eq!(event.model, "claude-sonnet-4-5");
    assert_eq!(event.provider, "droid");
    assert_eq!(event.input_tokens, 100);
    assert_eq!(event.output_tokens, 20);
    assert_eq!(event.cache_write_tokens, 10);
    assert_eq!(event.cache_read_tokens, 5);
    assert_eq!(event.reasoning_tokens, 3);
    assert_eq!(event.token_source, crate::types::TokenSource::Observed);
    assert_eq!(session.usage_parser_version, Some(USAGE_PARSER_VERSION));
}

#[test]
fn parse_distinguishes_empty_and_tool_only_records() {
    assert!(parse_droid_session("", None, SESSION_ID).is_none());
    let jsonl = r#"{"type":"message","id":"write-message","message":{"role":"assistant","content":[{"type":"tool_use","id":"write-1","name":"Create","input":{"file_path":"/repo/new.rs","content":"new contents"}}]}}"#;
    let session = parse_droid_session(jsonl, None, SESSION_ID).unwrap();
    assert!(session.messages.is_empty());
    assert!(session.usage_events.is_empty());
    assert_eq!(session.events[0].files[0].operation, FileOperation::Write);
    assert!(session.events[0].message_seq.is_none());
    for cwd in [Some("/repo"), None] {
        let header = serde_json::json!({"type":"session_start","cwd":cwd});
        let call = serde_json::json!({"type":"message","id":"execute-record","message":{"role":"assistant","content":[{"type":"tool_use","id":"execute-1","name":"Execute","input":{"command":"git restore -- src/auth.rs"}}]}});
        let command =
            parse_droid_session(&(header.to_string() + "\n" + &call.to_string()), None, SESSION_ID)
                .unwrap();
        assert!(command.messages.is_empty());
        assert_eq!(command.events[0].kind, "command");
        assert_eq!(command.events[0].files[0].path, "src/auth.rs");
        assert_eq!(command.events[0].files[0].cwd.as_deref(), cwd);
        assert_eq!(command.events[0].files[0].kind, FileEvidenceKind::Command);
        assert_eq!(
            command.events[0].command_evidence_status,
            Some(if cwd.is_some() {
                crate::types::CommandEvidenceStatus::Complete
            } else {
                crate::types::CommandEvidenceStatus::Unsupported
            })
        );
    }
    assert!(
        parse_droid_jsonl(
            jsonl.lines().map(|line| Ok(line.to_string())),
            SESSION_ID.to_string(),
            0,
            None,
            None,
            false
        )
        .unwrap()
        .is_none()
    );
    assert!(
        parse_droid_session(r#"{"type":"session_start","cwd":"/repo"}"#, None, SESSION_ID)
            .is_none()
    );
}

#[test]
fn parse_skips_malformed_jsonl_lines() {
    let jsonl = [
        r#"{"type":"session_start","cwd":"/repo","sessionTitle":"ok"}"#,
        "not-json",
        r#"{"type":"message","timestamp":"2024-01-01T00:00:01.000Z","message":{"role":"user","content":"kept"}}"#,
    ]
    .join("\n");
    let session = parse_droid_session(&jsonl, None, SESSION_ID).unwrap();
    assert_eq!(session.messages.len(), 1);
    assert_eq!(session.messages[0].content, "kept");
    assert!(
        parse_droid_jsonl(
            std::iter::once(Err(std::io::Error::from(std::io::ErrorKind::InvalidData))),
            SESSION_ID.to_string(),
            0,
            None,
            None,
            true
        )
        .is_err()
    );
}

#[test]
fn scan_discovers_project_jsonl_and_ignores_sidecars() {
    let root = tempfile::tempdir().unwrap();
    write_session(root.path(), "-Users-x-git-demo", &fixture_jsonl(), Some(fixture_settings()));
    fs::write(root.path().join("-Users-x-git-demo").join("notes.txt"), "ignore").unwrap();
    fs::write(root.path().join(".favorites"), "[]").unwrap();

    let sessions = scan_droid_sessions(root.path()).unwrap();
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].source_id, SESSION_ID);
    assert_eq!(sessions[0].directory.as_deref(), Some("/Users/x/git/demo"));
    assert_eq!(sessions[0].usage_events.len(), 1);
    let path = root.path().join("-Users-x-git-demo").join(format!("{SESSION_ID}.settings.json"));
    for content in [b"{\"model\":".as_slice(), b"[]", &[0xff]] {
        fs::write(&path, content).unwrap();
        let degraded = scan_droid_sessions(root.path()).unwrap();
        assert_eq!(degraded.len(), 1);
        assert_eq!(degraded[0].messages.len(), 2);
        assert_eq!(degraded[0].events.len(), 5);
        assert_eq!(degraded[0].usage_parser_version, None);
    }
    fs::remove_file(&path).unwrap();
    for present in [true, false] {
        if present {
            fs::create_dir(&path).unwrap();
        } else {
            fs::remove_dir(&path).unwrap();
        }
        let degraded = scan_droid_sessions(root.path()).unwrap();
        assert_eq!(degraded.len(), 1);
        assert_eq!(degraded[0].messages.len(), 2);
        assert_eq!(degraded[0].usage_parser_version, None);
    }
    fs::write(&path, fixture_settings()).unwrap();
    assert_eq!(scan_droid_sessions(root.path()).unwrap()[0].usage_events.len(), 1);
}

#[test]
fn scan_does_not_invent_cwd_from_project_slug() {
    let root = tempfile::tempdir().unwrap();
    let jsonl = r#"{"type":"message","timestamp":"2024-01-01T00:00:01.000Z","message":{"role":"user","content":"hello"}}"#;
    write_session(root.path(), "-Users-x-git-demo", jsonl, None);

    let sessions = scan_droid_sessions(root.path()).unwrap();
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].directory, None);
}

#[test]
fn resolve_prefers_existing_env_dir() {
    let root = tempfile::tempdir().unwrap();
    let resolved = resolve_sessions_dir_from(
        Some(root.path().to_string_lossy().into_owned()),
        Some(PathBuf::from("/unused-home")),
    );
    assert_eq!(resolved.as_deref(), Some(root.path()));
}

#[test]
fn resolve_uses_home_factory_sessions() {
    let home = tempfile::tempdir().unwrap();
    let sessions = home.path().join(".factory/sessions");
    fs::create_dir_all(&sessions).unwrap();
    let resolved = resolve_sessions_dir_from(None, Some(home.path().to_path_buf()));
    assert_eq!(resolved.as_deref(), Some(sessions.as_path()));
}

#[test]
fn incremental_scan_skips_unchanged_snapshot() {
    let root = tempfile::tempdir().unwrap();
    write_session(root.path(), "-Users-x-git-demo", &fixture_jsonl(), Some(fixture_settings()));

    let store = Store::open_in_memory().unwrap();
    let first = file_scan::run_file_scan_with_options_and_snapshot(
        &AdapterSyncContext::from_store_for_test(&store, "droid").unwrap(),
        None,
        FileScanOptions {
            stream_sessions: false,
            usage_parser_version: Some(USAGE_PARSER_VERSION),
            event_parser_version: None,
            metadata_parser_version: None,
        },
        collect_session_entries(root.path()),
        droid_session_snapshot,
        |entry, mtime| parse_droid_session_file(entry, mtime, false),
    )
    .unwrap();
    assert_eq!(first.stats.parsed, 1);
    assert_eq!(first.sessions.len(), 1);

    store
        .conn
        .execute(
            "INSERT INTO sessions (id, source, source_id, title, started_at, updated_at, message_count) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            rusqlite::params![
                "stored-id",
                "droid",
                SESSION_ID,
                "Fix auth",
                1_704_067_200_000_i64,
                first.sessions[0].updated_at.unwrap(),
                2,
            ],
        )
        .unwrap();
    store.conn.execute_batch("INSERT INTO native_bindings SELECT source, source_id, id, NOT is_import FROM sessions;").unwrap();
    seed_empty_usage_state(
        &store,
        "droid",
        SESSION_ID,
        USAGE_PARSER_VERSION,
        first.sessions[0].updated_at,
    );

    let second = file_scan::run_file_scan_with_options_and_snapshot(
        &AdapterSyncContext::from_store_for_test(&store, "droid").unwrap(),
        None,
        FileScanOptions {
            stream_sessions: false,
            usage_parser_version: Some(USAGE_PARSER_VERSION),
            event_parser_version: None,
            metadata_parser_version: None,
        },
        collect_session_entries(root.path()),
        droid_session_snapshot,
        |entry, mtime| parse_droid_session_file(entry, mtime, false),
    )
    .unwrap();
    assert_eq!(second.stats.parsed, 0);
    assert!(second.sessions.is_empty());
    for version in [None, Some(EVENT_PARSER_VERSION - 1), Some(EVENT_PARSER_VERSION)] {
        if let Some(version) = version {
            seed_empty_event_state(
                &store,
                "droid",
                SESSION_ID,
                version,
                first.sessions[0].updated_at,
            );
        }
        let result = file_scan::run_file_scan_with_options_and_snapshot(
            &AdapterSyncContext::from_store_for_test(&store, "droid").unwrap(),
            None,
            FileScanOptions {
                stream_sessions: false,
                usage_parser_version: Some(USAGE_PARSER_VERSION),
                event_parser_version: Some(EVENT_PARSER_VERSION),
                metadata_parser_version: None,
            },
            collect_session_entries(root.path()),
            droid_session_snapshot,
            |entry, mtime| parse_droid_session_file(entry, mtime, true),
        )
        .unwrap();
        assert_eq!(result.sessions.len(), usize::from(version != Some(EVENT_PARSER_VERSION)));
        if let Some(session) = result.sessions.first() {
            assert_eq!(session.events.len(), 5);
        }
    }
}
