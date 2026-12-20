use serde_json::json;

use super::*;

fn write_json(path: &Path, value: &Value) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, serde_json::to_vec(value).unwrap()).unwrap();
}

#[test]
fn legacy_child_preserves_usage_when_parent_lacks_stats() {
    let root = tempfile::tempdir().unwrap();
    let parent_dir = root.path().join("parent");
    write_json(&parent_dir.join("meta.json"), &json!({ "session_id": "parent" }));
    fs::write(parent_dir.join("messages.jsonl"), "{\"role\":\"user\",\"content\":\"p\"}\n")
        .unwrap();
    let child_dir = root.path().join("child");
    write_json(
        &child_dir.join("meta.json"),
        &json!({
            "session_id": "child",
            "parent_session_id": "parent",
            "stats": {
                "session_prompt_tokens": 1500,
                "session_completion_tokens": 150,
                "session_cached_tokens": 300
            }
        }),
    );
    fs::write(child_dir.join("messages.jsonl"), "{\"role\":\"user\",\"content\":\"c\"}\n").unwrap();
    let result =
        scan_at(root.path(), &AdapterSyncContext::empty_for_test("mistral-vibe"), None, true)
            .unwrap();
    let child = result.sessions.iter().find(|raw| raw.source_id == "child").unwrap();
    assert_eq!(child.usage_events.len(), 1);
    assert_eq!(
        (
            child.usage_events[0].input_tokens,
            child.usage_events[0].cache_read_tokens,
            child.usage_events[0].output_tokens
        ),
        (1200, 300, 150)
    );
    write_json(
        &child_dir.join("meta.json"),
        &json!({
            "session_id": "child",
            "parent_session_id": "parent",
            "stats": {
                "session_prompt_tokens": -1,
                "session_completion_tokens": 150
            }
        }),
    );
    let invalid =
        scan_at(root.path(), &AdapterSyncContext::empty_for_test("mistral-vibe"), None, true)
            .unwrap();
    let invalid_child = invalid.sessions.iter().find(|raw| raw.source_id == "child").unwrap();
    assert!(invalid_child.usage_events.is_empty());
}

#[test]
fn late_parent_discovery_recomputes_legacy_child_usage() {
    let root = tempfile::tempdir().unwrap();
    let child_dir = root.path().join("child");
    write_json(
        &child_dir.join("meta.json"),
        &json!({
            "session_id": "child",
            "parent_session_id": "parent",
            "stats": {
                "session_prompt_tokens": 1500,
                "session_completion_tokens": 150,
                "session_cached_tokens": 300
            }
        }),
    );
    fs::write(child_dir.join("messages.jsonl"), "{\"role\":\"user\",\"content\":\"c\"}\n").unwrap();
    let first =
        scan_at(root.path(), &AdapterSyncContext::empty_for_test("mistral-vibe"), None, true)
            .unwrap();
    let child = first.sessions.iter().find(|raw| raw.source_id == "child").unwrap();
    assert_eq!(child.usage_events[0].input_tokens, 1200);
    let store = crate::adapters::test_support::store();
    let mut session = crate::types::test_support::session("indexed-child");
    session.source = "mistral-vibe".into();
    session.source_id = "child".into();
    session.updated_at = child.updated_at;
    store.insert_session(&session).unwrap();
    crate::adapters::test_support::seed_empty_usage_state(
        &store,
        "mistral-vibe",
        "child",
        USAGE_PARSER_VERSION,
        child.updated_at,
    );
    crate::adapters::test_support::seed_empty_event_state(
        &store,
        "mistral-vibe",
        "child",
        EVENT_PARSER_VERSION,
        child.updated_at,
    );
    let parent_dir = root.path().join("parent");
    write_json(
        &parent_dir.join("meta.json"),
        &json!({
            "session_id": "parent",
            "stats": {
                "session_prompt_tokens": 1000,
                "session_completion_tokens": 100,
                "session_cached_tokens": 200
            }
        }),
    );
    fs::write(parent_dir.join("messages.jsonl"), "{\"role\":\"user\",\"content\":\"p\"}\n")
        .unwrap();
    let older = std::time::SystemTime::UNIX_EPOCH
        + std::time::Duration::from_millis(
            u64::try_from(child.updated_at.unwrap().saturating_sub(1000)).unwrap(),
        );
    for name in ["meta.json", "messages.jsonl"] {
        fs::File::options()
            .write(true)
            .open(parent_dir.join(name))
            .unwrap()
            .set_modified(older)
            .unwrap();
    }
    let context = AdapterSyncContext::from_store_for_test(&store, "mistral-vibe").unwrap();
    let second = scan_at(root.path(), &context, None, true).unwrap();
    let updated_child = second.sessions.iter().find(|raw| raw.source_id == "child").unwrap();
    assert!(updated_child.refresh_session_metadata);
    assert_eq!(
        (
            updated_child.usage_events[0].input_tokens,
            updated_child.usage_events[0].cache_read_tokens,
            updated_child.usage_events[0].output_tokens
        ),
        (400, 100, 50)
    );
}
