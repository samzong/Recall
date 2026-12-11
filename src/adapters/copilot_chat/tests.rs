use super::parse::{ChatProvider, classify_chat_provider, messages_from_doc};
use super::*;
use crate::adapters::test_support::store as setup_store;
use crate::types::{
    CommandEvidenceStatus, EvidenceVisibility, FileEvidenceKind, FileOperation, Role, Session,
};

fn temp_root(label: &str) -> PathBuf {
    let root =
        std::env::temp_dir().join(format!("recall-cch-test-{}-{}", label, uuid::Uuid::new_v4()));
    fs::create_dir_all(&root).unwrap();
    root
}

fn write_jsonl(path: &Path, lines: &[&str]) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, lines.join("\n") + "\n").unwrap();
}

fn sample_jsonl_lines() -> [&'static str; 4] {
    [
        r#"{"kind":0,"v":{"version":3,"creationDate":1700000000000,"customTitle":"Fix login","sessionId":"sess-1","requests":[],"lastMessageDate":1700000005000}}"#,
        r#"{"kind":1,"k":["requests",0],"v":{"requestId":"r1","timestamp":1700000001000,"message":{"text":"hello"},"response":[]}}"#,
        r#"{"kind":1,"k":["requests",0,"response"],"v":[{"kind":"thinking","value":"plan"},{"kind":"toolInvocationSerialized","toolId":"copilot_createFile","toolCallId":"jsonl-call","toolSpecificData":{"kind":"input","rawInput":{"filePath":"/tmp/new.rs","content":"new"}},"isComplete":true,"isConfirmed":{"type":5}},{"kind":"textEditGroup","uri":{"scheme":"file","path":"/tmp/new.rs"},"edits":[[{"range":{"startLineNumber":1,"startColumn":1,"endLineNumber":1,"endColumn":1},"text":"new"}]],"done":true},{"value":"Hi there."}]}"#,
        r#"{"kind":1,"k":["responderUsername"],"v":"GitHub Copilot"}"#,
    ]
}

#[test]
fn parse_jsonl_replays_patches_and_skips_thinking() {
    let root = temp_root("jsonl");
    let path = root.join("sess-1.jsonl");
    write_jsonl(&path, &sample_jsonl_lines());

    let session = parse_chat_session_for_entry(
        FileScanEntry {
            session_id: "sess-1".to_string(),
            stat_target: path,
            directory: Some("/tmp/proj".to_string()),
        },
        99,
    )
    .unwrap()
    .unwrap();

    assert_eq!(session.source_id, "sess-1");
    assert_eq!(session.directory.as_deref(), Some("/tmp/proj"));
    assert_eq!(session.custom_title.as_deref(), Some("Fix login"));
    assert_eq!(session.started_at, 1_700_000_000_000);
    assert_eq!(session.updated_at, Some(99));
    assert_eq!(session.messages.len(), 2);
    assert_eq!(session.messages[0].role, Role::User);
    assert_eq!(session.messages[0].content, "hello");
    assert_eq!(session.messages[1].role, Role::Assistant);
    assert_eq!(session.messages[1].content, "Hi there.");
    assert_eq!(session.events.len(), 2);
    assert_eq!(session.events[0].status.as_deref(), Some("skipped"));
    assert_eq!(session.events[0].tool_call_id.as_deref(), Some("jsonl-call"));
    assert_eq!(session.events[0].files[0].kind, FileEvidenceKind::Call);
    assert_eq!(session.events[1].files[0].kind, FileEvidenceKind::Observation);
    assert_eq!(session.events[1].source_event_id.as_deref(), Some("r1"));
    assert!(session.events[1].tool_call_id.is_none());

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn parse_json_snapshot_extracts_requests() {
    let root = temp_root("json");
    let path = root.join("sess-2.json");
    let payload = "€★".repeat(3000);
    let doc = serde_json::json!({
        "version": 3, "sessionId": "sess-2", "creationDate": 1700000000000i64,
        "customTitle": "Old chat", "responderUsername": "GitHub Copilot",
        "requests": [{"requestId": "request-2", "timestamp": 1700000001000i64, "message": {"text": "translate this"}, "response": [
            {"kind": "toolInvocationSerialized", "toolId": "copilot_readFile", "toolCallId": "read-1", "isComplete": true, "isConfirmed": true, "toolSpecificData": {"kind": "input", "rawInput": {"filePath": "/tmp/a.rs"}}, "resultDetails": {"input": "read", "output": [{"type": "embed", "value": payload}], "isError": false}},
            {"kind": "toolInvocationSerialized", "toolId": "copilot_multiReplaceString", "toolCallId": "edit-1", "isComplete": true, "isConfirmed": {"type": 0}, "toolSpecificData": {"kind": "input", "rawInput": {"replacements": [{"filePath": "/tmp/a.rs", "newString": "new"}, {"filePath": "/tmp/b.rs", "newString": "other"}]}}},
            {"kind": "toolInvocationSerialized", "toolId": "copilot_applyPatch", "toolCallId": "patch-1", "isComplete": true, "toolSpecificData": {"kind": "input", "rawInput": {"input": "*** Begin Patch\n*** Delete File: a.rs\n*** Add File: c.rs\n+new\n*** End Patch"}}, "resultDetails": {"input": "patch", "output": "partial failure", "isError": true}},
            {"kind": "textEditGroup", "uri": {"scheme": "file", "path": "/tmp/b.rs"}, "edits": [[{"range": {"startLineNumber": 1, "startColumn": 1, "endLineNumber": 1, "endColumn": 1}, "text": "new"}]], "state": {"sha1": "hash", "applied": 0}, "done": true},
            {"kind": "toolInvocationSerialized", "toolId": "other", "toolCallId": "refs", "isComplete": true, "resultDetails": [{"scheme": "file", "path": "/tmp/reference-only.rs"}]},
            {"kind": "toolInvocationSerialized", "toolId": "run_in_terminal", "toolCallId": "cmd", "isComplete": true, "toolSpecificData": {"kind": "terminal", "commandLine": {"original": "mv wrong-original wrong-target", "userEdited": "mv before.rs after.rs", "toolEdited": "mv wrong-tool wrong-target", "forDisplay": "mv wrong-display wrong-target"}, "cwd": {"scheme": "file", "path": "/actual/terminal"}, "terminalCommandOutput": {"text": "failed", "truncated": true}, "terminalCommandState": {"exitCode": 1}}},
            {"value": "done"}
        ]}]
    });
    fs::write(&path, doc.to_string()).unwrap();

    let session = parse_chat_session_for_entry(
        FileScanEntry {
            session_id: "sess-2".to_string(),
            stat_target: path.clone(),
            directory: None,
        },
        1,
    )
    .unwrap()
    .unwrap();

    assert_eq!(session.messages.len(), 2);
    assert_eq!(session.messages[0].content, "translate this");
    assert_eq!(session.messages[1].content, "done");
    assert_eq!(session.custom_title.as_deref(), Some("Old chat"));
    assert_eq!(session.events.len(), 10);
    assert_eq!(session.events[0].files[0].operation, FileOperation::Read);
    assert_eq!(session.events[1].status.as_deref(), Some("success"));
    assert!(session.events[1].attrs_json.as_deref().unwrap().contains(&payload));
    assert!(session.events[1].files.is_empty());
    assert_eq!(session.events[2].status.as_deref(), Some("denied"));
    assert_eq!(
        session.events[2].files.iter().map(|file| file.path.as_str()).collect::<Vec<_>>(),
        vec!["/tmp/a.rs", "/tmp/b.rs"]
    );
    assert_eq!(session.events[3].files[0].operation, FileOperation::Delete);
    assert!(session.events[3].status.is_none());
    assert_eq!(session.events[4].status.as_deref(), Some("error"));
    assert_eq!(session.events[5].files[0].kind, FileEvidenceKind::Observation);
    assert!(session.events[5].tool_call_id.is_none());
    assert!(session.events[5].status.is_none());
    assert!(session.events[6].files.is_empty());
    assert!(session.events[7].files.is_empty());
    assert!(session.events[7].status.is_none());
    assert_eq!(session.events[8].kind, "command");
    assert_eq!(session.events[8].command_evidence_status, Some(CommandEvidenceStatus::Complete));
    assert_eq!(
        session.events[8].files.iter().map(|file| file.path.as_str()).collect::<Vec<_>>(),
        vec!["before.rs", "after.rs"]
    );
    assert!(
        session.events[8].files.iter().all(|file| file.cwd.as_deref() == Some("/actual/terminal")
            && file.kind == FileEvidenceKind::Command)
    );
    assert!(session.events[8].status.is_none());
    assert_eq!(session.events[9].status.as_deref(), Some("error"));
    assert!(
        session.events.iter().all(|event| event.source_event_id.as_deref() == Some("request-2")
            && event.message_seq == Some(0))
    );

    for data in [
        serde_json::json!({"kind": "terminal", "commandLine": {"original": "mv old.rs new.rs", "toolEdited": "mv chosen.rs target.rs"}}),
        serde_json::json!({"kind": "terminal", "command": "mv chosen.rs target.rs", "language": "shellscript"}),
        serde_json::json!({"kind": "input", "rawInput": "{\"command\":\"mv chosen.rs target.rs\"}"}),
    ] {
        let mut doc = doc.clone();
        doc["requests"][0]["response"] = serde_json::json!([{"kind": "toolInvocationSerialized", "toolId": "run_in_terminal", "toolCallId": "cwd-unknown", "toolSpecificData": data}]);
        fs::write(&path, doc.to_string()).unwrap();
        let session = parse_chat_session_for_entry(
            FileScanEntry {
                session_id: "sess-2".to_string(),
                stat_target: path.clone(),
                directory: Some("/misleading/workspace".to_string()),
            },
            1,
        )
        .unwrap()
        .unwrap();
        let event = &session.events[0];
        assert_eq!(event.command_evidence_status, Some(CommandEvidenceStatus::Unsupported));
        assert_eq!(event.files[0].path, "chosen.rs");
        assert!(event.files.iter().all(|file| file.cwd.is_none() && file.target.is_none()));
        assert!(event.status.is_none());
    }
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn truncated_jsonl_keeps_replayed_prefix() {
    let root = temp_root("trunc");
    let path = root.join("trunc.jsonl");
    write_jsonl(
        &path,
        &[
            r#"{"kind":0,"v":{"version":3,"creationDate":1,"responderUsername":"GitHub Copilot","requests":[{"timestamp":2,"message":{"text":"keep"},"response":[{"value":"ok"}]}]}}"#,
            r#"{"kind":1,"k":["requests",0,"response""#,
        ],
    );
    let session = parse_chat_session_for_entry(
        FileScanEntry { session_id: "trunc".to_string(), stat_target: path, directory: None },
        1,
    )
    .unwrap()
    .unwrap();
    assert_eq!(session.messages[0].content, "keep");
    assert_eq!(session.messages[1].content, "ok");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn jsonl_rejects_corrupt_middle() {
    let root = temp_root("corrupt");
    let path = root.join("middle.jsonl");
    write_jsonl(
        &path,
        &[
            r#"{"kind":0,"v":{"responderUsername":"GitHub Copilot","requests":[{"message":{"text":"question A"},"response":[]},{"message":{"text":"question B"},"response":[]}]}}"#,
            r#"{"kind":2,"k":["requests"],"i":0,"v":[BROKEN"#,
            r#"{"kind":1,"k":["requests",0,"response"],"v":[{"value":"answer for B"}]}"#,
        ],
    );
    assert!(
        parse_chat_session_for_entry(
            FileScanEntry { session_id: "middle".into(), stat_target: path, directory: None },
            1,
        )
        .unwrap()
        .is_none()
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn jsonl_rejects_read_errors() {
    let root = temp_root("read-error");
    let path = root.join("read-error.jsonl");
    let initial = sample_jsonl_lines().join("\n") + "\n";
    for suffix in [b"\xff\n".as_slice(), b"{broken\n \n\xff\n"] {
        fs::write(&path, [initial.as_bytes(), suffix].concat()).unwrap();
        assert!(load_chat_document(&path).is_none());
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn jsonl_rejects_invalid_mutations() {
    let root = temp_root("invalid-mutation");
    let path = root.join("invalid.jsonl");
    let initial = r#"{"kind":0,"v":{"requests":[{"response":[]}]}}"#;
    let mutations = [
        r#"{"kind":1,"k":["requests",100000],"v":{}}"#,
        r#"{"kind":1,"k":["requests",100000,"response"],"v":[]}"#,
        r#"{"kind":2,"k":["requests",100000],"v":[]}"#,
        r#"{"kind":2,"k":["requests",100000,"response"],"v":[]}"#,
        r#"{"kind":3,"k":["requests",100000,"response"]}"#,
        r#"{"kind":3,"k":["requests",1]}"#,
        r#"{"kind":1,"k":["requests",1,"response"],"v":[]}"#,
        r#"{"kind":1,"k":["requests",-1],"v":{}}"#,
        r#"{"kind":1,"k":["requests",0.5],"v":{}}"#,
        r#"{"kind":1,"k":["requests",true],"v":{}}"#,
        r#"{"kind":1,"k":"requests","v":[]}"#,
        r#"{"kind":1,"v":[]}"#,
        r#"{"kind":1,"k":["requests"]}"#,
        r#"{"kind":2,"k":["requests"],"i":2}"#,
        r#"{"kind":2,"k":["requests"],"i":-1}"#,
        r#"{"kind":2,"k":["requests"],"i":0.5}"#,
        r#"{"kind":2,"k":["requests"],"i":"0"}"#,
        r#"{"kind":2,"k":["requests"],"v":{}}"#,
        r#"{"kind":2,"k":[],"v":[]}"#,
        r#"{"kind":3,"k":[]}"#,
        r#"{"kind":4,"k":["requests"]}"#,
        r#"{"kind":1.5,"k":["requests"],"v":[]}"#,
        r#"{"k":["requests"],"v":[]}"#,
        r#"{"kind":0}"#,
    ];
    for mutation in mutations {
        write_jsonl(&path, &[initial, mutation, initial]);
        assert!(load_chat_document(&path).is_none(), "{mutation}");
    }
    for mutation in &mutations[..4] {
        write_jsonl(&path, &[mutation, initial]);
        assert!(load_chat_document(&path).is_none(), "{mutation}");
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn collect_prefers_jsonl_over_json_and_reads_workspace_folder() {
    let root = temp_root("collect");
    let user = root.join("User");
    let ws = user.join("workspaceStorage").join("abc");
    fs::create_dir_all(ws.join("chatSessions")).unwrap();
    fs::write(ws.join("workspace.json"), r#"{"folder":"file:///Users/x/git/foo%20bar"}"#).unwrap();
    write_jsonl(&ws.join("chatSessions").join("sess-1.jsonl"), &sample_jsonl_lines());
    fs::write(ws.join("chatSessions").join("sess-1.json"), r#"{"requests":[]}"#).unwrap();
    fs::create_dir_all(user.join("globalStorage").join("emptyWindowChatSessions")).unwrap();
    write_jsonl(
        &user.join("globalStorage").join("emptyWindowChatSessions").join("empty.jsonl"),
        &[r#"{"kind":0,"v":{"version":3,"requests":[]}}"#],
    );

    let entries = collect_chat_entries(&[user]);
    assert_eq!(entries.len(), 2);
    let sess = entries.iter().find(|entry| entry.session_id == "sess-1").unwrap();
    assert!(sess.stat_target.extension().unwrap() == "jsonl");
    assert_eq!(sess.directory.as_deref(), Some("/Users/x/git/foo bar"));

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn jsonl_kind_two_pushes_and_kind_three_deletes() {
    let root = temp_root("push");
    let path = root.join("sess-push.jsonl");
    write_jsonl(
        &path,
        &[
            r#"{"kind":0,"v":{"version":3,"responderUsername":"GitHub Copilot","requests":[{"timestamp":1,"message":{"text":"hello"},"response":[]}]}}"#,
            r#"{"kind":2,"k":["requests",0,"response"],"v":[{"value":"Hi."}]}"#,
            r#"{"kind":3,"k":["requests",0,"response",0]}"#,
            r#"{"kind":2,"k":["requests",0,"response"],"v":[{"value":"Hello."}]}"#,
        ],
    );
    let session = parse_chat_session_for_entry(
        FileScanEntry { session_id: "sess-push".to_string(), stat_target: path, directory: None },
        1,
    )
    .unwrap()
    .unwrap();
    assert_eq!(session.messages.len(), 2);
    assert_eq!(session.messages[1].content, "Hello.");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn sync_tombstones_only_explicit_other_provider_and_can_rebuild() {
    let root = temp_root("reconcile");
    let user = root.join("User");
    let dir = user.join("globalStorage").join("emptyWindowChatSessions");
    fs::create_dir_all(&dir).unwrap();
    let other_path = dir.join("other.json");
    fs::write(
        &other_path,
        r#"{"responderUsername":"Other Agent","requests":[{"message":{"text":"other"},"response":[{"value":"answer"}]}]}"#,
    )
    .unwrap();
    fs::write(
        dir.join("unknown.json"),
        r#"{"requests":[{"message":{"text":"unknown"},"response":[{"value":"answer"}]}]}"#,
    )
    .unwrap();
    fs::write(
        dir.join("copilot.json"),
        r#"{"responderUsername":"GitHub Copilot","requests":[{"message":{"text":"copilot"},"response":[{"value":"answer"}]}]}"#,
    )
    .unwrap();

    let store = setup_store();
    for source_id in ["other", "unknown"] {
        store
            .insert_session(&Session {
                source: "copilot-chat".to_string(),
                source_id: source_id.to_string(),
                title: "existing".to_string(),
                updated_at: file_scan::stat_mtime_ms(&dir.join(format!("{source_id}.json"))),
                message_count: 2,
                ..crate::types::test_support::session(&format!("internal-{source_id}"))
            })
            .unwrap();
    }
    let context = AdapterSyncContext::from_store_for_test(&store, "copilot-chat").unwrap();
    let output = scan_chat_entries_for_sync(
        collect_chat_entries(std::slice::from_ref(&user)),
        &context,
        Some(i64::MAX),
        false,
        false,
    )
    .unwrap();
    assert!(matches!(
        output.reconcile,
        Some(ReconcilePlan::ExactTombstones(ids)) if ids == HashSet::from(["other".to_string()])
    ));
    assert!(output.scan.sessions.is_empty());

    fs::write(
        &other_path,
        r#"{"responderUsername":"GitHub Copilot","requests":[{"message":{"text":"restored"},"response":[{"value":"answer"}]}]}"#,
    )
    .unwrap();
    let rebuilt = scan_chat_entries_for_sync(
        collect_chat_entries(&[user]),
        &AdapterSyncContext::empty_for_test("copilot-chat"),
        None,
        true,
        true,
    )
    .unwrap();
    assert!(matches!(
        rebuilt.reconcile,
        Some(ReconcilePlan::ExactTombstones(ids)) if ids.is_empty()
    ));
    assert!(rebuilt.scan.sessions.iter().any(|session| session.source_id == "other"));
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn collect_includes_transferred_chat_sessions() {
    let root = temp_root("xfer");
    let user = root.join("User");
    write_jsonl(
        &user.join("globalStorage").join("transferredChatSessions").join("moved.jsonl"),
        &sample_jsonl_lines(),
    );
    let entries = collect_chat_entries(&[user]);
    assert!(entries.iter().any(|entry| entry.session_id == "moved"));
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn hidden_requests_are_skipped() {
    let doc = serde_json::json!({
        "creationDate": 1,
        "responderUsername": "GitHub Copilot",
        "requests": [{"message": {"text": "preceding"}, "response": [{"value": "preceding answer"}]}, {
            "hiddenFromTranscript": true,
            "timestamp": 2,
            "message": {"text": "secret"},
            "response": [{"value": "nope"}, {"kind": "toolInvocationSerialized", "toolId": "copilot_createFile", "toolCallId": "hidden-call", "isComplete": true, "toolSpecificData": {"kind": "input", "rawInput": {"filePath": "/tmp/hidden.rs", "content": "secret"}}}, {"kind": "textEditGroup", "uri": "file:///tmp/hidden.rs", "edits": [], "done": true}]
        }, {
            "timestamp": 3,
            "message": {"text": "visible"},
            "response": [{"value": "ok"}, {"kind": "toolInvocationSerialized", "toolId": "copilot_createFile", "presentation": "hidden", "toolSpecificData": {"kind": "input", "rawInput": {"filePath": "/tmp/presentation.rs"}}}, {"kind": "toolInvocationSerialized", "toolId": "copilot_createFile", "presentation": "hiddenAfterComplete", "isComplete": true}]
        }]
    });
    let parsed = messages_from_doc(&doc, 10, None);
    assert_eq!(parsed.messages.len(), 4);
    assert_eq!(parsed.messages[0].content, "preceding");
    assert_eq!(parsed.messages[2].content, "visible");
    assert_eq!(parsed.events.len(), 4);
    assert!(parsed.events.iter().all(|event| event.visibility == Some(EvidenceVisibility::Hidden)
        && event.message_seq.is_none()
        && event.status.is_none()));
    assert_eq!(parsed.events[0].tool_call_id.as_deref(), Some("hidden-call"));
    assert_eq!(parsed.events[0].files[0].kind, FileEvidenceKind::Call);
    assert_eq!(parsed.events[1].files[0].kind, FileEvidenceKind::Observation);
    assert_eq!(classify_chat_provider(&doc), ChatProvider::Copilot);
}
