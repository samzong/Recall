use super::*;
use crate::adapters::test_support::{
    seed_empty_event_state, seed_empty_metadata_state, seed_empty_usage_state, store as setup_store,
};
use crate::types::Session;

fn temp_root(label: &str) -> PathBuf {
    let root =
        std::env::temp_dir().join(format!("recall-cline-test-{}-{}", label, uuid::Uuid::new_v4()));
    fs::create_dir_all(&root).unwrap();
    root
}

fn write_task(root: &Path, task_id: &str, messages: &str) -> PathBuf {
    let task_dir = root.join(task_id);
    fs::create_dir_all(&task_dir).unwrap();
    let path = task_dir.join("ui_messages.json");
    fs::write(&path, messages).unwrap();
    path
}

fn make_existing_session(source_id: &str, updated_at: i64, message_count: u32) -> Session {
    Session {
        source: "cline".to_string(),
        source_id: source_id.to_string(),
        title: "existing".to_string(),
        updated_at: Some(updated_at),
        message_count,
        ..crate::types::test_support::session(&format!("internal-{source_id}"))
    }
}

#[test]
fn load_ui_messages_parses_text_and_feedback() {
    let root = temp_root("parse");
    let messages_json = r#"[
        {"ts": 1000, "type": "say", "say": "text", "text": "hello world"},
        {"ts": 2000, "type": "say", "say": "text", "text": "hi there"},
        {"ts": 3000, "type": "say", "say": "user_feedback", "text": "fix it"},
        {"ts": 4000, "type": "say", "say": "tool", "text": "{\"tool\":\"readFile\",\"path\":\"foo.txt\"}"}
    ]"#;
    let path = write_task(&root, "1000", messages_json);

    let (msgs, events) = load_ui_records(&path).unwrap();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].kind, "approval");
    assert_eq!(events[0].files[0].path, "foo.txt");
    assert_eq!(events[0].message_seq, Some(2));
    assert_eq!(events[0].status, None);
    assert!(events[0].attrs_json.as_ref().unwrap().contains("readFile"));
    assert_eq!(msgs.len(), 3);
    assert!(matches!(msgs[0].role, Role::User));
    assert_eq!(msgs[0].content, "hello world");
    assert!(matches!(msgs[1].role, Role::Assistant));
    assert_eq!(msgs[1].content, "hi there");
    assert!(matches!(msgs[2].role, Role::User));
    assert_eq!(msgs[2].content, "fix it");

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn load_ui_messages_question_type() {
    let root = temp_root("question");
    let messages_json = r#"[
        {"ts": 1000, "type": "say", "say": "task", "text": "do something"},
        {"ts": 2000, "type": "say", "say": "text", "text": "ok, let me check"},
        {"ts": 3000, "type": "question", "question": "Which option would you like to choose?"},
        {"ts": 4000, "type": "say", "say": "text", "text": "Continuing with your selection"}
    ]"#;
    let path = write_task(&root, "3000", messages_json);

    let msgs = load_ui_messages(&path).unwrap();
    assert_eq!(msgs.len(), 4);
    assert!(matches!(msgs[0].role, Role::User));
    assert_eq!(msgs[0].content, "do something");
    assert!(matches!(msgs[1].role, Role::Assistant));
    assert_eq!(msgs[1].content, "ok, let me check");
    assert!(matches!(msgs[2].role, Role::Assistant));
    assert_eq!(msgs[2].content, "Which option would you like to choose?");
    assert!(matches!(msgs[3].role, Role::Assistant));
    assert_eq!(msgs[3].content, "Continuing with your selection");

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn tool_approvals_preserve_evidence_outside_discussion() {
    let root = temp_root("tools");
    let messages_json = r#"[
        {"ts": 1000, "type": "say", "say": "task", "text": "test tools"},
        {"ts": 2000, "type": "say", "say": "tool", "text": "{\"tool\":\"readFile\",\"path\":\"src/main.rs\"}"},
        {"ts": 3000, "type": "say", "say": "tool", "text": "{\"tool\":\"editedExistingFile\",\"path\":\"src/main.rs\"}"},
        {"ts": 4000, "type": "say", "say": "tool", "text": "{\"tool\":\"listFilesTopLevel\",\"path\":\"src\"}"},
        {"ts": 5000, "type": "say", "say": "tool", "text": "{\"tool\":\"searchFiles\",\"path\":\"vllm\",\"regex\":\"gelu\",\"filePattern\":\"*.py\"}"},
        {"ts": 6000, "type": "ask", "ask": "command", "text": "rm -rf build", "partial": true},
        {"ts": 7000, "type": "say", "say": "command_output", "text": "permission denied"},
        {"ts": 8000, "type": "ask", "ask": "tool", "text": "{incomplete", "partial": true},
        {"ts": 9000, "type": "say", "say": "text", "text": "Approval is needed because this changes your project."}
    ]"#;
    let path = write_task(&root, "1000", messages_json);

    let msgs = load_ui_messages(&path).unwrap();
    assert_eq!(msgs.len(), 2);
    assert_eq!(msgs[0].content, "test tools");
    assert_eq!(msgs[1].content, "Approval is needed because this changes your project.");
    let (_, events) = load_ui_records(&path).unwrap();
    assert_eq!(events.len(), 7);
    assert_eq!(events[4].kind, "approval");
    assert_eq!(events[5].kind, "observation");
    assert_eq!(events[6].kind, "approval");
    assert!(events.iter().all(|event| event.message_seq == Some(0) && event.status.is_none()));
    assert_eq!(
        serde_json::from_str::<Value>(events[6].attrs_json.as_deref().unwrap()).unwrap()["text"],
        "{incomplete"
    );
    assert_eq!(events[1].kind, "approval");
    assert_eq!(events[1].files[0].operation, FileOperation::Write);
    assert_eq!(events[1].status, None);
    assert!(events[2].files.is_empty());
    assert!(events[3].files.is_empty());

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn load_ui_messages_task_type_is_user() {
    let root = temp_root("tasktype");
    let messages_json = r#"[
        {"ts": 1000, "type": "say", "say": "task", "text": "fix the bug"},
        {"ts": 2000, "type": "say", "say": "checkpoint_created"},
        {"ts": 3000, "type": "say", "say": "api_req_started", "text": "{\"request\":\"<task>fix the bug</task>\"}"},
        {"ts": 4000, "type": "say", "say": "reasoning", "text": "The user wants to fix the bug"},
        {"ts": 5000, "type": "say", "say": "text", "text": "I found the issue"}
    ]"#;
    let path = write_task(&root, "3000", messages_json);

    let msgs = load_ui_messages(&path).unwrap();
    assert_eq!(msgs.len(), 3);
    assert!(matches!(msgs[0].role, Role::User));
    assert_eq!(msgs[0].content, "fix the bug");
    assert!(matches!(msgs[1].role, Role::Assistant));
    assert!(matches!(msgs[2].role, Role::Assistant));
    assert_eq!(msgs[2].content, "I found the issue");

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn collect_cline_entries_skips_dirs_without_ui_messages() {
    let root = temp_root("collect");
    let good = root.join("1765706891317");
    fs::create_dir_all(&good).unwrap();
    fs::write(good.join("ui_messages.json"), "[]").unwrap();

    let empty = root.join("019e6d8d-588b-7fd2-a326-c525469ed120");
    fs::create_dir_all(&empty).unwrap();

    fs::write(empty.join("api_conversation_history.json"), r#"[{"role":"assistant","content":[{"type":"tool_use","id":"only","name":"write_to_file","input":{"path":"only.rs"}}]}]"#).unwrap();
    let entries = legacy::collect_cline_entries(&root);
    assert_eq!(entries.len(), 2);
    let sessions = scan_task_dirs(std::slice::from_ref(&root), TaskDialect::Cline).unwrap();
    assert_eq!(sessions.len(), 1);
    assert!(sessions[0].messages.is_empty());
    assert_eq!(sessions[0].events[0].files[0].path, "only.rs");

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn collect_cline_entries_accepts_uuid_task_ids() {
    let root = temp_root("uuid-collect");
    let uuid = "019e6d8d-588b-7fd2-a326-c525469ed120";
    let task = root.join(uuid);
    fs::create_dir_all(&task).unwrap();
    fs::write(task.join("ui_messages.json"), "[]").unwrap();

    let entries = legacy::collect_cline_entries(&root);
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].session_id, uuid);

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn parse_cline_task_sets_started_at_from_dir_name() {
    let root = temp_root("startedat");
    let messages_json = r#"[
        {"ts": 1000, "type": "say", "say": "text", "text": "hello"}
    ]"#;
    let path = write_task(&root, "1765706891317", messages_json);
    let api_path = path.parent().unwrap().join("api_conversation_history.json");
    fs::write(&api_path, serde_json::json!([
        {"role":"assistant","id":"native-message","condenseParent":"summary-1","content":[
            {"type":"tool_use","id":"call-1","name":"write_to_file","input":{"path":"a.rs","content":"next"}},
            {"type":"tool_use","id":"call-2","name":"read_file","input":{"files":[{"path":"a.rs"},{"path":"b.rs"}]}}
        ]},
        {"role":"user","content":[{"type":"tool_result","tool_use_id":"call-1","is_error":true,"content":"denied"}]},
        {"role":"assistant","content":"<write_to_file><path>legacy.rs</path><content><read_file><path>not-a-call</path></read_file></content></write_to_file><read_file><args><file><path>a&amp;b.rs</path></file><file><path>c.rs</path></file></args></read_file>"},
        {"role":"user","content":[{"type":"text","text":"[write_to_file for 'legacy.rs'] Result:"},{"type":"text","text":"operation denied"}]}
    ]).to_string()).unwrap();
    let mtime = file_scan::stat_mtime_ms(&path).unwrap();

    let entry = FileScanEntry {
        session_id: "1765706891317".to_string(),
        stat_target: path.clone(),
        directory: None,
    };
    let raw = parse_cline_task(entry, mtime, TaskDialect::Cline).unwrap().unwrap();

    assert_eq!(raw.source_id, "1765706891317");
    assert_eq!(raw.started_at, 1765706891317);
    assert_eq!(raw.updated_at, Some(mtime));
    assert_eq!(raw.source_file_path.as_deref(), path.to_str());
    assert_eq!(raw.messages.len(), 1);

    assert_eq!(raw.events.len(), 6);
    assert!(raw.events.iter().all(|event| event.message_seq.is_none()));
    assert_eq!(raw.events[0].tool_call_id.as_deref(), Some("call-1"));
    assert_eq!(raw.events[0].source_path.as_deref(), api_path.to_str());
    assert!(raw.events[0].attrs_json.as_ref().unwrap().contains("condenseParent"));
    assert_eq!(raw.events[1].files.len(), 2);
    assert_eq!(raw.events[2].status.as_deref(), Some("error"));
    assert!(raw.events[2].files.is_empty());
    assert_eq!(raw.events[3].files[0].path, "legacy.rs");
    assert_eq!(
        raw.events[4].files.iter().map(|file| file.path.as_str()).collect::<Vec<_>>(),
        ["a&b.rs", "c.rs"]
    );
    assert!(raw.events[3].tool_call_id.is_none());
    assert_eq!(raw.events[5].kind, "tool_result");
    assert_eq!(raw.events[5].status, None);
    assert!(raw.events[5].attrs_json.as_ref().unwrap().contains("operation denied"));
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn parse_cline_task_sets_started_at_from_history_item_for_uuid() {
    let root = temp_root("uuid-startedat");
    let uuid = "019e6d8d-588b-7fd2-a326-c525469ed120";
    let messages_json = r#"[{"ts":1000,"type":"say","say":"text","text":"hello"}]"#;
    let path = write_task(&root, uuid, messages_json);
    fs::write(
        path.parent().unwrap().join("history_item.json"),
        r#"{"ts":1765706891317,"workspace":"/work/roo"}"#,
    )
    .unwrap();
    let mtime = file_scan::stat_mtime_ms(&path).unwrap();

    let entry = FileScanEntry { session_id: uuid.to_string(), stat_target: path, directory: None };
    let raw = parse_cline_task(entry, mtime, TaskDialect::Cline).unwrap().unwrap();
    assert_eq!(raw.source_id, uuid);
    assert_eq!(raw.started_at, 1765706891317);
    assert_eq!(raw.directory.as_deref(), Some("/work/roo"));

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn parse_cline_task_returns_none_for_invalid_json() {
    let root = temp_root("invalid");
    let task_dir = root.join("1000");
    fs::create_dir_all(&task_dir).unwrap();
    let path = task_dir.join("ui_messages.json");
    fs::write(&path, "not valid json").unwrap();
    let mtime = file_scan::stat_mtime_ms(&path).unwrap();

    let entry = FileScanEntry {
        session_id: "1000".to_string(),
        stat_target: path.clone(),
        directory: None,
    };
    let raw = parse_cline_task(entry, mtime, TaskDialect::Cline).unwrap();
    assert!(raw.is_none());

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn scan_for_sync_skips_unchanged_session() {
    let root = temp_root("skip");
    let messages_json = r#"[
        {"ts": 1000, "type": "say", "say": "text", "text": "hello"}
    ]"#;
    let path = write_task(&root, "1765706891317", messages_json);
    let mtime = file_scan::stat_mtime_ms(&path).unwrap();

    let store = setup_store();
    store.insert_session(&make_existing_session("1765706891317", mtime, 1)).unwrap();
    seed_empty_usage_state(&store, "cline", "1765706891317", USAGE_PARSER_VERSION, Some(mtime));

    let result = scan_task_dirs_for_sync(
        std::slice::from_ref(&root),
        &AdapterSyncContext::from_store_for_test(&store, "cline").unwrap(),
        None,
        false,
        TaskDialect::Cline,
    )
    .unwrap();
    assert_eq!(result.sessions.len(), 0);
    assert_eq!(result.stats.skipped_sessions, 1);
    let backfill = scan_task_dirs_for_sync(
        std::slice::from_ref(&root),
        &AdapterSyncContext::from_store_for_test(&store, "cline").unwrap(),
        None,
        true,
        TaskDialect::Cline,
    )
    .unwrap();
    assert_eq!(backfill.sessions.len(), 1);
    assert_eq!(backfill.sessions[0].event_parser_version, Some(EVENT_PARSER_VERSION));
    seed_empty_event_state(&store, "cline", "1765706891317", EVENT_PARSER_VERSION, Some(mtime));
    let refresh = scan_task_dirs_for_sync(
        std::slice::from_ref(&root),
        &AdapterSyncContext::from_store_for_test(&store, "cline").unwrap(),
        None,
        true,
        TaskDialect::Cline,
    )
    .unwrap();
    assert_eq!(refresh.sessions.len(), 1);
    assert!(refresh.sessions[0].refresh_session_on_metadata_backfill);
    seed_empty_metadata_state(&store, "cline", "1765706891317", METADATA_PARSER_VERSION);
    let current = scan_task_dirs_for_sync(
        std::slice::from_ref(&root),
        &AdapterSyncContext::from_store_for_test(&store, "cline").unwrap(),
        None,
        true,
        TaskDialect::Cline,
    )
    .unwrap();
    assert_eq!(current.stats.skipped_sessions, 1);
    let api = path.parent().unwrap().join("api_conversation_history.json");
    fs::write(&api, r#"[{"role":"assistant","content":[{"type":"tool_use","id":"new-call","name":"write_to_file","input":{"path":"new.rs"}}]}]"#).unwrap();
    fs::File::options()
        .write(true)
        .open(&api)
        .unwrap()
        .set_modified(
            std::time::UNIX_EPOCH + std::time::Duration::from_millis((mtime + 1000) as u64),
        )
        .unwrap();
    let changed = scan_task_dirs_for_sync(
        std::slice::from_ref(&root),
        &AdapterSyncContext::from_store_for_test(&store, "cline").unwrap(),
        None,
        false,
        TaskDialect::Cline,
    )
    .unwrap();
    assert_eq!(changed.sessions[0].events[0].files[0].path, "new.rs");
    assert_eq!(changed.sessions[0].updated_at, Some(mtime + 1000));
    assert_eq!(file_scan::stat_mtime_ms(&path), Some(mtime));
    let unstable = file_scan::run_file_scan_with_options_and_snapshot(
        &AdapterSyncContext::empty_for_test("cline"),
        None,
        Default::default(),
        legacy::collect_all_entries(std::slice::from_ref(&root)),
        legacy::task_snapshot,
        |entry, mtime| {
            let raw = parse_cline_task(entry, mtime, TaskDialect::Cline)?;
            fs::write(&api, "[]")?;
            Ok(raw)
        },
    )
    .unwrap();
    assert!(unstable.sessions.is_empty());
    assert_eq!(unstable.stats.unstable_sessions, 1);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn collect_all_entries_reads_every_host_dir() {
    let first = temp_root("host-a");
    let second = temp_root("host-b");
    write_task(&first, "1765706891317", "[]");
    write_task(&second, "1765706891318", "[]");

    let entries = legacy::collect_all_entries(&[first.clone(), second.clone()]);
    let mut ids: Vec<_> = entries.into_iter().map(|entry| entry.session_id).collect();
    ids.sort();
    assert_eq!(ids, vec!["1765706891317", "1765706891318"]);

    let _ = fs::remove_dir_all(&first);
    let _ = fs::remove_dir_all(&second);
}

#[test]
fn extract_directory_prefers_history_item_workspace() {
    let root = temp_root("history-workspace");
    let path =
        write_task(&root, "1765706891317", r#"[{"ts":1,"type":"say","say":"text","text":"hi"}]"#);
    fs::write(
        path.parent().unwrap().join("history_item.json"),
        r#"{"workspace":"/Users/x/git/samzong/Recall"}"#,
    )
    .unwrap();
    fs::write(
        path.parent().unwrap().join("task_metadata.json"),
        r#"{"files_in_context":[{"path":"/tmp/other/file.rs"}]}"#,
    )
    .unwrap();

    assert_eq!(legacy::extract_directory(&path).as_deref(), Some("/Users/x/git/samzong/Recall"));

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn extract_directory_falls_back_to_task_metadata() {
    let root = temp_root("metadata-workspace");
    let path =
        write_task(&root, "1765706891317", r#"[{"ts":1,"type":"say","say":"text","text":"hi"}]"#);
    fs::write(
        path.parent().unwrap().join("task_metadata.json"),
        r#"{"files_in_context":[{"path":"/repo/src/main.rs"}]}"#,
    )
    .unwrap();

    assert_eq!(legacy::extract_directory(&path).as_deref(), Some("/repo/src"));

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn scan_task_dirs_sets_roo_source_id_and_workspace() {
    let root = temp_root("roo-scan");
    let path = write_task(
        &root,
        "1765706891317",
        r#"[{"ts":1000,"type":"say","say":"task","text":"fix it"}]"#,
    );
    fs::write(
        path.parent().unwrap().join("history_item.json"),
        r#"{"workspace":"/work/roo-project"}"#,
    )
    .unwrap();

    let store = setup_store();
    let result = scan_task_dirs_for_sync(
        std::slice::from_ref(&root),
        &AdapterSyncContext::from_store_for_test(&store, "roo").unwrap(),
        None,
        false,
        TaskDialect::Roo,
    )
    .unwrap();
    assert_eq!(result.sessions.len(), 1);
    assert_eq!(result.sessions[0].source_id, "1765706891317");
    assert_eq!(result.sessions[0].directory.as_deref(), Some("/work/roo-project"));

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn is_cli_source_path_distinguishes_plugin_and_cli() {
    assert!(!legacy::is_cli_source_path(Some(
        "/host/User/globalStorage/saoudrizwan.claude-dev/tasks/1/ui_messages.json"
    )));
    assert!(legacy::is_cli_source_path(Some(
        "/Users/x/.cline/data/sessions/1788285868712_2wszo/1788285868712_2wszo.messages.json"
    )));
    assert!(!legacy::is_cli_source_path(None));
}
