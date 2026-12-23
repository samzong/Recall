use std::path::Path;

use serde_json::Value;

use super::*;
use crate::types::{FileEvidence, FileOperation, RawSessionEvent};

#[test]
fn upstream_example_round_trips_semantically() {
    let example_path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/atif_v2/examples/session.atif.jsonl");
    let raw = std::fs::read_to_string(example_path).unwrap();
    let lines: Vec<&str> = raw.lines().collect();
    assert_eq!(lines.len(), 9);

    let mut records = Vec::with_capacity(lines.len());
    for (idx, line) in lines.iter().enumerate() {
        let parsed: AtifRecord = serde_json::from_str(line)
            .unwrap_or_else(|err| panic!("line {} failed to parse: {err}", idx + 1));
        let reserialized = serde_json::to_string(&parsed).unwrap();
        let reparsed: AtifRecord = serde_json::from_str(&reserialized).unwrap();
        assert_eq!(parsed, reparsed, "line {} round-trip mismatch", idx + 1);
        records.push(parsed);
    }

    match &records[0] {
        AtifRecord::Meta(meta) => {
            assert_eq!(meta.meta.schema_version, ATIF_SCHEMA_VERSION);
            assert_eq!(meta.meta.document_type, DocumentType::Trajectories);
            let manifest = meta.meta.manifest.as_ref().unwrap();
            assert_eq!(manifest.sessions.len(), 1);
            assert_eq!(manifest.trajectories.len(), 2);
        }
        other => panic!("expected Meta record on line 1, got {other:?}"),
    }

    match &records[1] {
        AtifRecord::Session(session) => {
            assert_eq!(session.session_id, "sess-1");
            let metrics = session.session.final_metrics.as_ref().unwrap();
            let disjoint = InclusiveTokens::from_final_metrics(metrics).to_disjoint().unwrap();
            assert_eq!(disjoint.input_tokens, 400);
            assert_eq!(disjoint.cache_read_tokens, 3400);
            assert_eq!(disjoint.output_tokens, 75);
            assert_eq!(disjoint.total_tokens().unwrap(), 3875);
        }
        other => panic!("expected Session record on line 2, got {other:?}"),
    }

    match &records[4] {
        AtifRecord::Step(step) => {
            assert_eq!(step.step.step_id, 2);
            assert_eq!(step.step.source, StepSource::Agent);
            assert_eq!(step.step.actions.len(), 1);
            let canonical = step.step.actions[0].canonical.as_ref().unwrap();
            canonical.validate().unwrap();
            let hint = recall_event_hint_from_canonical(canonical);
            assert_eq!(hint.kind, "command");
            assert_eq!(hint.target.as_deref(), Some("pytest test_auth.py"));
            let metrics = step.step.metrics.as_ref().unwrap();
            let disjoint = InclusiveTokens::from_step_metrics(metrics).to_disjoint().unwrap();
            assert_eq!(disjoint.input_tokens, 200);
            assert_eq!(disjoint.cache_read_tokens, 1000);
            assert_eq!(disjoint.output_tokens, 45);
        }
        other => panic!("expected Step record on line 5, got {other:?}"),
    }

    match &records[6] {
        AtifRecord::Trajectory(traj) => {
            assert_eq!(traj.trajectory_id, "traj-1#retry-1");
            assert_eq!(traj.trajectory.parent_reason, Some(TrajectoryLineageReason::Retry));
            assert_eq!(traj.trajectory.parent_steps_excluded, Some(true));
            assert_eq!(traj.trajectory.first_step_id, Some(3));
        }
        other => panic!("expected Trajectory record on line 7, got {other:?}"),
    }

    assert!(matches!(&records[8], AtifRecord::Extension(_)));
}

#[test]
fn disjoint_and_inclusive_tokens_round_trip_and_reject_violations() {
    let disjoint = DisjointTokens::from_signed(200, 45, 1000, 300, 15).unwrap();
    assert_eq!(disjoint.total_tokens().unwrap(), 1560);

    let inclusive = disjoint_to_inclusive(disjoint).unwrap();
    assert_eq!(inclusive.input_tokens, Some(1500));
    assert_eq!(inclusive.output_tokens, Some(60));
    assert_eq!(inclusive.cache_read_tokens, Some(1000));
    assert_eq!(inclusive.cache_write_tokens, Some(300));
    assert_eq!(inclusive.reasoning_tokens, Some(15));
    inclusive.validate().unwrap();

    let back = inclusive_to_disjoint(inclusive).unwrap();
    assert_eq!(back, disjoint);
    assert_eq!(back.total_tokens().unwrap(), 1560);

    let step_metrics = disjoint.to_step_metrics().unwrap();
    assert_eq!(InclusiveTokens::from_step_metrics(&step_metrics).to_disjoint().unwrap(), disjoint);

    let final_metrics = disjoint.to_final_metrics(Some(3), Some(2), Some(500.0)).unwrap();
    assert_eq!(
        InclusiveTokens::from_final_metrics(&final_metrics).to_disjoint().unwrap(),
        disjoint
    );

    let granular = GranularTokenUsage {
        model_name: Some("test-model".to_owned()),
        modality: Some("text".to_owned()),
        input_tokens: Some(1500),
        output_tokens: Some(60),
        cache_read_tokens: Some(1000),
        cache_write_tokens: Some(300),
        reasoning_tokens: Some(15),
        cost_usd: Some(0.01),
    };
    assert_eq!(InclusiveTokens::from_granular(&granular).to_disjoint().unwrap(), disjoint);

    let zero = DisjointTokens::default();
    let zero_inc = zero.to_inclusive().unwrap();
    assert_eq!(zero_inc.input_tokens, Some(0));
    assert_eq!(zero_inc.output_tokens, Some(0));
    assert_eq!(zero_inc.cache_read_tokens, None);
    assert_eq!(zero_inc.cache_write_tokens, None);
    assert_eq!(zero_inc.reasoning_tokens, None);
    assert_eq!(zero_inc.to_disjoint().unwrap(), zero);

    assert_eq!(
        DisjointTokens::from_signed(-1, 0, 0, 0, 0),
        Err(TokenConversionError::NegativeTokenCount { field: "input_tokens", value: -1 })
    );

    let bad_cache = InclusiveTokens {
        input_tokens: Some(999),
        output_tokens: Some(10),
        cache_read_tokens: Some(1000),
        cache_write_tokens: None,
        reasoning_tokens: None,
    };
    assert_eq!(
        bad_cache.to_disjoint(),
        Err(TokenConversionError::InputLessThanCache {
            input_tokens: 999,
            cache_read_tokens: 1000,
            cache_write_tokens: 0,
        })
    );
    assert!(!bad_cache.validate().unwrap_err().to_string().is_empty());

    let bad_combined_cache = InclusiveTokens {
        input_tokens: Some(1000),
        output_tokens: Some(10),
        cache_read_tokens: Some(700),
        cache_write_tokens: Some(301),
        reasoning_tokens: None,
    };
    assert!(matches!(
        bad_combined_cache.to_disjoint(),
        Err(TokenConversionError::InputLessThanCache { .. })
    ));

    let missing_input = InclusiveTokens {
        input_tokens: None,
        output_tokens: Some(10),
        cache_read_tokens: Some(10),
        cache_write_tokens: None,
        reasoning_tokens: None,
    };
    assert_eq!(
        missing_input.to_disjoint(),
        Err(TokenConversionError::MissingInputForCache {
            cache_read_tokens: 10,
            cache_write_tokens: 0,
        })
    );

    let bad_reasoning = InclusiveTokens {
        input_tokens: Some(100),
        output_tokens: Some(10),
        cache_read_tokens: None,
        cache_write_tokens: None,
        reasoning_tokens: Some(11),
    };
    assert_eq!(
        bad_reasoning.to_disjoint(),
        Err(TokenConversionError::OutputLessThanReasoning {
            output_tokens: 10,
            reasoning_tokens: 11,
        })
    );

    let missing_output = InclusiveTokens {
        input_tokens: Some(100),
        output_tokens: None,
        cache_read_tokens: None,
        cache_write_tokens: None,
        reasoning_tokens: Some(5),
    };
    assert_eq!(
        missing_output.to_disjoint(),
        Err(TokenConversionError::MissingOutputForReasoning { reasoning_tokens: 5 })
    );

    let overflow = DisjointTokens {
        input_tokens: u64::MAX,
        output_tokens: 0,
        cache_read_tokens: 1,
        cache_write_tokens: 0,
        reasoning_tokens: 0,
    };
    assert_eq!(
        overflow.to_inclusive(),
        Err(TokenConversionError::Overflow { field: "input_tokens" })
    );
    assert_eq!(
        overflow.total_tokens(),
        Err(TokenConversionError::Overflow { field: "total_tokens" })
    );

    let empty_inc = InclusiveTokens::default();
    assert_eq!(empty_inc.to_disjoint().unwrap(), DisjointTokens::default());
}

#[test]
fn canonical_actions_round_trip_and_map_recall_events() {
    let shell_event = RawSessionEvent {
        kind: "command".to_owned(),
        actor: "assistant".to_owned(),
        name: Some("Bash".to_owned()),
        target: Some("cargo test".to_owned()),
        attrs_json: Some(r#"{"command":"cargo test","cwd":"/repo","exit_code":0}"#.to_owned()),
        ..Default::default()
    };
    let shell_canonical = canonical_action_from_event(&shell_event).unwrap();
    shell_canonical.validate().unwrap();
    let shell_json: Value = serde_json::to_value(&shell_canonical).unwrap();
    assert_eq!(shell_json["type"], "shell_command");
    assert_eq!(shell_json["shell_command"]["command"], "cargo test");
    assert_eq!(shell_json["shell_command"]["cwd"], "/repo");
    assert_eq!(shell_json["shell_command"]["exit_code"], 0);
    let reparsed: CanonicalAction = serde_json::from_value(shell_json).unwrap();
    assert_eq!(reparsed, shell_canonical);
    let hint = recall_event_hint_from_canonical(&reparsed);
    assert_eq!(hint.kind, "command");
    assert_eq!(hint.target.as_deref(), Some("cargo test"));

    let patch_event = RawSessionEvent {
        kind: "file_write".to_owned(),
        actor: "assistant".to_owned(),
        name: Some("apply_patch".to_owned()),
        files: vec![
            FileEvidence::call("old.rs".to_owned(), FileOperation::MoveFrom, None),
            FileEvidence::call("new.rs".to_owned(), FileOperation::MoveTo, None),
            FileEvidence::call("gone.rs".to_owned(), FileOperation::Delete, None),
        ],
        ..Default::default()
    };
    let multi_canonical = canonical_action_from_event(&patch_event).unwrap();
    multi_canonical.validate().unwrap();
    let multi_hint = recall_event_hint_from_canonical(&multi_canonical);
    assert_eq!(multi_hint.kind, "file_write");
    assert_eq!(multi_hint.files.len(), 3);
    assert_eq!(multi_hint.files[0].operation, FileOperation::MoveFrom);
    assert_eq!(multi_hint.files[1].operation, FileOperation::MoveTo);
    assert_eq!(multi_hint.files[2].operation, FileOperation::Delete);

    let mcp_event = RawSessionEvent {
        kind: "tool_call".to_owned(),
        actor: "assistant".to_owned(),
        name: Some("mcp__github__list_prs".to_owned()),
        ..Default::default()
    };
    let mcp_canonical = canonical_action_from_event(&mcp_event).unwrap();
    mcp_canonical.validate().unwrap();
    let mcp_json: Value = serde_json::to_value(&mcp_canonical).unwrap();
    assert_eq!(mcp_json["type"], "mcp_tool");
    assert_eq!(mcp_json["mcp"]["server_name"], "github");
    assert_eq!(mcp_json["mcp"]["tool_name"], "list_prs");
    assert_eq!(serde_json::from_value::<CanonicalAction>(mcp_json).unwrap(), mcp_canonical);
    let mcp_hint = recall_event_hint_from_canonical(&mcp_canonical);
    assert_eq!(mcp_hint.target.as_deref(), Some("github:list_prs"));

    let invalid_mcp = CanonicalAction::new(CanonicalActionPayload::McpTool {});
    assert_eq!(invalid_mcp.validate(), Err(CanonicalActionError::MissingMcpProvenance));
    assert!(!invalid_mcp.validate().unwrap_err().to_string().is_empty());

    assert_eq!(
        parse_mcp_tool_name("mcp:linear:list_issues"),
        Some(CanonicalMcpProvenance {
            server_name: "linear".to_owned(),
            server_identifier: None,
            tool_name: "list_issues".to_owned(),
        })
    );

    let read_event = RawSessionEvent {
        kind: "file_read".to_owned(),
        actor: "assistant".to_owned(),
        name: Some("Read".to_owned()),
        target: Some("src/lib.rs".to_owned()),
        attrs_json: Some(r#"{"file_path":"src/lib.rs","line_start":1,"line_end":50}"#.to_owned()),
        ..Default::default()
    };
    let read_canonical = canonical_action_from_event(&read_event).unwrap();
    let read_hint = recall_event_hint_from_canonical(&read_canonical);
    assert_eq!(read_hint.kind, "file_read");
    assert_eq!(read_hint.files.len(), 1);
    assert_eq!(read_hint.files[0].operation, FileOperation::Read);

    let search_event = RawSessionEvent {
        kind: "search".to_owned(),
        actor: "assistant".to_owned(),
        name: Some("Grep".to_owned()),
        attrs_json: Some(r#"{"pattern":"AtifRecord","path":"src"}"#.to_owned()),
        ..Default::default()
    };
    let search_canonical = canonical_action_from_event(&search_event).unwrap();
    assert_eq!(recall_event_hint_from_canonical(&search_canonical).kind, "search");

    let list_event = RawSessionEvent {
        kind: "search".to_owned(),
        actor: "assistant".to_owned(),
        name: Some("Glob".to_owned()),
        attrs_json: Some(r#"{"path":"src","pattern":"*.rs"}"#.to_owned()),
        ..Default::default()
    };
    let list_canonical = canonical_action_from_event(&list_event).unwrap();
    assert!(matches!(list_canonical.payload, CanonicalActionPayload::FileList { .. }));

    let web_event = RawSessionEvent {
        kind: "tool_call".to_owned(),
        actor: "assistant".to_owned(),
        name: Some("WebFetch".to_owned()),
        attrs_json: Some(r#"{"url":"https://atif.dev"}"#.to_owned()),
        ..Default::default()
    };
    let web_canonical = canonical_action_from_event(&web_event).unwrap();
    assert_eq!(
        recall_event_hint_from_canonical(&web_canonical).target.as_deref(),
        Some("https://atif.dev")
    );

    let subagent_event = RawSessionEvent {
        kind: "subagent".to_owned(),
        actor: "assistant".to_owned(),
        name: Some("Task".to_owned()),
        attrs_json: Some(r#"{"subagent_type":"research","prompt":"scan repo"}"#.to_owned()),
        ..Default::default()
    };
    let subagent_canonical = canonical_action_from_event(&subagent_event).unwrap();
    assert!(matches!(subagent_canonical.payload, CanonicalActionPayload::Subagent { .. }));

    let skill_event = RawSessionEvent {
        kind: "tool_call".to_owned(),
        actor: "assistant".to_owned(),
        name: Some("Skill".to_owned()),
        attrs_json: Some(r#"{"skill":"ship"}"#.to_owned()),
        ..Default::default()
    };
    let skill_canonical = canonical_action_from_event(&skill_event).unwrap();
    assert_eq!(recall_event_hint_from_canonical(&skill_canonical).target.as_deref(), Some("ship"));

    let mcp_keyword_event = RawSessionEvent {
        kind: "tool_call".to_owned(),
        actor: "assistant".to_owned(),
        name: Some("mcp__github__search_issues".to_owned()),
        attrs_json: Some(r#"{"repo":"Recall","q":"bug"}"#.to_owned()),
        ..Default::default()
    };
    let mcp_keyword_canonical = canonical_action_from_event(&mcp_keyword_event).unwrap();
    mcp_keyword_canonical.validate().unwrap();
    assert!(matches!(mcp_keyword_canonical.payload, CanonicalActionPayload::McpTool {}));
    assert_eq!(
        mcp_keyword_canonical.mcp.as_ref().map(|m| (m.server_name.as_str(), m.tool_name.as_str())),
        Some(("github", "search_issues"))
    );
}
