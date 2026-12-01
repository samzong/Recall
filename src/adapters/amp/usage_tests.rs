use super::*;
use crate::adapters::test_support::{
    seed_empty_event_state, seed_empty_metadata_state, seed_empty_usage_state, store as setup_store,
};
use crate::types::Session;

#[test]
fn amp_reconciles_ledger_and_message_usage_without_double_counting() {
    let root = tempfile::tempdir().unwrap();
    let thread_path = root.path().join("T-reconcile.json");
    fs::write(
        &thread_path,
        serde_json::json!({
            "id": "T-reconcile",
            "created": 1000,
            "messages": [
                {"role": "user", "messageId": 1, "content": [{"type": "text", "text": "go"}], "created": 1000},
                {
                    "role": "assistant",
                    "messageId": 2,
                    "created": 2000,
                    "content": [{"type": "text", "text": "done"}],
                    "usage": {
                        "model": "claude-sonnet-4-5",
                        "inputTokens": 400,
                        "outputTokens": 120,
                        "cacheReadInputTokens": 800,
                        "cacheCreationInputTokens": 100,
                        "reasoningTokens": 35
                    }
                },
                {
                    "role": "assistant",
                    "messageId": 3,
                    "created": 3000,
                    "content": [{"type": "text", "text": "more"}],
                    "usage": {
                        "model": "gpt-5",
                        "inputTokens": 250,
                        "outputTokens": 60
                    }
                }
            ],
            "usageLedger": {
                "events": [
                    {
                        "id": "led-1",
                        "toMessageId": 2,
                        "model": "claude-sonnet-4-5",
                        "timestamp": 2000,
                        "tokens": {
                            "input": 400,
                            "output": 120,
                            "cacheReadInputTokens": 800,
                            "cacheCreationInputTokens": 100
                        }
                    },
                    {
                        "id": "led-2",
                        "model": "gpt-5",
                        "timestamp": 3000,
                        "tokens": {
                            "input": 250,
                            "output": 60
                        }
                    },
                    {
                        "id": "led-bg",
                        "model": "claude-haiku-4-5",
                        "timestamp": 3500,
                        "tokens": {
                            "input": 70,
                            "output": 15,
                            "cacheReadInputTokens": 20
                        }
                    }
                ]
            }
        })
        .to_string(),
    )
    .unwrap();

    let scan = scan_threads(&[root.path().to_path_buf()], None, None).unwrap();
    assert_eq!(scan.sessions.len(), 1);
    let usage = &scan.sessions[0].usage_events;
    assert_eq!(usage.len(), 3);
    assert_eq!(usage[0].input_tokens, 400);
    assert_eq!(usage[0].output_tokens, 120);
    assert_eq!(usage[0].cache_read_tokens, 800);
    assert_eq!(usage[0].cache_write_tokens, 100);
    assert_eq!(usage[0].reasoning_tokens, 35);
    assert_eq!(usage[0].provider, "anthropic");
    assert_eq!(usage[0].message_seq, Some(1));

    assert_eq!(usage[1].input_tokens, 250);
    assert_eq!(usage[1].output_tokens, 60);
    assert_eq!(usage[1].provider, "openai");
    assert_eq!(usage[1].message_seq, Some(2));

    assert_eq!(usage[2].input_tokens, 70);
    assert_eq!(usage[2].output_tokens, 15);
    assert_eq!(usage[2].cache_read_tokens, 20);
    assert_eq!(usage[2].provider, "anthropic");
    assert_eq!(scan.sessions[0].updated_at, Some(3500));
}

#[test]
fn amp_rejects_malformed_usage_and_backfills_on_usage_only() {
    let root = tempfile::tempdir().unwrap();
    let invalid_path = root.path().join("T-invalid.json");
    fs::write(
        &invalid_path,
        serde_json::json!({
            "id": "T-invalid",
            "created": 1000,
            "messages": [
                {
                    "role": "assistant",
                    "messageId": 1,
                    "created": 1000,
                    "content": [{"type": "text", "text": "bad"}],
                    "usage": {"inputTokens": 1.5, "outputTokens": 10}
                }
            ],
            "usageLedger": {
                "events": [
                    {"id": "bad", "tokens": {"input": -1, "output": 5}}
                ]
            }
        })
        .to_string(),
    )
    .unwrap();
    let valid_path = root.path().join("T-backfill.json");
    fs::write(
        &valid_path,
        serde_json::json!({
            "id": "T-backfill",
            "created": 1000,
            "messages": [
                {
                    "role": "assistant",
                    "messageId": 1,
                    "created": 1000,
                    "content": [{"type": "text", "text": "ok"}],
                    "usage": {"model": "gemini-2.5-pro", "inputTokens": 300, "outputTokens": 50}
                }
            ]
        })
        .to_string(),
    )
    .unwrap();
    let valid_mtime = file_scan::stat_mtime_ms(&valid_path).unwrap();

    let scan = scan_threads(&[root.path().to_path_buf()], None, None).unwrap();
    let invalid = scan.sessions.iter().find(|s| s.source_id == "T-invalid").unwrap();
    assert!(invalid.usage_events.is_empty());

    let store = setup_store();
    for raw in &scan.sessions {
        store
            .insert_session(&Session {
                source: SOURCE.into(),
                source_id: raw.source_id.clone(),
                updated_at: raw.updated_at,
                source_file_path: raw.source_file_path.clone(),
                ..crate::types::test_support::session(&raw.source_id)
            })
            .unwrap();
    }

    let usage_ctx =
        AdapterSyncContext::from_store_for_test(&store, SOURCE).unwrap().with_usage_only(true);
    let backfill = scan_threads(
        &[root.path().to_path_buf()],
        if usage_ctx.is_usage_only() { None } else { Some(i64::MAX) },
        Some(&usage_ctx),
    )
    .unwrap();
    let bf = backfill.sessions.iter().find(|s| s.source_id == "T-backfill").unwrap();
    assert_eq!(bf.usage_events.len(), 1);
    assert_eq!(bf.usage_events[0].provider, "google");

    for (id, path) in [("T-backfill", &valid_path), ("T-invalid", &invalid_path)] {
        let mtime = file_scan::stat_mtime_ms(path);
        seed_empty_event_state(&store, SOURCE, id, EVENT_PARSER_VERSION, mtime);
        seed_empty_metadata_state(&store, SOURCE, id, METADATA_PARSER_VERSION);
        seed_empty_usage_state(&store, SOURCE, id, usage::USAGE_PARSER_VERSION, mtime);
    }
    let _ = valid_mtime;
    let done_ctx =
        AdapterSyncContext::from_store_for_test(&store, SOURCE).unwrap().with_usage_only(true);
    let skipped = scan_threads(&[root.path().to_path_buf()], None, Some(&done_ctx)).unwrap();
    assert_eq!(skipped.sessions.len(), 0);
    assert_eq!(skipped.stats.skipped_sessions, 2);
}
