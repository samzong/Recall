use super::USAGE_PARSER_VERSION;
use super::cli_store::*;
use crate::adapters::AdapterSyncContext;
use crate::adapters::file_scan;
use crate::adapters::test_support::{seed_empty_usage_state, store as setup_store};
use crate::types::{FileOperation, Role, Session};
use serde_json::Value;
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

fn temp_root(label: &str) -> PathBuf {
    let root = std::env::temp_dir()
        .join(format!("recall-cline-cli-test-{label}-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&root).unwrap();
    root
}

fn write_session(root: &Path, session_id: &str, messages: &str, manifest: &str) -> PathBuf {
    let session_dir = root.join(session_id);
    fs::create_dir_all(&session_dir).unwrap();
    let messages_path = session_dir.join(format!("{session_id}.messages.json"));
    fs::write(&messages_path, messages).unwrap();
    fs::write(session_dir.join(format!("{session_id}.json")), manifest).unwrap();
    messages_path
}

fn sample_messages(user: &str, assistant: &str) -> String {
    serde_json::json!({
        "version": 1,
        "updated_at": "2026-09-01T18:05:34.196Z",
        "sessionId": "ignored",
        "messages": [
            {
                "id": "msg_user",
                "role": "user",
                "content": [{"type": "text", "text": user}],
                "ts": 1_788_285_882_068_i64
            },
            {
                "id": "msg_assistant",
                "role": "assistant",
                "content": [
                    {"type": "thinking", "thinking": "plan first"},
                    {"type": "text", "text": assistant},
                    {
                        "type": "tool_use",
                        "id": "call_1",
                        "name": "read_files",
                        "input": {"files": [{"path": "/tmp/x"}]}
                    },
                    {"type": "tool_result", "tool_use_id": "call_1", "content": "skip"}
                ],
                "ts": 1_788_285_884_886_i64
            }
        ]
    })
    .to_string()
}

fn sample_manifest(session_id: &str, workspace: &str, title: &str) -> String {
    serde_json::json!({
        "version": 1,
        "session_id": session_id,
        "source": "cli",
        "started_at": "2026-09-01T18:04:28.712Z",
        "ended_at": "2026-09-01T18:08:12.610Z",
        "cwd": "/tmp/other",
        "workspace_root": workspace,
        "prompt": title,
        "metadata": { "title": title }
    })
    .to_string()
}

#[test]
fn parse_session_extracts_text_and_skips_tools() {
    let root = temp_root("parse");
    let session_id = "1788285868712_2wszo";
    let path = write_session(
        &root,
        session_id,
        &sample_messages("<user_input mode=\"act\">hello, analyze</user_input>", "done"),
        &sample_manifest(session_id, "/work/recall", "hello, analyze"),
    );
    let mtime = file_scan::stat_mtime_ms(&path).unwrap();
    let raw = parse_session(&path, session_id, mtime).unwrap().unwrap();
    assert_eq!(raw.source_id, session_id);
    assert_eq!(raw.messages.len(), 2);
    assert_eq!(raw.messages[0].role, Role::User);
    assert_eq!(raw.messages[0].content, "hello, analyze");
    assert_eq!(raw.messages[1].role, Role::Assistant);
    assert_eq!(raw.messages[1].content, "done");
    assert_eq!(raw.directory.as_deref(), Some("/work/recall"));
    assert_eq!(raw.entrypoint.as_deref(), Some("cli"));
    assert_eq!(raw.started_at, 1_788_285_868_712);
    assert_eq!(raw.updated_at, Some(mtime));
    assert_eq!(raw.source_file_path.as_deref(), path.to_str());
    assert_eq!(raw.custom_title.as_deref(), Some("hello, analyze"));
    assert_eq!(raw.events.len(), 1);
    assert_eq!(raw.events[0].tool_call_id.as_deref(), Some("call_1"));
    assert_eq!(raw.events[0].message_seq, Some(0));
    assert_eq!(raw.events[0].files[0].path, "/tmp/x");
    assert_eq!(raw.events[0].files[0].operation, FileOperation::Read);
    assert_eq!(raw.events[0].files[0].cwd.as_deref(), Some("/tmp/other"));
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn parse_session_skips_assistant_without_text() {
    let root = temp_root("empty-assistant");
    let session_id = "1788285542858_9c8cv";
    let messages = serde_json::json!({
        "messages": [
            {
                "role": "user",
                "content": [{"type": "text", "text": "pong"}],
                "ts": 10
            },
            {
                "role": "assistant",
                "content": [
                    {"type":"tool_use","id":"write-1","name":"editor","input":{"path":"src/main.rs","new_text":"updated"}},
                    {"type":"tool_use","id":"read-1","name":"read_files","input":{"files":[{"path":"a.rs"},{"path":"b.rs"},{"path":"  "}]}}
                ],
                "ts": 11
            },
            {"id":"result-message","role":"user","ts":12,"content":[
                {"type":"tool_result","tool_use_id":"write-1","is_error":true,"content":"permission denied"},
                {"type":"tool_result","tool_use_id":"read-1","content":"x".repeat(5000)}
            ]}
        ]
    })
    .to_string();
    let path = write_session(&root, session_id, &messages, "{}");
    let raw = parse_session(&path, session_id, 20).unwrap().unwrap();
    assert_eq!(raw.messages.len(), 1);
    assert_eq!(raw.messages[0].content, "pong");
    assert_eq!(raw.started_at, 10);
    assert_eq!(raw.events.len(), 4);
    assert!(raw.events.iter().all(|event| event.message_seq == Some(0)));
    assert_eq!(raw.events[0].files[0].operation, FileOperation::Write);
    assert_eq!(
        raw.events[1].files.iter().map(|file| file.path.as_str()).collect::<Vec<_>>(),
        ["a.rs", "b.rs"]
    );
    assert_eq!(raw.events[2].status.as_deref(), Some("error"));
    assert_eq!(raw.events[2].tool_call_id.as_deref(), Some("write-1"));
    assert!(raw.events[2].files.is_empty());
    assert_eq!(raw.events[3].status, None);
    let attrs: Value = serde_json::from_str(raw.events[3].attrs_json.as_ref().unwrap()).unwrap();
    assert_eq!(attrs["content"][1]["content"].as_str().unwrap().len(), 5000);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn collect_session_entries_skips_covered_ids() {
    let root = temp_root("collect");
    write_session(
        &root,
        "keep_1",
        &sample_messages("keep", "ok"),
        &sample_manifest("keep_1", "/tmp/keep", "keep"),
    );
    write_session(
        &root,
        "skip_1",
        &sample_messages("skip", "no"),
        &sample_manifest("skip_1", "/tmp/skip", "skip"),
    );
    let covered = HashSet::from(["skip_1".to_string()]);
    let entries = collect_session_entries(&root, &covered);
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].session_id, "keep_1");
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn scan_session_dirs_reads_uncovered_sessions() {
    let root = temp_root("scan");
    write_session(
        &root,
        "1788285868712_2wszo",
        &sample_messages("hello", "world"),
        &sample_manifest("1788285868712_2wszo", "/repo", "hello"),
    );
    let sessions = scan_session_dirs(&root, &HashSet::new()).unwrap();
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].messages[0].content, "hello");
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn parse_session_extracts_cli_metrics_subtracts_caches_and_rejects_malformed() {
    let root = temp_root("cli-usage");
    let session_id = "cli_usage_1";
    let messages = serde_json::json!({
        "messages": [
            {"id": "u1", "role": "user", "ts": 1000, "content": [{"type": "text", "text": "go"}]},
            {
                "id": "a1",
                "role": "assistant",
                "ts": 2000,
                "modelInfo": {"id": "claude-sonnet-4", "provider": "anthropic"},
                "content": [{"type": "text", "text": "first"}],
                "metrics": {
                    "inputTokens": 1000,
                    "outputTokens": 200,
                    "cacheReadTokens": 700,
                    "cacheWriteTokens": 100
                }
            },
            {
                "id": "a1",
                "role": "assistant",
                "ts": 2500,
                "content": [{"type": "text", "text": "dup"}],
                "metrics": {"inputTokens": 99, "outputTokens": 1}
            },
            {
                "id": "a2",
                "role": "assistant",
                "ts": 3000,
                "content": [{"type": "text", "text": "carry model"}],
                "metrics": {"inputTokens": 50, "outputTokens": 25}
            },
            {
                "id": "a_bad",
                "role": "assistant",
                "ts": 4000,
                "content": [{"type": "text", "text": "bad"}],
                "metrics": {"inputTokens": 1.5, "outputTokens": 10}
            }
        ]
    })
    .to_string();
    let manifest = serde_json::json!({
        "model": "fallback-model",
        "provider": "fallback-provider"
    })
    .to_string();
    let path = write_session(&root, session_id, &messages, &manifest);
    let raw = parse_session(&path, session_id, 9000).unwrap().unwrap();
    assert_eq!(raw.usage_parser_version, Some(USAGE_PARSER_VERSION));
    assert_eq!(raw.usage_events.len(), 2);
    assert_eq!(raw.usage_events[0].input_tokens, 200);
    assert_eq!(raw.usage_events[0].output_tokens, 200);
    assert_eq!(raw.usage_events[0].cache_read_tokens, 700);
    assert_eq!(raw.usage_events[0].cache_write_tokens, 100);
    assert_eq!(raw.usage_events[0].model, "claude-sonnet-4");
    assert_eq!(raw.usage_events[0].provider, "anthropic");
    assert_eq!(raw.usage_events[0].message_seq, Some(1));
    assert_eq!(raw.usage_events[1].model, "claude-sonnet-4");
    assert_eq!(raw.usage_events[1].provider, "anthropic");
    assert_eq!(raw.usage_events[1].input_tokens, 50);
    assert_eq!(raw.usage_events[1].output_tokens, 25);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn cli_usage_only_backfills_old_sessions_past_since_ts() {
    let root = temp_root("cli-backfill");
    let session_id = "1788285868712_backfill";
    let messages = serde_json::json!({
        "messages": [
            {
                "id": "a1",
                "role": "assistant",
                "ts": 1000,
                "content": [{"type": "text", "text": "ok"}],
                "metrics": {"inputTokens": 120, "outputTokens": 30, "cacheReadTokens": 20}
            }
        ]
    })
    .to_string();
    let manifest = serde_json::json!({
        "model": "gpt-5",
        "provider": "openai",
        "started_at": "2026-09-01T18:04:28.712Z"
    })
    .to_string();
    write_session(&root, session_id, &messages, &manifest);
    let entries = collect_session_entries(&root, &HashSet::new());
    let mtime = super::cli_store::session_snapshot(&entries[0]).unwrap().effective_mtime_ms();

    let store = setup_store();
    store
        .insert_session(&Session {
            source: "cline".to_string(),
            source_id: session_id.to_string(),
            updated_at: Some(mtime),
            message_count: 1,
            ..crate::types::test_support::session(&format!("internal-{session_id}"))
        })
        .unwrap();

    let normal_ctx = AdapterSyncContext::from_store_for_test(&store, "cline").unwrap();
    let filtered = file_scan::run_file_scan_with_options_and_snapshot(
        &normal_ctx,
        Some(mtime + 10_000),
        file_scan::FileScanOptions {
            stream_sessions: true,
            usage_parser_version: Some(USAGE_PARSER_VERSION),
            ..Default::default()
        },
        collect_session_entries(&root, &HashSet::new()),
        super::cli_store::session_snapshot,
        |entry, mtime| super::cli_store::parse_session_entry(&entry, mtime),
    )
    .unwrap();
    assert_eq!(filtered.sessions.len(), 0);
    assert_eq!(filtered.stats.filtered_sessions, 1);

    let usage_ctx =
        AdapterSyncContext::from_store_for_test(&store, "cline").unwrap().with_usage_only(true);
    let entries = collect_session_entries(&root, &HashSet::new());
    let mut streamed = Vec::new();
    let mut sink = |raw| {
        streamed.push(raw);
        Ok(())
    };
    let usage_ctx_with_sink = usage_ctx.with_session_sink(&mut sink);
    file_scan::run_file_scan_with_options_and_snapshot(
        &usage_ctx_with_sink,
        if usage_ctx_with_sink.is_usage_only() { None } else { Some(mtime + 10_000) },
        file_scan::FileScanOptions {
            stream_sessions: true,
            usage_parser_version: Some(USAGE_PARSER_VERSION),
            ..Default::default()
        },
        entries,
        super::cli_store::session_snapshot,
        |entry, mtime| super::cli_store::parse_session_entry(&entry, mtime),
    )
    .unwrap();
    assert_eq!(streamed.len(), 1);
    assert_eq!(streamed[0].usage_events.len(), 1);
    assert_eq!(streamed[0].usage_events[0].input_tokens, 100);
    assert_eq!(streamed[0].usage_events[0].model, "gpt-5");
    assert_eq!(streamed[0].usage_events[0].provider, "openai");

    seed_empty_usage_state(&store, "cline", session_id, USAGE_PARSER_VERSION, Some(mtime));
    let done_ctx =
        AdapterSyncContext::from_store_for_test(&store, "cline").unwrap().with_usage_only(true);
    let entries = collect_session_entries(&root, &HashSet::new());
    let skipped = file_scan::run_file_scan_with_options_and_snapshot(
        &done_ctx,
        None,
        file_scan::FileScanOptions {
            stream_sessions: true,
            usage_parser_version: Some(USAGE_PARSER_VERSION),
            ..Default::default()
        },
        entries,
        super::cli_store::session_snapshot,
        |entry, mtime| super::cli_store::parse_session_entry(&entry, mtime),
    )
    .unwrap();
    assert_eq!(skipped.sessions.len(), 0);
    assert_eq!(skipped.stats.skipped_sessions, 1);

    fs::remove_dir_all(root).unwrap();
}
