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
        .hybrid_search("tokio streams", None, &no_filters(), 10, 3)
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
        .hybrid_search("tokio streams", None, &no_filters(), 10, 3)
        .unwrap()
        .into_iter()
        .map(|r| r.session.id)
        .collect();
    ids.sort();
    assert_eq!(ids, vec!["alpha".to_string(), "beta".to_string()]);
}

fn seed_semantic_boundary_sessions(store: &Store, count: usize) {
    store
        .conn
        .execute_batch(&format!(
            "WITH RECURSIVE seq(n) AS (
                 SELECT 0
                 UNION ALL
                 SELECT n + 1 FROM seq WHERE n + 1 < {count}
             )
             INSERT INTO sessions (id, source, source_id, title, started_at, message_count)
             SELECT printf('semantic-%05d', n), 'test', printf('raw-%05d', n),
                    printf('Semantic session %05d', n), n, 1
             FROM seq;
             INSERT INTO messages (session_id, role, content, timestamp, seq)
             SELECT id, 'user', 'semanticboundary ' || id, started_at, 0
             FROM sessions
             WHERE source = 'test';"
        ))
        .unwrap();
}

fn add_semantic_boundary_embedding(store: &Store) -> Vec<f32> {
    let message_id: i64 = store
        .conn
        .query_row("SELECT id FROM messages ORDER BY id LIMIT 1", [], |row| row.get(0))
        .unwrap();
    let embedding = vec![0.1f32; 384];
    store.upsert_embeddings(&[(message_id, &embedding)]).unwrap();
    embedding
}

fn seed_semantic_page_fixture(store: &Store) -> Vec<f32> {
    for index in 0..6 {
        let id = format!("semantic-fts-{index:02}");
        let session = make_session(&id, "test", &format!("raw-fts-{index:02}"), "Semantic FTS");
        store.insert_session(&session).unwrap();
        store.insert_messages(&[make_message(&id, Role::User, "semanticstable", 0)]).unwrap();
    }

    let mut filler =
        make_session("semantic-vec-fill", "test", "raw-vec-fill", "Semantic vector filler");
    filler.message_count = 30;
    store.insert_session(&filler).unwrap();
    let filler_messages = (0..30)
        .map(|seq| make_message("semantic-vec-fill", Role::User, "semantic filler", seq))
        .collect::<Vec<_>>();
    store.insert_messages(&filler_messages).unwrap();

    let mut stmt = store
        .conn
        .prepare("SELECT id FROM messages WHERE session_id = 'semantic-vec-fill' ORDER BY seq")
        .unwrap();
    let mut message_ids = stmt
        .query_map([], |row| row.get::<_, i64>(0))
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap();
    message_ids.push(
        store
            .conn
            .query_row("SELECT id FROM messages WHERE session_id = 'semantic-fts-04'", [], |row| {
                row.get(0)
            })
            .unwrap(),
    );

    let vectors = (1..=message_ids.len())
        .map(|rank| {
            let mut vector = vec![0.0f32; 384];
            vector[0] = rank as f32 / 1_000.0;
            vector
        })
        .collect::<Vec<_>>();
    let embeddings = message_ids
        .iter()
        .zip(&vectors)
        .map(|(&message_id, vector)| (message_id, vector.as_slice()))
        .collect::<Vec<_>>();
    store.upsert_embeddings(&embeddings).unwrap();

    vec![0.0f32; 384]
}

#[test]
fn semantic_query_crosses_sqlite_vec_boundary() {
    let store = setup();
    seed_semantic_boundary_sessions(&store, 300);
    let embedding = add_semantic_boundary_embedding(&store);
    let engine = SearchEngine::new(&store.conn);

    let results =
        engine.hybrid_search("semanticboundary", Some(&embedding), &no_filters(), 274, 3).unwrap();
    assert_eq!(results.len(), 274);

    let page = engine
        .hybrid_search_page("semanticboundary", Some(&embedding), &no_filters(), Some(50), 224)
        .unwrap();
    assert_eq!(page.len(), 50);
}

#[test]
fn semantic_adjacent_pages_follow_one_global_order() {
    let store = setup();
    let embedding = seed_semantic_page_fixture(&store);
    let engine = SearchEngine::new(&store.conn);

    let first_page = engine
        .hybrid_search_page("semanticstable", Some(&embedding), &no_filters(), Some(2), 0)
        .unwrap();
    let second_page = engine
        .hybrid_search_page("semanticstable", Some(&embedding), &no_filters(), Some(2), 2)
        .unwrap();
    let global = engine
        .hybrid_search_page("semanticstable", Some(&embedding), &no_filters(), None, 0)
        .unwrap();

    let paged_ids = first_page
        .iter()
        .chain(&second_page)
        .map(|result| result.session.id.as_str())
        .collect::<Vec<_>>();
    let global_prefix =
        global.iter().take(4).map(|result| result.session.id.as_str()).collect::<Vec<_>>();

    assert_eq!(global_prefix[0], "semantic-fts-04");
    assert_eq!(paged_ids, global_prefix);
}

#[test]
fn semantic_search_excludes_a_session_before_vector_and_hybrid_limits() {
    let store = setup();
    let embedding = seed_semantic_page_fixture(&store);
    let engine = SearchEngine::new(&store.conn);

    let mut vector_filters = no_filters();
    vector_filters.excluded_session_id = Some("semantic-vec-fill".to_string());
    let vector =
        engine.hybrid_search("lexically-absent", Some(&embedding), &vector_filters, 1, 3).unwrap();
    assert_eq!(vector.len(), 1);
    assert_eq!(vector[0].session.id, "semantic-fts-04");

    let mut hybrid_filters = no_filters();
    hybrid_filters.excluded_session_id = Some("semantic-fts-04".to_string());
    let hybrid =
        engine.hybrid_search("semanticstable", Some(&embedding), &hybrid_filters, 2, 3).unwrap();
    assert_eq!(hybrid.len(), 2);
    assert!(hybrid.iter().all(|result| result.session.id != "semantic-fts-04"));
}

#[test]
fn semantic_query_all_returns_complete_fts_set() {
    let store = setup();
    seed_semantic_boundary_sessions(&store, 10_001);
    let engine = SearchEngine::new(&store.conn);

    let text_results =
        engine.hybrid_search_page("semanticboundary", None, &no_filters(), None, 0).unwrap();
    assert_eq!(text_results.len(), 10_001);
    assert!(text_results.iter().all(|result| {
        result.snippet.as_deref().and_then(|snippet| snippet.strip_prefix("semanticboundary "))
            == Some(result.session.id.as_str())
    }));

    let embedding = add_semantic_boundary_embedding(&store);
    let semantic_results = engine
        .hybrid_search_page("semanticboundary", Some(&embedding), &no_filters(), None, 0)
        .unwrap();
    assert_eq!(semantic_results.len(), 10_001);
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
    let results = engine.hybrid_search("parser", None, &filters, 10, 3).unwrap();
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
    let results = engine.hybrid_search("wombat", None, &no_filters(), 10, 3).unwrap();
    let ids: Vec<String> = results.into_iter().map(|result| result.session.id).collect();
    assert_eq!(ids, vec!["child".to_string()], "subagent content stays searchable");
}
