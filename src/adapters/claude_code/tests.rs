use super::*;
use crate::adapters::test_support::{
    seed_empty_event_state, seed_empty_metadata_state, seed_empty_usage_state, store as setup_store,
};
use crate::types::Session;
use std::io::Write;

fn temp_claude_root(label: &str) -> PathBuf {
    let root =
        std::env::temp_dir().join(format!("recall-cc-test-{}-{}", label, uuid::Uuid::new_v4()));
    fs::create_dir_all(&root).unwrap();
    root
}

fn write_user_jsonl(project_dir: &Path, session_id: &str, text: &str) -> PathBuf {
    fs::create_dir_all(project_dir).unwrap();
    let path = project_dir.join(format!("{session_id}.jsonl"));
    let line = serde_json::json!({
        "type": "user",
        "message": {"content": text},
        "timestamp": "2026-04-13T10:00:00Z"
    });
    let mut f = fs::File::create(&path).unwrap();
    writeln!(f, "{line}").unwrap();
    path
}

fn write_usage_jsonl(project_dir: &Path, session_id: &str) -> PathBuf {
    fs::create_dir_all(project_dir).unwrap();
    let path = project_dir.join(format!("{session_id}.jsonl"));
    let first = serde_json::json!({
        "type": "assistant",
        "requestId": "req-1",
        "timestamp": "2026-04-13T10:00:00Z",
        "message": {
            "id": "msg-1",
            "model": "claude-sonnet-4-5",
            "content": [{"type": "text", "text": "partial"}],
            "usage": {
                "input_tokens": 100,
                "output_tokens": 20,
                "cache_read_input_tokens": 50,
                "cache_creation_input_tokens": 5
            }
        }
    });
    let second = serde_json::json!({
        "type": "assistant",
        "requestId": "req-1",
        "timestamp": "2026-04-13T10:00:02Z",
        "message": {
            "id": "msg-1",
            "model": "claude-sonnet-4-5",
            "content": [{"type": "text", "text": "complete"}],
            "usage": {
                "input_tokens": 100,
                "output_tokens": 30,
                "cache_read_input_tokens": 50,
                "cache_creation_input_tokens": 5
            }
        }
    });
    let mut f = fs::File::create(&path).unwrap();
    writeln!(f, "{first}").unwrap();
    writeln!(f, "{second}").unwrap();
    path
}

fn write_usage_only_jsonl(project_dir: &Path, session_id: &str) -> PathBuf {
    fs::create_dir_all(project_dir).unwrap();
    let path = project_dir.join(format!("{session_id}.jsonl"));
    let line = serde_json::json!({
        "type": "assistant",
        "requestId": "req-usage-only",
        "timestamp": "2026-04-13T10:00:00Z",
        "message": {
            "id": "msg-usage-only",
            "model": "claude-opus-4-7",
            "content": [],
            "usage": {
                "input_tokens": 10,
                "output_tokens": 20,
                "cache_read_input_tokens": 30,
                "cache_creation_input_tokens": 40
            }
        }
    });
    let mut f = fs::File::create(&path).unwrap();
    writeln!(f, "{line}").unwrap();
    path
}

fn make_existing_session(source_id: &str, updated_at: i64, message_count: u32) -> Session {
    Session {
        source: "claude-code".to_string(),
        source_id: source_id.to_string(),
        title: "existing".to_string(),
        updated_at: Some(updated_at),
        message_count,
        ..crate::types::test_support::session(&format!("internal-{source_id}"))
    }
}

mod events;

mod metadata;

mod backfill;

mod discovery;

mod topology;

mod subagents;
