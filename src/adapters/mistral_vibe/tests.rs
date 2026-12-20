use std::io::Write;

use serde_json::json;
use sha2::{Digest, Sha256};

use super::*;

const ID: &str = "7e6961da-04a2-de6c-1bf9-8ea8cda11377";

fn write_json(path: &Path, value: &Value) -> String {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let body = serde_json::to_vec(value).unwrap();
    let hash = format!("{:x}", Sha256::digest(&body));
    fs::write(path, body).unwrap();
    hash
}

fn unified(root: &Path, compressed: bool) -> PathBuf {
    let fixture: Value =
        serde_json::from_str(include_str!("../../../tests/fixtures/mistral-vibe/unified.json"))
            .unwrap();
    let session = root.join("unified").join(ID);
    write_json(&session.join("meta.json"), &fixture["meta"]);
    let mut state = fixture["snapshot"].clone();
    let entries = state["history"]["entries"].take();
    state["history"]["entries"] = json!([]);
    let chunk = serde_json::to_vec(&entries).unwrap();
    let hash = format!("{:x}", Sha256::digest(&chunk));
    fs::create_dir_all(session.join("chunks")).unwrap();
    if compressed {
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        encoder.write_all(&chunk).unwrap();
        fs::write(
            session.join("chunks").join(format!("{hash}.json.gz")),
            encoder.finish().unwrap(),
        )
        .unwrap();
    } else {
        fs::write(session.join("chunks").join(format!("{hash}.json")), chunk).unwrap();
    }
    let generation = session.join("generations/0000000000000043");
    let projection_hash = write_json(
        &generation.join("projection-state.json"),
        &json!({
            "projection_state_version":1, "session_id":ID, "snapshot_sequence":43, "snapshot":state
        }),
    );
    let manifest = json!({
        "generation":"0000000000000043", "session_id":ID, "snapshot_sequence":43,
        "projection_state":{"path":"projection-state.json","sha256":projection_hash,"chunks":[hash]},
        "recovery_journal_segment":{"first_sequence":44,"path":"journal/0000000000000044.jsonl"}
    });
    let manifest_hash = write_json(&generation.join("manifest.json"), &manifest);
    write_json(
        &session.join("CURRENT"),
        &json!({
            "store_format":"mistral.vibe.unified-session-store/v1", "store_format_minor":10,
            "generation":"0000000000000043", "session_id":ID, "snapshot_sequence":43, "manifest_sha256":manifest_hash
        }),
    );
    fs::create_dir_all(session.join("journal")).unwrap();
    fs::write(session.join("journal/0000000000000044.jsonl"), "").unwrap();
    session
}

fn scan(root: &Path, events: bool) -> SyncScanResult {
    scan_at(root, &AdapterSyncContext::empty_for_test("mistral-vibe"), None, events).unwrap()
}

#[test]
fn real_unified_snapshot_preserves_text_tools_and_observed_totals() {
    for compressed in [false, true] {
        let root = tempfile::tempdir().unwrap();
        unified(root.path(), compressed);
        let result = scan(root.path(), true);
        assert_eq!(result.sessions.len(), 1);
        let raw = &result.sessions[0];
        assert_eq!(raw.source_id, ID);
        assert_eq!(raw.directory.as_deref(), Some("/tmp/recall-vibe-project"));
        assert_eq!(raw.started_at, 1796054280678);
        assert_eq!(raw.messages.len(), 2);
        assert_eq!(raw.messages[1].content, "RECALL_VIBE_ACCEPTED");
        assert_eq!(raw.messages[1].timestamp, Some(1796054292649));
        assert_eq!(raw.events.len(), 6);
        assert_eq!(raw.events[0].kind, "file_read");
        assert_eq!(raw.events[0].files[0].operation, crate::types::FileOperation::Read);
        assert_eq!(raw.events[2].kind, "command");
        assert_eq!(raw.events[2].target.as_deref(), Some("pwd"));
        assert_eq!(raw.events[4].kind, "file_write");
        assert_eq!(raw.events[4].files[0].operation, crate::types::FileOperation::Write);
        assert_eq!(raw.events[4].tool_call_id, raw.events[5].tool_call_id);
        assert_eq!(raw.events[5].status.as_deref(), Some("success"));
        assert_eq!(raw.usage_events.len(), 1);
        assert_eq!(raw.usage_events[0].input_tokens, 25277);
        assert_eq!(raw.usage_events[0].output_tokens, 143);
        assert_eq!(raw.usage_events[0].model, "unknown");
        let without_events = scan(root.path(), false);
        assert!(without_events.sessions[0].events.is_empty());
        assert_eq!(without_events.sessions[0].event_parser_version, None);
    }
}

#[test]
fn journal_replays_edits_removals_and_envelopes_after_the_snapshot() {
    let root = tempfile::tempdir().unwrap();
    let session = unified(root.path(), false);
    let path = session.join("journal/0000000000000044.jsonl");
    let replacement = json!({"type":"message","role":"assistant","id":"last", "content":[{"type":"text","text":"journal response"}],"createdAt":1796054392649_i64});
    for record_type in ["projection_delta", "session_relocated"] {
        let records = [json!({"sequence":44,"type":record_type,"payload":{"delta":[
            {"op":"set_history_entries","entries":[]},
            {"op":"append_entry","entry":replacement},
            {"op":"append_entry","entry":{"id":"deleted"}},
            {"op":"remove_entry","id":"deleted"},
            {"op":"replace_entry","id":"last","entry":replacement},
            {"op":"set_envelope","state":{"history":{"entries":[]},"session":{"id":ID,"updatedAt":1796054392649_i64,"tokenUsage":{"inputTokens":120,"outputTokens":5,"cachedInputTokens":20}}}}
        ]}})];
        fs::write(
            &path,
            records.iter().fold(String::new(), |mut text, v| {
                use std::fmt::Write;
                writeln!(text, "{v}").unwrap();
                text
            }),
        )
        .unwrap();
        let result = scan(root.path(), true);
        let raw = &result.sessions[0];
        assert_eq!(raw.messages.len(), 1);
        assert_eq!(raw.messages[0].content, "journal response");
        assert!(raw.events.is_empty());
        assert_eq!(raw.usage_events[0].input_tokens, 100);
        assert_eq!(raw.usage_events[0].cache_read_tokens, 20);
        assert_eq!(raw.usage_events[0].output_tokens, 5);
    }
    for record_type in ["projection_delta", "session_relocated"] {
        for state in [json!(5), json!({"history":5})] {
            let record = json!({"sequence":44,"type":record_type,"payload":{"delta":[{"op":"set_envelope","state":state}]}});
            fs::write(&path, format!("{record}\n")).unwrap();
            assert!(scan(root.path(), true).sessions.is_empty());
        }
    }
    fs::write(&path, "{\"sequence\":45,\"type\":\"projection_delta\"}\n").unwrap();
    assert!(scan(root.path(), true).sessions.is_empty());
    fs::write(&path, "{\"sequence\":44,\"type\":\"projection_advanced\",\"payload\":{\"snapshot\":{\"history\":{\"entries\":[]}}}}\n").unwrap();
    assert!(scan(root.path(), true).sessions.is_empty());
}

#[test]
fn legacy_jsonl_excludes_tool_payloads_and_injected_messages() {
    let root = tempfile::tempdir().unwrap();
    let session = root.path().join("session_20261130_120000_legacy");
    write_json(
        &session.join("meta.json"),
        &json!({
            "session_id":"legacy-id","start_time":"2026-11-30T12:00:00Z", "end_time":"2026-11-30T12:01:00Z",
            "environment":{"working_directory":"/tmp/vibe-legacy"},"title":"Legacy task",
            "stats":{"session_prompt_tokens":100,"session_completion_tokens":5,"session_cached_tokens":20}
        }),
    );
    let messages = [
        json!({"role":"user","content":"legacy prompt"}),
        json!({"role":"user","content":"injected noise","injected":true}),
        json!({"role":"assistant","content":null,"tool_calls":[{"id":"read","function":{"name":"read_file","arguments":"{\"path\":\"note.txt\"}"}}]}),
        json!({"role":"tool","tool_call_id":"read","content":"private tool text"}),
        json!({"role":"assistant","content":[{"type":"text","text":"legacy answer"},{"type":"image_url","image_url":"skip"}]}),
    ];
    fs::write(
        session.join("messages.jsonl"),
        messages.iter().fold(String::new(), |mut text, v| {
            use std::fmt::Write;
            writeln!(text, "{v}\ninvalid JSON").unwrap();
            text
        }),
    )
    .unwrap();
    let result = scan(root.path(), true);
    let raw = &result.sessions[0];
    assert_eq!(raw.source_id, "legacy-id");
    assert_eq!(raw.custom_title.as_deref(), Some("Legacy task"));
    assert_eq!(raw.messages.len(), 2);
    assert_eq!(raw.messages[1].content, "legacy answer");
    assert_eq!(raw.messages[1].timestamp, None);
    assert_eq!(raw.events.len(), 2);
    assert_eq!(raw.events[0].files[0].path, "note.txt");
    assert_eq!(raw.events[0].tool_call_id, raw.events[1].tool_call_id);
    assert_eq!(raw.usage_events[0].input_tokens, 80);
    assert_eq!(raw.usage_events[0].cache_read_tokens, 20);
}

#[test]
fn incremental_scan_skips_current_state_and_reloads_journal_changes() {
    let root = tempfile::tempdir().unwrap();
    let dir = unified(root.path(), false);
    let first = scan(root.path(), true);
    let raw = &first.sessions[0];
    let mut session = crate::types::test_support::session("vibe-indexed");
    session.source = "mistral-vibe".into();
    session.source_id = raw.source_id.clone();
    session.updated_at = raw.updated_at;
    let store = crate::adapters::test_support::store();
    store.insert_session(&session).unwrap();
    crate::adapters::test_support::seed_empty_usage_state(
        &store,
        "mistral-vibe",
        ID,
        USAGE_PARSER_VERSION,
        raw.updated_at,
    );
    crate::adapters::test_support::seed_empty_event_state(
        &store,
        "mistral-vibe",
        ID,
        EVENT_PARSER_VERSION,
        raw.updated_at,
    );
    let context = AdapterSyncContext::from_store_for_test(&store, "mistral-vibe").unwrap();
    assert_eq!(scan_at(root.path(), &context, None, true).unwrap().stats.skipped_sessions, 1);
    assert_eq!(
        scan_at(root.path(), &context, Some(i64::MAX), true).unwrap().stats.filtered_sessions,
        1
    );
    let restricted = AdapterSyncContext::empty_for_test("mistral-vibe").restricted_to("other");
    assert_eq!(scan_at(root.path(), &restricted, None, true).unwrap().stats.candidates, 0);
    let path = dir.join("journal/0000000000000044.jsonl");
    fs::write(&path, "{\"sequence\":44,\"type\":\"command_reserved\"}\n").unwrap();
    let stamp = std::time::SystemTime::UNIX_EPOCH
        + std::time::Duration::from_millis(u64::try_from(raw.updated_at.unwrap()).unwrap() + 1000);
    fs::File::options().write(true).open(path).unwrap().set_modified(stamp).unwrap();
    assert_eq!(scan_at(root.path(), &context, None, true).unwrap().stats.parsed, 1);
}

#[test]
fn invalid_usage_never_wraps_or_invents_tokens() {
    let path = Path::new("meta.json");
    for value in [
        json!({"inputTokens":-1,"outputTokens":1}),
        json!({"inputTokens":1.5,"outputTokens":1}),
        json!({"inputTokens":9223372036854775808_u64,"outputTokens":1}),
        json!({"inputTokens":i64::MAX,"outputTokens":1}),
        json!({"inputTokens":1,"outputTokens":1,"cachedInputTokens":2}),
        json!({"inputTokens":0,"outputTokens":0}),
        json!({"totalTokens":123}),
    ] {
        assert!(parse::usage(&value, true, 1, path).is_none(), "{value}");
    }
}

#[test]
fn missing_or_corrupt_chunks_do_not_publish_partial_sessions() {
    let root = tempfile::tempdir().unwrap();
    let dir = unified(root.path(), false);
    let chunk = fs::read_dir(dir.join("chunks")).unwrap().next().unwrap().unwrap().path();
    fs::write(&chunk, "[]").unwrap();
    assert!(scan(root.path(), true).sessions.is_empty());
    fs::remove_file(chunk).unwrap();
    assert!(scan(root.path(), true).sessions.is_empty());
}

#[test]
fn legacy_lineage_counts_only_new_tokens_and_tracks_parent_changes() {
    let root = tempfile::tempdir().unwrap();
    for (id, parent, input, output, cache) in
        [("parent", None, 1000, 100, 200), ("child", Some("parent"), 1500, 150, 300)]
    {
        let dir = root.path().join(id);
        write_json(
            &dir.join("meta.json"),
            &json!({
                "session_id":id, "parent_session_id":parent,
                "stats":{"session_prompt_tokens":input,"session_completion_tokens":output,"session_cached_tokens":cache}
            }),
        );
        fs::write(dir.join("messages.jsonl"), "{\"role\":\"user\",\"content\":\"lineage\"}\n")
            .unwrap();
    }
    let first = scan(root.path(), true);
    let child = first.sessions.iter().find(|raw| raw.source_id == "child").unwrap();
    let usage = &child.usage_events[0];
    assert_eq!((usage.input_tokens, usage.cache_read_tokens, usage.output_tokens), (400, 100, 50));
    assert_eq!(
        first
            .sessions
            .iter()
            .flat_map(|raw| &raw.usage_events)
            .map(|usage| usage.input_tokens + usage.cache_read_tokens + usage.output_tokens)
            .sum::<i64>(),
        1650
    );
    let store = crate::adapters::test_support::store();
    for raw in &first.sessions {
        let mut session =
            crate::types::test_support::session(&format!("indexed-{}", raw.source_id));
        session.source = "mistral-vibe".into();
        session.source_id = raw.source_id.clone();
        session.updated_at = raw.updated_at;
        store.insert_session(&session).unwrap();
        crate::adapters::test_support::seed_empty_usage_state(
            &store,
            "mistral-vibe",
            &raw.source_id,
            USAGE_PARSER_VERSION,
            raw.updated_at,
        );
        crate::adapters::test_support::seed_empty_event_state(
            &store,
            "mistral-vibe",
            &raw.source_id,
            EVENT_PARSER_VERSION,
            raw.updated_at,
        );
    }
    let context = AdapterSyncContext::from_store_for_test(&store, "mistral-vibe").unwrap();
    assert_eq!(scan_at(root.path(), &context, None, true).unwrap().stats.skipped_sessions, 2);
    let parent = root.path().join("parent/meta.json");
    let mut meta = storage::read_json(&parent).unwrap();
    meta["stats"]["session_prompt_tokens"] = json!(1100);
    write_json(&parent, &meta);
    let stamp = std::time::SystemTime::UNIX_EPOCH
        + std::time::Duration::from_millis(
            u64::try_from(child.updated_at.unwrap()).unwrap() + 1000,
        );
    fs::File::options().write(true).open(&parent).unwrap().set_modified(stamp).unwrap();
    let updated = scan_at(root.path(), &context, None, true).unwrap();
    let child = updated.sessions.iter().find(|raw| raw.source_id == "child").unwrap();
    assert_eq!(child.usage_events[0].input_tokens, 300);
    meta["stats"]["session_prompt_tokens"] = json!(1600);
    write_json(&parent, &meta);
    let reset = scan(root.path(), true);
    let child = reset.sessions.iter().find(|raw| raw.source_id == "child").unwrap();
    let usage = &child.usage_events[0];
    assert_eq!(
        (usage.input_tokens, usage.cache_read_tokens, usage.output_tokens),
        (1200, 300, 150)
    );
    let child_path = root.path().join("child/meta.json");
    let mut child_meta = storage::read_json(&child_path).unwrap();
    for (input, output, cache) in
        [(300, 30, 60), (1700, 30, 300), (1700, 150, 100), (1700, 150, 800)]
    {
        child_meta["stats"] = json!({
            "session_prompt_tokens":input,"session_completion_tokens":output,"session_cached_tokens":cache
        });
        write_json(&child_path, &child_meta);
        let reset = scan(root.path(), true);
        let child = reset.sessions.iter().find(|raw| raw.source_id == "child").unwrap();
        let usage = &child.usage_events[0];
        assert_eq!(
            (usage.input_tokens, usage.cache_read_tokens, usage.output_tokens),
            (input - cache, cache, output)
        );
    }
    meta["stats"]["session_prompt_tokens"] = json!("invalid");
    write_json(&parent, &meta);
    let invalid = scan(root.path(), true);
    let child = invalid.sessions.iter().find(|raw| raw.source_id == "child").unwrap();
    assert!(child.usage_events.is_empty());
}
