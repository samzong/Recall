use std::fs;

use rusqlite::Connection;

use super::tests::{create_full_schema, load_fixture_db};
use super::*;
use crate::adapters::test_support::{
    seed_empty_event_state, seed_empty_metadata_state, seed_empty_usage_state, store,
};
use crate::types::{ParentRelation, ThreadRole, TokenSource};

#[test]
fn discovers_default_and_named_profiles_and_skips_deleted() {
    let dir = tempfile::tempdir().unwrap();
    let root = if cfg!(windows) {
        dir.path().join("AppData").join("Local").join("hermes")
    } else {
        dir.path().join(".hermes")
    };
    let coder = root.join("profiles").join("coder");
    let alpha = root.join("profiles").join("alpha");
    let default_profile = root.join("profiles").join("default");
    let removed = root.join("profiles").join("removed");
    for path in [&root, &coder, &alpha, &default_profile, &removed] {
        fs::create_dir_all(path).unwrap();
        fs::write(path.join("state.db"), []).unwrap();
    }
    fs::create_dir_all(root.join("profiles").join(".deleted")).unwrap();
    fs::write(root.join("profiles").join(".deleted").join("removed"), b"deleted\n").unwrap();

    let discovered = discover_db_paths(None, Some(dir.path()), None, "");
    assert_eq!(
        discovered,
        vec![root.join("state.db"), alpha.join("state.db"), coder.join("state.db")]
    );

    let scoped = discover_db_paths(Some(&coder), Some(dir.path()), None, "");
    assert_eq!(scoped, vec![coder.join("state.db")]);

    let suffixed_root = if cfg!(windows) {
        dir.path().join("AppData").join("Local").join("hermes-dev")
    } else {
        dir.path().join(".hermes-dev")
    };
    fs::create_dir_all(&suffixed_root).unwrap();
    fs::write(suffixed_root.join("state.db"), []).unwrap();
    assert_eq!(
        discover_db_paths(None, Some(dir.path()), None, "-dev"),
        vec![suffixed_root.join("state.db")]
    );
}

#[test]
fn resume_and_start_commands_handle_profiles_and_dash_prompts() {
    let adapter = HermesAdapter;
    assert_eq!(
        adapter
            .resume_command_for_session("s1", Some("/Users/x/.hermes/state.db"))
            .unwrap()
            .display(),
        "hermes --resume s1"
    );
    assert_eq!(
        adapter
            .resume_command_for_session("s1", Some("/Users/x/.hermes/profiles/coder/state.db"))
            .unwrap()
            .display(),
        "hermes -p coder --resume s1"
    );
    assert_eq!(adapter.start_command("hello".into()).unwrap().args, vec!["chat", "-q", "hello"]);
    assert_eq!(
        adapter.start_command("-leading".into()).unwrap().args,
        vec!["chat", "--query=-leading"]
    );
    assert!(adapter.resume_command("").is_none());
    assert!(adapter.resume_command("-bad").is_none());
    assert!(
        adapter
            .resume_command_for_session("@bad", Some("/Users/x/.hermes/profiles/coder/state.db"))
            .is_none()
    );
}

#[test]
fn classifies_topology_filters_tool_source_and_excludes_hidden_messages() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("state.db");
    let conn = Connection::open(&db_path).unwrap();
    create_full_schema(&conn);

    conn.execute_batch(
        "INSERT INTO sessions (id, source, started_at, ended_at, end_reason, session_key, cwd) VALUES
            ('root', 'cli', 100.0, 200.0, 'branched', '', '/repo'),
            ('branch', 'cli', 205.0, NULL, NULL, '', '/repo'),
            ('comp-parent', 'telegram', 100.0, 200.0, 'compression', 'tg:1', '/repo'),
            ('comp-child', 'telegram', 201.0, NULL, NULL, 'tg:1', '/repo'),
            ('reset-parent', 'cron', 100.0, 200.0, 'daily', 'cron:1', '/repo'),
            ('reset-child', 'cron', 201.0, NULL, NULL, 'cron:1', '/repo'),
            ('worker', 'subagent', 150.0, NULL, NULL, '', '/repo'),
            ('self-cycle', 'cli', 150.0, NULL, NULL, '', '/repo'),
            ('tool-hidden', 'tool', 150.0, NULL, NULL, '', '/repo');
         UPDATE sessions SET parent_session_id = 'root', model_config = '{\"_branched_from\":\"root\"}' WHERE id = 'branch';
         UPDATE sessions SET parent_session_id = 'comp-parent' WHERE id = 'comp-child';
         UPDATE sessions SET parent_session_id = 'reset-parent' WHERE id = 'reset-child';
         UPDATE sessions SET parent_session_id = 'root', model_config = '{\"_delegate_from\":\"root\"}' WHERE id = 'worker';
         UPDATE sessions SET parent_session_id = 'self-cycle' WHERE id = 'self-cycle';
         INSERT INTO messages (session_id, role, content, timestamp, active, compacted, display_kind, _compressed_summary, display_metadata) VALUES
            ('root', 'user', 'visible', 101.0, 1, 0, NULL, 0, NULL),
            ('root', 'user', 'compacted visible', 102.0, 0, 1, NULL, 0, NULL),
            ('root', 'user', 'rewound dropped', 103.0, 0, 0, NULL, 0, NULL),
            ('root', 'user', 'hidden dropped', 104.0, 1, 0, 'hidden', 0, NULL),
            ('root', 'assistant', 'failed dropped', 105.0, 1, 0, 'failed_turn', 0, NULL),
            ('root', 'user', 'summary dropped', 106.0, 1, 0, NULL, 1, NULL),
            ('root', 'user', 'model only dropped', 107.0, 1, 0, NULL, 0, '{\"model_only\": true}'),
            ('root', 'system', 'system dropped', 108.0, 1, 0, NULL, 0, NULL),
            ('branch', 'user', 'branch text', 206.0, 1, 0, NULL, 0, NULL),
            ('comp-parent', 'user', 'tg text', 101.0, 1, 0, NULL, 0, NULL),
            ('comp-child', 'user', 'tg cont', 202.0, 1, 0, NULL, 0, NULL),
            ('reset-parent', 'user', 'cron text', 101.0, 1, 0, NULL, 0, NULL),
            ('reset-child', 'user', 'cron next', 202.0, 1, 0, NULL, 0, NULL),
            ('worker', 'user', 'subtask', 151.0, 1, 0, NULL, 0, NULL),
            ('self-cycle', 'user', 'cycle text', 151.0, 1, 0, NULL, 0, NULL),
            ('tool-hidden', 'user', 'should skip', 151.0, 1, 0, NULL, 0, NULL);",
    )
    .unwrap();
    drop(conn);

    let output = scan_db_paths(
        &[db_path],
        &AdapterSyncContext::empty_for_test(SOURCE_ID),
        ScanSettings::FULL,
    );
    let by_id: std::collections::HashMap<_, _> =
        output.scan.sessions.iter().map(|s| (s.source_id.as_str(), s)).collect();
    assert!(!by_id.contains_key("tool-hidden"));
    assert_eq!(by_id["root"].messages.len(), 2);
    assert_eq!(by_id["branch"].thread_role, None);
    assert_eq!(by_id["branch"].parent_links[0].relation, ParentRelation::Fork);
    assert_eq!(by_id["comp-child"].entrypoint.as_deref(), Some("telegram"));
    assert_eq!(by_id["comp-child"].parent_links[0].relation, ParentRelation::Resume);
    assert_eq!(by_id["comp-child"].thread_role, None);
    assert_eq!(by_id["reset-child"].entrypoint.as_deref(), Some("cron"));
    assert_eq!(by_id["reset-child"].parent_links[0].relation, ParentRelation::Fork);
    assert_eq!(by_id["reset-child"].thread_role, None);
    assert_eq!(by_id["worker"].thread_role, Some(ThreadRole::Subagent));
    assert_eq!(by_id["worker"].parent_links[0].relation, ParentRelation::Spawn);
    assert!(by_id["self-cycle"].parent_links.is_empty());
    assert_eq!(by_id["self-cycle"].thread_role, Some(ThreadRole::Primary));
}

#[test]
fn reconciles_session_summary_residual_and_legacy_schema() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("state.db");
    let conn = Connection::open(&db_path).unwrap();
    create_full_schema(&conn);
    conn.execute_batch(
        "INSERT INTO sessions (id, source, started_at, model, billing_provider, input_tokens, output_tokens, reasoning_tokens) VALUES
            ('s-residual', 'cli', 100.0, 'm1', 'p1', 100, 50, 20),
            ('s-no-main', 'cli', 100.0, 'm1', 'p1', 40, 10, 4);
         INSERT INTO session_model_usage (session_id, model, billing_provider, task, input_tokens, output_tokens, reasoning_tokens) VALUES
            ('s-residual', 'm1', 'p1', '', 40, 20, 10),
            ('s-no-main', 'm2', 'p2', 'title_generation', 5, 3, 0);
         INSERT INTO messages (session_id, role, content, timestamp) VALUES
            ('s-residual', 'user', 'hi', 101.0),
            ('s-no-main', 'user', 'hello', 101.0);",
    )
    .unwrap();
    drop(conn);

    let output = scan_db_paths(
        &[db_path],
        &AdapterSyncContext::empty_for_test(SOURCE_ID),
        ScanSettings::FULL,
    );
    let by_id: std::collections::HashMap<_, _> =
        output.scan.sessions.iter().map(|s| (s.source_id.as_str(), s)).collect();

    let residual = &by_id["s-residual"].usage_events;
    assert_eq!(residual.len(), 2);
    assert_eq!(residual[0].token_source, TokenSource::Observed);
    assert_eq!(residual[1].token_source, TokenSource::Derived);
    assert_eq!(residual[1].input_tokens, 60);
    assert_eq!(residual[1].output_tokens, 20);
    assert_eq!(residual[1].reasoning_tokens, 10);

    let no_main = &by_id["s-no-main"].usage_events;
    assert_eq!(no_main.len(), 2);
    assert!(no_main.iter().all(|event| event.token_source == TokenSource::Observed));
    let summary =
        no_main.iter().find(|event| event.event_key == "session_summary:s-no-main").unwrap();
    assert_eq!(summary.input_tokens, 40);
    assert_eq!(summary.output_tokens, 6);
    assert_eq!(summary.reasoning_tokens, 4);

    let legacy_path = dir.path().join("legacy.db");
    let legacy = Connection::open(&legacy_path).unwrap();
    legacy
        .execute_batch(
            "CREATE TABLE sessions (id TEXT PRIMARY KEY, source TEXT, started_at REAL, cwd TEXT);
             CREATE TABLE messages (id INTEGER PRIMARY KEY, session_id TEXT, role TEXT, content TEXT, timestamp REAL);
             INSERT INTO sessions VALUES ('old-1', 'cli', 100.0, '/legacy');
             INSERT INTO messages VALUES (1, 'old-1', 'user', 'legacy msg', 101.0);",
        )
        .unwrap();
    drop(legacy);

    let legacy_out = scan_db_paths(
        &[legacy_path],
        &AdapterSyncContext::empty_for_test(SOURCE_ID),
        ScanSettings::FULL,
    );
    assert_eq!(legacy_out.scan.sessions.len(), 1);
    assert_eq!(legacy_out.scan.sessions[0].messages[0].content, "legacy msg");
}

#[test]
fn handles_wal_incremental_sync_tombstones_and_corrupt_inventory() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("state.db");
    load_fixture_db(&db_path);
    let conn = Connection::open(&db_path).unwrap();
    conn.execute_batch("PRAGMA journal_mode=WAL;").unwrap();
    conn.execute(
        "INSERT INTO sessions (id, source, started_at, cwd) VALUES ('extra', 'cli', 1797957700.0, '/repo')",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO messages (session_id, role, content, timestamp) VALUES ('extra', 'user', 'wal msg', 1797957701.0)",
        [],
    )
    .unwrap();

    let st = store();
    let first = scan_db_paths(
        std::slice::from_ref(&db_path),
        &AdapterSyncContext::empty_for_test(SOURCE_ID),
        ScanSettings { since_ts: None, include_events: true, force: false },
    );
    assert_eq!(first.scan.sessions.len(), 2);

    let mut existing =
        crate::adapters::test_support::existing_session(SOURCE_ID, "extra", 1_797_957_701_000, 1);
    existing.source_file_path = db_path.to_str().map(str::to_string);
    st.insert_session(&existing).unwrap();
    seed_empty_usage_state(&st, SOURCE_ID, "extra", USAGE_PARSER_VERSION, Some(1_797_957_701_000));
    seed_empty_event_state(&st, SOURCE_ID, "extra", EVENT_PARSER_VERSION, Some(1_797_957_701_000));
    seed_empty_metadata_state(&st, SOURCE_ID, "extra", METADATA_PARSER_VERSION);

    let mut stale =
        crate::adapters::test_support::existing_session(SOURCE_ID, "deleted-id", 1000, 1);
    stale.source_file_path = db_path.to_str().map(str::to_string);
    st.insert_session(&stale).unwrap();

    let ctx = AdapterSyncContext::from_store_for_test(&st, SOURCE_ID).unwrap();
    let second = scan_db_paths(
        std::slice::from_ref(&db_path),
        &ctx,
        ScanSettings { since_ts: None, include_events: true, force: false },
    );
    assert_eq!(second.scan.stats.skipped_sessions, 1);
    match second.reconcile {
        Some(ReconcilePlan::ExactTombstones(ids)) => {
            assert!(ids.contains("deleted-id"));
            assert!(!ids.contains("extra"));
        }
        other => panic!("expected ExactTombstones, got {other:?}"),
    }

    let corrupt_path = dir.path().join("corrupt.db");
    fs::write(&corrupt_path, b"not a sqlite db").unwrap();
    let partial = scan_db_paths(
        &[db_path, corrupt_path],
        &ctx,
        ScanSettings { since_ts: None, include_events: true, force: false },
    );
    assert!(matches!(partial.reconcile, Some(ReconcilePlan::PartialInventory(_))));
}

#[test]
fn parses_v4a_patch_and_error_tool_results() {
    let args = serde_json::json!({
        "patch": "*** Begin Patch\n*** Update File: src/main.rs\n@@\n-a\n+b\n*** End Patch"
    });
    let mut event = crate::adapters::events::tool_call_event(
        crate::adapters::events::EventContext {
            event_seq: 0,
            timestamp: Some(1000),
            source_path: None,
            source_event_id: None,
            message_seq: None,
            parser_version: EVENT_PARSER_VERSION,
        },
        "patch".into(),
        Some(&args),
    );
    events::apply_hermes_tool_evidence(&mut event, Some(&args), Some("/repo"));
    assert_eq!(event.kind, "file_write");
    assert_eq!(event.target.as_deref(), Some("src/main.rs"));
    assert_eq!(event.files.len(), 1);
    assert_eq!(event.files[0].cwd.as_deref(), Some("/repo"));

    let term_args = serde_json::json!({"command": "mv old.txt new.txt", "workdir": "sub"});
    let mut term = crate::adapters::events::tool_call_event(
        crate::adapters::events::EventContext {
            event_seq: 1,
            timestamp: Some(1000),
            source_path: None,
            source_event_id: None,
            message_seq: None,
            parser_version: EVENT_PARSER_VERSION,
        },
        "terminal".into(),
        Some(&term_args),
    );
    events::apply_hermes_tool_evidence(&mut term, Some(&term_args), Some("/repo"));
    assert_eq!(term.kind, "command");
    assert_eq!(term.files[0].path, "old.txt");
    assert_eq!(term.files[0].cwd.as_deref(), Some("/repo/sub"));
    assert_eq!(term.files[1].path, "new.txt");
    assert_eq!(term.files[1].cwd.as_deref(), Some("/repo/sub"));

    assert_eq!(events::tool_result_status(&serde_json::json!({"exit_code": 1})), Some("error"));
    assert_eq!(
        events::tool_result_status(&serde_json::json!({"error": "missing file"})),
        Some("error")
    );
    assert_eq!(events::tool_result_status(&serde_json::json!({"not_found": true})), Some("error"));
    assert_eq!(events::tool_result_status(&serde_json::json!({"exit_code": 0})), Some("success"));
}
