use super::*;

#[test]
fn parse_claude_session_file_extracts_structured_tool_events() {
    let root = temp_claude_root("events");
    let project = root.join("projects").join("-tmp-foo");
    fs::create_dir_all(&project).unwrap();
    let path = project.join("tool-session.jsonl");
    let large_content = "€🦀".repeat(3000);
    let cases = [
        ("Read", serde_json::json!({"file_path": "src/main.rs"}), Some(false)),
        (
            "Edit",
            serde_json::json!({"file_path": "src/main.rs", "old_string": "before", "new_string": "after"}),
            Some(true),
        ),
        ("Write", serde_json::json!({"file_path": "src/other.rs", "content": large_content}), None),
        (
            "MultiEdit",
            serde_json::json!({"file_path": "src/main.rs", "edits": [
                {"old_string": "before", "new_string": "after"},
                {"old_string": "first", "new_string": "second"}
            ]}),
            None,
        ),
    ];
    let mut f = fs::File::create(&path).unwrap();
    let mut expected_calls = Vec::new();
    let mut expected_results = Vec::new();
    for (index, (name, input, is_error)) in cases.iter().enumerate() {
        let call_id = format!("tool-{index}");
        let call = serde_json::json!({
            "type": "tool_use", "id": call_id, "name": name, "input": input
        });
        let mut assistant = serde_json::json!({
            "type": "assistant", "isMeta": false,
            "timestamp": "2026-04-13T10:00:00Z",
            "message": {"content": [
                {"type": "text", "text": format!("Operation {index}")}, call.clone()
            ]}
        });
        if index == 1 {
            assistant["cwd"] = serde_json::json!("/tmp/target-worktree");
        }
        let mut result = serde_json::json!({
            "type": "tool_result", "tool_use_id": call_id, "content": large_content
        });
        if let Some(value) = is_error {
            result["is_error"] = serde_json::json!(value);
        } else if index == 3 {
            result["is_error"] = serde_json::json!("false");
        }
        let user = serde_json::json!({
            "type": "user", "timestamp": "2026-04-13T10:00:01Z",
            "message": {"content": [result.clone()]}
        });
        writeln!(f, "{assistant}").unwrap();
        writeln!(f, "{user}").unwrap();
        expected_calls.push(call);
        expected_results.push(result);
    }
    let mtime = file_scan::stat_mtime_ms(&path).unwrap();
    let entry = FileScanEntry {
        session_id: "tool-session".to_string(),
        stat_target: path.clone(),
        directory: Some("/tmp/origin".to_string()),
    };
    let indexes = SessionIndexes {
        live: HashMap::from([(
            "tool-session".to_string(),
            SessionMeta {
                cwd: Some("/tmp/session-origin".to_string()),
                started_at: None,
                entrypoint: None,
            },
        )]),
        project_summaries: HashMap::new(),
    };
    let raw = parse_claude_session_file(entry, mtime, &indexes, true).unwrap().unwrap();

    assert_eq!(raw.events.len(), cases.len() * 2);
    assert_eq!(raw.directory.as_deref(), Some("/tmp/session-origin"));
    for (index, (name, input, is_error)) in cases.iter().enumerate() {
        let call = &raw.events[index * 2];
        let result = &raw.events[index * 2 + 1];
        assert_eq!(call.name.as_deref(), Some(*name));
        assert_eq!(call.files.len(), 1);
        assert_eq!(call.files[0].path, input["file_path"].as_str().unwrap());
        assert_eq!(call.files[0].kind, FileEvidenceKind::Call);
        assert_eq!(
            call.files[0].operation,
            if index == 0 { FileOperation::Read } else { FileOperation::Write }
        );
        assert_eq!(
            call.files[0].cwd.as_deref(),
            Some(if index == 0 { "/tmp/session-origin" } else { "/tmp/target-worktree" })
        );
        assert_eq!(call.is_meta, Some(false));
        assert_eq!(call.message_seq, Some(u32::try_from(index).unwrap()));
        assert_eq!(result.message_seq, call.message_seq);
        assert_eq!(call.tool_call_id, result.tool_call_id);
        assert_eq!(call.source_event_id, Some(format!("{}:1", index * 2)));
        assert_eq!(result.source_event_id, Some(format!("{}:0", index * 2 + 1)));
        assert_eq!(
            result.status.as_deref(),
            is_error.map(|value| if value { "error" } else { "success" })
        );
        assert!(result.files.is_empty());
        assert_eq!(
            serde_json::from_str::<Value>(call.attrs_json.as_deref().unwrap()).unwrap(),
            expected_calls[index]
        );
        assert_eq!(
            serde_json::from_str::<Value>(result.attrs_json.as_deref().unwrap()).unwrap(),
            expected_results[index]
        );
    }
    assert_eq!(raw.event_parser_version, Some(EVENT_PARSER_VERSION));

    let entry = FileScanEntry {
        session_id: "tool-session".to_string(),
        stat_target: path,
        directory: Some("/tmp/foo".to_string()),
    };
    let without_index =
        parse_claude_session_file(entry.clone(), mtime, &SessionIndexes::default(), true)
            .unwrap()
            .unwrap();
    assert!(without_index.events[0].files[0].cwd.is_none());
    assert_eq!(without_index.events[2].files[0].cwd.as_deref(), Some("/tmp/target-worktree"));
    let raw = parse_claude_session_file(entry, mtime, &indexes, false).unwrap().unwrap();
    assert!(raw.events.is_empty());
    assert_eq!(raw.event_parser_version, None);

    fs::remove_dir_all(&root).unwrap();
}
#[test]
fn parse_claude_session_preserves_relationships_meta_and_source_order_anchors() {
    let root = temp_claude_root("event-relationships");
    let project = root.join("projects").join("-tmp-foo");
    fs::create_dir_all(&project).unwrap();
    let path = project.join("event-relationships.jsonl");
    let lines = [
        serde_json::json!({
            "type": "user",
            "timestamp": "2026-04-13T10:00:00Z",
            "message": {"content": "Inspect the repository"}
        }),
        serde_json::json!({
            "type": "assistant",
            "timestamp": "2026-04-13T10:00:01Z",
            "message": {
                "content": [
                    {
                        "type": "tool_use",
                        "id": "tool-before",
                        "name": "Read",
                        "input": {"path": "Cargo.toml"}
                    },
                    {"type": "text", "text": "I found the manifest."},
                    {
                        "type": "tool_use",
                        "id": "tool-after",
                        "name": "Read",
                        "input": {"path": "src/lib.rs"}
                    },
                    {
                        "type": "tool_use",
                        "id": "   ",
                        "name": "Read",
                        "input": {"path": "src/main.rs"}
                    },
                    {
                        "type": "tool_use",
                        "id": 42,
                        "name": "Read",
                        "input": {"path": "src/cli.rs"}
                    }
                ]
            }
        }),
        serde_json::json!({
            "type": "user",
            "timestamp": "2026-04-13T10:00:02Z",
            "message": {
                "content": [
                    {
                        "type": "tool_result",
                        "tool_use_id": "tool-after",
                        "name": "Read result",
                        "content": "library body"
                    },
                    {
                        "type": "tool_result",
                        "tool_use_id": "tool-before",
                        "content": "manifest body"
                    },
                    {"type": "tool_result", "tool_use_id": "", "content": "empty id"},
                    {"type": "tool_result", "tool_use_id": false, "content": "wrong id"}
                ]
            }
        }),
        serde_json::json!({
            "type": "assistant",
            "isMeta": false,
            "timestamp": "2026-04-13T10:00:03Z",
            "message": {
                "content": [
                    {"type": "text", "text": "Continue."},
                    {
                        "type": "tool_use",
                        "id": "tool-explicit-false",
                        "name": "Glob",
                        "input": {"pattern": "src/**/*.rs"}
                    }
                ]
            }
        }),
        serde_json::json!({
            "type": "assistant",
            "isMeta": true,
            "timestamp": "2026-04-13T10:00:04Z",
            "message": {"content": [{"type": "text", "text": "€".repeat(5000)}]}
        }),
        serde_json::json!({
            "type": "user",
            "isCompactSummary": true,
            "timestamp": "2026-04-13T10:00:05Z",
            "message": {"content": "Compacted context"}
        }),
        serde_json::json!({
            "type": "assistant",
            "isSidechain": true,
            "timestamp": "2026-04-13T10:00:06Z",
            "cwd": "/tmp/sidechain",
            "message": {"content": [
                {"type": "text", "text": "Hidden sidechain"},
                {"type": "tool_use", "id": "hidden-edit", "name": "Edit", "input": {"file_path": "src/lib.rs", "old_string": "a", "new_string": "b"}}
            ]}
        }),
        serde_json::json!({
            "type": "assistant",
            "isMeta": true,
            "isSidechain": true,
            "timestamp": "2026-04-13T10:00:07Z",
            "message": {"content": "Explicit sidechain metadata"}
        }),
    ];
    let mut file = fs::File::create(&path).unwrap();
    for line in lines {
        writeln!(file, "{line}").unwrap();
    }

    let parsed = parse_conversation_jsonl(&path, 0, true).unwrap();

    assert_eq!(parsed.messages.len(), 3);
    assert!(parsed.messages.iter().all(|message| message.content != "Hidden sidechain"));
    assert_eq!(parsed.usage_events.len(), 0);
    assert_eq!(parsed.events.len(), 13);
    assert_eq!(parsed.events[0].message_seq, Some(0));
    assert_eq!(parsed.events[0].tool_call_id.as_deref(), Some("tool-before"));
    assert_eq!(parsed.events[1].message_seq, Some(1));
    assert_eq!(parsed.events[1].tool_call_id.as_deref(), Some("tool-after"));
    assert_eq!(parsed.events[2].tool_call_id, None);
    assert_eq!(parsed.events[3].tool_call_id, None);
    assert_eq!(parsed.events[4].name.as_deref(), Some("Read result"));
    assert_eq!(parsed.events[4].tool_call_id.as_deref(), Some("tool-after"));
    assert_eq!(parsed.events[5].name, None);
    assert_eq!(parsed.events[5].tool_call_id.as_deref(), Some("tool-before"));
    assert_eq!(parsed.events[6].tool_call_id, None);
    assert_eq!(parsed.events[7].tool_call_id, None);
    assert_eq!(parsed.events[8].source_event_id.as_deref(), Some("3:1"));
    assert_eq!(parsed.events[8].message_seq, Some(2));
    assert_eq!(parsed.events[8].is_meta, Some(false));
    assert_eq!(parsed.events[9].source_event_id.as_deref(), Some("4"));
    assert_eq!(parsed.events[9].is_meta, Some(true));
    assert_eq!(parsed.events[9].visibility, None);
    let summary = parsed.events[9].summary.as_deref().unwrap();
    assert!(summary.ends_with('…'));
    assert!(summary.len() <= 4099);
    assert_eq!(parsed.events[10].source_event_id.as_deref(), Some("5"));
    assert_eq!(parsed.events[10].summary.as_deref(), Some("Compacted context"));
    assert_eq!(parsed.events[10].is_meta, Some(true));
    assert_eq!(parsed.events[11].visibility, Some(EvidenceVisibility::Hidden));
    assert_eq!(parsed.events[11].message_seq, None);
    assert_eq!(parsed.events[11].tool_call_id.as_deref(), Some("hidden-edit"));
    assert_eq!(parsed.events[11].files[0].cwd.as_deref(), Some("/tmp/sidechain"));
    assert_eq!(parsed.events[12].summary.as_deref(), Some("Explicit sidechain metadata"));
    assert_eq!(parsed.events[12].is_meta, Some(true));
    assert_eq!(parsed.events[12].visibility, None);

    fs::remove_dir_all(&root).unwrap();
}
#[test]
fn parse_claude_session_file_uses_jsonl_cwd_between_session_index_and_entry_hint() {
    let root = temp_claude_root("cwd");
    let project = root.join("projects").join("-tmp-encoded");
    fs::create_dir_all(&project).unwrap();
    let path = project.join("cwd-session.jsonl");
    let line = serde_json::json!({
        "type": "user",
        "cwd": "/tmp/from-jsonl",
        "message": {"content": "hello"},
        "timestamp": "2026-04-13T10:00:00Z"
    });
    let mut f = fs::File::create(&path).unwrap();
    writeln!(f, "{line}").unwrap();
    let mtime = file_scan::stat_mtime_ms(&path).unwrap();

    let entry = FileScanEntry {
        session_id: "cwd-session".to_string(),
        stat_target: path.clone(),
        directory: Some("/tmp/from-entry".to_string()),
    };
    let indexes = SessionIndexes::default();
    let raw = parse_claude_session_file(entry, mtime, &indexes, true).unwrap().unwrap();
    assert_eq!(raw.directory.as_deref(), Some("/tmp/from-jsonl"));
    assert_eq!(raw.duration_minutes, Some(0));
    assert_eq!(raw.source_file_path.as_deref(), path.to_str());

    let entry = FileScanEntry {
        session_id: "cwd-session".to_string(),
        stat_target: path,
        directory: Some("/tmp/from-entry".to_string()),
    };
    let indexes = SessionIndexes {
        live: HashMap::from([(
            "cwd-session".to_string(),
            SessionMeta {
                cwd: Some("/tmp/from-index".to_string()),
                started_at: None,
                entrypoint: None,
            },
        )]),
        project_summaries: HashMap::new(),
    };
    let raw = parse_claude_session_file(entry, mtime, &indexes, true).unwrap().unwrap();
    assert_eq!(raw.directory.as_deref(), Some("/tmp/from-index"));
    assert_eq!(raw.started_at, 1_776_074_400_000);

    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn claude_code_event_execution_and_truncation_export_valid_atif_v2() {
    let root = temp_claude_root("atif-v44-events");
    let proj = root.join("projects").join("-tmp-repo");
    fs::create_dir_all(&proj).unwrap();
    let big_out = format!("Exit code 2\n{}", "b".repeat(5000));
    let lines = [
        serde_json::json!({"type":"user","cwd":"/tmp/repo","truncated":true,"originalBytes":12345,"timestamp":"2026-06-01T10:00:00Z","message":{"role":"user","content":"Run tests"}}),
        serde_json::json!({"type":"assistant","requestId":"req-e1","timestamp":"2026-06-01T10:00:01Z","message":{"id":"msg_e1","model":"claude-sonnet-4-6","role":"assistant","content":[{"type":"text","text":"Running bash."},{"type":"tool_use","id":"toolu_bash_1","name":"Bash","truncated":true,"originalBytes":6144,"input":{"command":"cargo test"}},{"type":"tool_use","id":"toolu_read_1","name":"Read","input":{"file_path":"log.txt"}},{"type":"tool_use","id":"toolu_bg_1","name":"Bash","input":{"command":"sleep 300"}}]}}),
        serde_json::json!({"type":"user","timestamp":"2026-06-01T10:00:05Z","toolUseResult":{"stderr":"error[E0425]: missing symbol","persistedOutputSize":9876,"durationMs":4000},"message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"toolu_bash_1","is_error":true,"content":big_out}]}}),
        serde_json::json!({"type":"user","timestamp":"2026-06-01T10:00:06Z","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"toolu_read_1","content":"Exit code 9\nplain file content"}]}}),
        serde_json::json!({"type":"user","timestamp":"2026-06-01T10:00:07Z","toolUseResult":{"timedOutAfterMs":120000,"backgroundTaskId":"bg-1","interrupted":false},"message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"toolu_bg_1","is_error":false,"content":"Moved to background task bg-1"}]}}),
    ];
    fs::write(
        proj.join("exec-trunc-v44.jsonl"),
        lines.iter().map(ToString::to_string).collect::<Vec<_>>().join("\n"),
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
    let out_file = root.join("exec-trunc.atif.jsonl");
    fs::write(&out_file, &ndjson).unwrap();
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/contract_atif_v2.py");
    let py = if cfg!(windows) { "python" } else { "python3" };
    assert!(std::process::Command::new(py).arg(&script).arg(&out_file).status().unwrap().success());

    let records: Vec<Value> = ndjson.lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    let user =
        records.iter().find(|r| r["type"] == "step" && r["step"]["source"] == "user").unwrap();
    assert_eq!(
        user["step"]["content"][0]["modified_fields"]["text"]["truncation"]["original_bytes"],
        12_345
    );
    let agent =
        records.iter().find(|r| r["type"] == "step" && r["step"]["source"] == "agent").unwrap();
    let action = &agent["step"]["actions"][0];
    assert_eq!(action["canonical"]["shell_command"]["exit_code"], 2);
    assert_eq!(action["errored"], true);
    assert_eq!(action["error"]["message"], "error[E0425]: missing symbol");
    assert_eq!(action["start_time"], "2026-06-01T10:00:01Z");
    assert_eq!(action["end_time"], "2026-06-01T10:00:05Z");
    assert_eq!(action["modified_fields"]["arguments"]["truncation"]["original_bytes"], 6144);
    assert_eq!(action["modified_fields"]["output"]["truncation"]["original_bytes"], 9876);
    let read_action = &agent["step"]["actions"][1];
    assert_eq!(read_action["action_id"], "toolu_read_1");
    assert!(read_action.get("errored").is_none());
    assert!(read_action.get("error").is_none());
    let bg_action = &agent["step"]["actions"][2];
    assert_eq!(bg_action["action_id"], "toolu_bg_1");
    assert_eq!(bg_action["errored"], false);
    assert!(bg_action.get("error").is_none());

    fs::remove_dir_all(&root).unwrap();
}
