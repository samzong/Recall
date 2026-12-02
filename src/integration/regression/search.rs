use super::*;

#[test]
fn fts_search_keeps_partial_matches_when_full_match_exists() {
    let store = setup();
    store.insert_session(&make_session("both", "test", "both", "Both")).unwrap();
    store.insert_session(&make_session("partial", "test", "partial", "Partial")).unwrap();
    store
        .insert_messages(&[
            make_message("both", Role::User, "debug tokio runtime", 0),
            make_message("both", Role::Assistant, "look at streams backpressure", 1),
            make_message("partial", Role::User, "tokio parser", 0),
        ])
        .unwrap();

    let engine = SearchEngine::new(&store.conn);
    let mut ids: Vec<_> = engine
        .search("tokio streams", &no_filters(), 10)
        .unwrap()
        .into_iter()
        .map(|result| result.session.id)
        .collect();
    ids.sort();
    assert_eq!(ids, vec!["both".to_string(), "partial".to_string()]);
}

#[test]
fn fts_search_matches_any_term_without_full_match() {
    let store = setup();
    store.insert_session(&make_session("alpha", "test", "alpha", "Alpha")).unwrap();
    store.insert_session(&make_session("beta", "test", "beta", "Beta")).unwrap();
    store
        .insert_messages(&[
            make_message("alpha", Role::User, "only tokio here", 0),
            make_message("beta", Role::User, "only streams here", 0),
        ])
        .unwrap();

    let engine = SearchEngine::new(&store.conn);
    let mut ids: Vec<_> = engine
        .search("tokio streams", &no_filters(), 10)
        .unwrap()
        .into_iter()
        .map(|r| r.session.id)
        .collect();
    ids.sort();
    assert_eq!(ids, vec!["alpha".to_string(), "beta".to_string()]);
}

fn seed_boundary_sessions(store: &Store, count: usize) {
    store
        .conn
        .execute_batch(&format!(
            "WITH RECURSIVE seq(n) AS (
                 SELECT 0
                 UNION ALL
                 SELECT n + 1 FROM seq WHERE n + 1 < {count}
             )
             INSERT INTO sessions (id, source, source_id, title, started_at, message_count)
             SELECT printf('fts-%05d', n), 'test', printf('raw-%05d', n),
                    printf('FTS session %05d', n), n, 1
             FROM seq;
             INSERT INTO messages (session_id, role, content, timestamp, seq)
             SELECT id, 'user', 'ftsboundary ' || id, started_at, 0
             FROM sessions
             WHERE source = 'test';"
        ))
        .unwrap();
}

#[test]
fn search_adjacent_pages_follow_one_global_order() {
    let store = setup();
    seed_boundary_sessions(&store, 12);
    let engine = SearchEngine::new(&store.conn);

    let first_page = engine.search_page("ftsboundary", &no_filters(), Some(3), 0).unwrap();
    let second_page = engine.search_page("ftsboundary", &no_filters(), Some(3), 3).unwrap();
    let global = engine.search_page("ftsboundary", &no_filters(), None, 0).unwrap();

    let paged_ids = first_page
        .iter()
        .chain(&second_page)
        .map(|result| result.session.id.as_str())
        .collect::<Vec<_>>();
    let global_prefix =
        global.iter().take(6).map(|result| result.session.id.as_str()).collect::<Vec<_>>();

    assert_eq!(paged_ids, global_prefix);
}

#[test]
fn search_query_all_returns_complete_fts_set() {
    let store = setup();
    seed_boundary_sessions(&store, 10_001);
    let engine = SearchEngine::new(&store.conn);

    let text_results = engine.search_page("ftsboundary", &no_filters(), None, 0).unwrap();
    assert_eq!(text_results.len(), 10_001);
    assert!(text_results.iter().all(|result| {
        result.snippet.as_deref().and_then(|snippet| snippet.strip_prefix("ftsboundary "))
            == Some(result.session.id.as_str())
    }));
}

#[test]
fn search_with_source_filter() {
    let store = setup();
    let s1 = make_session("s1", "claude-code", "raw1", "Claude session");
    let s2 = make_session("s2", "opencode", "raw2", "OpenCode session");
    store.insert_session(&s1).unwrap();
    store.insert_session(&s2).unwrap();

    let messages = vec![
        make_message("s1", Role::User, "fix the parser", 0),
        make_message("s2", Role::User, "fix the parser", 0),
    ];
    store.insert_messages(&messages).unwrap();

    let engine = SearchEngine::new(&store.conn);
    let filters = SearchFilters {
        sources: Some(vec!["claude-code".to_string()]),
        time_range: TimeRange::All,
        scope: ProjectScope::Global,
        thread_role: None,
        excluded_session_id: None,
    };
    let results = engine.search("parser", &filters, 10).unwrap();
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].session.source, "claude-code");
}

#[test]
fn search_surfaces_subagent_content_when_parent_does_not_match() {
    let store = setup();
    store.insert_session(&make_session("parent", "codex", "P", "Primary")).unwrap();
    store.insert_session(&make_session("child", "codex", "C", "Subagent")).unwrap();
    store
        .conn
        .execute("UPDATE sessions SET thread_role = 'subagent' WHERE id = 'child'", [])
        .unwrap();
    store
        .conn
        .execute(
            "INSERT INTO session_parent_links
                 (session_id, relation, parent_source, parent_source_id)
             VALUES ('child', 'spawn', 'codex', 'P')",
            [],
        )
        .unwrap();
    let messages = vec![
        make_message("parent", Role::User, "set up deployment", 0),
        make_message("child", Role::User, "investigate the flaky wombat test", 0),
    ];
    store.insert_messages(&messages).unwrap();

    let engine = SearchEngine::new(&store.conn);
    let results = engine.search("wombat", &no_filters(), 10).unwrap();
    let ids: Vec<String> = results.into_iter().map(|result| result.session.id).collect();
    assert_eq!(ids, vec!["child".to_string()], "subagent content stays searchable");
}
