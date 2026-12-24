mod fixtures;
mod v44_invariance;
mod v44_roundtrip;

use serde_json::{Value, json};

use crate::adapters::{RawMessage, RawSession};
use crate::db::store::Store;
use crate::export::{ExportFormat, ExportTransform, MessageMode, run_cli_with_format};
use crate::sync::persist_raw_session_for_conformance;
use crate::types::{
    FileEvidence, FileOperation, ParentLink, ParentRelation, RawSessionEvent, Role, ThreadRole,
};
use fixtures::{
    export_to_string, parse_ndjson, seed_claude_fixture, seed_codex_fixture, seed_cursor_fixture,
    seed_gemini_fixture, seed_goose_fixture, seed_pi_fixture, seed_text_only_fixture,
    validate_atif_document,
};

#[test]
fn atif_v2_exports_five_sources_and_passes_upstream_validator() {
    let mut store = Store::open_in_memory().unwrap();
    store = seed_claude_fixture(store);
    store = seed_codex_fixture(store);
    store = seed_cursor_fixture(store);
    store = seed_gemini_fixture(store);
    store = seed_goose_fixture(store);
    store = seed_pi_fixture(store);
    store = seed_text_only_fixture(store);

    for source in ["claude-code", "codex", "cursor", "gemini-cli", "goose", "pi", "cherry-studio"] {
        let output =
            export_to_string(&store, ExportFormat::AtifV2, Some(source), false, Default::default())
                .unwrap();
        validate_atif_document(&output);
        let records = parse_ndjson(&output);
        assert_eq!(records[0]["type"], "meta");
        assert_eq!(records[0]["meta"]["schema_version"], "ATIF-v2.0");
        assert_eq!(records[0]["meta"]["document_type"], "trajectories");
        assert_eq!(
            records[0]["meta"]["extensions"]["io.github.recall-org.recall"]["exporter"],
            "recall"
        );
        assert!(records.iter().any(|r| r["type"] == "session"), "{source} missing session");
        assert!(records.iter().any(|r| r["type"] == "trajectory"), "{source} missing trajectory");
        assert!(records.iter().any(|r| r["type"] == "step"), "{source} missing step");
    }

    let combined =
        export_to_string(&store, ExportFormat::AtifV2, None, false, Default::default()).unwrap();
    validate_atif_document(&combined);
    let combined_records = parse_ndjson(&combined);
    let session_count = combined_records.iter().filter(|r| r["type"] == "session").count();
    assert_eq!(session_count, 7);

    let goose_out =
        export_to_string(&store, ExportFormat::AtifV2, Some("goose"), false, Default::default())
            .unwrap();
    let goose_records = parse_ndjson(&goose_out);
    let goose_sess = goose_records.iter().find(|r| r["type"] == "session").unwrap();
    assert_eq!(goose_sess["session"]["final_metrics"]["total_input_tokens"], 300);
    assert_eq!(goose_sess["session"]["final_metrics"]["total_cache_read_tokens"], 80);
    assert_eq!(goose_sess["session"]["final_metrics"]["total_cache_write_tokens"], 20);
    assert_eq!(goose_sess["session"]["final_metrics"]["total_output_tokens"], 65);
    assert_eq!(goose_sess["session"]["final_metrics"]["total_reasoning_tokens"], 15);
    let goose_steps: Vec<&Value> = goose_records.iter().filter(|r| r["type"] == "step").collect();
    assert_eq!(goose_steps.len(), 3);
    let goose_agent_step = goose_steps[1];
    assert_eq!(goose_agent_step["step"]["source"], "agent");
    assert_eq!(goose_agent_step["step"]["metrics"]["input_tokens"], 300);
    assert_eq!(goose_agent_step["step"]["metrics"]["output_tokens"], 65);
    assert_eq!(goose_agent_step["step"]["model"]["name"], "gpt-5");
    assert_eq!(goose_agent_step["step"]["model"]["provider"], "openai");
    assert_eq!(goose_agent_step["step"]["actions"].as_array().unwrap().len(), 1);
    assert_eq!(goose_agent_step["step"]["actions"][0]["action_id"], "goose-call-1");
    assert_eq!(goose_agent_step["step"]["actions"][0]["canonical"]["type"], "shell_command");
    assert_eq!(goose_steps[2]["step"]["source"], "agent");
    assert_eq!(goose_steps[2]["step"]["actions"].as_array().unwrap().len(), 1);
    assert_eq!(goose_steps[2]["step"]["actions"][0]["action_id"], "goose-call-2");

    let claude_out = export_to_string(
        &store,
        ExportFormat::AtifV2,
        Some("claude-code"),
        false,
        Default::default(),
    )
    .unwrap();
    let claude_records = parse_ndjson(&claude_out);
    let claude_sess = claude_records.iter().find(|r| r["type"] == "session").unwrap();
    assert_eq!(claude_sess["session"]["final_metrics"]["total_input_tokens"], 240);
    assert_eq!(claude_sess["session"]["final_metrics"]["total_cache_read_tokens"], 55);
    assert_eq!(claude_sess["session"]["final_metrics"]["total_cache_write_tokens"], 5);
    assert_eq!(claude_sess["session"]["final_metrics"]["total_output_tokens"], 35);

    let claude_steps: Vec<&Value> = claude_records.iter().filter(|r| r["type"] == "step").collect();
    assert_eq!(claude_steps.len(), 4);
    for step in &claude_steps {
        if let Some(actions) = step["step"]["actions"].as_array() {
            assert!(
                actions.iter().all(|a| a["name"] != "tool_result"),
                "tool_result should be folded into its call action: {step}"
            );
        }
    }
    let step2 = claude_steps[1];
    assert_eq!(step2["step"]["step_id"], 2);
    let step2_actions = step2["step"]["actions"].as_array().unwrap();
    assert_eq!(step2_actions.len(), 1);
    assert_eq!(step2_actions[0]["action_id"], "tool-claude-1");
    assert_eq!(step2_actions[0]["name"], "Read");
    assert_eq!(step2_actions[0]["arguments"], json!({"file_path": "src/db/session_store.rs"}));
    assert_eq!(step2_actions[0]["output"], json!([{"type": "text", "text": "fn persist() {}"}]));
    assert_eq!(step2_actions[0]["errored"], false);
    assert_eq!(step2_actions[0]["end_time"], "2026-04-13T10:00:03Z");

    let step3 = claude_steps[2];
    assert_eq!(step3["step"]["step_id"], 3);
    assert_eq!(step3["step"]["metrics"]["input_tokens"], 60);
    assert_eq!(
        step3["step"]["content"],
        json!([
            {"type": "action", "action_id": "tool-claude-2a"},
            {"type": "action", "action_id": "tool-claude-2b"}
        ])
    );
    let step3_actions = step3["step"]["actions"].as_array().unwrap();
    assert_eq!(step3_actions.len(), 2);
    assert_eq!(step3_actions[0]["action_id"], "tool-claude-2a");
    assert_eq!(step3_actions[0]["name"], "Bash");
    assert_eq!(step3_actions[0]["arguments"], json!({"command": "cargo check"}));
    assert_eq!(step3_actions[0]["output"], json!([{"type": "text", "text": "Exit code 1"}]));
    assert_eq!(step3_actions[0]["errored"], true);
    assert_eq!(step3_actions[0]["end_time"], "2026-04-13T10:00:07Z");
    assert_eq!(step3_actions[0]["canonical"]["type"], "shell_command");
    assert_eq!(step3_actions[0]["canonical"]["shell_command"]["command"], "cargo check");
    assert_eq!(step3_actions[1]["action_id"], "tool-claude-2b");
    assert_eq!(step3_actions[1]["output"], json!([{"type": "text", "text": "mod atif;"}]));

    let step4 = claude_steps[3];
    assert_eq!(step4["step"]["step_id"], 4);
    assert_eq!(step4["step"]["metrics"]["input_tokens"], 35);
    assert_eq!(
        step4["step"]["content"],
        json!([
            {"type": "action", "action_id": "tool-claude-3a"},
            {"type": "action", "action_id": "tool-claude-3b"}
        ])
    );
    let step4_actions = step4["step"]["actions"].as_array().unwrap();
    assert_eq!(step4_actions.len(), 2);
    assert_eq!(step4_actions[0]["action_id"], "tool-claude-3a");
    assert_eq!(step4_actions[1]["action_id"], "tool-claude-3b");

    let gemini_out = export_to_string(
        &store,
        ExportFormat::AtifV2,
        Some("gemini-cli"),
        false,
        Default::default(),
    )
    .unwrap();
    let gemini_records = parse_ndjson(&gemini_out);
    let gemini_steps: Vec<&Value> = gemini_records.iter().filter(|r| r["type"] == "step").collect();
    assert_eq!(gemini_steps.len(), 6);
    assert_eq!(gemini_steps[0]["step"]["source"], "user");
    assert!(gemini_steps[0]["step"].get("actions").is_none());
    for (idx, (tokens, call)) in [
        (100, Some("gem-call-1")),
        (150, Some("gem-call-2")),
        (200, Some("gem-call-3")),
        (250, Some("gem-call-4")),
        (300, None),
    ]
    .into_iter()
    .enumerate()
    {
        let step = &gemini_steps[idx + 1]["step"];
        assert_eq!(step["source"], "agent");
        assert_eq!(step["metrics"]["input_tokens"], tokens);
        match call {
            Some(id) => {
                assert_eq!(step["actions"].as_array().unwrap().len(), 1);
                assert_eq!(step["actions"][0]["action_id"], id);
            }
            None => assert!(step.get("actions").is_none()),
        }
    }

    let pi_out =
        export_to_string(&store, ExportFormat::AtifV2, Some("pi"), false, Default::default())
            .unwrap();
    let pi_records = parse_ndjson(&pi_out);
    let pi_steps: Vec<&Value> = pi_records.iter().filter(|r| r["type"] == "step").collect();
    assert_eq!(pi_steps.len(), 4);
    assert!(pi_steps[0]["step"].get("actions").is_none());
    assert_eq!(pi_steps[1]["step"]["actions"].as_array().unwrap().len(), 1);
    assert_eq!(pi_steps[1]["step"]["actions"][0]["action_id"], "pi-call-1");
    assert_eq!(pi_steps[2]["step"]["actions"].as_array().unwrap().len(), 1);
    assert_eq!(pi_steps[2]["step"]["actions"][0]["action_id"], "pi-call-2");
    assert!(pi_steps[3]["step"].get("actions").is_none());
}

#[test]
fn default_export_matches_explicit_recall_v7_byte_for_byte() {
    let store = seed_goose_fixture(Store::open_in_memory().unwrap());
    let mut default_bytes = Vec::new();
    crate::export::run_cli(
        &store,
        &mut default_bytes,
        None,
        None,
        Some("all"),
        None,
        0,
        None,
        MessageMode::All,
        false,
        false,
        ExportTransform::default(),
    )
    .unwrap();
    let mut explicit_bytes = Vec::new();
    run_cli_with_format(
        &store,
        &mut explicit_bytes,
        ExportFormat::RecallV7,
        None,
        None,
        Some("all"),
        None,
        0,
        None,
        MessageMode::All,
        false,
        false,
        ExportTransform::default(),
    )
    .unwrap();
    assert_eq!(default_bytes, explicit_bytes);
}

#[test]
fn atif_v2_rejects_unsupported_flag_combinations() {
    let store = seed_text_only_fixture(Store::open_in_memory().unwrap());
    let cases = [
        ("since-cursor", MessageMode::All, false, None, Some(0)),
        ("messages none", MessageMode::None, false, None, None),
        ("messages preview", MessageMode::Preview, false, None, None),
        ("with-scope", MessageMode::All, true, None, None),
        ("include", MessageMode::All, false, Some("metadata,messages"), None),
    ];
    for (label, messages, with_scope, include, since_cursor) in cases {
        let mut out = Vec::new();
        let err = run_cli_with_format(
            &store,
            &mut out,
            ExportFormat::AtifV2,
            None,
            None,
            Some("all"),
            None,
            0,
            include,
            messages,
            with_scope,
            false,
            ExportTransform { since_cursor, ..Default::default() },
        )
        .unwrap_err();
        assert!(out.is_empty(), "{label} wrote stdout on error");
        assert!(
            err.to_string().contains("--format atif-v2"),
            "{label} missing clear format error: {err}"
        );
    }
    let changes_err = crate::export::validate_format_flags(
        ExportFormat::AtifV2,
        true,
        None,
        MessageMode::All,
        false,
        None,
    )
    .unwrap_err();
    assert!(changes_err.to_string().contains("--changes"));
}

#[test]
fn atif_v2_redacts_secrets_strips_host_paths_and_emits_modified_fields() {
    let secret = format!("{}{}", "ghp_", "A".repeat(36));
    let mut raw = RawSession::search_only(
        "privacy-1",
        Some("/work/acme/api".into()),
        1_760_200_000_000,
        Some(1_760_200_005_000),
        None,
        vec![
            RawMessage {
                role: Role::User,
                content: format!("Open /work/acme/api/src/lib.rs using token {secret}"),
                timestamp: Some(1_760_200_000_000),
                ..Default::default()
            },
            RawMessage {
                role: Role::Assistant,
                content: "Done.".into(),
                timestamp: Some(1_760_200_002_000),
                ..Default::default()
            },
        ],
    )
    .with_events(
        vec![
            RawSessionEvent {
                event_seq: 0,
                timestamp: Some(1_760_200_001_000),
                kind: "command".into(),
                actor: "assistant".into(),
                name: Some("Bash".into()),
                status: Some("ok".into()),
                target: Some(format!("cat /work/acme/api/src/lib.rs # {secret}")),
                message_seq: Some(1),
                summary: Some("[Bash] cat /work/acme/api/src/lib.rs".into()),
                tool_call_id: Some("bash-priv-1".into()),
                attrs_json: Some(
                    json!({
                        "command": "cat /work/acme/api/src/lib.rs",
                        "exit_code": 9_999_999_999_i64
                    })
                    .to_string(),
                ),
                files: vec![FileEvidence::call(
                    "/work/acme/api/src/lib.rs".into(),
                    FileOperation::Read,
                    None,
                )],
                parser_version: 1,
                ..Default::default()
            },
            RawSessionEvent {
                event_seq: 1,
                timestamp: Some(1_760_200_002_000),
                kind: "tool_result".into(),
                actor: "tool".into(),
                name: Some("Bash".into()),
                status: Some("ok".into()),
                message_seq: Some(1),
                summary: Some(format!("token={secret} path=/work/acme/api/src/lib.rs")),
                tool_call_id: Some("bash-priv-1".into()),
                parser_version: 1,
                ..Default::default()
            },
        ],
        1,
    );
    raw.custom_title = Some(format!("Debug /work/acme/api with {secret}"));
    raw.source_file_path = Some("/Users/dev/.codex/sessions/privacy.jsonl".into());
    raw.thread_role = Some(ThreadRole::Primary);
    raw.parent_links = vec![ParentLink {
        relation: ParentRelation::Fork,
        source: "codex".into(),
        source_id: "unindexed-parent-1".into(),
        parent_action_id: None,
    }];
    raw.metadata_parser_version = Some(1);
    let mut store =
        persist_raw_session_for_conformance(Store::open_in_memory().unwrap(), "codex", raw)
            .unwrap();

    let mut rejected_out = Vec::new();
    let reject_err = run_cli_with_format(
        &store,
        &mut rejected_out,
        ExportFormat::AtifV2,
        None,
        None,
        Some("all"),
        None,
        0,
        None,
        MessageMode::All,
        false,
        true,
        ExportTransform::default(),
    )
    .unwrap_err();
    assert!(rejected_out.is_empty());
    assert!(reject_err.to_string().contains("github_token"));

    let redacted = export_to_string(
        &store,
        ExportFormat::AtifV2,
        None,
        false,
        ExportTransform { redact_secrets: true, strip_host_paths: true, ..Default::default() },
    )
    .unwrap();
    validate_atif_document(&redacted);
    assert!(!redacted.contains(&secret));
    assert!(!redacted.contains("/work/acme/api"));
    assert!(!redacted.contains("/Users/dev/.codex/sessions/privacy.jsonl"));

    let records = parse_ndjson(&redacted);
    let sess = records.iter().find(|r| r["type"] == "session").unwrap();
    assert_eq!(
        sess["session"]["extensions"]["io.github.recall-org.recall"]["parents"][0]["source_id"],
        "unindexed-parent-1"
    );
    let traj = records.iter().find(|r| r["type"] == "trajectory").unwrap();
    assert!(traj["trajectory"]["modified_fields"]["title"].is_object());
    assert!(traj["trajectory"]["modified_fields"]["environments"].is_object());
    assert!(traj["trajectory"]["modified_fields"]["extensions"].is_object());
    assert!(traj["trajectory"].get("parent_trajectory_id").is_none());
    assert!(traj["trajectory"].get("parent_reason").is_none());
    assert!(traj["trajectory"].get("trajectory_depth").is_none());

    let user_step =
        records.iter().find(|r| r["type"] == "step" && r["step"]["source"] == "user").unwrap();
    assert!(user_step["step"].get("modified_fields").is_none());
    assert!(user_step["step"]["content"][0]["modified_fields"]["text"].is_object());

    let agent_step =
        records.iter().find(|r| r["type"] == "step" && r["step"]["source"] == "agent").unwrap();
    assert!(agent_step["step"].get("modified_fields").is_none());
    let action_mods = &agent_step["step"]["actions"][0]["modified_fields"];
    assert!(action_mods["output"].is_object());
    assert!(action_mods["arguments"].is_object());
    assert!(action_mods.get("source_path").is_none());
    assert!(
        agent_step["step"]["actions"][0]["canonical"]["shell_command"].get("exit_code").is_none()
    );

    let parent_raw = RawSession::search_only(
        "indexed-parent-1",
        Some("/work/acme/api".into()),
        1_760_190_000_000,
        Some(1_760_190_005_000),
        None,
        vec![RawMessage {
            role: Role::User,
            content: "Parent session".into(),
            timestamp: Some(1_760_190_000_000),
            ..Default::default()
        }],
    );
    store = persist_raw_session_for_conformance(store, "codex", parent_raw).unwrap();
    let mut child_raw = RawSession::search_only(
        "indexed-child-1",
        Some("/work/acme/api".into()),
        1_760_195_000_000,
        Some(1_760_195_005_000),
        None,
        vec![RawMessage {
            role: Role::User,
            content: "Child session".into(),
            timestamp: Some(1_760_195_000_000),
            ..Default::default()
        }],
    );
    child_raw.parent_links = vec![ParentLink {
        relation: ParentRelation::Fork,
        source: "codex".into(),
        source_id: "indexed-parent-1".into(),
        parent_action_id: None,
    }];
    child_raw.metadata_parser_version = Some(1);
    store = persist_raw_session_for_conformance(store, "codex", child_raw).unwrap();
    let lineage_out =
        export_to_string(&store, ExportFormat::AtifV2, Some("codex"), false, Default::default())
            .unwrap();
    validate_atif_document(&lineage_out);
    let lineage_records = parse_ndjson(&lineage_out);
    let parent_traj = lineage_records
        .iter()
        .find(|r| {
            r["type"] == "trajectory"
                && r["trajectory"]["extensions"]["io.github.recall-org.recall"]["source_id"]
                    == "indexed-parent-1"
        })
        .unwrap();
    let child_traj = lineage_records
        .iter()
        .find(|r| {
            r["type"] == "trajectory"
                && r["trajectory"]["extensions"]["io.github.recall-org.recall"]["source_id"]
                    == "indexed-child-1"
        })
        .unwrap();
    assert_eq!(child_traj["trajectory"]["parent_trajectory_id"], parent_traj["trajectory_id"]);
    assert_eq!(child_traj["trajectory"]["parent_reason"], "fork");
}

#[test]
fn atif_v2_empty_export_emits_valid_header_only_document() {
    let store = Store::open_in_memory().unwrap();
    let output =
        export_to_string(&store, ExportFormat::AtifV2, None, false, Default::default()).unwrap();
    validate_atif_document(&output);
    let records = parse_ndjson(&output);
    assert_eq!(records.len(), 1);
    assert_eq!(records[0]["type"], "meta");
    assert_eq!(records[0]["meta"]["document_type"], "trajectories");
}
