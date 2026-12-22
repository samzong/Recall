use std::path::Path;

use rusqlite::{Connection, params};
use serde_json::Value;

use super::*;
use crate::types::{FileEvidenceKind, FileOperation, Role, ThreadRole, TokenSource};

const FIXTURE: &str = include_str!("../../../tests/fixtures/hermes-agent/session.json");

pub(super) fn create_full_schema(conn: &Connection) {
    conn.execute_batch(
        "CREATE TABLE sessions (
            id TEXT PRIMARY KEY,
            source TEXT NOT NULL,
            created_source TEXT,
            session_key TEXT,
            model TEXT,
            model_config TEXT,
            parent_session_id TEXT,
            started_at REAL NOT NULL,
            ended_at REAL,
            end_reason TEXT,
            message_count INTEGER DEFAULT 0,
            tool_call_count INTEGER DEFAULT 0,
            input_tokens INTEGER DEFAULT 0,
            output_tokens INTEGER DEFAULT 0,
            cache_read_tokens INTEGER DEFAULT 0,
            cache_write_tokens INTEGER DEFAULT 0,
            reasoning_tokens INTEGER DEFAULT 0,
            cwd TEXT,
            billing_provider TEXT,
            billing_base_url TEXT,
            billing_mode TEXT,
            title TEXT,
            last_activity_at REAL,
            api_call_count INTEGER DEFAULT 0,
            profile_name TEXT,
            hidden INTEGER DEFAULT 0,
            archived INTEGER DEFAULT 0
        );
        CREATE TABLE messages (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            session_id TEXT NOT NULL,
            role TEXT NOT NULL,
            content TEXT,
            tool_call_id TEXT,
            tool_calls TEXT,
            tool_name TEXT,
            effect_disposition TEXT,
            timestamp REAL NOT NULL,
            token_count INTEGER,
            finish_reason TEXT,
            _compressed_summary INTEGER NOT NULL DEFAULT 0,
            active INTEGER NOT NULL DEFAULT 1,
            compacted INTEGER NOT NULL DEFAULT 0,
            display_kind TEXT,
            display_metadata TEXT,
            tool_call_uids TEXT,
            tool_call_uid TEXT
        );
        CREATE TABLE session_model_usage (
            session_id TEXT NOT NULL,
            model TEXT NOT NULL,
            billing_provider TEXT NOT NULL DEFAULT '',
            billing_base_url TEXT NOT NULL DEFAULT '',
            billing_mode TEXT NOT NULL DEFAULT '',
            task TEXT NOT NULL DEFAULT '',
            api_call_count INTEGER NOT NULL DEFAULT 0,
            input_tokens INTEGER NOT NULL DEFAULT 0,
            output_tokens INTEGER NOT NULL DEFAULT 0,
            cache_read_tokens INTEGER NOT NULL DEFAULT 0,
            cache_write_tokens INTEGER NOT NULL DEFAULT 0,
            reasoning_tokens INTEGER NOT NULL DEFAULT 0,
            estimated_cost_usd REAL NOT NULL DEFAULT 0,
            actual_cost_usd REAL NOT NULL DEFAULT 0,
            cost_status TEXT,
            cost_source TEXT,
            first_seen REAL,
            last_seen REAL,
            PRIMARY KEY (session_id, model, billing_provider, billing_base_url, billing_mode, task)
        );
        CREATE TABLE tool_attempts (
            request_row INTEGER NOT NULL,
            call_uid TEXT NOT NULL,
            attempt_uid TEXT NOT NULL,
            PRIMARY KEY (request_row, call_uid, attempt_uid)
        );",
    )
    .unwrap();
}

pub(super) fn load_fixture_db(path: &Path) {
    let fixture: Value = serde_json::from_str(FIXTURE).unwrap();
    let conn = Connection::open(path).unwrap();
    create_full_schema(&conn);
    for session in fixture["sessions"].as_array().unwrap() {
        conn.execute(
            "INSERT INTO sessions (
                id, source, created_source, cwd, model, model_config, billing_provider,
                billing_base_url, billing_mode, parent_session_id, started_at, ended_at,
                last_activity_at, end_reason, message_count, tool_call_count, api_call_count,
                input_tokens, output_tokens, cache_read_tokens, cache_write_tokens, reasoning_tokens,
                title, profile_name, hidden, archived
            ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,?21,?22,?23,?24,?25,?26)",
            params![
                session["id"].as_str(),
                session["source"].as_str(),
                session["created_source"].as_str(),
                session["cwd"].as_str(),
                session["model"].as_str(),
                session["model_config"].as_str(),
                session["billing_provider"].as_str(),
                session["billing_base_url"].as_str(),
                session["billing_mode"].as_str(),
                session["parent_session_id"].as_str(),
                session["started_at"].as_f64(),
                session["ended_at"].as_f64(),
                session["last_activity_at"].as_f64(),
                session["end_reason"].as_str(),
                session["message_count"].as_i64(),
                session["tool_call_count"].as_i64(),
                session["api_call_count"].as_i64(),
                session["input_tokens"].as_i64(),
                session["output_tokens"].as_i64(),
                session["cache_read_tokens"].as_i64(),
                session["cache_write_tokens"].as_i64(),
                session["reasoning_tokens"].as_i64(),
                session["title"].as_str(),
                session["profile_name"].as_str(),
                session["hidden"].as_i64(),
                session["archived"].as_i64(),
            ],
        )
        .unwrap();
    }
    for msg in fixture["messages"].as_array().unwrap() {
        conn.execute(
            "INSERT INTO messages (
                id, session_id, role, content, tool_call_id, tool_calls, tool_name,
                effect_disposition, timestamp, token_count, finish_reason, active, compacted,
                display_kind, _compressed_summary, display_metadata, tool_call_uids, tool_call_uid
            ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18)",
            params![
                msg["id"].as_i64(),
                msg["session_id"].as_str(),
                msg["role"].as_str(),
                msg["content"].as_str(),
                msg["tool_call_id"].as_str(),
                msg["tool_calls"].as_str(),
                msg["tool_name"].as_str(),
                msg["effect_disposition"].as_str(),
                msg["timestamp"].as_f64(),
                msg["token_count"].as_i64(),
                msg["finish_reason"].as_str(),
                msg["active"].as_i64(),
                msg["compacted"].as_i64(),
                msg["display_kind"].as_str(),
                msg["_compressed_summary"].as_i64(),
                msg["display_metadata"].as_str(),
                msg["tool_call_uids"].as_str(),
                msg["tool_call_uid"].as_str(),
            ],
        )
        .unwrap();
    }
    for usage in fixture["session_model_usage"].as_array().unwrap() {
        conn.execute(
            "INSERT INTO session_model_usage VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18)",
            params![
                usage["session_id"].as_str(),
                usage["model"].as_str(),
                usage["billing_provider"].as_str(),
                usage["billing_base_url"].as_str(),
                usage["billing_mode"].as_str(),
                usage["task"].as_str(),
                usage["api_call_count"].as_i64(),
                usage["input_tokens"].as_i64(),
                usage["output_tokens"].as_i64(),
                usage["cache_read_tokens"].as_i64(),
                usage["cache_write_tokens"].as_i64(),
                usage["reasoning_tokens"].as_i64(),
                usage["estimated_cost_usd"].as_f64(),
                usage["actual_cost_usd"].as_f64(),
                usage["cost_status"].as_str(),
                usage["cost_source"].as_str(),
                usage["first_seen"].as_f64(),
                usage["last_seen"].as_f64(),
            ],
        )
        .unwrap();
    }
    for attempt in fixture["tool_attempts"].as_array().unwrap() {
        conn.execute(
            "INSERT INTO tool_attempts VALUES (?1,?2,?3)",
            params![
                attempt["request_row"].as_i64(),
                attempt["call_uid"].as_str(),
                attempt["attempt_uid"].as_str(),
            ],
        )
        .unwrap();
    }
}

#[test]
fn parses_real_hermes_session_fixture() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("state.db");
    load_fixture_db(&db_path);

    let output = scan_db_paths(
        std::slice::from_ref(&db_path),
        &AdapterSyncContext::empty_for_test(SOURCE_ID),
        ScanSettings::FULL,
    );
    assert_eq!(output.scan.sessions.len(), 1);
    let session = &output.scan.sessions[0];
    assert_eq!(
        session.source_id,
        "local-119e8cd73c1c2cb3ff45bd9408dcfd75a25a116035f84ae92a6b7d582cddf281"
    );
    assert_eq!(session.directory.as_deref(), Some("/tmp/hermes-project"));
    assert_eq!(session.entrypoint.as_deref(), Some("cli"));
    assert_eq!(session.custom_title.as_deref(), Some("Update acceptance.txt variable name"));
    assert_eq!(session.thread_role, Some(ThreadRole::Primary));
    assert!(session.parent_links.is_empty());

    assert_eq!(session.messages.len(), 5);
    assert_eq!(session.messages[0].role, Role::User);
    assert_eq!(session.messages[2].content, "HERMES_RECALL_DONE");
    assert_eq!(session.messages[4].content, "HERMES_ACCEPTANCE_BETA\nHERMES_RECALL_RESUMED");

    let kinds: Vec<_> = session.events.iter().map(|event| event.kind.as_str()).collect();
    assert_eq!(
        kinds,
        vec!["file_read", "command", "tool_result", "tool_result", "file_write", "tool_result"]
    );
    assert_eq!(session.events[0].files[0].path, "acceptance.txt");
    assert_eq!(session.events[0].files[0].operation, FileOperation::Read);
    assert_eq!(session.events[1].target.as_deref(), Some("pwd"));
    let attrs: Value =
        serde_json::from_str(session.events[0].attrs_json.as_deref().unwrap()).unwrap();
    assert_eq!(attrs["attempt_count"], 1);
    assert_eq!(session.events[4].files[0].path, "acceptance.txt");
    assert_eq!(session.events[4].files[0].operation, FileOperation::Write);
    assert_eq!(session.events[4].message_seq, Some(1));
    assert_eq!(session.events[5].status.as_deref(), Some("success"));
    assert_eq!(session.events[5].files[0].kind, FileEvidenceKind::Observation);
    assert_eq!(session.events[5].files[0].path, "/tmp/hermes-project/acceptance.txt");
    assert_eq!(session.events[5].message_seq, Some(1));

    assert_eq!(session.usage_events.len(), 2);
    let total_tokens: i64 = session
        .usage_events
        .iter()
        .map(|u| {
            u.input_tokens
                + u.output_tokens
                + u.cache_read_tokens
                + u.cache_write_tokens
                + u.reasoning_tokens
        })
        .sum();
    assert_eq!(total_tokens, 53_706);
    assert!(session.usage_events.iter().all(|u| u.token_source == TokenSource::Observed));
    let main = session.usage_events.iter().find(|u| u.event_key.ends_with(':')).unwrap();
    assert_eq!(main.input_tokens, 52_727);
    assert_eq!(main.output_tokens, 259);
    assert_eq!(main.reasoning_tokens, 253);
    let aux =
        session.usage_events.iter().find(|u| u.event_key.ends_with(":title_generation")).unwrap();
    assert_eq!(aux.input_tokens, 453);
    assert_eq!(aux.output_tokens, 14);
}
