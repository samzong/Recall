use std::collections::BTreeMap;

use serde_json::json;

use super::*;
use crate::types::{
    CommandEvidenceStatus, EvidenceVisibility, ParentRelation, ThreadRole, TokenSource,
};

#[test]
fn timestamps_lineage_and_recall_extensions_round_trip() {
    let ts_ms = parse_rfc3339_ms("2026-10-30T18:00:01Z").unwrap();
    assert_eq!(format_rfc3339_utc(ts_ms).unwrap(), "2026-10-30T18:00:01Z");

    let frac_ms = parse_rfc3339_ms("2026-10-30T18:00:01.250+02:00").unwrap();
    assert_eq!(format_rfc3339_utc(frac_ms).unwrap(), "2026-10-30T16:00:01.25Z");

    assert_eq!(parse_rfc3339_ms("2016-12-31T23:59:60.001Z").unwrap(), 1_483_228_800_001);
    assert!(parse_rfc3339_ms("2026-10-30T18:00:01").is_err());
    assert!(parse_rfc3339_ms("2026-10-30T18:00:01+24:00").is_err());
    assert!(format_rfc3339_utc(i64::MAX).is_err());
    assert!(!TimestampError::OutOfRange(1).to_string().is_empty());
    assert!(!TimestampError::InvalidTimestamp("bad".to_owned()).to_string().is_empty());

    for (rel, reason) in [
        (ParentRelation::Spawn, TrajectoryLineageReason::Subagent),
        (ParentRelation::Fork, TrajectoryLineageReason::Fork),
        (ParentRelation::Resume, TrajectoryLineageReason::Continuation),
    ] {
        assert_eq!(TrajectoryLineageReason::from_parent_relation(rel), reason);
        assert_eq!(reason.to_parent_relation(), Some(rel));
    }
    let custom: TrajectoryLineageReason = serde_json::from_str(r#""vendor_split""#).unwrap();
    assert_eq!(custom, TrajectoryLineageReason::Custom("vendor_split".to_owned()));
    assert_eq!(custom.to_parent_relation(), None);
    assert_eq!(serde_json::to_string(&custom).unwrap(), r#""vendor_split""#);

    let mut extensions = None;
    let session_ext = RecallSessionExt {
        session_id: Some("sess-1".to_owned()),
        source: Some("codex".to_owned()),
        source_id: Some("rollout-1".to_owned()),
        directory: Some("/workspace".to_owned()),
        repo_remote: Some("github.com/recall-org/recall".to_owned()),
        repo_slug: Some("recall-org/recall".to_owned()),
        repo_name: Some("recall".to_owned()),
        entrypoint: Some("cli".to_owned()),
        custom_title: None,
        summary: Some("test summary".to_owned()),
        duration_minutes: Some(5),
        source_file_path: None,
        local_only: Some(false),
        thread_role: Some(ThreadRole::Primary),
        parents: vec![RecallParentLink {
            relation: ParentRelation::Spawn,
            source: "codex".to_owned(),
            source_id: "parent-1".to_owned(),
            parent_action_id: Some("call-spawn-1".to_owned()),
        }],
    };
    insert_recall_extension(&mut extensions, &session_ext).unwrap();
    let decoded: RecallSessionExt = extract_recall_extension(extensions.as_ref()).unwrap().unwrap();
    assert_eq!(decoded, session_ext);

    let mut empty_ext = None;
    insert_recall_extension(&mut empty_ext, &RecallMetaExt::default()).unwrap();
    assert!(empty_ext.is_none());
    assert_eq!(extract_recall_extension::<RecallMetaExt>(None).unwrap(), None);

    let meta_ext = RecallMetaExt {
        exporter: Some("recall".to_owned()),
        recall_version: Some("1.3.0-rc.1".to_owned()),
        fidelity: Some("index".to_owned()),
    };
    let traj_ext = RecallTrajectoryExt {
        source: Some("codex".to_owned()),
        source_id: Some("rollout-1".to_owned()),
        thread_role: Some(ThreadRole::Subagent),
        git_branch: Some("main".to_owned()),
        head_commit: Some("63e2cb8".to_owned()),
        git_observations: Vec::new(),
        schema_version: Some(7),
    };
    let step_ext = RecallStepExt {
        message_seq: Some(1),
        event_seqs: vec![1, 2],
        usage_event_keys: vec!["u1".to_owned()],
        token_source: Some(TokenSource::Observed),
        parser_version: Some(8),
        visibility: Some(EvidenceVisibility::Visible),
        is_meta: Some(false),
        raw_event_kind: Some("command".to_owned()),
        response_id: Some("resp-1".to_owned()),
    };
    let action_ext = RecallActionExt {
        event_seq: Some(2),
        kind: Some("command".to_owned()),
        status: Some("ok".to_owned()),
        target: Some("cargo test".to_owned()),
        command_evidence_status: Some(CommandEvidenceStatus::Complete),
        files: Vec::new(),
        source_event_id: Some("ev-2".to_owned()),
        tool_call_id: Some("call-1".to_owned()),
    };
    assert!(serde_json::to_value(&meta_ext).unwrap().is_object());
    assert!(serde_json::to_value(&traj_ext).unwrap().is_object());
    assert!(serde_json::to_value(&step_ext).unwrap().is_object());
    assert!(serde_json::to_value(&action_ext).unwrap().is_object());

    assert_eq!(ATIF_DOC_TRAJECTORIES, "trajectories");
    assert_eq!(ATIF_DOC_EVENTS, "events");
    assert_eq!(RECALL_EXTENSION_KEY, "io.github.recall-org.recall");

    let mut mod_fields = BTreeMap::new();
    mod_fields.insert(
        "content[0].text".to_owned(),
        FieldModification {
            truncation: Some(TruncationInfo {
                original_bytes: Some(100),
                strategy: Some(TruncationStrategy::HeadTail),
                blob: Some(BlobReference {
                    digest: Some(format!("urn:sha256:{}", "a".repeat(64))),
                    uri: None,
                    media_type: "text/plain".to_owned(),
                    size_bytes: Some(100),
                    filename: Some("out.txt".to_owned()),
                }),
                extensions: None,
            }),
            redactions: vec![RedactionInfo {
                strategy: Some("masked".to_owned()),
                reason: Some("secret".to_owned()),
                code: Some("api_key".to_owned()),
                count: Some(1),
                extensions: None,
            }],
            extensions: None,
        },
    );
    let parts = vec![
        ContentPart::text("hello"),
        ContentPart::reasoning("think"),
        ContentPart::action("a1"),
        ContentPart::Data {
            data: json!({"k": 1}).as_object().unwrap().clone(),
            modified_fields: Some(mod_fields),
            extensions: None,
        },
        ContentPart::Image {
            source: MediaSource {
                digest: None,
                uri: Some("file:///tmp/a.png".to_owned()),
                media_type: "image/png".to_owned(),
                size_bytes: Some(42),
                filename: None,
                duration_sec: None,
            },
            modified_fields: None,
            extensions: None,
        },
    ];
    let encoded_parts = serde_json::to_string(&parts).unwrap();
    let decoded_parts: Vec<ContentPart> = serde_json::from_str(&encoded_parts).unwrap();
    assert_eq!(decoded_parts, parts);

    let out_parts = vec![OutputContentPart::text("ok")];
    let encoded_out = serde_json::to_string(&out_parts).unwrap();
    assert_eq!(serde_json::from_str::<Vec<OutputContentPart>>(&encoded_out).unwrap(), out_parts);

    let event_record = AtifRecord::Event(EventRecord {
        session_id: Some("sess-1".to_owned()),
        trajectory_id: None,
        event: json!({"event_id": "e1", "timestamp": "2026-10-30T18:00:01Z"})
            .as_object()
            .unwrap()
            .clone(),
    });
    let encoded_ev = serde_json::to_string(&event_record).unwrap();
    assert_eq!(serde_json::from_str::<AtifRecord>(&encoded_ev).unwrap(), event_record);
}

#[test]
fn all_remaining_canonical_payload_variants_serialize_cleanly() {
    let variants = vec![
        CanonicalAction::new(CanonicalActionPayload::MessageSend {
            message_send: CanonicalMessageSend {
                sender: Some(MessageParticipant {
                    name: Some("a".to_owned()),
                    ..Default::default()
                }),
                message: Some("hi".to_owned()),
                ..Default::default()
            },
        }),
        CanonicalAction::new(CanonicalActionPayload::MessageRead {
            message_read: CanonicalMessageRead {
                channel_id: Some("c1".to_owned()),
                ..Default::default()
            },
        }),
        CanonicalAction::new(CanonicalActionPayload::Elicitation {
            elicitation: CanonicalElicitation {
                question: "proceed?".to_owned(),
                choices: vec!["yes".to_owned()],
                requested_schema: None,
            },
        }),
        CanonicalAction::new(CanonicalActionPayload::Timer {
            timer: CanonicalTimer { duration_sec: Some(5.0), ..Default::default() },
        }),
        CanonicalAction::new(CanonicalActionPayload::SyntheticContext {
            synthetic_context: CanonicalSyntheticContext { source: SyntheticContextSource::System },
        }),
        CanonicalAction::new(CanonicalActionPayload::TaskStatus {
            task_status: CanonicalTaskStatus {
                task_id: "t1".to_owned(),
                wait: Some(false),
                wait_timeout_sec: None,
            },
        }),
        CanonicalAction::new(CanonicalActionPayload::TaskList {
            task_list: CanonicalTaskList { task_type: None, include_completed: Some(true) },
        }),
        CanonicalAction::new(CanonicalActionPayload::TaskStop {
            task_stop: CanonicalTaskStop {
                task_id: "t1".to_owned(),
                signal: Some("SIGTERM".to_owned()),
                reason: None,
            },
        }),
        CanonicalAction::new(CanonicalActionPayload::ShellSendInput {
            shell_send_input: CanonicalShellSendInput {
                task_id: "t1".to_owned(),
                input: "y\n".to_owned(),
            },
        }),
        CanonicalAction::new(CanonicalActionPayload::ScriptExec {
            script_exec: CanonicalScriptExec {
                language: Some("python".to_owned()),
                ..Default::default()
            },
        }),
        CanonicalAction::new(CanonicalActionPayload::SkillReference {
            skill_reference: CanonicalSkillReference {
                skill_name: "ship".to_owned(),
                skill_identifier: None,
                path: "references/stack.md".to_owned(),
            },
        }),
        CanonicalAction::new(CanonicalActionPayload::SkillScript {
            skill_script: CanonicalSkillScript {
                skill_name: "ship".to_owned(),
                skill_identifier: None,
                script_name: "publish-draft.py".to_owned(),
                arguments: vec!["--help".to_owned()],
                cwd: None,
            },
        }),
        CanonicalAction::new(CanonicalActionPayload::GenerateMedia {
            generate_media: CanonicalGenerateMedia {
                modality: "image".to_owned(),
                prompt: "diagram".to_owned(),
                model: None,
                candidate_count: Some(1),
            },
        }),
        CanonicalAction::new(CanonicalActionPayload::Extension {
            extension: CanonicalExtension { namespace: "com.example.ext".to_owned(), data: None },
        }),
        CanonicalAction::new(CanonicalActionPayload::ResourceDiscovery {
            resource_discovery: CanonicalResourceDiscovery {
                query: "git".to_owned(),
                types: vec!["tool".to_owned()],
            },
        }),
    ];

    for variant in variants {
        variant.validate().unwrap();
        let encoded = serde_json::to_string(&variant).unwrap();
        let decoded: CanonicalAction = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded, variant);
        let _ = recall_event_hint_from_canonical(&decoded);
    }

    let env = EnvironmentDefinition {
        name: Some("main".to_owned()),
        os: Some("macos".to_owned()),
        sandbox: Some(SandboxMetadata {
            sandbox_type: Some("none".to_owned()),
            ..Default::default()
        }),
        vcs: Some(VcsMetadata {
            system: Some("git".to_owned()),
            branch: Some("main".to_owned()),
            ..Default::default()
        }),
        ..Default::default()
    };
    let approval = ApprovalInfo {
        decision: ApprovalDecision::Approved,
        authority: ApprovalAuthority::User,
        reason: None,
        reviewer: None,
        decision_time: None,
        extensions: None,
    };
    let compaction = CompactionInfo { trigger: Some("limit".to_owned()), ..Default::default() };
    let skill = SkillDefinition {
        name: "ship".to_owned(),
        description: None,
        version: None,
        uri: None,
        identifier: None,
        skill_type: None,
        source: None,
        extensions: None,
    };
    let mcp = McpServerDefinition {
        name: "lody".to_owned(),
        transport: Some("stdio".to_owned()),
        uri: None,
        command: None,
        args: Vec::new(),
        version: None,
        identifier: None,
        tools: Vec::new(),
        extensions: None,
    };
    let subagent = SubagentDefinition {
        name: "research".to_owned(),
        description: None,
        model_name: None,
        system_instructions: None,
        allowed_tools: Vec::new(),
        identifier: None,
        modified_fields: None,
        extensions: None,
    };
    let tool = ToolDefinition {
        name: "Bash".to_owned(),
        title: None,
        description: None,
        input_schema: None,
        output_schema: None,
        annotations: None,
        executor: Some(ActionExecutor::Environment),
        mcp_server: None,
        identifier: None,
        extensions: None,
    };
    let citation = Citation { uri: Some("https://atif.dev".to_owned()), ..Default::default() };
    let scope = FileScope::Workspace;
    assert!(
        serde_json::to_value((
            &env,
            &approval,
            &compaction,
            &skill,
            &mcp,
            &subagent,
            &tool,
            &citation,
            scope
        ))
        .is_ok()
    );
}
