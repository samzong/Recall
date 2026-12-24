use super::*;

#[test]
fn standalone_subagent_transcript_keeps_messages_events_and_meta_json() {
    let root = temp_claude_root("subagent-meta");
    let subagents_dir = root.join("projects").join("-tmp-proj").join("root-uuid").join("subagents");
    fs::create_dir_all(&subagents_dir).unwrap();
    let path = subagents_dir.join("agent-child1.jsonl");
    let meta_path = subagents_dir.join("agent-child1.meta.json");

    let lines = [
        serde_json::json!({
            "type": "user",
            "isSidechain": true,
            "sessionId": "root-uuid",
            "cwd": "/tmp/subagent-cwd",
            "timestamp": "2026-04-13T10:00:00Z",
            "message": {"role": "user", "content": "Inspect auth module"}
        }),
        serde_json::json!({
            "type": "assistant",
            "isSidechain": true,
            "sessionId": "root-uuid",
            "timestamp": "2026-04-13T10:01:00Z",
            "message": {
                "role": "assistant",
                "content": [
                    {"type": "text", "text": "Reading auth.rs."},
                    {"type": "tool_use", "id": "call-1", "name": "Read", "input": {"file_path": "src/auth.rs"}}
                ]
            }
        }),
    ];
    let mut f = fs::File::create(&path).unwrap();
    for line in lines {
        writeln!(f, "{line}").unwrap();
    }
    fs::write(
        &meta_path,
        serde_json::json!({
            "agentType": "Explore",
            "description": "  Analyze auth engine  ",
            "parentAgentId": "  parent123  ",
            "toolUseId": "  toolu_parent_call  "
        })
        .to_string(),
    )
    .unwrap();

    let mtime = file_scan::stat_mtime_ms(&path).unwrap();
    let entry = FileScanEntry {
        session_id: "agent-child1".to_string(),
        stat_target: path.clone(),
        directory: None,
    };
    let raw = parse_claude_session_file(entry.clone(), mtime, &SessionIndexes::default(), true)
        .unwrap()
        .unwrap();

    assert_eq!(raw.thread_role, Some(ThreadRole::Subagent));
    assert_eq!(
        raw.parent_links,
        vec![ParentLink {
            relation: ParentRelation::Spawn,
            source: "claude-code".to_string(),
            source_id: "agent-parent123".to_string(),
            parent_action_id: Some("toolu_parent_call".to_string())
        }]
    );
    assert_eq!(raw.custom_title.as_deref(), Some("Analyze auth engine"));
    assert_eq!(raw.messages.len(), 2);
    assert_eq!(raw.messages[0].content, "Inspect auth module");
    assert_eq!(raw.messages[1].content, "Reading auth.rs.");
    assert_eq!(raw.started_at, 1_776_074_400_000);
    assert_eq!(raw.duration_minutes, Some(1));
    assert_eq!(raw.directory.as_deref(), Some("/tmp/subagent-cwd"));
    assert_eq!(raw.events.len(), 2);
    assert_eq!(raw.events[0].name.as_deref(), Some("Read"));
    assert_eq!(raw.events[0].visibility, None);
    assert_eq!(raw.events[0].message_seq, Some(1));
    assert_eq!(raw.events[0].files[0].cwd.as_deref(), Some("/tmp/subagent-cwd"));
    assert_eq!(raw.events[1].kind, "native_record");
    assert_eq!(raw.events[1].actor, "system");
    assert_eq!(raw.events[1].name.as_deref(), Some("subagent_meta"));
    assert_eq!(raw.events[1].tool_call_id.as_deref(), Some("toolu_parent_call"));
    assert_eq!(raw.events[1].is_meta, Some(true));
    assert_eq!(raw.events[1].visibility, Some(EvidenceVisibility::Hidden));

    let no_events =
        parse_claude_session_file(entry.clone(), mtime, &SessionIndexes::default(), false)
            .unwrap()
            .unwrap();
    assert!(no_events.events.is_empty());
    assert_eq!(no_events.custom_title.as_deref(), Some("Analyze auth engine"));

    fs::write(&meta_path, "{malformed json").unwrap();
    let malformed =
        parse_claude_session_file(entry.clone(), mtime, &SessionIndexes::default(), true)
            .unwrap()
            .unwrap();
    assert_eq!(malformed.custom_title, None);
    assert_eq!(
        malformed.parent_links,
        vec![ParentLink {
            relation: ParentRelation::Spawn,
            source: "claude-code".to_string(),
            source_id: "root-uuid".to_string(),
            parent_action_id: None
        }]
    );
    assert_eq!(malformed.events.len(), 1);

    fs::write(
        &meta_path,
        serde_json::json!({
            "description": "Meta description fallback",
            "parentAgentId": "child1",
            "toolUseId": "   "
        })
        .to_string(),
    )
    .unwrap();
    let mut f_append = fs::OpenOptions::new().append(true).open(&path).unwrap();
    writeln!(
        f_append,
        "{}",
        serde_json::json!({"type": "custom-title", "customTitle": "Explicit jsonl title"})
    )
    .unwrap();
    let override_check =
        parse_claude_session_file(entry, mtime, &SessionIndexes::default(), true).unwrap().unwrap();
    assert_eq!(override_check.custom_title.as_deref(), Some("Explicit jsonl title"));
    assert_eq!(
        override_check.parent_links,
        vec![ParentLink {
            relation: ParentRelation::Spawn,
            source: "claude-code".to_string(),
            source_id: "root-uuid".to_string(),
            parent_action_id: None
        }]
    );
    assert_eq!(override_check.events.len(), 1);

    fs::remove_dir_all(&root).unwrap();
}
#[test]
fn subagent_meta_json_mtime_triggers_incremental_rescan() {
    let root = temp_claude_root("subagent-meta-mtime");
    let subagents_dir = root.join("projects").join("-tmp-proj").join("root-uuid").join("subagents");
    fs::create_dir_all(&subagents_dir).unwrap();
    let path = subagents_dir.join("agent-child2.jsonl");
    let meta_path = subagents_dir.join("agent-child2.meta.json");

    fs::write(
        &path,
        format!(
            "{}\n",
            serde_json::json!({
                "type": "user",
                "isSidechain": true,
                "sessionId": "root-uuid",
                "timestamp": "2026-04-13T10:00:00Z",
                "message": {"role": "user", "content": "Inspect auth"}
            })
        ),
    )
    .unwrap();
    let old_time = std::time::SystemTime::now() - std::time::Duration::from_secs(10);
    fs::OpenOptions::new().write(true).open(&path).unwrap().set_modified(old_time).unwrap();

    let store = setup_store();
    let initial = scan_for_sync_impl(
        &root,
        &AdapterSyncContext::from_store_for_test(&store, "claude-code").unwrap(),
        None,
        true,
    )
    .unwrap();
    assert_eq!(initial.sessions.len(), 1);
    let raw = &initial.sessions[0];
    let msgs: Vec<crate::types::Message> = raw
        .messages
        .iter()
        .enumerate()
        .map(|(seq, m)| crate::types::Message {
            session_id: "s-child2".to_string(),
            role: m.role.clone(),
            content: m.content.clone(),
            timestamp: m.timestamp,
            seq: u32::try_from(seq).unwrap(),
            ..Default::default()
        })
        .collect();
    let session = crate::types::Session {
        id: "s-child2".to_string(),
        source: "claude-code".to_string(),
        source_id: raw.source_id.clone(),
        title: "Inspect auth".to_string(),
        directory: raw.directory.clone(),
        started_at: raw.started_at,
        updated_at: raw.updated_at,
        message_count: u32::try_from(msgs.len()).unwrap(),
        custom_title: raw.custom_title.clone(),
        ..Default::default()
    };
    store
        .persist_session_with_usage_and_events_with_topology(
            &session,
            &msgs,
            &[],
            Some(USAGE_PARSER_VERSION),
            &raw.events,
            raw.event_parser_version,
            &crate::db::store::SessionTopologyWrite {
                thread_role: raw.thread_role,
                parents: &raw.parent_links,
                parser_version: raw.metadata_parser_version,
            },
        )
        .unwrap();

    let skipped = scan_for_sync_impl(
        &root,
        &AdapterSyncContext::from_store_for_test(&store, "claude-code").unwrap(),
        None,
        true,
    )
    .unwrap();
    assert!(skipped.sessions.is_empty());

    fs::write(
        &meta_path,
        serde_json::json!({
            "description": "Updated sidecar title",
            "parentAgentId": "parent999"
        })
        .to_string(),
    )
    .unwrap();

    let rescanned = scan_for_sync_impl(
        &root,
        &AdapterSyncContext::from_store_for_test(&store, "claude-code").unwrap(),
        None,
        true,
    )
    .unwrap();
    assert_eq!(rescanned.sessions.len(), 1);
    assert_eq!(rescanned.sessions[0].custom_title.as_deref(), Some("Updated sidecar title"));
    assert_eq!(
        rescanned.sessions[0].parent_links,
        vec![ParentLink {
            relation: ParentRelation::Spawn,
            source: "claude-code".to_string(),
            source_id: "agent-parent999".to_string(),
            parent_action_id: None
        }]
    );

    fs::remove_dir_all(&root).unwrap();
}
#[test]
fn extracts_per_turn_and_row_effort_and_preserves_across_duplicate_rows() {
    let root = temp_claude_root("effort");
    let proj = root.join("projects").join("-Users-x-project");
    fs::create_dir_all(&proj).unwrap();
    let path = proj.join("sess-effort.jsonl");
    let lines = [
        serde_json::json!({
            "type": "user",
            "timestamp": "2026-04-01T10:00:00Z",
            "message": { "role": "user", "content": "hi" }
        }),
        serde_json::json!({
            "type": "assistant",
            "timestamp": "2026-04-01T10:00:01Z",
            "requestId": "req-1",
            "perTurnEffort": "xhigh",
            "effort": "high",
            "message": {
                "id": "msg-1",
                "model": "claude-opus-4-6",
                "usage": { "input_tokens": 10, "output_tokens": 2 },
                "content": []
            }
        }),
        serde_json::json!({
            "type": "assistant",
            "timestamp": "2026-04-01T10:00:02Z",
            "requestId": "req-1",
            "message": {
                "id": "msg-1",
                "model": "claude-opus-4-6",
                "usage": { "input_tokens": 10, "output_tokens": 8 },
                "content": [{ "type": "text", "text": "done" }]
            }
        }),
        serde_json::json!({
            "type": "assistant",
            "timestamp": "2026-04-01T10:00:03Z",
            "requestId": "req-2",
            "perTurnEffort": null,
            "effort": "medium",
            "message": {
                "id": "msg-2",
                "model": "claude-sonnet-4-6",
                "usage": { "input_tokens": 5, "output_tokens": 3 },
                "content": [{ "type": "text", "text": "ok" }]
            }
        }),
        serde_json::json!({
            "type": "assistant",
            "timestamp": "2026-04-01T10:00:04Z",
            "requestId": "req-3",
            "effort": "unknown",
            "message": {
                "id": "msg-3",
                "model": "claude-sonnet-4-6",
                "usage": { "input_tokens": 4, "output_tokens": 1 },
                "content": [{ "type": "text", "text": "plain" }]
            }
        }),
    ];
    fs::write(&path, lines.iter().map(ToString::to_string).collect::<Vec<_>>().join("\n")).unwrap();

    let parsed = parse_conversation_jsonl(&path, 1_760_000_000_000, false).unwrap();
    assert_eq!(parsed.usage_events.len(), 3);
    assert_eq!(parsed.usage_events[0].effort.as_deref(), Some("xhigh"));
    assert_eq!(parsed.usage_events[1].effort.as_deref(), Some("medium"));
    assert_eq!(parsed.usage_events[2].effort, None);

    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn claude_code_lineage_turn_provenance_and_compaction_export_valid_atif_v2() {
    let root = temp_claude_root("atif-v44-lineage");
    let proj = root.join("projects").join("-tmp-repo");
    let subs = proj.join("parent-cc-v44").join("subagents");
    fs::create_dir_all(&subs).unwrap();
    fs::write(
        proj.join("parent-cc-v44.jsonl"),
        [
            r#"{"type":"user","sessionId":"parent-cc-v44","cwd":"/tmp/repo","timestamp":"2026-06-01T10:00:00Z","message":{"role":"user","content":"Delegate check"}}"#,
            r#"{"type":"assistant","sessionId":"parent-cc-v44","requestId":"req-p1","timestamp":"2026-06-01T10:00:01Z","message":{"id":"msg_p1","model":"claude-opus-4-6","role":"assistant","content":[{"type":"text","text":"Spawning."},{"type":"tool_use","id":"toolu_spawn_1","name":"Agent","input":{"prompt":"Run tests"}}],"usage":{"input_tokens":50,"output_tokens":15}}}"#,
        ]
        .join("\n"),
    )
    .unwrap();
    fs::write(
        subs.join("agent-child-v44.meta.json"),
        r#"{"agentType":"general","description":"Run tests","toolUseId":"toolu_spawn_1"}"#,
    )
    .unwrap();
    fs::write(
        subs.join("agent-child-v44.jsonl"),
        [
            r#"{"type":"user","isSidechain":true,"sessionId":"parent-cc-v44","cwd":"/tmp/repo","timestamp":"2026-06-01T10:00:02Z","message":{"role":"user","content":"Run cargo test"}}"#,
            r#"{"type":"assistant","isSidechain":true,"sessionId":"parent-cc-v44","requestId":"req-c1","timestamp":"2026-06-01T10:00:03Z","message":{"id":"msg_c1","model":"claude-sonnet-4-6","role":"assistant","content":[{"type":"text","text":"Running tests."}],"usage":{"input_tokens":80,"output_tokens":25}}}"#,
            r#"{"type":"system","subtype":"compact_boundary","isSidechain":true,"sessionId":"parent-cc-v44","timestamp":"2026-06-01T10:00:10Z","content":"Conversation compacted","compactMetadata":{"trigger":"auto","preTokens":120000,"postTokens":7500,"durationMs":1200}}"#,
            r#"{"type":"user","isSidechain":true,"isCompactSummary":true,"sessionId":"parent-cc-v44","timestamp":"2026-06-01T10:00:11Z","message":{"role":"user","content":"Compacted prior diagnostics."}}"#,
        ]
        .join("\n"),
    )
    .unwrap();

    let mut store = setup_store();
    for raw in scan_roots(&[SessionRoot::ConfigDir(root.clone())], "claude-code").unwrap() {
        store =
            crate::sync::persist_raw_session_for_conformance(store, "claude-code", raw).unwrap();
    }
    let mut buf = Vec::new();
    crate::export::run_cli_with_format(
        &store,
        &mut buf,
        crate::export::ExportFormat::AtifV2,
        Some("claude-code"),
        None,
        Some("all"),
        None,
        0,
        None,
        crate::export::MessageMode::All,
        false,
        false,
        crate::export::ExportTransform::default(),
    )
    .unwrap();
    let ndjson = String::from_utf8(buf).unwrap();
    let out_file = root.join("out.atif.jsonl");
    fs::write(&out_file, &ndjson).unwrap();
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/contract_atif_v2.py");
    let py = if cfg!(windows) { "python" } else { "python3" };
    let status = std::process::Command::new(py).arg(&script).arg(&out_file).status().unwrap();
    assert!(status.success());

    let records: Vec<Value> = ndjson.lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    let child_traj = records
        .iter()
        .find(|r| {
            r["type"] == "trajectory"
                && r["trajectory"]["extensions"]["io.github.recall-org.recall"]["source_id"]
                    == "agent-child-v44"
        })
        .unwrap();
    assert_eq!(child_traj["trajectory"]["parent_action_id"], "toolu_spawn_1");
    let tid = child_traj["trajectory_id"].as_str().unwrap();
    let steps: Vec<&Value> =
        records.iter().filter(|r| r["type"] == "step" && r["trajectory_id"] == tid).collect();
    let agent = steps.iter().find(|s| s["step"]["source"] == "agent").unwrap();
    assert_eq!(agent["step"]["model"]["name"], "claude-sonnet-4-6");
    assert_eq!(agent["step"]["metrics"]["response_id"], "msg_c1");
    let compact = steps.iter().find(|s| s["step"].get("compaction").is_some()).unwrap();
    assert_eq!(compact["step"]["compaction"]["trigger"], "limit");
    assert_eq!(compact["step"]["compaction"]["boundary"], "replace");
    assert_eq!(compact["step"]["compaction"]["tokens_before"], 120_000);
    assert_eq!(compact["step"]["compaction"]["tokens_after"], 7_500);
    assert_eq!(compact["step"]["compaction"]["summary"], "Compacted prior diagnostics.");

    fs::remove_dir_all(&root).unwrap();
}
