use super::*;

#[test]
fn oversized_metadata_respects_inline_budget_contract() {
    let store = setup();
    let mut stored = session("s1", "codex", "needle", 1_000);
    stored.source_id = "界\"".repeat(6_000);
    store.insert_session(&stored).unwrap();
    store.insert_messages(&[message("s1", Role::User, "needle", 0)]).unwrap();
    let index = ready(store);
    let responses = [
        (
            "search_sessions",
            to_json(
                search_sessions(
                    &index,
                    &SearchSessionsArgs { query: "needle".into(), ..Default::default() },
                )
                .unwrap_or_else(|error| *error),
            ),
        ),
        (
            "list_recent_sessions",
            to_json(
                list_recent_sessions(&index, &ListRecentSessionsArgs::default())
                    .unwrap_or_else(|error| *error),
            ),
        ),
        (
            "search_messages",
            to_json(search_message_matches(
                &index,
                &SearchMessagesArgs {
                    search: SearchSessionsArgs { query: "needle".into(), ..Default::default() },
                    session_id: None,
                },
                &CurrentSessionContext::default(),
            )),
        ),
        (
            "get_session",
            to_json(
                get_session(
                    &index,
                    &GetSessionArgs {
                        session_id: "s1".into(),
                        max_chars: Some(100),
                        ..Default::default()
                    },
                )
                .map_err(|error| match error {
                    SessionReadError::Missing(message) | SessionReadError::Failed(message) => {
                        message
                    }
                }),
            ),
        ),
    ];
    let oversized: Vec<_> = responses
        .into_iter()
        .filter_map(|(name, value)| {
            let bytes = serde_json::to_vec(&value).unwrap().len();
            (bytes > MCP_INLINE_MAX_BYTES).then_some((name, bytes))
        })
        .collect();
    assert!(oversized.is_empty(), "oversized responses: {oversized:?}");
    let legacy =
        get_session(&index, &GetSessionArgs { session_id: "s1".into(), ..Default::default() })
            .unwrap();
    assert_eq!(legacy.source_session_id.as_deref(), Some("界\"".repeat(6_000).as_str()));
}

#[test]
fn file_history_target_respects_inline_budget_contract() {
    let index = ready(seed_history_store());
    for path in ["src/lib.rs".to_string(), format!("a{}z", "\u{1}".repeat(2_000))] {
        let result = file_history(
            &index,
            &FileHistoryArgs {
                path,
                target_project: Some("github.com/example/budget".into()),
                ..Default::default()
            },
        );
        let value = match result {
            Ok(value) => to_json(value),
            Err(value) => to_json(value),
        };
        let bytes = serde_json::to_vec(&value).unwrap().len();
        assert!(bytes <= MCP_INLINE_MAX_BYTES, "file_history {bytes} bytes");
    }
}

fn seed_history_store() -> Store {
    let store = setup();
    let mut stored = session("s1", "codex", "history", 1_000);
    stored.repo_remote = Some("github.com/example/budget".into());
    store.insert_session(&stored).unwrap();
    store
}

#[test]
fn file_history_coverage_defaults_to_indexed_sources() {
    let index = ready(seed_history_store());
    let args = FileHistoryArgs {
        path: "src/lib.rs".into(),
        target_project: Some("github.com/example/budget".into()),
        ..Default::default()
    };
    let page = file_history(&index, &args).unwrap();
    let sources = page.coverage.unwrap().sources;
    assert_eq!(sources.len(), 1);
    assert_eq!(sources[0].source, "codex");
    assert!(sources[0].registered && sources[0].supports_event_backfill);
    assert_eq!(sources[0].indexed_sessions, 1);
    let explicit =
        file_history(&index, &FileHistoryArgs { source: Some("claude-code".into()), ..args })
            .unwrap();
    let sources = explicit.coverage.unwrap().sources;
    assert_eq!(sources.len(), 1);
    assert_eq!(sources[0].source, "claude-code");
    assert!(sources[0].registered);
    assert_eq!(sources[0].indexed_sessions, 0);
}

#[test]
fn event_evidence_preserves_unavailable_index_reason() {
    let index = IndexState::Unavailable {
        path: None,
        message: "database version 24 is newer than supported version 23".into(),
    };
    let error = get_event_evidence(
        &index,
        &GetSessionArgs {
            session_id: "s1".into(),
            event_ref: Some("{}".into()),
            ..Default::default()
        },
    )
    .unwrap_err();
    assert!(error.contains("newer than supported"), "{error}");
}
