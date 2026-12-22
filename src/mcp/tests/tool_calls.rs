use super::*;

#[test]
fn mcp_search_tool_calls_filters_errors_groups_by_tool_and_fits_budget() {
    let store = setup();
    store.insert_session(&session("s1", "codex", "Failure session", 1_000)).unwrap();
    store
        .insert_messages(&[
            message("s1", Role::User, "run tests", 0),
            message("s1", Role::Assistant, "fixing error", 1),
        ])
        .unwrap();
    let mut call_ev =
        event(0, "command", Some("cargo test"), Some(1_500), None, Some("exec_command"));
    call_ev.status = Some("completed".into());
    call_ev.tool_call_id = Some("c1".into());
    call_ev.message_seq = Some(0);
    let mut res_ev = event(1, "tool_result", None, Some(1_600), Some("permission denied"), None);
    res_ev.status = Some("error".into());
    res_ev.tool_call_id = Some("c1".into());
    res_ev.message_seq = Some(0);
    let tx = store.conn.unchecked_transaction().unwrap();
    crate::db::event_store::replace_session_events(
        &tx,
        "s1",
        "codex",
        "s1",
        &[call_ev, res_ev],
        Some(7),
        None,
    )
    .unwrap();
    tx.commit().unwrap();

    let index = IndexState::Ready(store);
    let resp = search_tool_calls_ready(
        &index,
        &SearchToolCallsArgs {
            status: Some("error".into()),
            query: Some("permission".into()),
            around: Some(1),
            ..Default::default()
        },
        &CurrentSessionContext::default(),
    )
    .unwrap();
    assert_eq!(resp["index_scope"], "local_only");
    assert_eq!(resp["search_scope"], "payload");
    assert_eq!(resp["scan_complete"], true);
    assert_eq!(resp["calls"].as_array().unwrap().len(), 1);
    assert_eq!(resp["calls"][0]["tool"], "exec_command");
    assert_eq!(resp["calls"][0]["target"], "cargo test");
    assert!(resp["calls"][0]["event_ref"].as_str().is_some());
    assert_eq!(resp["calls"][0]["context_after"].as_array().unwrap().len(), 1);

    let grouped = search_tool_calls_ready(
        &index,
        &SearchToolCallsArgs {
            status: Some("error".into()),
            group_by: Some("tool".into()),
            ..Default::default()
        },
        &CurrentSessionContext::default(),
    )
    .unwrap();
    assert_eq!(grouped["total_calls"], 1);
    assert_eq!(grouped["tool_buckets"][0]["tool"], "exec_command");

    let bad_match = search_tool_calls_ready(
        &index,
        &SearchToolCallsArgs {
            query: Some("err".into()),
            r#match: Some("keywords".into()),
            ..Default::default()
        },
        &CurrentSessionContext::default(),
    );
    assert!(bad_match.is_err());
}

#[test]
fn mcp_search_tool_calls_sanitizes_ansi_and_truncates_oversized_session_bucket_titles() {
    let store = setup();
    let huge_title = format!("\u{1b}[31mALERT\u{1b}[0m\r{}", "A".repeat(12_000));
    store.insert_session(&session("s-ansi", "codex", &huge_title, 2_000)).unwrap();
    let mut call_ev = event(
        0,
        "tool_call",
        Some("arg"),
        Some(2_100),
        None,
        Some("\u{1b}[32mtool\rname\u{1b}[0m"),
    );
    call_ev.tool_call_id = Some("c-ansi".into());
    let mut res_ev = event(1, "tool_result", None, Some(2_200), Some("boom"), None);
    res_ev.status = Some("error".into());
    res_ev.tool_call_id = Some("c-ansi".into());
    let tx = store.conn.unchecked_transaction().unwrap();
    crate::db::event_store::replace_session_events(
        &tx,
        "s-ansi",
        "codex",
        "s-ansi",
        &[call_ev, res_ev],
        Some(7),
        None,
    )
    .unwrap();
    tx.commit().unwrap();

    let index = IndexState::Ready(store);
    let sessions = search_tool_calls_ready(
        &index,
        &SearchToolCallsArgs {
            status: Some("error".into()),
            group_by: Some("session".into()),
            ..Default::default()
        },
        &CurrentSessionContext::default(),
    )
    .unwrap();
    let title = sessions["session_buckets"][0]["title"].as_str().unwrap();
    assert!(!title.contains('\u{1b}'));
    assert!(!title.contains('\r'));
    assert!(title.len() <= 100);

    let tools = search_tool_calls_ready(
        &index,
        &SearchToolCallsArgs {
            status: Some("error".into()),
            group_by: Some("tool".into()),
            ..Default::default()
        },
        &CurrentSessionContext::default(),
    )
    .unwrap();
    let tool = tools["tool_buckets"][0]["tool"].as_str().unwrap();
    assert!(!tool.contains('\u{1b}'));
    assert!(!tool.contains('\r'));
}
