use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::Command;

use serde_json::{Value, json};

use crate::adapters::{RawMessage, RawSession, claude_code, codex, cursor, gemini};
use crate::db::store::Store;
use crate::export::{ExportFormat, ExportTransform, MessageMode, run_cli_with_format};
use crate::sync::persist_raw_session_for_conformance;
use crate::types::{RawSessionEvent, RawUsageEvent, Role, ThreadRole, TokenSource};

pub(super) fn write_jsonl(path: &Path, lines: &[Value]) {
    let mut file = fs::File::create(path).unwrap();
    for line in lines {
        writeln!(file, "{line}").unwrap();
    }
}

fn python_bin() -> &'static str {
    let candidates: &[&str] =
        if cfg!(windows) { &["python", "python3"] } else { &["python3", "python"] };
    for bin in candidates {
        if Command::new(bin).arg("--version").output().is_ok_and(|out| out.status.success()) {
            return bin;
        }
    }
    panic!("python interpreter not found for contract_atif_v2.py");
}

pub(super) fn validate_atif_document(ndjson: &str) {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("export.atif.jsonl");
    fs::write(&file, ndjson).unwrap();
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts").join("contract_atif_v2.py");
    let output = Command::new(python_bin())
        .arg(&script)
        .arg(&file)
        .output()
        .expect("failed to execute contract_atif_v2.py");
    assert!(
        output.status.success(),
        "contract_atif_v2.py failed:\nstdout:\n{}\nstderr:\n{}\nndjson:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
        ndjson
    );
}

pub(super) fn export_to_string(
    store: &Store,
    format: ExportFormat,
    source: Option<&str>,
    reject_secrets: bool,
    transform: ExportTransform,
) -> anyhow::Result<String> {
    let mut buf = Vec::new();
    run_cli_with_format(
        store,
        &mut buf,
        format,
        source,
        None,
        Some("all"),
        None,
        0,
        None,
        MessageMode::All,
        false,
        reject_secrets,
        transform,
    )?;
    Ok(String::from_utf8(buf)?)
}

pub(super) fn parse_ndjson(ndjson: &str) -> Vec<Value> {
    ndjson.lines().map(|line| serde_json::from_str(line).unwrap()).collect()
}

pub(super) fn seed_claude_fixture(store: Store) -> Store {
    let root = tempfile::tempdir().unwrap();
    let transcript_dir =
        root.path().join("projects").join("fixture").join("parent-claude").join("subagents");
    fs::create_dir_all(&transcript_dir).unwrap();
    let path = transcript_dir.join("agent-claude.jsonl");
    write_jsonl(
        &path,
        &[
            json!({
                "type": "custom-title",
                "customTitle": "Claude ATIF export check"
            }),
            json!({
                "type": "summary",
                "summary": "Read store and inspect tokens"
            }),
            json!({
                "type": "user",
                "sessionId": "parent-claude",
                "cwd": "/fixture/claude",
                "timestamp": "2026-04-13T10:00:00Z",
                "message": {"content": "Inspect the session store"}
            }),
            json!({
                "type": "assistant",
                "sessionId": "parent-claude",
                "requestId": "req-atif-1",
                "timestamp": "2026-04-13T10:00:01Z",
                "message": {
                    "id": "msg-atif-1",
                    "model": "claude-sonnet-4-5",
                    "content": [{"type": "text", "text": "Reading the store."}],
                    "usage": {
                        "input_tokens": 100,
                        "output_tokens": 20,
                        "cache_read_input_tokens": 40,
                        "cache_creation_input_tokens": 5
                    }
                }
            }),
            json!({
                "type": "assistant",
                "sessionId": "parent-claude",
                "requestId": "req-atif-1",
                "timestamp": "2026-04-13T10:00:02Z",
                "message": {
                    "id": "msg-atif-1",
                    "model": "claude-sonnet-4-5",
                    "content": [{
                        "type": "tool_use",
                        "id": "tool-claude-1",
                        "name": "Read",
                        "input": {"file_path": "src/db/session_store.rs"}
                    }],
                    "usage": {
                        "input_tokens": 100,
                        "output_tokens": 20,
                        "cache_read_input_tokens": 40,
                        "cache_creation_input_tokens": 5
                    }
                }
            }),
            json!({
                "type": "user",
                "sessionId": "parent-claude",
                "timestamp": "2026-04-13T10:00:03Z",
                "message": {
                    "content": [{
                        "type": "tool_result",
                        "tool_use_id": "tool-claude-1",
                        "is_error": false,
                        "content": "fn persist() {}"
                    }]
                }
            }),
            json!({
                "type": "assistant",
                "sessionId": "parent-claude",
                "requestId": "req-atif-2",
                "timestamp": "2026-04-13T10:00:05Z",
                "message": {
                    "id": "msg-atif-2",
                    "model": "claude-sonnet-4-5",
                    "content": [{
                        "type": "tool_use",
                        "id": "tool-claude-2a",
                        "name": "Bash",
                        "input": {"command": "cargo check"}
                    }],
                    "usage": {
                        "input_tokens": 50,
                        "output_tokens": 10,
                        "cache_read_input_tokens": 10,
                        "cache_creation_input_tokens": 0
                    }
                }
            }),
            json!({
                "type": "assistant",
                "sessionId": "parent-claude",
                "requestId": "req-atif-2",
                "timestamp": "2026-04-13T10:00:06Z",
                "message": {
                    "id": "msg-atif-2",
                    "model": "claude-sonnet-4-5",
                    "content": [{
                        "type": "tool_use",
                        "id": "tool-claude-2b",
                        "name": "Read",
                        "input": {"file_path": "src/export.rs"}
                    }],
                    "usage": {
                        "input_tokens": 50,
                        "output_tokens": 10,
                        "cache_read_input_tokens": 10,
                        "cache_creation_input_tokens": 0
                    }
                }
            }),
            json!({
                "type": "user",
                "sessionId": "parent-claude",
                "timestamp": "2026-04-13T10:00:07Z",
                "message": {
                    "content": [
                        {
                            "type": "tool_result",
                            "tool_use_id": "tool-claude-2a",
                            "is_error": true,
                            "content": "Exit code 1"
                        },
                        {
                            "type": "tool_result",
                            "tool_use_id": "tool-claude-2b",
                            "is_error": false,
                            "content": "mod atif;"
                        }
                    ]
                }
            }),
            json!({
                "type": "assistant",
                "sessionId": "parent-claude",
                "requestId": "req-atif-3",
                "timestamp": "2026-04-13T10:00:09Z",
                "message": {
                    "id": "msg-atif-3",
                    "model": "claude-sonnet-4-5",
                    "content": [{
                        "type": "tool_use",
                        "id": "tool-claude-3a",
                        "name": "Read",
                        "input": {"file_path": "src/lib.rs"}
                    }],
                    "usage": {
                        "input_tokens": 30,
                        "output_tokens": 5,
                        "cache_read_input_tokens": 5,
                        "cache_creation_input_tokens": 0
                    }
                }
            }),
            json!({
                "type": "assistant",
                "sessionId": "parent-claude",
                "requestId": "req-atif-3",
                "timestamp": "2026-04-13T10:00:10Z",
                "message": {
                    "id": "msg-atif-3",
                    "model": "claude-sonnet-4-5",
                    "content": [{
                        "type": "tool_use",
                        "id": "tool-claude-3b",
                        "name": "Bash",
                        "input": {"command": "cargo test"}
                    }],
                    "usage": {
                        "input_tokens": 30,
                        "output_tokens": 5,
                        "cache_read_input_tokens": 5,
                        "cache_creation_input_tokens": 0
                    }
                }
            }),
            json!({
                "type": "user",
                "sessionId": "parent-claude",
                "timestamp": "2026-04-13T10:00:11Z",
                "message": {
                    "content": [
                        {
                            "type": "tool_result",
                            "tool_use_id": "tool-claude-3a",
                            "is_error": false,
                            "content": "pub mod export;"
                        },
                        {
                            "type": "tool_result",
                            "tool_use_id": "tool-claude-3b",
                            "is_error": false,
                            "content": "test result: ok"
                        }
                    ]
                }
            }),
        ],
    );
    let raw = claude_code::parse_conformance_fixture(root.path()).unwrap().unwrap();
    persist_raw_session_for_conformance(store, "claude-code", raw).unwrap()
}

pub(super) fn seed_codex_fixture(store: Store) -> Store {
    let root = tempfile::tempdir().unwrap();
    let sessions = root.path().join("sessions");
    fs::create_dir_all(&sessions).unwrap();
    let source_id = "019a4c01-e8f4-7270-bdab-7f19273b2381";
    let path = sessions.join(format!("rollout-2026-11-26T10-00-00-{source_id}.jsonl"));
    fs::write(&path, include_str!("../../../tests/fixtures/codex-archive.jsonl")).unwrap();
    let raw = codex::parse_rollout(&path, true, codex::RolloutDialect::Codex).unwrap().unwrap();
    persist_raw_session_for_conformance(store, "codex", raw).unwrap()
}

pub(super) fn seed_cursor_fixture(store: Store) -> Store {
    let root = tempfile::tempdir().unwrap();
    let source_id = "019a4c01-e8f4-7270-bdab-7f19273b2502";
    let path = root.path().join(format!("{source_id}.jsonl"));
    write_jsonl(
        &path,
        &[
            json!({
                "role": "user",
                "message": {
                    "content": [{"type": "text", "text": "Inspect the Cursor transcript"}]
                }
            }),
            json!({
                "role": "assistant",
                "message": {
                    "content": [
                        {"type": "text", "text": "Reading the parser."},
                        {
                            "type": "tool_use",
                            "id": "cursor-tool-atif",
                            "name": "Read",
                            "input": {"path": "src/adapters/cursor.rs"}
                        }
                    ]
                }
            }),
        ],
    );
    let raw = cursor::parse_conformance_fixture(&path, source_id).unwrap().unwrap();
    persist_raw_session_for_conformance(store, "cursor", raw).unwrap()
}

pub(super) fn seed_goose_fixture(store: Store) -> Store {
    let mut raw = RawSession::search_only(
        "goose-atif-1",
        Some("/fixture/goose".into()),
        1_760_000_000_000,
        Some(1_760_000_005_000),
        Some("cli".into()),
        vec![
            RawMessage {
                role: Role::User,
                content: "Run cargo test".into(),
                timestamp: Some(1_760_000_000_000),
            },
            RawMessage {
                role: Role::Assistant,
                content: "Tests finished cleanly.".into(),
                timestamp: Some(1_760_000_004_000),
            },
        ],
    )
    .with_usage(
        vec![RawUsageEvent {
            event_key: "goose:1".into(),
            event_seq: 0,
            message_seq: Some(1),
            timestamp: 1_760_000_004_000,
            model: "gpt-5".into(),
            provider: "openai".into(),
            effort: Some("high".into()),
            input_tokens: 200,
            output_tokens: 50,
            cache_read_tokens: 80,
            cache_write_tokens: 20,
            reasoning_tokens: 15,
            token_source: TokenSource::Observed,
            parser_version: 1,
            source_path: None,
            raw_usage_json: None,
        }],
        1,
    )
    .with_events(
        vec![RawSessionEvent {
            event_seq: 0,
            timestamp: Some(1_760_000_002_000),
            kind: "command".into(),
            actor: "assistant".into(),
            name: Some("shell".into()),
            status: Some("ok".into()),
            target: Some("cargo test".into()),
            message_seq: Some(1),
            summary: Some("[shell] cargo test".into()),
            tool_call_id: Some("goose-call-1".into()),
            attrs_json: Some(r#"{"command":"cargo test","exit_code":0}"#.into()),
            parser_version: 2,
            ..Default::default()
        }],
        2,
    );
    raw.summary = Some("Ran cargo test".into());
    raw.source_file_path = Some("/Users/dev/.local/share/goose/sessions/sessions.db".into());
    raw.thread_role = Some(ThreadRole::Primary);
    raw.metadata_parser_version = Some(2);
    persist_raw_session_for_conformance(store, "goose", raw).unwrap()
}

pub(super) fn seed_gemini_fixture(store: Store) -> Store {
    let payload = json!({
        "sessionId": "gemini-atif-1",
        "startTime": "2026-04-13T11:00:00Z",
        "lastUpdated": "2026-04-13T11:00:09Z",
        "messages": [
            {
                "id": "u1",
                "type": "user",
                "timestamp": "2026-04-13T11:00:00Z",
                "content": "Read the config"
            },
            {
                "id": "g1",
                "type": "gemini",
                "timestamp": "2026-04-13T11:00:01Z",
                "model": "gemini-2.5-pro",
                "content": "Reading Cargo.toml.",
                "tokens": {"input": 100, "output": 10, "cached": 20, "thoughts": 5},
                "toolCalls": [
                    {
                        "id": "gem-call-1",
                        "name": "read_file",
                        "timestamp": "2026-04-13T11:00:02Z",
                        "status": "success",
                        "args": {"file_path": "Cargo.toml"},
                        "result": "version = \"1.3.0-rc.1\""
                    }
                ]
            },
            {
                "id": "g2",
                "type": "gemini",
                "timestamp": "2026-04-13T11:00:03Z",
                "model": "gemini-2.5-pro",
                "content": "Now reading lib.rs.",
                "tokens": {"input": 150, "output": 12, "cached": 0, "thoughts": 0},
                "toolCalls": [
                    {
                        "id": "gem-call-2",
                        "name": "read_file",
                        "timestamp": "2026-04-13T11:00:04Z",
                        "status": "success",
                        "args": {"file_path": "src/lib.rs"},
                        "result": "pub mod export;"
                    }
                ]
            },
            {
                "id": "g3",
                "type": "gemini",
                "timestamp": "2026-04-13T11:00:05Z",
                "model": "gemini-2.5-pro",
                "content": "",
                "tokens": {"input": 200, "output": 20, "cached": 0, "thoughts": 0},
                "toolCalls": [
                    {
                        "id": "gem-call-3",
                        "name": "read_file",
                        "timestamp": "2026-04-13T11:00:06Z",
                        "status": "success",
                        "args": {"file_path": "src/export.rs"},
                        "result": "mod atif;"
                    }
                ]
            },
            {
                "id": "g4",
                "type": "gemini",
                "timestamp": "2026-04-13T11:00:07Z",
                "model": "gemini-2.5-pro",
                "content": "Checking main.rs.",
                "tokens": {"input": 250, "output": 18, "cached": 0, "thoughts": 0},
                "toolCalls": [
                    {
                        "id": "gem-call-4",
                        "name": "read_file",
                        "timestamp": "2026-04-13T11:00:08Z",
                        "status": "success",
                        "args": {"file_path": "src/main.rs"},
                        "result": "fn main() {}"
                    }
                ]
            },
            {
                "id": "g5",
                "type": "gemini",
                "timestamp": "2026-04-13T11:00:09Z",
                "model": "gemini-2.5-pro",
                "content": "Done.",
                "tokens": {"input": 300, "output": 15, "cached": 0, "thoughts": 0}
            }
        ]
    });
    let raw = gemini::parse_gemini_session(&payload.to_string(), "gemini-atif-1").unwrap().unwrap();
    persist_raw_session_for_conformance(store, "gemini-cli", raw).unwrap()
}

pub(super) fn seed_text_only_fixture(store: Store) -> Store {
    let raw = RawSession::search_only(
        "text-only-1",
        None,
        1_760_100_000_000,
        Some(1_760_100_010_000),
        None,
        vec![
            RawMessage {
                role: Role::User,
                content: "Explain inclusive token accounting.".into(),
                timestamp: Some(1_760_100_000_000),
            },
            RawMessage {
                role: Role::Assistant,
                content: "Input tokens include cache read and cache write tokens.".into(),
                timestamp: Some(1_760_100_005_000),
            },
        ],
    );
    persist_raw_session_for_conformance(store, "cherry-studio", raw).unwrap()
}
