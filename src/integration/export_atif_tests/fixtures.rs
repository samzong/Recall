use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::Command;

use serde_json::{Value, json};

use crate::adapters::file_scan::FileScanEntry;
use crate::adapters::{RawMessage, RawSession, claude_code, codex, cursor, gemini, rx_agent};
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

fn claude_assistant_line(
    req_id: &str,
    msg_id: &str,
    ts: &str,
    block: &Value,
    tokens: (u64, u64, u64, u64),
) -> Value {
    let (input, output, cache_read, cache_write) = tokens;
    json!({
        "type": "assistant",
        "sessionId": "parent-claude",
        "requestId": req_id,
        "timestamp": ts,
        "message": {
            "id": msg_id,
            "model": "claude-sonnet-4-5",
            "content": [block],
            "usage": {
                "input_tokens": input,
                "output_tokens": output,
                "cache_read_input_tokens": cache_read,
                "cache_creation_input_tokens": cache_write
            }
        }
    })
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
            json!({"type": "custom-title", "customTitle": "Claude ATIF export check"}),
            json!({"type": "summary", "summary": "Read store and inspect tokens"}),
            json!({
                "type": "user",
                "sessionId": "parent-claude",
                "cwd": "/fixture/claude",
                "timestamp": "2026-04-13T10:00:00Z",
                "message": {"content": "Inspect the session store"}
            }),
            claude_assistant_line(
                "req-atif-1",
                "msg-atif-1",
                "2026-04-13T10:00:01Z",
                &json!({"type": "text", "text": "Reading the store."}),
                (100, 20, 40, 5),
            ),
            claude_assistant_line(
                "req-atif-1",
                "msg-atif-1",
                "2026-04-13T10:00:02Z",
                &json!({"type": "tool_use", "id": "tool-claude-1", "name": "Read", "input": {"file_path": "src/db/session_store.rs"}}),
                (100, 20, 40, 5),
            ),
            json!({
                "type": "user",
                "sessionId": "parent-claude",
                "timestamp": "2026-04-13T10:00:03Z",
                "message": {"content": [{"type": "tool_result", "tool_use_id": "tool-claude-1", "is_error": false, "content": "fn persist() {}"}]}
            }),
            claude_assistant_line(
                "req-atif-2",
                "msg-atif-2",
                "2026-04-13T10:00:05Z",
                &json!({"type": "tool_use", "id": "tool-claude-2a", "name": "Bash", "input": {"command": "cargo check"}}),
                (50, 10, 10, 0),
            ),
            claude_assistant_line(
                "req-atif-2",
                "msg-atif-2",
                "2026-04-13T10:00:06Z",
                &json!({"type": "tool_use", "id": "tool-claude-2b", "name": "Read", "input": {"file_path": "src/export.rs"}}),
                (50, 10, 10, 0),
            ),
            json!({
                "type": "user",
                "sessionId": "parent-claude",
                "timestamp": "2026-04-13T10:00:07Z",
                "message": {"content": [
                    {"type": "tool_result", "tool_use_id": "tool-claude-2a", "is_error": true, "content": "Exit code 1"},
                    {"type": "tool_result", "tool_use_id": "tool-claude-2b", "is_error": false, "content": "mod atif;"}
                ]}
            }),
            claude_assistant_line(
                "req-atif-3",
                "msg-atif-3",
                "2026-04-13T10:00:09Z",
                &json!({"type": "tool_use", "id": "tool-claude-3a", "name": "Read", "input": {"file_path": "src/lib.rs"}}),
                (30, 5, 5, 0),
            ),
            claude_assistant_line(
                "req-atif-3",
                "msg-atif-3",
                "2026-04-13T10:00:10Z",
                &json!({"type": "tool_use", "id": "tool-claude-3b", "name": "Bash", "input": {"command": "cargo test"}}),
                (30, 5, 5, 0),
            ),
            json!({
                "type": "user",
                "sessionId": "parent-claude",
                "timestamp": "2026-04-13T10:00:11Z",
                "message": {"content": [
                    {"type": "tool_result", "tool_use_id": "tool-claude-3a", "is_error": false, "content": "pub mod export;"},
                    {"type": "tool_result", "tool_use_id": "tool-claude-3b", "is_error": false, "content": "test result: ok"}
                ]}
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
                ..Default::default()
            },
            RawMessage {
                role: Role::Assistant,
                content: "Running cargo test.".into(),
                timestamp: Some(1_760_000_004_000),
                ..Default::default()
            },
            RawMessage {
                role: Role::Assistant,
                content: "Tests finished cleanly.".into(),
                timestamp: Some(1_760_000_004_000),
                ..Default::default()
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
        vec![
            RawSessionEvent {
                event_seq: 0,
                timestamp: Some(1_760_000_004_000),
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
            },
            RawSessionEvent {
                event_seq: 1,
                timestamp: Some(1_760_000_004_000),
                kind: "tool_call".into(),
                actor: "assistant".into(),
                name: Some("read_file".into()),
                status: Some("ok".into()),
                target: Some("README.md".into()),
                message_seq: Some(2),
                summary: Some("[read_file] README.md".into()),
                tool_call_id: Some("goose-call-2".into()),
                attrs_json: Some(r#"{"path":"README.md"}"#.into()),
                parser_version: 2,
                ..Default::default()
            },
        ],
        2,
    );
    raw.summary = Some("Ran cargo test".into());
    raw.source_file_path = Some("/Users/dev/.local/share/goose/sessions/sessions.db".into());
    raw.thread_role = Some(ThreadRole::Primary);
    raw.metadata_parser_version = Some(2);
    persist_raw_session_for_conformance(store, "goose", raw).unwrap()
}

fn gemini_tool_turn(
    id: &str,
    ts: &str,
    content: &str,
    tokens: (u64, u64, u64, u64),
    call: Option<(&str, &str, &str, &str)>,
) -> Value {
    let (input, output, cached, thoughts) = tokens;
    let mut obj = json!({
        "id": id,
        "type": "gemini",
        "timestamp": ts,
        "model": "gemini-2.5-pro",
        "content": content,
        "tokens": {"input": input, "output": output, "cached": cached, "thoughts": thoughts}
    });
    if let Some((call_id, call_ts, file_path, result)) = call {
        obj["toolCalls"] = json!([{
            "id": call_id,
            "name": "read_file",
            "timestamp": call_ts,
            "status": "success",
            "args": {"file_path": file_path},
            "result": result
        }]);
    }
    obj
}

pub(super) fn seed_gemini_fixture(store: Store) -> Store {
    let payload = json!({
        "sessionId": "gemini-atif-1",
        "startTime": "2026-04-13T11:00:00Z",
        "lastUpdated": "2026-04-13T11:00:09Z",
        "messages": [
            {"id": "u1", "type": "user", "timestamp": "2026-04-13T11:00:00Z", "content": "Read the config"},
            gemini_tool_turn("g1", "2026-04-13T11:00:01Z", "Reading Cargo.toml.", (100, 10, 20, 5), Some(("gem-call-1", "2026-04-13T11:00:02Z", "Cargo.toml", "version = \"1.3.0-rc.1\""))),
            gemini_tool_turn("g2", "2026-04-13T11:00:03Z", "Now reading lib.rs.", (150, 12, 0, 0), Some(("gem-call-2", "2026-04-13T11:00:04Z", "src/lib.rs", "pub mod export;"))),
            gemini_tool_turn("g3", "2026-04-13T11:00:05Z", "", (200, 20, 0, 0), Some(("gem-call-3", "2026-04-13T11:00:06Z", "src/export.rs", "mod atif;"))),
            gemini_tool_turn("g4", "2026-04-13T11:00:07Z", "Checking main.rs.", (250, 18, 0, 0), Some(("gem-call-4", "2026-04-13T11:00:08Z", "src/main.rs", "fn main() {}"))),
            gemini_tool_turn("g5", "2026-04-13T11:00:09Z", "Done.", (300, 15, 0, 0), None)
        ]
    });
    let raw = gemini::parse_gemini_session(&payload.to_string(), "gemini-atif-1").unwrap().unwrap();
    persist_raw_session_for_conformance(store, "gemini-cli", raw).unwrap()
}

pub(super) fn seed_pi_fixture(store: Store) -> Store {
    let root = tempfile::tempdir().unwrap();
    let session_id = "019a0000-0000-7000-8000-000000000042";
    let path = root.path().join(format!("{session_id}.jsonl"));
    write_jsonl(
        &path,
        &[
            json!({"v":1,"type":"session","id":session_id,"cwd":"/fixture/pi","createdAt":"2026-04-13T12:00:00.000Z"}),
            json!({"type":"message","at":"2026-04-13T12:00:01.000Z","message":{"role":"user","content":[{"type":"text","text":"Inspect two files"}],"timestamp":1776081601000_i64}}),
            json!({"type":"message","at":"2026-04-13T12:00:02.000Z","message":{"role":"assistant","content":[{"type":"text","text":"Step one."},{"type":"toolCall","id":"pi-call-1","name":"read","arguments":{"path":"Cargo.toml"}}],"provider":"openai","model":"gpt-5","usage":{"input":100,"output":20,"cacheRead":0,"cacheWrite":0},"timestamp":1776081602000_i64}}),
            json!({"type":"message","at":"2026-04-13T12:00:03.000Z","message":{"role":"toolResult","toolCallId":"pi-call-1","toolName":"read","content":[{"type":"text","text":"ok"}],"isError":false,"timestamp":1776081603000_i64}}),
            json!({"type":"message","at":"2026-04-13T12:00:04.000Z","message":{"role":"assistant","content":[{"type":"text","text":"Step two."},{"type":"toolCall","id":"pi-call-2","name":"read","arguments":{"path":"src/lib.rs"}}],"provider":"openai","model":"gpt-5","usage":{"input":120,"output":25,"cacheRead":0,"cacheWrite":0},"timestamp":1776081604000_i64}}),
            json!({"type":"message","at":"2026-04-13T12:00:05.000Z","message":{"role":"toolResult","toolCallId":"pi-call-2","toolName":"read","content":[{"type":"text","text":"ok"}],"isError":false,"timestamp":1776081605000_i64}}),
            json!({"type":"message","at":"2026-04-13T12:00:06.000Z","message":{"role":"assistant","content":[{"type":"text","text":"All done."}],"provider":"openai","model":"gpt-5","usage":{"input":80,"output":10,"cacheRead":0,"cacheWrite":0},"timestamp":1776081606000_i64}}),
        ],
    );
    let entry = FileScanEntry {
        session_id: session_id.to_owned(),
        stat_target: path,
        directory: Some("/fixture/pi".to_owned()),
    };
    let raw = rx_agent::parse_session(&entry, 1_776_081_606_000, true).unwrap().unwrap();
    persist_raw_session_for_conformance(store, "pi", raw).unwrap()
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
                ..Default::default()
            },
            RawMessage {
                role: Role::Assistant,
                content: "Input tokens include cache read and cache write tokens.".into(),
                timestamp: Some(1_760_100_005_000),
                ..Default::default()
            },
        ],
    );
    persist_raw_session_for_conformance(store, "cherry-studio", raw).unwrap()
}
