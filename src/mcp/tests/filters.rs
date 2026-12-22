use super::*;

#[test]
fn flat_scalar_list_deserializers_accept_strings_and_arrays_and_reject_corruption() {
    let parsed: SearchMessagesArgs = serde_json::from_value(serde_json::json!({
        "query": "alpha",
        "session_ids": "s1, s2",
        "exclude": "noise,with,comma\nsecond",
        "or_queries": "beta\ngamma"
    }))
    .unwrap();
    assert_eq!(parsed.session_ids, Some(vec!["s1".into(), "s2".into()]));
    assert_eq!(parsed.exclude, Some(vec!["noise,with,comma".into(), "second".into()]));
    assert_eq!(parsed.or_queries, Some(vec!["beta".into(), "gamma".into()]));

    let array_parsed: SearchMessagesArgs = serde_json::from_value(serde_json::json!({
        "query": "alpha",
        "session_ids": ["s1", "s2"],
        "exclude": ["noise"],
        "or_queries": ["beta"]
    }))
    .unwrap();
    assert_eq!(array_parsed.session_ids, Some(vec!["s1".into(), "s2".into()]));

    for bad in [
        serde_json::json!([]),
        serde_json::json!(true),
        serde_json::json!({}),
        serde_json::json!(""),
        serde_json::json!(" , "),
    ] {
        let err = serde_json::from_value::<SearchMessagesArgs>(serde_json::json!({
            "query": "alpha",
            "session_ids": bad
        }))
        .unwrap_err()
        .to_string();
        assert!(err.contains("Do NOT retry"), "{err}");
    }

    let free_text: SearchMessagesArgs = serde_json::from_value(serde_json::json!({
        "query": "alpha",
        "exclude": "[ERROR]\ntrue\nnull",
        "or_queries": ["[WARN]", "false"]
    }))
    .unwrap();
    assert_eq!(free_text.exclude, Some(vec!["[ERROR]".into(), "true".into(), "null".into()]));
    assert_eq!(free_text.or_queries, Some(vec!["[WARN]".into(), "false".into()]));
}

#[test]
fn mcp_search_messages_supports_filters_local_only_scope_and_neighbor_budget_trimming() {
    let store = setup();
    store.insert_session(&session("s1", "codex", "session one", 10_000)).unwrap();
    store.insert_session(&session("s2", "claude-code", "session two", 20_000)).unwrap();
    store
        .insert_messages(&[
            message("s1", Role::User, &"before-pad ".repeat(40), 0),
            message("s1", Role::Assistant, "target_needle primary match", 1),
            message("s1", Role::User, &"after-pad ".repeat(40), 2),
        ])
        .unwrap();
    store
        .insert_messages(&[message("s2", Role::User, "target_needle in second session", 0)])
        .unwrap();

    let index = ready(store);
    let args = SearchMessagesArgs {
        query: "target_needle".into(),
        session_ids: Some(vec!["s1".into()]),
        role: Some("assistant".into()),
        around: Some(1),
        ..Default::default()
    };
    let response =
        search_message_matches(&index, &args, &CurrentSessionContext::default()).unwrap();
    assert_eq!(response["index_scope"], "local_only");
    let matches = response["matches"].as_array().unwrap();
    assert_eq!(matches.len(), 1);
    assert_eq!(matches[0]["session_id"], "s1");
    assert_eq!(matches[0]["context_before"][0]["seq"], 0);
    assert_eq!(matches[0]["context_after"][0]["seq"], 2);

    let conflict = SearchMessagesArgs {
        query: "target_needle".into(),
        session_id: Some("s1".into()),
        session_ids: Some(vec!["s2".into()]),
        ..Default::default()
    };
    let err =
        search_message_matches(&index, &conflict, &CurrentSessionContext::default()).unwrap_err();
    assert!(err.contains("cannot be combined"), "{err}");
}

#[test]
fn mcp_search_messages_trims_neighbors_before_primary_excerpt_and_sets_flag() {
    let store = setup();
    let pad = "x".repeat(380);
    for i in 0..10_u32 {
        let id = format!("sess-{i:02}");
        store
            .insert_session(&session(
                &id,
                "codex",
                &format!("session title {i}"),
                10_000 + i64::from(i),
            ))
            .unwrap();
        store
            .insert_messages(&[
                message(&id, Role::User, &format!("before-{i} {pad}"), 0),
                message(&id, Role::Assistant, &format!("budget_anchor_{i} {pad}"), 1),
                message(&id, Role::User, &format!("after-{i} {pad}"), 2),
            ])
            .unwrap();
    }
    let index = ready(store);
    let args =
        SearchMessagesArgs { query: "budget_anchor".into(), around: Some(1), ..Default::default() };
    let response =
        search_message_matches(&index, &args, &CurrentSessionContext::default()).unwrap();
    let bytes = serde_json::to_vec(&response).unwrap().len();
    assert!(bytes <= MCP_INLINE_MAX_BYTES, "response exceeded budget: {bytes}");
    assert_eq!(response["index_scope"], "local_only");
    assert_eq!(response["context_trimmed"], true);
    let matches = response["matches"].as_array().unwrap();
    assert_eq!(matches.len(), 10);
    assert!(matches.iter().all(|m| m["excerpt"].as_str().unwrap().contains("budget_anchor")));
}
