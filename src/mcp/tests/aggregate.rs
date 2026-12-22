use super::*;

#[test]
fn mcp_aggregate_messages_defaults_to_all_and_reports_local_totals() {
    let store = setup();
    store.insert_session(&session("s1", "codex", "deploy session", 10_000)).unwrap();
    store.insert_session(&session("s2", "claude-code", "other session", 20_000)).unwrap();
    store
        .insert_messages(&[
            message("s1", Role::User, "deploy webhook alpha", 0),
            message("s1", Role::Assistant, "deploy only", 1),
            message("s2", Role::User, "deploy webhook beta", 0),
        ])
        .unwrap();
    let index = ready(store);
    let args = AggregateMessagesArgs {
        query: Some("deploy webhook".into()),
        group_by: Some("source".into()),
        ..Default::default()
    };
    let resp = aggregate_messages_ready(&index, &args, &CurrentSessionContext::default()).unwrap();
    assert_eq!(resp["index_scope"], "local_only");
    assert_eq!(resp["match"], "all");
    assert_eq!(resp["total_messages"], 2);
    assert_eq!(resp["total_sessions"], 2);
    assert_eq!(resp["buckets"].as_array().unwrap().len(), 2);

    let err = aggregate_messages_ready(
        &index,
        &AggregateMessagesArgs { r#match: Some("all".into()), ..Default::default() },
        &CurrentSessionContext::default(),
    )
    .unwrap_err();
    assert!(err.contains("match requires query"), "{err}");
}

#[test]
fn mcp_file_history_supports_group_by_session_and_time_bounds() {
    let store = setup();
    store.insert_session(&session("s1", "codex", "early edit", 5_000)).unwrap();
    store.insert_session(&session("s2", "claude-code", "late edit", 20_000)).unwrap();
    persist_events(
        &store,
        "codex",
        "s1",
        &[event(
            0,
            "file_write",
            Some("/tmp/demo/src/lib.rs"),
            Some(5_000),
            Some("early"),
            Some("Edit"),
        )],
    );
    persist_events(
        &store,
        "claude-code",
        "s2",
        &[
            event(
                0,
                "file_read",
                Some("/tmp/demo/src/lib.rs"),
                Some(20_000),
                Some("read"),
                Some("Read"),
            ),
            event(
                1,
                "file_write",
                Some("/tmp/demo/src/lib.rs"),
                Some(21_000),
                Some("write"),
                Some("Edit"),
            ),
        ],
    );
    let index = ready(store);
    let grouped = file_history(
        &index,
        &FileHistoryArgs {
            path: "src/lib.rs".into(),
            group_by: Some("session".into()),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(grouped.index_scope.as_deref(), Some("local_only"));
    assert_eq!(grouped.total_events, Some(3));
    assert_eq!(grouped.total_writes, Some(2));
    assert_eq!(grouped.total_reads, Some(1));
    assert_eq!(grouped.total_sessions, Some(2));
    assert_eq!(grouped.sessions[0].session_id, "s2");
    assert_eq!(grouped.sessions[0].writes, 1);
    assert_eq!(grouped.sessions[0].reads, 1);

    let err = file_history(
        &index,
        &FileHistoryArgs {
            path: "src/lib.rs".into(),
            group_by: Some("session".into()),
            cursor: Some("{\"v\":1}".into()),
            ..Default::default()
        },
    )
    .unwrap_err();
    assert!(err.message.as_deref().unwrap().contains("cursor cannot be combined"));
}
