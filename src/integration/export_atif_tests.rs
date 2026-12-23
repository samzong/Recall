use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::Command;

use serde_json::{Value, json};

use crate::adapters::{RawMessage, RawSession, claude_code, codex, cursor};
use crate::db::store::Store;
use crate::export::{ExportFormat, ExportTransform, MessageMode, run_cli_with_format};
use crate::sync::persist_raw_session_for_conformance;
use crate::types::{
    FileEvidence, FileOperation, ParentLink, ParentRelation, RawSessionEvent, RawUsageEvent, Role,
    ThreadRole, TokenSource,
};

fn write_jsonl(path: &Path, lines: &[Value]) {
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

fn validate_atif_document(ndjson: &str) {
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

fn export_to_string(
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

fn parse_ndjson(ndjson: &str) -> Vec<Value> {
    ndjson.lines().map(|line| serde_json::from_str(line).unwrap()).collect()
}

fn seed_claude_fixture(store: Store) -> Store {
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
                    "content": [
                        {"type": "text", "text": "Reading the store."},
                        {
                            "type": "tool_use",
                            "id": "tool-claude-1",
                            "name": "Read",
                            "input": {"path": "src/db/session_store.rs"}
                        }
                    ],
                    "usage": {
                        "input_tokens": 100,
                        "output_tokens": 20,
                        "cache_read_input_tokens": 40,
                        "cache_creation_input_tokens": 5
                    }
                }
            }),
        ],
    );
    let raw = claude_code::parse_conformance_fixture(root.path()).unwrap().unwrap();
    persist_raw_session_for_conformance(store, "claude-code", raw).unwrap()
}

fn seed_codex_fixture(store: Store) -> Store {
    let root = tempfile::tempdir().unwrap();
    let sessions = root.path().join("sessions");
    fs::create_dir_all(&sessions).unwrap();
    let source_id = "019a4c01-e8f4-7270-bdab-7f19273b2381";
    let path = sessions.join(format!("rollout-2026-11-26T10-00-00-{source_id}.jsonl"));
    fs::write(&path, include_str!("../../tests/fixtures/codex-archive.jsonl")).unwrap();
    let raw = codex::parse_rollout(&path, true, codex::RolloutDialect::Codex).unwrap().unwrap();
    persist_raw_session_for_conformance(store, "codex", raw).unwrap()
}

fn seed_cursor_fixture(store: Store) -> Store {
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

fn seed_goose_fixture(store: Store) -> Store {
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
            summary: Some("ok: 42 passed".into()),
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

fn seed_text_only_fixture(store: Store) -> Store {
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

#[test]
fn atif_v2_exports_five_sources_and_passes_upstream_validator() {
    let mut store = Store::open_in_memory().unwrap();
    store = seed_claude_fixture(store);
    store = seed_codex_fixture(store);
    store = seed_cursor_fixture(store);
    store = seed_goose_fixture(store);
    store = seed_text_only_fixture(store);

    for source in ["claude-code", "codex", "cursor", "goose", "cherry-studio"] {
        let output =
            export_to_string(&store, ExportFormat::AtifV2, Some(source), false, Default::default())
                .unwrap();
        validate_atif_document(&output);
        let records = parse_ndjson(&output);
        assert_eq!(records[0]["type"], "meta");
        assert_eq!(records[0]["meta"]["schema_version"], "ATIF-v2.0");
        assert_eq!(records[0]["meta"]["document_type"], "trajectories");
        assert_eq!(
            records[0]["meta"]["extensions"]["io.github.recall-org.recall"]["exporter"],
            "recall"
        );
        assert!(records.iter().any(|r| r["type"] == "session"), "{source} missing session");
        assert!(records.iter().any(|r| r["type"] == "trajectory"), "{source} missing trajectory");
        assert!(records.iter().any(|r| r["type"] == "step"), "{source} missing step");
    }

    let combined =
        export_to_string(&store, ExportFormat::AtifV2, None, false, Default::default()).unwrap();
    validate_atif_document(&combined);
    let combined_records = parse_ndjson(&combined);
    let session_count = combined_records.iter().filter(|r| r["type"] == "session").count();
    assert_eq!(session_count, 5);

    let goose_out =
        export_to_string(&store, ExportFormat::AtifV2, Some("goose"), false, Default::default())
            .unwrap();
    let goose_records = parse_ndjson(&goose_out);
    let goose_sess = goose_records.iter().find(|r| r["type"] == "session").unwrap();
    assert_eq!(goose_sess["session"]["final_metrics"]["total_input_tokens"], 300);
    assert_eq!(goose_sess["session"]["final_metrics"]["total_cache_read_tokens"], 80);
    assert_eq!(goose_sess["session"]["final_metrics"]["total_cache_write_tokens"], 20);
    assert_eq!(goose_sess["session"]["final_metrics"]["total_output_tokens"], 65);
    assert_eq!(goose_sess["session"]["final_metrics"]["total_reasoning_tokens"], 15);
    let goose_agent_step = goose_records
        .iter()
        .find(|r| r["type"] == "step" && r["step"]["source"] == "agent")
        .unwrap();
    assert_eq!(goose_agent_step["step"]["metrics"]["input_tokens"], 300);
    assert_eq!(goose_agent_step["step"]["metrics"]["output_tokens"], 65);
    assert_eq!(goose_agent_step["step"]["model"]["name"], "gpt-5");
    assert_eq!(goose_agent_step["step"]["model"]["provider"], "openai");
    assert_eq!(goose_agent_step["step"]["actions"][0]["canonical"]["type"], "shell_command");

    let claude_out = export_to_string(
        &store,
        ExportFormat::AtifV2,
        Some("claude-code"),
        false,
        Default::default(),
    )
    .unwrap();
    let claude_records = parse_ndjson(&claude_out);
    let claude_sess = claude_records.iter().find(|r| r["type"] == "session").unwrap();
    assert_eq!(claude_sess["session"]["final_metrics"]["total_input_tokens"], 145);
    assert_eq!(claude_sess["session"]["final_metrics"]["total_cache_read_tokens"], 40);
    assert_eq!(claude_sess["session"]["final_metrics"]["total_cache_write_tokens"], 5);
    assert_eq!(claude_sess["session"]["final_metrics"]["total_output_tokens"], 20);
}

#[test]
fn default_export_matches_explicit_recall_v7_byte_for_byte() {
    let store = seed_goose_fixture(Store::open_in_memory().unwrap());
    let mut default_bytes = Vec::new();
    crate::export::run_cli(
        &store,
        &mut default_bytes,
        None,
        None,
        Some("all"),
        None,
        0,
        None,
        MessageMode::All,
        false,
        false,
        ExportTransform::default(),
    )
    .unwrap();
    let mut explicit_bytes = Vec::new();
    run_cli_with_format(
        &store,
        &mut explicit_bytes,
        ExportFormat::RecallV7,
        None,
        None,
        Some("all"),
        None,
        0,
        None,
        MessageMode::All,
        false,
        false,
        ExportTransform::default(),
    )
    .unwrap();
    assert_eq!(default_bytes, explicit_bytes);
}

#[test]
fn atif_v2_rejects_unsupported_flag_combinations() {
    let store = seed_text_only_fixture(Store::open_in_memory().unwrap());
    let cases = [
        ("since-cursor", MessageMode::All, false, None, Some(0)),
        ("messages none", MessageMode::None, false, None, None),
        ("messages preview", MessageMode::Preview, false, None, None),
        ("with-scope", MessageMode::All, true, None, None),
        ("include", MessageMode::All, false, Some("metadata,messages"), None),
    ];
    for (label, messages, with_scope, include, since_cursor) in cases {
        let mut out = Vec::new();
        let err = run_cli_with_format(
            &store,
            &mut out,
            ExportFormat::AtifV2,
            None,
            None,
            Some("all"),
            None,
            0,
            include,
            messages,
            with_scope,
            false,
            ExportTransform { since_cursor, ..Default::default() },
        )
        .unwrap_err();
        assert!(out.is_empty(), "{label} wrote stdout on error");
        assert!(
            err.to_string().contains("--format atif-v2"),
            "{label} missing clear format error: {err}"
        );
    }
    let changes_err = crate::export::validate_format_flags(
        ExportFormat::AtifV2,
        true,
        None,
        MessageMode::All,
        false,
        None,
    )
    .unwrap_err();
    assert!(changes_err.to_string().contains("--changes"));
}

#[test]
fn atif_v2_redacts_secrets_strips_host_paths_and_emits_modified_fields() {
    let secret = format!("{}{}", "ghp_", "A".repeat(36));
    let mut raw = RawSession::search_only(
        "privacy-1",
        Some("/work/acme/api".into()),
        1_760_200_000_000,
        Some(1_760_200_005_000),
        None,
        vec![
            RawMessage {
                role: Role::User,
                content: format!("Open /work/acme/api/src/lib.rs using token {secret}"),
                timestamp: Some(1_760_200_000_000),
            },
            RawMessage {
                role: Role::Assistant,
                content: "Done.".into(),
                timestamp: Some(1_760_200_002_000),
            },
        ],
    )
    .with_events(
        vec![RawSessionEvent {
            event_seq: 0,
            timestamp: Some(1_760_200_001_000),
            kind: "command".into(),
            actor: "assistant".into(),
            name: Some("Bash".into()),
            status: Some("ok".into()),
            target: Some(format!("cat /work/acme/api/src/lib.rs # {secret}")),
            message_seq: Some(1),
            summary: Some(format!("token={secret} path=/work/acme/api/src/lib.rs")),
            attrs_json: Some(
                json!({
                    "command": "cat /work/acme/api/src/lib.rs",
                    "exit_code": 9_999_999_999_i64
                })
                .to_string(),
            ),
            files: vec![FileEvidence::call(
                "/work/acme/api/src/lib.rs".into(),
                FileOperation::Read,
                None,
            )],
            parser_version: 1,
            ..Default::default()
        }],
        1,
    );
    raw.custom_title = Some(format!("Debug /work/acme/api with {secret}"));
    raw.source_file_path = Some("/Users/dev/.codex/sessions/privacy.jsonl".into());
    raw.thread_role = Some(ThreadRole::Primary);
    raw.parent_links = vec![ParentLink {
        relation: ParentRelation::Fork,
        source: "codex".into(),
        source_id: "parent-fork-1".into(),
    }];
    raw.metadata_parser_version = Some(1);
    let store = persist_raw_session_for_conformance(Store::open_in_memory().unwrap(), "codex", raw)
        .unwrap();

    let mut rejected_out = Vec::new();
    let reject_err = run_cli_with_format(
        &store,
        &mut rejected_out,
        ExportFormat::AtifV2,
        None,
        None,
        Some("all"),
        None,
        0,
        None,
        MessageMode::All,
        false,
        true,
        ExportTransform::default(),
    )
    .unwrap_err();
    assert!(rejected_out.is_empty());
    assert!(reject_err.to_string().contains("github_token"));

    let redacted = export_to_string(
        &store,
        ExportFormat::AtifV2,
        None,
        false,
        ExportTransform { redact_secrets: true, strip_host_paths: true, ..Default::default() },
    )
    .unwrap();
    validate_atif_document(&redacted);
    assert!(!redacted.contains(&secret));
    assert!(!redacted.contains("/work/acme/api"));
    assert!(!redacted.contains("/Users/dev/.codex/sessions/privacy.jsonl"));

    let records = parse_ndjson(&redacted);
    let traj = records.iter().find(|r| r["type"] == "trajectory").unwrap();
    assert!(traj["trajectory"]["modified_fields"]["title"].is_object());
    assert!(traj["trajectory"]["modified_fields"]["environments[0].cwd"].is_object());
    assert_eq!(traj["trajectory"]["parent_trajectory_id"], "parent-fork-1");
    assert_eq!(traj["trajectory"]["parent_reason"], "fork");
    assert!(traj["trajectory"].get("trajectory_depth").is_none());

    let user_step =
        records.iter().find(|r| r["type"] == "step" && r["step"]["source"] == "user").unwrap();
    assert!(user_step["step"]["modified_fields"]["content[0].text"].is_object());

    let agent_step =
        records.iter().find(|r| r["type"] == "step" && r["step"]["source"] == "agent").unwrap();
    assert!(agent_step["step"]["modified_fields"]["actions[0].output"].is_object());
    assert!(agent_step["step"]["actions"][0]["modified_fields"]["output"].is_object());
    assert!(
        agent_step["step"]["actions"][0]["canonical"]["shell_command"].get("exit_code").is_none()
    );
}

#[test]
fn atif_v2_empty_export_emits_valid_header_only_document() {
    let store = Store::open_in_memory().unwrap();
    let output =
        export_to_string(&store, ExportFormat::AtifV2, None, false, Default::default()).unwrap();
    validate_atif_document(&output);
    let records = parse_ndjson(&output);
    assert_eq!(records.len(), 1);
    assert_eq!(records[0]["type"], "meta");
    assert_eq!(records[0]["meta"]["document_type"], "trajectories");
}
