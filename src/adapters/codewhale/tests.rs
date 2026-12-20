use super::*;
use crate::adapters::RawSession;
use crate::types::{FileOperation, Role};
use serde_json::{Value, json};

const ID: &str = "d2002750-ef09-4f7b-97ae-e3d6f467792c";
const SESSION: &str = include_str!("../../../tests/fixtures/codewhale/session.json");

fn parse_value(value: &Value) -> RawSession {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join(format!("{ID}.json"));
    fs::write(&path, serde_json::to_vec(value).unwrap()).unwrap();
    parse::session(
        &FileScanEntry { session_id: ID.into(), stat_target: path, directory: None },
        42,
        true,
    )
    .unwrap()
    .unwrap()
}

#[test]
fn recorded_session_preserves_transcript_tools_and_disjoint_usage() {
    let value: Value = serde_json::from_str(SESSION).unwrap();
    let raw = parse_value(&value);
    assert_eq!(raw.directory.as_deref(), Some("/tmp/codewhale-acceptance"));
    assert_eq!(raw.messages.len(), 4);
    assert_eq!(raw.messages[0].role, Role::User);
    assert!(raw.messages.last().unwrap().content.contains("CODEWHALE_ACCEPTANCE_COMPLETE"));
    assert!(
        raw.messages
            .iter()
            .all(|message| message.timestamp.is_some() && !message.content.contains("<turn_meta>"))
    );
    assert_eq!(raw.events.len(), 6);
    let calls: Vec<_> = raw.events.iter().filter(|event| event.actor == "assistant").collect();
    assert_eq!(
        calls.iter().map(|event| event.name.as_deref().unwrap()).collect::<Vec<_>>(),
        ["read", "bash", "edit"]
    );
    assert_eq!(calls[0].files[0].operation, FileOperation::Read);
    assert_eq!(calls[2].files[0].operation, FileOperation::Write);
    assert_eq!(calls[2].files[0].cwd.as_deref(), Some("/tmp/codewhale-acceptance"));
    for result in raw.events.iter().filter(|event| event.kind == "tool_result") {
        let call = calls.iter().find(|call| call.tool_call_id == result.tool_call_id).unwrap();
        assert_eq!(call.name, result.name);
        assert_eq!(result.status.as_deref(), Some("success"));
    }
    let totals = raw.usage_events.iter().fold([0; 5], |mut totals, event| {
        for (total, count) in totals.iter_mut().zip([
            event.input_tokens,
            event.output_tokens,
            event.cache_read_tokens,
            event.cache_write_tokens,
            event.reasoning_tokens,
        ]) {
            *total += count;
        }
        totals
    });
    assert_eq!(totals, [16, 355, 17131, 8887, 0]);
    assert_eq!(raw.usage_events.len(), 3);
    assert!(
        raw.usage_events.iter().all(
            |event| event.provider == "anthropic" && event.model == "claude-haiku-4-5-20251001"
        )
    );
}

#[test]
fn journal_selects_active_branch_and_legacy_projection_preserves_user_text() {
    let mut value: Value = serde_json::from_str(SESSION).unwrap();
    value["journal"]["entries"].as_array_mut().unwrap().push(json!({"id":"inactive", "kind":"message", "message":{"role":"assistant","content":[{"type":"text","text":"INACTIVE_BRANCH"}]}}));
    value["messages"] = json!([{"role":"assistant","content":"STALE_PROJECTION"}]);
    let raw = parse_value(&value);
    assert_eq!(raw.messages.len(), 4);
    assert!(!raw.messages.iter().any(|message| message.content.contains("INACTIVE_BRANCH")
        || message.content.contains("STALE_PROJECTION")));
    value.as_object_mut().unwrap().remove("journal");
    value["messages"] = json!([
        {"role":"user","content":[{"type":"text","text":"<turn_meta>Input provenance: runtime (non-authoritative)</turn_meta>"}]},
        {"role":"assistant","content":[{"type":"thinking","thinking":"PRIVATE_THOUGHT"},{"type":"text","text":"legacy answer"}]}
    ]);
    let raw = parse_value(&value);
    assert_eq!(raw.messages.len(), 2);
    assert!(raw.messages[0].content.starts_with("<turn_meta>"));
    assert_eq!(raw.messages[1].content, "legacy answer");
}

#[test]
fn invalid_usage_is_not_estimated_and_primary_session_wins_legacy_duplicate() {
    let mut value: Value = serde_json::from_str(SESSION).unwrap();
    let records = value["metadata"]["cost"]["accounted_usage_sources"].as_object_mut().unwrap();
    for (record, input) in
        records.values_mut().zip([json!(0), json!(9223372036854775808u64), json!(1.5)])
    {
        record["record"]["usage"]["usage"] = json!({"input_tokens":input, "output_tokens":0});
    }
    assert!(parse_value(&value).usage_events.is_empty());
    let root = tempfile::tempdir().unwrap();
    let primary = root.path().join(".codewhale/sessions");
    let legacy = root.path().join(".deepseek/sessions");
    fs::create_dir_all(&primary).unwrap();
    fs::create_dir_all(&legacy).unwrap();
    fs::write(primary.join(format!("{ID}.json")), SESSION).unwrap();
    fs::write(legacy.join(format!("{ID}.json")), "broken duplicate").unwrap();
    fs::write(legacy.join("legacy-only.json"), "{}").unwrap();
    fs::write(primary.join("session_boot_owners.json"), "{}").unwrap();
    let entries = collect_entries(&[primary.clone(), legacy]).unwrap();
    assert_eq!(entries.len(), 2);
    assert_eq!(
        entries.iter().find(|entry| entry.session_id == ID).unwrap().stat_target.parent(),
        Some(primary.as_path())
    );
}
