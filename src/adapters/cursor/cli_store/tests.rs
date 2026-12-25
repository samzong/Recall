use super::*;

fn temp_root(label: &str) -> PathBuf {
    let root =
        std::env::temp_dir().join(format!("recall-cursor-cli-{}-{}", label, uuid::Uuid::new_v4()));
    fs::create_dir_all(&root).unwrap();
    root
}

fn encode_varint(mut value: u64) -> Vec<u8> {
    let mut out = Vec::new();
    loop {
        let mut byte = (value & 0x7f) as u8;
        value >>= 7;
        if value != 0 {
            byte |= 0x80;
        }
        out.push(byte);
        if value == 0 {
            break;
        }
    }
    out
}

fn encode_len_field(number: u64, bytes: &[u8]) -> Vec<u8> {
    let mut out = encode_varint((number << 3) | 2);
    out.extend(encode_varint(bytes.len() as u64));
    out.extend(bytes);
    out
}

fn encode_varint_field(number: u64, value: u64) -> Vec<u8> {
    let mut out = encode_varint(number << 3);
    out.extend(encode_varint(value));
    out
}

fn write_store(
    path: &Path,
    session_id: &str,
    user: &str,
    assistant: &str,
    directory: &str,
) -> PathBuf {
    write_store_with_parent(path, session_id, user, assistant, directory, None)
}

fn write_store_with_parent(
    path: &Path,
    session_id: &str,
    user: &str,
    assistant: &str,
    directory: &str,
    subagent_parent: Option<&str>,
) -> PathBuf {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let user_id = [0x11u8; 32];
    let assistant_id = [0x22u8; 32];
    let root_id = [0x33u8; 32];
    let mut root = Vec::new();
    root.extend(encode_len_field(1, &user_id));
    root.extend(encode_len_field(1, &assistant_id));
    root.extend(encode_len_field(9, format!("file://{directory}").as_bytes()));
    root.extend(encode_len_field(22, b"cli"));
    root.extend(encode_varint_field(26, 1_700_000_000_000));

    let conn = Connection::open(path).unwrap();
    conn.execute_batch(
        "CREATE TABLE blobs (id TEXT PRIMARY KEY, data BLOB);
         CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT);",
    )
    .unwrap();
    conn.execute(
        "INSERT INTO blobs (id, data) VALUES (?1, ?2)",
        rusqlite::params![to_hex(&user_id), user.as_bytes()],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO blobs (id, data) VALUES (?1, ?2)",
        rusqlite::params![to_hex(&assistant_id), assistant.as_bytes()],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO blobs (id, data) VALUES (?1, ?2)",
        rusqlite::params![to_hex(&root_id), root],
    )
    .unwrap();
    let mut meta = serde_json::json!({
        "agentId": session_id,
        "latestRootBlobId": to_hex(&root_id),
        "createdAt": 1_700_000_000_000_i64,
        "name": "New Agent",
        "mode": "default"
    });
    let mut sidecar = serde_json::json!({
        "schemaVersion": 1,
        "createdAtMs": 1_700_000_000_000_i64,
        "updatedAtMs": 1_700_000_100_000_i64,
        "hasConversation": true,
        "title": "Store Session"
    });
    if let Some(parent) = subagent_parent {
        meta["subagentInfo"] = serde_json::json!({ "parentAgentId": parent });
        sidecar["isSubagent"] = serde_json::json!(true);
        sidecar.as_object_mut().unwrap().remove("title");
    }
    conn.execute(
        "INSERT INTO meta (key, value) VALUES ('0', ?1)",
        [to_hex(meta.to_string().as_bytes())],
    )
    .unwrap();
    fs::write(path.parent().unwrap().join("meta.json"), sidecar.to_string()).unwrap();
    path.to_path_buf()
}

#[test]
fn parse_store_db_extracts_user_query_and_directory() {
    let root = temp_root("parse");
    let session_id = uuid::Uuid::new_v4().to_string();
    let store_db = root.join("ws").join(&session_id).join("store.db");
    write_store(
        &store_db,
        &session_id,
        r#"{"role":"user","content":"<user_info>skip</user_info>\n<user_query>\nhello store\n</user_query>"}"#,
        r#"{"role":"assistant","content":[{"type":"redacted-reasoning","data":"x"},{"type":"text","text":"hi"},{"type":"tool-call","toolCallId":"t1"}]}"#,
        "/tmp/cursor-cli-project",
    );
    let raw = parse_store_db(&store_db, &session_id, 9, 2, true).unwrap().unwrap();
    assert_eq!(raw.source_id, session_id);
    assert_eq!(raw.messages.len(), 2);
    assert_eq!(raw.messages[0].content, "hello store");
    assert_eq!(raw.messages[1].content, "hi");
    assert_eq!(raw.directory.as_deref(), Some("/tmp/cursor-cli-project"));
    assert_eq!(raw.entrypoint.as_deref(), Some("cli"));
    assert_eq!(raw.started_at, 1_700_000_000_000);
    assert_eq!(raw.updated_at, Some(9));
    assert_eq!(raw.source_file_path.as_deref(), store_db.to_str());
    assert_eq!(raw.usage_parser_version, Some(2));
    assert_eq!(raw.custom_title.as_deref(), Some("Store Session"));
    assert_eq!(raw.thread_role, Some(ThreadRole::Primary));
    assert!(raw.parent_links.is_empty());
    assert_eq!(raw.metadata_parser_version, Some(METADATA_PARSER_VERSION));
    assert!(raw.refresh_session_on_metadata_backfill);
    drop(fs::remove_dir_all(root));
}

#[test]
fn parse_store_db_marks_subagent_and_strips_system_reminder() {
    let root = temp_root("subagent");
    let session_id = uuid::Uuid::new_v4().to_string();
    let parent_id = uuid::Uuid::new_v4().to_string();
    let store_db = root.join("ws").join(&session_id).join("store.db");
    write_store_with_parent(
        &store_db,
        &session_id,
        r#"{"role":"user","content":[{"type":"text","text":"<system_reminder>\nYou are running as a subagent.\n</system_reminder>"},{"type":"text","text":"<user_query>\nreal task\n</user_query>"}]}"#,
        r#"{"role":"assistant","content":[{"type":"text","text":"done"}]}"#,
        "/tmp/cursor-cli-sub",
        Some(&parent_id),
    );
    let raw = parse_store_db(&store_db, &session_id, 9, 2, true).unwrap().unwrap();
    assert_eq!(raw.messages[0].content, "real task");
    assert_eq!(raw.thread_role, Some(ThreadRole::Subagent));
    assert_eq!(raw.parent_links.len(), 1);
    assert_eq!(raw.parent_links[0].source_id, parent_id);
    assert_eq!(raw.parent_links[0].source, "cursor");
    assert!(raw.custom_title.is_none());
    drop(fs::remove_dir_all(root));
}

#[test]
fn parse_store_preserves_only_root_referenced_calls_and_results() {
    let root = tempfile::tempdir().unwrap();
    let session_id = uuid::Uuid::new_v4().to_string();
    let path = root.path().join("store.db");
    let result = format!("Error: {}", "native output ".repeat(500));
    write_store(
        &path,
        &session_id,
        r#"{"role":"assistant","content":[{"type":"tool-call","toolCallId":"edit","toolName":"StrReplace","args":{"path":"src/file.rs","old_string":"old","new_string":"new"}}]}"#,
        &serde_json::json!({"role":"tool","content":[{"type":"tool-result","toolCallId":"edit","toolName":"StrReplace","result":result}]}).to_string(),
        "/repo",
    );
    let conn = Connection::open(&path).unwrap();
    conn.execute("INSERT INTO blobs (id, data) VALUES (?1, ?2)", rusqlite::params!["orphan", br#"{"role":"assistant","content":[{"type":"tool-call","toolCallId":"unreferenced","toolName":"Delete","args":{"path":"src/file.rs"}}]}"#.as_slice()]).unwrap();
    let session = parse_store_db(&path, &session_id, 9, 2, true).unwrap().unwrap();
    assert!(session.messages.is_empty());
    assert_eq!(session.events.len(), 2);
    assert_eq!(session.events[0].files[0].path, "src/file.rs");
    assert!(session.events.iter().all(|event| event.tool_call_id.as_deref() == Some("edit")));
    assert!(
        session.events[1].source_event_id.as_deref().unwrap().starts_with(&to_hex(&[0x22; 32]))
    );
    assert_eq!(session.events[1].status, None);
    assert!(session.events[1].summary.as_ref().unwrap().len() < result.len());
    let native: Value =
        serde_json::from_str(session.events[1].attrs_json.as_deref().unwrap()).unwrap();
    assert_eq!(native["result"], result);
    assert!(parse_store_db(&path, &session_id, 9, 2, false).unwrap().is_none());
    let shell = serde_json::json!({"role":"assistant","content":[{"type":"tool-call","toolCallId":"shell","toolName":"Shell","args":{"command":"mv old.rs new.rs"}}]});
    conn.execute(
        "UPDATE blobs SET data=?1 WHERE id=?2",
        rusqlite::params![shell.to_string().as_bytes(), to_hex(&[0x11; 32])],
    )
    .unwrap();
    let native = parse_store_db(&path, &session_id, 9, 2, true).unwrap().unwrap();
    assert_eq!(native.events[0].files.len(), 2);
    assert!(
        native.events[0]
            .files
            .iter()
            .all(|file| file.cwd.is_none() && file.kind == crate::types::FileEvidenceKind::Command)
    );
    assert_eq!(native.events[0].message_seq, None);
    assert_eq!(native.events[0].status, None);
}

#[test]
fn scan_timestamp_uses_newest_of_mtime_and_sidecar() {
    let root = temp_root("timestamp");
    let session_id = uuid::Uuid::new_v4().to_string();
    let store_db = root.join("ws").join(&session_id).join("store.db");
    write_store(
        &store_db,
        &session_id,
        r#"{"role":"user","content":"<user_query>hi</user_query>"}"#,
        r#"{"role":"assistant","content":[{"type":"text","text":"ok"}]}"#,
        "/tmp/ts",
    );
    let mtime = file_scan::stat_mtime_ms(&store_db).unwrap();
    assert!(scan_timestamp_ms(&store_db).unwrap() >= mtime.max(1_700_000_100_000));
    let future = mtime + 86_400_000;
    fs::write(
        store_db.parent().unwrap().join("meta.json"),
        serde_json::json!({ "updatedAtMs": future }).to_string(),
    )
    .unwrap();
    assert_eq!(scan_timestamp_ms(&store_db), Some(future));
    fs::write(store_db.parent().unwrap().join("meta.json"), "{}").unwrap();
    let conn = Connection::open(&store_db).unwrap();
    conn.execute_batch("PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=0;").unwrap();
    for path in [&store_db, &store_db.parent().unwrap().join("meta.json")] {
        fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(std::time::UNIX_EPOCH)
            .unwrap();
    }
    let before = scan_snapshot(&store_db).unwrap();
    let main_before = file_scan::file_metadata_snapshot(&store_db);
    conn.execute("INSERT INTO blobs (id, data) VALUES ('wal-only', X'01')", []).unwrap();
    let after = scan_snapshot(&store_db).unwrap();
    assert_eq!(file_scan::file_metadata_snapshot(&store_db), main_before);
    assert_ne!(before, after);
    assert!(after.effective_mtime_ms() > before.effective_mtime_ms());
    drop(conn);
    drop(fs::remove_dir_all(root));
}

#[test]
fn collect_store_entries_skips_covered_ids() {
    let root = temp_root("collect");
    let keep = uuid::Uuid::new_v4().to_string();
    let skip = uuid::Uuid::new_v4().to_string();
    write_store(
        &root.join("ws").join(&keep).join("store.db"),
        &keep,
        r#"{"role":"user","content":"<user_query>keep</user_query>"}"#,
        r#"{"role":"assistant","content":[{"type":"text","text":"ok"}]}"#,
        "/tmp/keep",
    );
    write_store(
        &root.join("ws").join(&skip).join("store.db"),
        &skip,
        r#"{"role":"user","content":"<user_query>skip</user_query>"}"#,
        r#"{"role":"assistant","content":[{"type":"text","text":"no"}]}"#,
        "/tmp/skip",
    );
    let covered = HashSet::from([skip]);
    let entries = collect_store_entries(&root, &covered);
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].session_id, keep);
    drop(fs::remove_dir_all(root));
}

#[test]
fn extract_visible_text_ignores_user_info_without_query() {
    assert_eq!(extract_visible_text("<user_info>os and skills</user_info>", true), None);
    assert_eq!(
        extract_visible_text("<user_query>\nreal ask\n</user_query>", true).as_deref(),
        Some("real ask")
    );
}

#[test]
fn chats_dir_resolution_honors_cursor_config_override_and_xdg_fallback() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("home");
    let xdg = root.path().join("xdg");
    let custom = root.path().join("custom");
    let missing = root.path().join("missing");

    let home_chats = home.join(".cursor").join("chats");
    let xdg_chats = xdg.join("cursor").join("chats");
    let custom_chats = custom.join("chats");

    let id_both = uuid::Uuid::new_v4().to_string();
    let id_home = uuid::Uuid::new_v4().to_string();
    let id_custom = uuid::Uuid::new_v4().to_string();

    write_store(
        &home_chats.join("ws").join(&id_both).join("store.db"),
        &id_both,
        r#"{"role":"user","content":"<user_query>home copy</user_query>"}"#,
        r#"{"role":"assistant","content":[{"type":"text","text":"ok"}]}"#,
        "/tmp/home",
    );
    write_store(
        &xdg_chats.join("ws").join(&id_both).join("store.db"),
        &id_both,
        r#"{"role":"user","content":"<user_query>xdg copy</user_query>"}"#,
        r#"{"role":"assistant","content":[{"type":"text","text":"ok"}]}"#,
        "/tmp/xdg",
    );
    write_store(
        &home_chats.join("ws").join(&id_home).join("store.db"),
        &id_home,
        r#"{"role":"user","content":"<user_query>home only</user_query>"}"#,
        r#"{"role":"assistant","content":[{"type":"text","text":"ok"}]}"#,
        "/tmp/home-only",
    );
    write_store(
        &custom_chats.join("ws").join(&id_custom).join("store.db"),
        &id_custom,
        r#"{"role":"user","content":"<user_query>custom only</user_query>"}"#,
        r#"{"role":"assistant","content":[{"type":"text","text":"ok"}]}"#,
        "/tmp/custom",
    );

    let override_candidates = paths::resolve_chats_dir_candidates_from(
        Some(custom.clone()),
        Some(xdg.clone()),
        Some(home.clone()),
    )
    .unwrap();
    assert_eq!(override_candidates, vec![custom_chats.clone()]);
    let override_dirs = paths::existing_chats_dirs_from(override_candidates);
    let override_entries = collect_store_entries_from_dirs(&override_dirs, &HashSet::new());
    assert_eq!(override_entries.len(), 1);
    assert_eq!(override_entries[0].session_id, id_custom);
    assert!(find_store_db_in(&override_dirs, &id_custom).is_some());
    assert!(find_store_db_in(&override_dirs, &id_home).is_none());

    let missing_override = paths::resolve_chats_dir_candidates_from(
        Some(missing),
        Some(xdg.clone()),
        Some(home.clone()),
    )
    .unwrap();
    assert!(paths::existing_chats_dirs_from(missing_override).is_empty());

    let xdg_and_home =
        paths::resolve_chats_dir_candidates_from(None, Some(xdg), Some(home)).unwrap();
    assert_eq!(xdg_and_home, vec![xdg_chats.clone(), home_chats.clone()]);
    let dirs = paths::existing_chats_dirs_from(xdg_and_home);
    let entries = collect_store_entries_from_dirs(&dirs, &HashSet::new());
    assert_eq!(entries.len(), 2);
    let both_entry = entries.iter().find(|entry| entry.session_id == id_both).unwrap();
    assert!(both_entry.stat_target.starts_with(&xdg_chats));
    assert!(entries.iter().any(|entry| entry.session_id == id_home));
    assert_eq!(
        find_store_db_in(&dirs, &id_both),
        Some(xdg_chats.join("ws").join(&id_both).join("store.db"))
    );
    assert_eq!(
        find_store_db_in(&dirs, &id_home),
        Some(home_chats.join("ws").join(&id_home).join("store.db"))
    );
}

#[test]
fn cursor_env_dir_preserves_non_blank_whitespace_and_ignores_blank() {
    assert_eq!(paths::cursor_env_dir_from(None), None);
    assert_eq!(paths::cursor_env_dir_from(Some("".into())), None);
    assert_eq!(paths::cursor_env_dir_from(Some(" \t\n ".into())), None);
    assert_eq!(paths::cursor_env_dir_from(Some("\u{feff}".into())), None);
    assert_eq!(
        paths::cursor_env_dir_from(Some("\u{0085}".into())),
        Some(PathBuf::from("\u{0085}"))
    );
    assert_eq!(
        paths::cursor_env_dir_from(Some("/tmp/cursor-dir ".into())),
        Some(PathBuf::from("/tmp/cursor-dir "))
    );
    assert_eq!(
        paths::cursor_env_dir_from(Some(" /tmp/xdg".into())),
        Some(PathBuf::from(" /tmp/xdg"))
    );
}
