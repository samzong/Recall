use serde_json::{Value, json};

use super::fixtures::{export_to_string, parse_ndjson, validate_atif_document};
use crate::adapters::{RawMessage, RawSession};
use crate::db::store::Store;
use crate::export::{ExportFormat, ExportTransform};
use crate::sync::persist_raw_session_for_conformance;
use crate::types::{ParentLink, ParentRelation, RawSessionEvent, Role, ThreadRole};

#[test]
fn atif_v2_exports_and_roundtrips_all_five_v44_semantic_items() {
    let secret = format!("{}{}", "ghp_", "Z".repeat(36));
    let mut store = Store::open_in_memory().unwrap();

    let parent_raw = RawSession::search_only(
        "parent-v44",
        Some("/work/acme/api".into()),
        1_760_400_000_000,
        Some(1_760_400_005_000),
        None,
        vec![
            RawMessage::new(Role::User, "Spawn a worker", Some(1_760_400_000_000)),
            RawMessage::new(Role::Assistant, "Launching worker.", Some(1_760_400_002_000)),
        ],
    )
    .with_events(
        vec![RawSessionEvent {
            event_seq: 0,
            timestamp: Some(1_760_400_001_000),
            kind: "subagent".into(),
            actor: "assistant".into(),
            name: Some("Agent".into()),
            status: Some("ok".into()),
            message_seq: Some(1),
            tool_call_id: Some("call-spawn-1".into()),
            attrs_json: Some(json!({"prompt": "Run diagnostics"}).to_string()),
            parser_version: 1,
            ..Default::default()
        }],
        1,
    );
    store = persist_raw_session_for_conformance(store, "codex", parent_raw).unwrap();

    let mut child_raw = RawSession::search_only(
        "child-v44",
        Some("/work/acme/api".into()),
        1_760_400_010_000,
        Some(1_760_400_030_000),
        None,
        vec![
            RawMessage::new(
                Role::User,
                format!("Inspect /work/acme/api/src/main.rs with {secret}"),
                Some(1_760_400_010_000),
            )
            .with_truncation(Some(12_345)),
            RawMessage::new(Role::Assistant, "Running checks now.", Some(1_760_400_015_000))
                .with_turn_meta(Some("resp_turn_01".into()), Some("gpt-5.4".into())),
            RawMessage::new(
                Role::Assistant,
                "Compacted summary of earlier diagnostic steps.",
                Some(1_760_400_025_000),
            )
            .with_turn_meta(Some("resp_turn_02".into()), Some("gpt-5.4".into()))
            .with_compaction(),
        ],
    )
    .with_events(
        vec![
            RawSessionEvent {
                event_seq: 0,
                timestamp: Some(1_760_400_012_000),
                kind: "command".into(),
                actor: "assistant".into(),
                name: Some("Bash".into()),
                status: Some("error".into()),
                target: Some("cargo test".into()),
                message_seq: Some(1),
                tool_call_id: Some("call-cmd-1".into()),
                attrs_json: Some(json!({"command": "cargo test"}).to_string()),
                parser_version: 1,
                ..Default::default()
            }
            .with_timing(Some(1_760_400_011_500), None)
            .with_truncation(Some(8_192)),
            RawSessionEvent {
                event_seq: 1,
                timestamp: Some(1_760_400_014_000),
                kind: "tool_result".into(),
                actor: "tool".into(),
                name: Some("Bash".into()),
                status: Some("error".into()),
                message_seq: Some(1),
                summary: Some(format!("failed at /work/acme/api with {secret}")),
                tool_call_id: Some("call-cmd-1".into()),
                parser_version: 1,
                ..Default::default()
            }
            .with_exit_code(Some(2))
            .with_timing(None, Some(1_760_400_014_500))
            .with_error_message(Some(format!(
                "test failure in /work/acme/api using token {secret}"
            )))
            .with_truncation(Some(99_999)),
            RawSessionEvent {
                event_seq: 2,
                timestamp: Some(1_760_400_016_000),
                kind: "command".into(),
                actor: "assistant".into(),
                name: Some("Bash".into()),
                status: Some("ok".into()),
                target: Some("true".into()),
                message_seq: Some(1),
                tool_call_id: Some("call-cmd-overflow".into()),
                attrs_json: Some(json!({"command": "true"}).to_string()),
                parser_version: 1,
                ..Default::default()
            }
            .with_exit_code(Some(i64::from(i32::MAX) + 5)),
            RawSessionEvent {
                event_seq: 3,
                timestamp: Some(1_760_400_020_000),
                kind: "compaction".into(),
                actor: "system".into(),
                summary: Some("Compacted 40 steps before retry.".into()),
                attrs_json: Some(
                    json!({
                        "trigger": "limit",
                        "boundary": "replace",
                        "tokens_before": 120_000,
                        "tokens_after": 8_500
                    })
                    .to_string(),
                ),
                parser_version: 1,
                ..Default::default()
            }
            .with_truncation(Some(4_096)),
        ],
        1,
    );
    child_raw.thread_role = Some(ThreadRole::Subagent);
    child_raw.parent_links = vec![
        ParentLink::new(ParentRelation::Spawn, "codex", "parent-v44")
            .with_parent_action_id(Some("call-spawn-1".into())),
    ];
    child_raw.metadata_parser_version = Some(1);
    store = persist_raw_session_for_conformance(store, "codex", child_raw).unwrap();

    let mut dangling_child_raw = RawSession::search_only(
        "child-v44-dangling-action",
        Some("/work/acme/api".into()),
        1_760_400_040_000,
        Some(1_760_400_045_000),
        None,
        vec![RawMessage::new(Role::User, "Dangling parent action", Some(1_760_400_040_000))],
    );
    dangling_child_raw.thread_role = Some(ThreadRole::Subagent);
    dangling_child_raw.parent_links = vec![
        ParentLink::new(ParentRelation::Spawn, "codex", "parent-v44")
            .with_parent_action_id(Some("nonexistent-action-id".into())),
    ];
    dangling_child_raw.metadata_parser_version = Some(1);
    store = persist_raw_session_for_conformance(store, "codex", dangling_child_raw).unwrap();

    let raw_atif =
        export_to_string(&store, ExportFormat::AtifV2, Some("codex"), false, Default::default())
            .unwrap();
    validate_atif_document(&raw_atif);

    let shaped_atif = export_to_string(
        &store,
        ExportFormat::AtifV2,
        Some("codex"),
        false,
        ExportTransform { redact_secrets: true, strip_host_paths: true, ..Default::default() },
    )
    .unwrap();
    validate_atif_document(&shaped_atif);
    assert!(!shaped_atif.contains(&secret));
    assert!(!shaped_atif.contains("/work/acme/api"));

    let shaped_records = parse_ndjson(&shaped_atif);
    let parent_traj = shaped_records
        .iter()
        .find(|r| {
            r["type"] == "trajectory"
                && r["trajectory"]["extensions"]["io.github.recall-org.recall"]["source_id"]
                    == "parent-v44"
        })
        .unwrap();
    let child_traj = shaped_records
        .iter()
        .find(|r| {
            r["type"] == "trajectory"
                && r["trajectory"]["extensions"]["io.github.recall-org.recall"]["source_id"]
                    == "child-v44"
        })
        .unwrap();
    let child_tid = child_traj["trajectory_id"].as_str().unwrap();
    assert_eq!(child_traj["trajectory"]["parent_trajectory_id"], parent_traj["trajectory_id"]);
    assert_eq!(child_traj["trajectory"]["parent_reason"], "subagent");
    assert_eq!(child_traj["trajectory"]["parent_action_id"], "call-spawn-1");
    assert_eq!(child_traj["trajectory"]["agent"]["model"]["name"], "gpt-5.4");

    let dangling_traj = shaped_records
        .iter()
        .find(|r| {
            r["type"] == "trajectory"
                && r["trajectory"]["extensions"]["io.github.recall-org.recall"]["source_id"]
                    == "child-v44-dangling-action"
        })
        .unwrap();
    assert_eq!(dangling_traj["trajectory"]["parent_trajectory_id"], parent_traj["trajectory_id"]);
    assert!(dangling_traj["trajectory"].get("parent_action_id").is_none());
    let dangling_sess = shaped_records
        .iter()
        .find(|r| {
            r["type"] == "session"
                && r["session"]["extensions"]["io.github.recall-org.recall"]["source_id"]
                    == "child-v44-dangling-action"
        })
        .unwrap();
    assert_eq!(
        dangling_sess["session"]["extensions"]["io.github.recall-org.recall"]["parents"][0]["parent_action_id"],
        "nonexistent-action-id"
    );

    let child_steps: Vec<&Value> = shaped_records
        .iter()
        .filter(|r| r["type"] == "step" && r["trajectory_id"] == child_tid)
        .collect();
    assert_eq!(child_steps.len(), 4);

    let user_text_mods = &child_steps[0]["step"]["content"][0]["modified_fields"]["text"];
    assert_eq!(user_text_mods["truncation"]["original_bytes"], 12_345);
    assert!(!user_text_mods["redactions"].as_array().unwrap().is_empty());

    let agent_step = &child_steps[1]["step"];
    assert_eq!(agent_step["model"]["name"], "gpt-5.4");
    assert_eq!(agent_step["metrics"]["response_id"], "resp_turn_01");
    assert_eq!(
        agent_step["extensions"]["io.github.recall-org.recall"]["response_id"],
        "resp_turn_01"
    );
    let cmd_action = &agent_step["actions"][0];
    assert_eq!(cmd_action["canonical"]["shell_command"]["exit_code"], 2);
    assert_eq!(cmd_action["start_time"], "2025-10-14T00:00:11.5Z");
    assert_eq!(cmd_action["end_time"], "2025-10-14T00:00:14.5Z");
    assert_eq!(cmd_action["errored"], true);
    let err_msg = cmd_action["error"]["message"].as_str().unwrap();
    assert!(!err_msg.contains(&secret));
    assert!(!err_msg.contains("/work/acme/api"));
    assert_eq!(cmd_action["modified_fields"]["arguments"]["truncation"]["original_bytes"], 8_192);
    assert_eq!(cmd_action["modified_fields"]["output"]["truncation"]["original_bytes"], 99_999);
    assert!(!cmd_action["modified_fields"]["output"]["redactions"].as_array().unwrap().is_empty());
    assert!(!cmd_action["modified_fields"]["error"]["redactions"].as_array().unwrap().is_empty());
    let overflow_action = &agent_step["actions"][1];
    assert!(overflow_action["canonical"]["shell_command"].get("exit_code").is_none());

    let sys_compaction_step = &child_steps[2]["step"];
    assert_eq!(sys_compaction_step["source"], "system");
    assert_eq!(sys_compaction_step["compaction"]["trigger"], "limit");
    assert_eq!(sys_compaction_step["compaction"]["boundary"], "replace");
    assert_eq!(sys_compaction_step["compaction"]["tokens_before"], 120_000);
    assert_eq!(sys_compaction_step["compaction"]["tokens_after"], 8_500);
    assert_eq!(
        sys_compaction_step["modified_fields"]["compaction"]["truncation"]["original_bytes"],
        4_096
    );
    assert!(sys_compaction_step.get("actions").is_none());

    let msg_compaction_step = &child_steps[3]["step"];
    assert_eq!(msg_compaction_step["source"], "agent");
    assert_eq!(msg_compaction_step["metrics"]["response_id"], "resp_turn_02");
    assert_eq!(
        msg_compaction_step["compaction"]["summary"],
        "Compacted summary of earlier diagnostic steps."
    );

    let reimported = Store::open_in_memory().unwrap();
    let import_summary =
        crate::import::import_jsonl(&reimported, false, raw_atif.as_bytes()).unwrap();
    assert_eq!(import_summary.imported, 3);

    let imported_child =
        reimported.get_session_by_source_id("codex", "child-v44").unwrap().unwrap();
    let imported_topology = reimported.session_topology(&imported_child.id).unwrap();
    assert_eq!(imported_topology.parents[0].parent_action_id.as_deref(), Some("call-spawn-1"));
    let imported_messages = reimported.get_messages(&imported_child.id).unwrap();
    assert_eq!(imported_messages.len(), 3);
    assert!(imported_messages[0].truncated);
    assert_eq!(imported_messages[0].original_bytes, Some(12_345));
    assert_eq!(imported_messages[1].response_id.as_deref(), Some("resp_turn_01"));
    assert_eq!(imported_messages[1].model.as_deref(), Some("gpt-5.4"));
    assert!(imported_messages[2].is_compaction);
    assert_eq!(imported_messages[2].response_id.as_deref(), Some("resp_turn_02"));

    let imported_events = reimported.list_session_events_for_session(&imported_child.id).unwrap();
    let imported_cmd =
        imported_events.iter().find(|e| e.tool_call_id.as_deref() == Some("call-cmd-1")).unwrap();
    assert_eq!(imported_cmd.exit_code, Some(2));
    assert_eq!(imported_cmd.started_at, Some(1_760_400_011_500));
    assert_eq!(imported_cmd.ended_at, Some(1_760_400_014_500));
    assert!(imported_cmd.error_message.as_deref().is_some_and(|m| m.contains("test failure")));
    assert!(imported_cmd.truncated);
    assert_eq!(imported_cmd.original_bytes, Some(99_999));
    let imported_compaction = imported_events.iter().find(|e| e.kind == "compaction").unwrap();
    assert_eq!(imported_compaction.summary.as_deref(), Some("Compacted 40 steps before retry."));
    assert!(imported_compaction.truncated);
    assert_eq!(imported_compaction.original_bytes, Some(4_096));

    let reexported_atif = export_to_string(
        &reimported,
        ExportFormat::AtifV2,
        Some("codex"),
        false,
        Default::default(),
    )
    .unwrap();
    validate_atif_document(&reexported_atif);
    let reexported_records = parse_ndjson(&reexported_atif);
    let rt_child_traj = reexported_records
        .iter()
        .find(|r| {
            r["type"] == "trajectory"
                && r["trajectory"]["extensions"]["io.github.recall-org.recall"]["source_id"]
                    == "child-v44"
        })
        .unwrap();
    assert_eq!(rt_child_traj["trajectory"]["parent_action_id"], "call-spawn-1");
    assert_eq!(rt_child_traj["trajectory"]["agent"]["model"]["name"], "gpt-5.4");
    let rt_child_tid = rt_child_traj["trajectory_id"].as_str().unwrap();
    let rt_steps: Vec<&Value> = reexported_records
        .iter()
        .filter(|r| r["type"] == "step" && r["trajectory_id"] == rt_child_tid)
        .collect();
    assert_eq!(rt_steps.len(), 4);
    assert_eq!(
        rt_steps[0]["step"]["content"][0]["modified_fields"]["text"]["truncation"]["original_bytes"],
        12_345
    );
    assert_eq!(rt_steps[1]["step"]["model"]["name"], "gpt-5.4");
    assert_eq!(rt_steps[1]["step"]["metrics"]["response_id"], "resp_turn_01");
    assert_eq!(rt_steps[1]["step"]["actions"][0]["canonical"]["shell_command"]["exit_code"], 2);
    assert_eq!(rt_steps[1]["step"]["actions"][0]["start_time"], "2025-10-14T00:00:11.5Z");
    assert_eq!(rt_steps[1]["step"]["actions"][0]["end_time"], "2025-10-14T00:00:14.5Z");
    assert_eq!(rt_steps[1]["step"]["actions"][0]["errored"], true);
    assert_eq!(rt_steps[2]["step"]["compaction"]["trigger"], "limit");
    assert_eq!(rt_steps[2]["step"]["compaction"]["tokens_before"], 120_000);
    assert_eq!(rt_steps[2]["step"]["compaction"]["tokens_after"], 8_500);
    assert_eq!(
        rt_steps[3]["step"]["compaction"]["summary"],
        "Compacted summary of earlier diagnostic steps."
    );
}
