use super::*;
use std::time::{Duration, UNIX_EPOCH};

fn fixtures_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/amp")
}

#[test]
fn amp_threads_dir_and_xdg_are_scanned_when_present() {
    let root = tempfile::tempdir().unwrap();
    let amp_dir = root.path().join("amp-threads");
    let xdg = root.path().join("xdg");
    fs::create_dir_all(&amp_dir).unwrap();
    fs::create_dir_all(xdg.join("amp/threads")).unwrap();
    let roots = thread_roots_from(
        Some(amp_dir.to_string_lossy().into_owned()),
        Some(xdg.to_string_lossy().into_owned()),
        Some(PathBuf::from("/unused")),
        None,
    );
    assert_eq!(roots, vec![amp_dir, xdg.join("amp/threads")]);
}

#[test]
fn vscode_threads3_and_threads_children_are_roots() {
    let config = tempfile::tempdir().unwrap();
    let storage = config.path().join("Code").join("User").join("globalStorage").join(EXTENSION_ID);
    fs::create_dir_all(storage.join("threads3")).unwrap();
    fs::create_dir_all(storage.join("threads")).unwrap();
    let roots = thread_roots_from(
        None,
        None,
        Some(PathBuf::from("/unused")),
        Some(config.path().to_path_buf()),
    );
    assert!(roots.contains(&storage.join("threads3")));
    assert!(roots.contains(&storage.join("threads")));
}

#[test]
fn parse_prefers_object_id_over_filename_thread_json() {
    let path = fixtures_dir().join("thread.json");
    let session = parse_thread_file(&path, None).unwrap().unwrap();
    assert_eq!(session.source_id, "T-0199aaaa-bbbb-7ccc-8ddd-eeeeffff0001");
    assert_eq!(session.custom_title.as_deref(), Some("Amp thread title"));
    assert_eq!(session.directory.as_deref(), Some("/tmp/amp-project"));
    assert_eq!(session.started_at, 1_700_000_000_000);
    assert_eq!(session.updated_at, Some(1_700_000_002_000));
    assert_eq!(session.messages.len(), 2);
    assert_eq!(session.messages[0].role, Role::User);
    assert_eq!(session.messages[0].content, "hello from amp");
    assert_eq!(session.messages[1].role, Role::Assistant);
    assert_eq!(session.messages[1].content, "hi back");
}

#[test]
fn parse_reads_thread_messages_wrapper() {
    let path = fixtures_dir().join("wrapped-thread.json");
    let session = parse_thread_file(&path, None).unwrap().unwrap();
    assert_eq!(session.source_id, "T-0199cccc-dddd-7eee-8fff-000011112222");
    assert_eq!(session.messages[0].content, "wrapped user");
    assert_eq!(session.messages[1].content, "wrapped assistant");
    let payload = "€★".repeat(3000);
    let value = serde_json::json!({
        "thread": { "id": "native", "env": {"initial": {"trees": [{"uri": "file:///tmp/work"}]}},
            "messages": [
                {"messageId": "m1", "role": "user", "content": [{"type": "text", "text": "update both files"}]},
                {"messageId": "m2", "role": "assistant", "created": 1700000004000i64, "content": [
                    {"type": "tool_use", "id": "read1", "name": "Read", "input": {"path": "a.rs"}},
                    {"type": "tool_use", "id": "edit1", "name": "edit_file", "input": {"path": "a.rs", "old_str": "a", "new_str": "b"}},
                    {"type": "tool_use", "id": "patch1", "name": "apply_patch", "input": {"patchText": "*** Begin Patch\n*** Update File: a.rs\n*** Move to: b.rs\n*** Add File: c.rs\n+new\n*** End Patch"}},
                    {"type": "tool_use", "id": "blank", "name": "create_file", "input": {"path": "   "}}
                ]},
                {"messageId": "m3", "role": "user", "created": 1700000005000i64, "content": [
                    {"type": "tool_result", "toolUseID": "read1", "run": {"status": "done", "result": payload}},
                    {"type": "tool_result", "toolUseID": "edit1", "run": {"status": "rejected-by-user"}},
                    {"type": "tool_result", "toolUseID": "patch1", "run": {"status": "error", "error": {"partialResult": {"files": [{"uri": "file:///tmp/work/b.rs"}, {"uri": "file:///tmp/work/c.rs"}]}}}},
                    {"type": "tool_use", "id": "wrong-role", "name": "create_file", "input": {"path": "not-a-call"}}
                ]}
            ]}
    });
    let session = parse_thread_value(&value, &path, None).unwrap();
    assert_eq!(session.messages.len(), 1);
    assert_eq!(session.events.len(), 7);
    assert_eq!(session.events[0].files[0].operation, FileOperation::Read);
    assert_eq!(session.events[1].files[0].operation, FileOperation::Write);
    assert!(session.events.iter().flat_map(|event| &event.files).all(|file| file.cwd.is_none()));
    assert_eq!(
        session.events[2]
            .files
            .iter()
            .map(|file| (&file.path, &file.operation))
            .collect::<Vec<_>>(),
        vec![
            (&"a.rs".to_string(), &FileOperation::MoveFrom),
            (&"b.rs".to_string(), &FileOperation::MoveTo),
            (&"c.rs".to_string(), &FileOperation::Write)
        ]
    );
    assert!(session.events[3].files.is_empty());
    assert_eq!(session.events[4].status.as_deref(), Some("done"));
    assert!(session.events[4].files.is_empty());
    assert!(session.events[4].attrs_json.as_deref().unwrap().contains(&payload));
    assert_eq!(session.events[5].status.as_deref(), Some("rejected-by-user"));
    assert_eq!(session.events[6].status.as_deref(), Some("error"));
    assert_eq!(session.events[6].files.len(), 2);
    assert!(session.events[6].files.iter().all(|file| file.kind == FileEvidenceKind::Observation));
    assert_eq!(session.events[6].tool_call_id.as_deref(), Some("patch1"));
    assert_eq!(session.events[6].source_event_id.as_deref(), Some("m3"));
    assert!(session.events.iter().all(|event| event.message_seq == Some(0)));
    assert_eq!(session.updated_at, Some(1700000005000));
    let mut value = value;
    value["thread"]["env"]["initial"]["trees"] = serde_json::json!([
        {"uri": "file:///wrong/first"}, {"uri": "file:///other/second"}
    ]);
    value["thread"]["messages"] = serde_json::json!([
        {"role": "assistant", "content": [
            {"type": "tool_use", "id": "bash", "name": "Bash", "input": {"cmd": "mv a.rs b.rs", "cwd": "/actual/base"}},
            {"type": "tool_use", "id": "shell", "name": "shell_command", "input": {"command": "git restore -- a.rs", "workdir": "/actual/other"}},
            {"type": "tool_use", "id": "async", "name": "async_shell_command", "input": {"command": "mv c.rs d.rs"}},
            {"type": "tool_use", "id": "dynamic", "name": "Bash", "input": {"cmd": "mv a.rs b.rs", "cwd": "relative"}}
        ]},
        {"role": "user", "content": [{"type": "tool_result", "toolUseID": "bash", "run": {"status": "done", "result": {"output": "Error: failed", "exitCode": 1}}}]}
    ]);
    let session = parse_thread_value(&value, &path, None).unwrap();
    assert!(session.messages.is_empty());
    assert_eq!(session.directory.as_deref(), Some("/wrong/first"));
    assert_eq!(session.events[0].files[0].cwd.as_deref(), Some("/actual/base"));
    assert_eq!(session.events[1].files[0].cwd.as_deref(), Some("/actual/other"));
    for event in &session.events[2..4] {
        assert_eq!(event.command_evidence_status, Some(CommandEvidenceStatus::Unsupported));
        assert!(event.files.iter().all(|file| file.cwd.is_none()));
    }
    assert!(session.events.iter().all(|event| event.message_seq.is_none()));
    assert!(
        session
            .events
            .iter()
            .flat_map(|event| &event.files)
            .all(|file| file.kind == FileEvidenceKind::Command && file.target.is_none())
    );
    assert_eq!(session.events[4].status.as_deref(), Some("done"));
    let attrs: Value =
        serde_json::from_str(session.events[4].attrs_json.as_deref().unwrap()).unwrap();
    assert_eq!(attrs.pointer("/part/run/result/exitCode"), Some(&serde_json::json!(1)));
}

#[test]
fn skips_secrets_and_settings() {
    assert!(!is_amp_thread_file(Path::new("/tmp/threads/secrets.json")));
    assert!(!is_amp_thread_file(Path::new("/tmp/threads/settings.json")));
    assert!(!is_amp_thread_file(Path::new("/tmp/threads/config.json")));
    assert!(is_amp_thread_file(Path::new("/tmp/threads/T-abc.json")));
    assert!(is_amp_thread_file(Path::new("/tmp/threads/thread.json")));
    assert!(is_amp_thread_file(Path::new("/tmp/threads/conversation-1.json")));
}

#[test]
fn incremental_rereads_when_mtime_stale_and_size_grown() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("thread.json");
    fs::copy(fixtures_dir().join("thread.json"), &path).unwrap();
    let first_mtime = 1_700_000_000_000i64;
    fs::File::open(&path)
        .unwrap()
        .set_modified(UNIX_EPOCH + Duration::from_millis(first_mtime as u64))
        .unwrap();

    let first = scan_threads(&[root.path().to_path_buf()], None, None).unwrap();
    assert_eq!(first.sessions.len(), 1);
    assert_eq!(first.sessions[0].messages.len(), 2);

    let mut value: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    value["messages"].as_array_mut().unwrap().push(serde_json::json!({
        "role": "human",
        "content": [{ "type": "text", "text": "appended without mtime" }],
        "created": 1700000003000u64
    }));
    let content = "large native payload ".repeat(450_000);
    value["messages"].as_array_mut().unwrap().push(serde_json::json!({
        "messageId": "large-call-message", "role": "assistant", "created": 1700000004000i64,
        "content": [{"type": "tool_use", "id": "large-call", "name": "create_file", "input": {"path": "large.txt", "content": content}}]
    }));
    fs::write(&path, serde_json::to_string(&value).unwrap()).unwrap();
    fs::File::open(&path)
        .unwrap()
        .set_modified(UNIX_EPOCH + Duration::from_millis(first_mtime as u64))
        .unwrap();

    let result = scan_threads(&[root.path().to_path_buf()], None, None).unwrap();
    assert_eq!(result.stats.skipped_sessions, 0);
    assert_eq!(result.sessions.len(), 1);
    assert_eq!(result.sessions[0].messages.len(), 3);
    assert_eq!(result.sessions[0].messages[2].content, "appended without mtime");
    assert_eq!(result.sessions[0].events.len(), 2);
    assert_eq!(result.sessions[0].events[1].files[0].path, "large.txt");
    assert_eq!(result.sessions[0].events[1].tool_call_id.as_deref(), Some("large-call"));
    let attrs: Value =
        serde_json::from_str(result.sessions[0].events[1].attrs_json.as_deref().unwrap()).unwrap();
    assert_eq!(
        attrs.pointer("/part/input/content").and_then(Value::as_str),
        Some(content.as_str())
    );
    assert_eq!(result.sessions[0].updated_at, Some(1700000004000));
}

#[test]
fn w3d_amp_warm_scan_skips_and_target_only_reads_one_thread() {
    use crate::adapters::test_support::{
        seed_empty_event_state, seed_empty_metadata_state, seed_empty_usage_state, store,
    };
    let root = tempfile::tempdir().unwrap();
    for id in ["T-one", "T-two"] {
        fs::write(root.path().join(format!("{id}.json")), serde_json::json!({
            "id": id, "created": 1000, "messages": [{"role": "user", "content": [{"type": "text", "text": "hello"}], "created": 1000}]
        }).to_string()).unwrap();
    }
    fs::copy(fixtures_dir().join("wrapped-thread.json"), root.path().join("conversation-1.json"))
        .unwrap();
    let duplicate = tempfile::tempdir().unwrap();
    let duplicate_path = duplicate.path().join("T-one.json");
    fs::write(&duplicate_path, serde_json::json!({
        "id": "T-one", "created": 2000, "messages": [{"role": "user", "content": [{"type": "text", "text": "duplicate"}], "created": 2000}]
    }).to_string()).unwrap();
    fs::File::open(&duplicate_path)
        .unwrap()
        .set_modified(UNIX_EPOCH + Duration::from_secs(2000))
        .unwrap();
    let roots = [root.path().to_path_buf(), duplicate.path().to_path_buf()];
    let initial = scan_threads(&roots, None, None).unwrap();
    assert_eq!(initial.sessions.len(), 3);
    let store = store();
    for raw in &initial.sessions {
        let session = crate::types::Session {
            source: SOURCE.into(),
            source_id: raw.source_id.clone(),
            updated_at: raw.updated_at,
            source_file_path: raw.source_file_path.clone(),
            ..crate::types::test_support::session(&raw.source_id)
        };
        store.insert_session(&session).unwrap();
        seed_empty_event_state(
            &store,
            SOURCE,
            &raw.source_id,
            EVENT_PARSER_VERSION,
            raw.source_updated_at,
        );
        seed_empty_metadata_state(&store, SOURCE, &raw.source_id, METADATA_PARSER_VERSION);
        seed_empty_usage_state(
            &store,
            SOURCE,
            &raw.source_id,
            usage::USAGE_PARSER_VERSION,
            raw.source_updated_at,
        );
    }
    let context = AdapterSyncContext::from_store_for_test(&store, SOURCE).unwrap();
    let warm = scan_threads(&roots, None, Some(&context)).unwrap();
    assert_eq!(warm.stats.parsed, 0);
    assert_eq!(warm.stats.skipped_sessions, 3);
    assert_eq!(warm.observations.len(), 3);
    for target in ["T-one", "T-0199cccc-dddd-7eee-8fff-000011112222"] {
        seed_empty_event_state(
            &store,
            SOURCE,
            target,
            0,
            initial.sessions.iter().find(|s| s.source_id == target).unwrap().source_updated_at,
        );
        let context =
            AdapterSyncContext::from_store_for_test(&store, SOURCE).unwrap().restricted_to(target);
        let targeted = scan_threads(&roots, None, Some(&context)).unwrap();
        assert_eq!(targeted.stats.candidates, 1);
        assert_eq!(targeted.sessions.len(), 1);
        assert_eq!(targeted.sessions[0].source_id, target);
    }
}

#[test]
fn w3d_amp_unusable_first_copy_does_not_hide_valid_thread() {
    let first = tempfile::tempdir().unwrap();
    let second = tempfile::tempdir().unwrap();
    let roots = [first.path().to_path_buf(), second.path().to_path_buf()];
    fs::write(second.path().join("T-copy.json"), serde_json::json!({
        "id": "T-copy", "messages": [{"role": "user", "content": [{"type": "text", "text": "valid copy"}]}]
    }).to_string()).unwrap();
    for invalid in [r#"{"id":"T-copy","messages":[]}"#, "invalid JSON"] {
        fs::write(first.path().join("T-copy.json"), invalid).unwrap();
        let scan = scan_threads(&roots, None, None).unwrap();
        assert_eq!(scan.sessions.len(), 1);
        assert_eq!(scan.sessions[0].source_id, "T-copy");
        assert_eq!(scan.sessions[0].messages[0].content, "valid copy");
        assert_eq!(
            scan.sessions[0].source_file_path.as_deref(),
            second.path().join("T-copy.json").to_str()
        );
    }
}
