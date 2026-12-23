use serde_json::json;

use super::*;

#[test]
fn reexported_atif_surface_constructs_complete_document_types() {
    let manifest_traj = ManifestTrajectoryRecord {
        session_id: Some("s1".to_owned()),
        trajectory_id: "t1".to_owned(),
        trajectory: ManifestTrajectory {
            agent: Some(AgentMetadataPatch {
                name: Some("codex".to_owned()),
                ..Default::default()
            }),
            ..Default::default()
        },
    };
    let meta = MetaRecord {
        meta: DocumentMeta {
            schema_version: ATIF_SCHEMA_VERSION.to_owned(),
            document_type: DocumentType::Trajectories,
            create_time: Some("2026-10-30T18:00:00Z".to_owned()),
            manifest: Some(DocumentManifest {
                sessions: vec![ManifestSessionEntry::Session(SessionRecord {
                    session_id: "s1".to_owned(),
                    session: Session {
                        principal: Some(Principal {
                            identifier: Some("u1".to_owned()),
                            extensions: None,
                        }),
                        ..Default::default()
                    },
                })],
                trajectories: vec![ManifestTrajectoryEntry::Trajectory(manifest_traj)],
            }),
            extensions: Some(Extensions::new()),
        },
    };
    let mut args = JsonObject::new();
    args.insert("command".to_owned(), json!("echo hi"));
    let action = Action {
        action_id: "a1".to_owned(),
        event_ids: Vec::new(),
        action_type: Some("tool".to_owned()),
        parent_action_id: None,
        executor: Some(ActionExecutor::Environment),
        environment_name: None,
        task_id: None,
        task_detached: None,
        errored: Some(false),
        error: Some(ErrorInfo { code: None, message: None, extensions: None }),
        name: "Bash".to_owned(),
        uri: None,
        arguments: Some(args),
        approval: None,
        output: vec![OutputContentPart::text("hi")],
        canonical: Some(CanonicalAction::new(CanonicalActionPayload::Multi {
            multi: CanonicalMultiAction {
                actions: vec![
                    CanonicalAction::new(CanonicalActionPayload::ShellCommand {
                        shell_command: CanonicalShellCommand {
                            task_id: None,
                            cwd: None,
                            command: "echo hi".to_owned(),
                            exit_code: Some(0),
                            timeout_sec: None,
                        },
                    }),
                    CanonicalAction::new(CanonicalActionPayload::FileRead {
                        file_read: CanonicalFileRead {
                            scope: None,
                            path: "a.rs".to_owned(),
                            line_start: None,
                            line_end: None,
                            digest: None,
                        },
                    }),
                    CanonicalAction::new(CanonicalActionPayload::FileWrite {
                        file_write: CanonicalFileWrite {
                            scope: None,
                            path: "b.rs".to_owned(),
                            operation: Some(FileWriteOperation::Edit),
                            diff: None,
                            lines_added: None,
                            lines_deleted: None,
                            before_digest: None,
                            after_digest: None,
                        },
                    }),
                    CanonicalAction::new(CanonicalActionPayload::FileSearch {
                        file_search: CanonicalFileSearch {
                            scope: None,
                            query: "foo".to_owned(),
                            directory: None,
                            file_extensions: Vec::new(),
                        },
                    }),
                    CanonicalAction::new(CanonicalActionPayload::FileList {
                        file_list: CanonicalFileList {
                            scope: None,
                            directory: ".".to_owned(),
                            glob_pattern: None,
                            recurse: None,
                        },
                    }),
                    CanonicalAction::new(CanonicalActionPayload::FileMove {
                        file_move: CanonicalFileMove {
                            scope: None,
                            source: "a.rs".to_owned(),
                            destination: "c.rs".to_owned(),
                        },
                    }),
                    CanonicalAction::new(CanonicalActionPayload::FileDelete {
                        file_delete: CanonicalFileDelete {
                            scope: None,
                            path: "d.rs".to_owned(),
                            recurse: None,
                            before_digest: None,
                        },
                    }),
                    CanonicalAction::new(CanonicalActionPayload::Search {
                        search: CanonicalSearch { query: "atif".to_owned(), source: None },
                    }),
                    CanonicalAction::new(CanonicalActionPayload::WebFetch {
                        web_fetch: CanonicalWebFetch {
                            method: None,
                            url: "https://atif.dev".to_owned(),
                            headers: None,
                            request_body: None,
                            response_status: None,
                        },
                    }),
                    CanonicalAction::new(CanonicalActionPayload::Subagent {
                        subagent: CanonicalSubagent::default(),
                    }),
                    CanonicalAction::new(CanonicalActionPayload::SkillActivate {
                        skill_activate: CanonicalSkillActivate {
                            skill_name: "ship".to_owned(),
                            skill_identifier: None,
                            prompt: None,
                        },
                    }),
                ],
            },
        })),
        model: Some(ModelMetadata { name: Some("m1".to_owned()), ..Default::default() }),
        metrics: Some(StepMetrics::default()),
        start_time: None,
        end_time: None,
        modified_fields: Some(ModifiedFieldsMap::new()),
        extensions: None,
    };
    let traj = TrajectoryRecord {
        session_id: Some("s1".to_owned()),
        trajectory_id: "t1".to_owned(),
        trajectory: Trajectory {
            parent_trajectory_id: None,
            parent_reason: None,
            parent_event_id: None,
            parent_action_id: None,
            parent_step_id: None,
            parent_steps_excluded: None,
            ancestor_trajectory_ids: Vec::new(),
            child_trajectory_ids: Vec::new(),
            trajectory_depth: Some(0),
            version: None,
            title: None,
            principal: None,
            status: Some("completed".to_owned()),
            error: None,
            start_time: None,
            end_time: None,
            agent: AgentMetadata {
                name: "codex".to_owned(),
                version: None,
                role: None,
                identifier: None,
                model: None,
                system_instructions: None,
                skills: Vec::new(),
                mcp_servers: Vec::new(),
                subagents: Vec::new(),
                tools: Vec::new(),
                modified_fields: None,
                extensions: None,
            },
            environments: Vec::new(),
            step_count: Some(1),
            first_step_id: Some(1),
            final_metrics: Some(FinalMetrics::default()),
            tags: Vec::new(),
            notes: None,
            modified_fields: None,
            extensions: None,
        },
    };
    let step = StepRecord {
        session_id: Some("s1".to_owned()),
        trajectory_id: "t1".to_owned(),
        step: Step {
            step_id: 1,
            event_ids: Vec::new(),
            original_trajectory_id: None,
            original_trajectory_reason: None,
            source: StepSource::Agent,
            agent_name: None,
            start_time: None,
            end_time: None,
            model: None,
            compaction: None,
            content: vec![ContentPart::Reasoning {
                reasoning: ReasoningContent {
                    text: Some("ok".to_owned()),
                    summarized: Some(false),
                    signature: None,
                },
                modified_fields: None,
                extensions: None,
            }],
            actions: vec![action],
            citations: Vec::new(),
            error: None,
            stop_reason: None,
            metrics: None,
            modified_fields: None,
            extensions: None,
        },
    };
    let ext = ExtensionRecord {
        session_id: Some("s1".to_owned()),
        trajectory_id: Some("t1".to_owned()),
        extension: ExtensionPayload {
            namespace: "com.example.test".to_owned(),
            data: JsonObject::new(),
        },
    };
    let hint: CanonicalEventHint =
        recall_event_hint_from_canonical(step.step.actions[0].canonical.as_ref().unwrap());
    assert_eq!(hint.kind, "command");
    assert!(serde_json::to_value((&meta, &traj, &step, &ext)).is_ok());
}
