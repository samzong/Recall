use super::search::{SearchEngine, SearchFilters, TimeRange};
use super::store::Store;
use crate::project_scope::ProjectScope;
use crate::types::{Role, test_support};

#[test]
fn short_index_upgrade_preserves_search_through_resume_and_deletion() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("index.db");
    let store = Store::open_at(&path).unwrap();
    for id in ["first", "second", "deleted"] {
        store.insert_session(&test_support::session(id)).unwrap();
        for seq in (0..130).rev() {
            let body = match seq % 5 {
                0 => "prefix中文日本한글𠀀中Á中á中A中Σ中σ",
                1 => "other中文中a",
                _ => "only ascii content",
            };
            store.insert_messages(&[test_support::message(id, Role::User, body, seq)]).unwrap();
        }
    }
    super::short_index::remove_for_legacy_fixture(&store.conn);
    store.conn.execute_batch("PRAGMA user_version=25;").unwrap();
    drop(store);
    let store = Store::open_at(&path).unwrap();
    assert!(store.short_index_backfill_pending().unwrap());
    assert!(store.backfill_short_index_batch().unwrap());
    store.conn.execute("DELETE FROM sessions WHERE id='deleted'", []).unwrap();
    store.insert_session(&test_support::session("added")).unwrap();
    store
        .insert_messages(&[test_support::message("added", Role::User, "prefix魑後中文", 1)])
        .unwrap();
    let filters = SearchFilters {
        sources: None,
        time_range: TimeRange::All,
        scope: ProjectScope::Global,
        thread_role: None,
        excluded_session_id: None,
    };
    let queries =
        ["中", "中文", "中a", "中á", "中Σ", "𠀀", "한글", "日本", "中 中文", "prefix 中文", "魑"];
    let sessions = |store: &Store, query| {
        SearchEngine::new(&store.conn)
            .search(query, &filters, 20)
            .unwrap()
            .into_iter()
            .map(|r| (r.session.id, r.snippet))
            .collect::<Vec<_>>()
    };
    let messages = |store: &Store, query| {
        SearchEngine::new(&store.conn)
            .search_messages(query, &filters, None, 50)
            .unwrap()
            .into_iter()
            .map(|r| (r.session_id, r.seq, r.excerpt))
            .collect::<Vec<_>>()
    };
    let before: Vec<_> =
        queries.iter().map(|q| (sessions(&store, q), messages(&store, q))).collect();
    drop(store);
    let store = Store::open_at(&path).unwrap();
    while store.backfill_short_index_batch().unwrap() {}
    assert!(!store.short_index_backfill_pending().unwrap());
    for (query, expected) in queries.iter().zip(before) {
        assert_eq!(sessions(&store, query), expected.0, "{query}");
        assert_eq!(messages(&store, query), expected.1, "{query}");
    }
    store.conn.execute_batch("DELETE FROM sessions WHERE id='added';").unwrap();
    assert!(sessions(&store, "魑").is_empty());
    store
        .conn
        .execute_batch(
            "INSERT INTO messages_fts_short(messages_fts_short) VALUES ('integrity-check');",
        )
        .unwrap();
}
