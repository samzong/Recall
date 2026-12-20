use super::*;
use crate::adapters::test_support::{seed_empty_usage_state, store as setup_store};
use crate::types::Session;

fn temp_root(label: &str) -> PathBuf {
    let root = std::env::temp_dir()
        .join(format!("recall-cline-usage-test-{label}-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&root).unwrap();
    root
}

#[test]
fn cline_task_extracts_disjoint_usage_across_all_three_say_kinds_with_fallback_identity() {
    let root = temp_root("disjoint");
    let task_dir = root.join("1765706891317");
    fs::create_dir_all(&task_dir).unwrap();

    let ui_messages = serde_json::json!([
        {"ts": 1000, "type": "say", "say": "task", "text": "fix it"},
        {
            "ts": 2000,
            "type": "say",
            "say": "api_req_started",
            "modelInfo": {"modelId": "claude-sonnet-4-5", "providerId": "anthropic"},
            "text": serde_json::json!({
                "tokensIn": 500,
                "tokensOut": 100,
                "cacheWrites": 200,
                "cacheReads": 900
            }).to_string()
        },
        {
            "ts": 3000,
            "type": "say",
            "say": "deleted_api_reqs",
            "text": serde_json::json!({
                "tokensIn": 50,
                "tokensOut": 25
            }).to_string()
        },
        {
            "ts": 4000,
            "type": "say",
            "say": "subagent_usage",
            "text": serde_json::json!({
                "tokensIn": 80,
                "tokensOut": 40,
                "cacheReads": 120
            }).to_string()
        }
    ]);
    fs::write(task_dir.join("ui_messages.json"), ui_messages.to_string()).unwrap();

    let api_history = serde_json::json!([
        {
            "role": "user",
            "content": [{"type": "text", "text": "<environment_details><model>gpt-5-codex</model></environment_details>"}]
        }
    ]);
    fs::write(task_dir.join("api_conversation_history.json"), api_history.to_string()).unwrap();

    fs::write(
        task_dir.join("task_metadata.json"),
        serde_json::json!({"model_usage": [{"model_id": "meta-model", "model_provider_id": "openrouter"}]}).to_string(),
    )
    .unwrap();

    let sessions = scan_task_dirs(std::slice::from_ref(&root), TaskDialect::Cline).unwrap();
    assert_eq!(sessions.len(), 1);
    let usage = &sessions[0].usage_events;
    assert_eq!(usage.len(), 3);
    assert_eq!(usage[0].model, "claude-sonnet-4-5");
    assert_eq!(usage[0].provider, "anthropic");
    assert_eq!(usage[0].input_tokens, 500);
    assert_eq!(usage[0].output_tokens, 100);
    assert_eq!(usage[0].cache_write_tokens, 200);
    assert_eq!(usage[0].cache_read_tokens, 900);
    assert_eq!(usage[0].message_seq, Some(0));

    assert_eq!(usage[1].model, "gpt-5-codex");
    assert_eq!(usage[1].provider, "openai");
    assert_eq!(usage[1].input_tokens, 50);
    assert_eq!(usage[1].output_tokens, 25);

    assert_eq!(usage[2].model, "gpt-5-codex");
    assert_eq!(usage[2].input_tokens, 80);
    assert_eq!(usage[2].output_tokens, 40);
    assert_eq!(usage[2].cache_read_tokens, 120);

    fs::remove_dir_all(root).unwrap();
}

#[test]
fn cline_task_rejects_malformed_and_zero_usage_rows() {
    let root = temp_root("reject");
    let task_dir = root.join("1765706891318");
    fs::create_dir_all(&task_dir).unwrap();

    let ui_messages = serde_json::json!([
        {
            "ts": 2000,
            "type": "say",
            "say": "api_req_started",
            "text": serde_json::json!({"tokensIn": 1.5, "tokensOut": 10}).to_string()
        },
        {
            "ts": 3000,
            "type": "say",
            "say": "api_req_started",
            "text": serde_json::json!({"tokensIn": -1, "tokensOut": 10}).to_string()
        },
        {
            "ts": 4000,
            "type": "say",
            "say": "api_req_started",
            "text": serde_json::json!({"tokensIn": 0, "tokensOut": 0}).to_string()
        }
    ]);
    fs::write(task_dir.join("ui_messages.json"), ui_messages.to_string()).unwrap();

    let sessions = scan_task_dirs(std::slice::from_ref(&root), TaskDialect::Cline).unwrap();
    assert_eq!(sessions.len(), 1);
    assert!(sessions[0].usage_events.is_empty());

    fs::remove_dir_all(root).unwrap();
}

#[test]
fn cline_task_usage_only_backfills_old_sessions_and_skips_once_seeded() {
    let root = temp_root("backfill");
    let task_dir = root.join("1765706891319");
    fs::create_dir_all(&task_dir).unwrap();
    let ui_path = task_dir.join("ui_messages.json");
    let ui_messages = serde_json::json!([
        {"ts": 1000, "type": "say", "say": "task", "text": "old task"},
        {
            "ts": 2000,
            "type": "say",
            "say": "api_req_started",
            "text": serde_json::json!({"tokensIn": 300, "tokensOut": 45}).to_string()
        }
    ]);
    fs::write(&ui_path, ui_messages.to_string()).unwrap();
    let mtime = file_scan::stat_mtime_ms(&ui_path).unwrap();

    let store = setup_store();
    store
        .insert_session(&Session {
            source: "cline".to_string(),
            source_id: "1765706891319".to_string(),
            updated_at: Some(mtime),
            message_count: 1,
            ..crate::types::test_support::session("internal-cline-old")
        })
        .unwrap();

    let usage_ctx =
        AdapterSyncContext::from_store_for_test(&store, "cline").unwrap().with_usage_only(true);
    let backfill = scan_task_dirs_for_sync(
        std::slice::from_ref(&root),
        &usage_ctx,
        Some(i64::MAX),
        false,
        TaskDialect::Cline,
    )
    .unwrap();
    assert_eq!(backfill.sessions.len(), 1);
    assert_eq!(backfill.sessions[0].usage_events.len(), 1);
    assert_eq!(backfill.sessions[0].usage_events[0].input_tokens, 300);

    seed_empty_usage_state(&store, "cline", "1765706891319", USAGE_PARSER_VERSION, Some(mtime));
    let done_ctx =
        AdapterSyncContext::from_store_for_test(&store, "cline").unwrap().with_usage_only(true);
    let skipped = scan_task_dirs_for_sync(
        std::slice::from_ref(&root),
        &done_ctx,
        None,
        false,
        TaskDialect::Cline,
    )
    .unwrap();
    assert_eq!(skipped.sessions.len(), 0);
    assert_eq!(skipped.stats.skipped_sessions, 1);

    fs::remove_dir_all(root).unwrap();
}
