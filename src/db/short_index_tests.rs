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

#[test]
fn lean_short_rebuild_keeps_readers_live_and_import_bounded() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("index.db");
    let store = Store::open_at(&path).unwrap();
    for id in ["first", "second", "deleted"] {
        store.insert_session(&test_support::session(id)).unwrap();
        for seq in 0..260 {
            store
                .insert_messages(&[test_support::message(id, Role::User, "会话修复中瓶颈", seq)])
                .unwrap();
        }
    }
    super::short_index::remove_for_legacy_fixture(&store.conn);
    store.conn.execute_batch("PRAGMA user_version=25;").unwrap();
    super::short_index::migrate_v26(&store.conn).unwrap();
    let rows: Vec<(i64, String, u32, String)> = store
        .conn
        .prepare("SELECT id,session_id,seq,content FROM messages")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    for (id, session, seq, content) in rows {
        store
            .conn
            .execute(
                "INSERT INTO messages_fts_short(rowid,grams,session_id,seq) VALUES (?1,?2,?3,?4)",
                rusqlite::params![id, super::short_index::terms(&content), session, seq],
            )
            .unwrap();
    }
    store
        .conn
        .execute_batch(
            "UPDATE background_job_state SET phase='done' WHERE job='short_index';
         PRAGMA user_version=31;",
        )
        .unwrap();
    drop(store);
    let store = Store::open_at(&path).unwrap();
    assert!(super::short_index::ready(&store.conn).unwrap());
    assert!(store.short_index_backfill_pending().unwrap());
    let reader = Store::open_read_only_at(&path).unwrap();
    assert_eq!(reader.conn.query_row("PRAGMA query_only", [], |r| r.get::<_, i64>(0)).unwrap(), 1);
    let filters = SearchFilters {
        sources: None,
        time_range: TimeRange::All,
        scope: ProjectScope::Global,
        thread_role: None,
        excluded_session_id: None,
    };
    let results = |store: &Store| {
        ["会话", "中", "魑魅", "prefix 会话"].map(|query| {
            let engine = SearchEngine::new(&store.conn);
            let sessions: Vec<_> = engine
                .search(query, &filters, 20)
                .unwrap()
                .into_iter()
                .map(|r| (r.session.id, r.snippet))
                .collect();
            let messages: Vec<_> = engine
                .search_messages(query, &filters, None, 50)
                .unwrap()
                .into_iter()
                .map(|r| (r.session_id, r.seq, r.excerpt))
                .collect();
            (sessions, messages)
        })
    };
    let before = results(&reader);
    store.run_pending_maintenance_locked().unwrap();
    let cursor: i64 = store.conn.query_row(
        "SELECT json_extract(detail,'$.cursor') FROM background_job_state WHERE job='short_index'",
        [], |r| r.get(0),
    ).unwrap();
    assert_eq!(cursor, 128);
    assert!(store.short_index_backfill_pending().unwrap());
    assert_eq!(results(&reader), before);
    for _ in 0..3 {
        assert!(store.run_pending_maintenance_step_locked().unwrap());
    }
    let mut session = test_support::session("first");
    session.message_count = 1;
    store
        .replace_session_with_usage_and_events(
            &session.source,
            &session.source_id,
            &session,
            &[test_support::message("first", Role::User, "prefix 魑魅会话", 0)],
            &[],
            None,
            &[],
            None,
        )
        .unwrap();
    assert_eq!(
        store
            .conn
            .query_row("SELECT COUNT(*) FROM messages WHERE session_id='first'", [], |r| r
                .get::<_, i64>(0))
            .unwrap(),
        1,
    );
    store.conn.execute("DELETE FROM sessions WHERE id='deleted'", []).unwrap();
    store.insert_session(&test_support::session("added")).unwrap();
    store.insert_messages(&[test_support::message("added", Role::User, "魑魅", 0)]).unwrap();
    let expected = results(&reader);
    drop(store);
    let store = Store::open_at(&path).unwrap();
    assert!(store.short_index_backfill_pending().unwrap());
    assert_eq!(results(&reader), expected);
    reader.conn.execute_batch("BEGIN;").unwrap();
    assert_eq!(results(&reader), expected);
    while store.backfill_short_index_batch().unwrap() {}
    assert_eq!(results(&reader), expected);
    reader.conn.execute_batch("COMMIT;").unwrap();
    assert_eq!(results(&reader), expected);
    assert!(!store.short_index_backfill_pending().unwrap());
    assert_eq!(store.conn.query_row(
        "SELECT COUNT(*) FROM sqlite_master WHERE name GLOB 'messages_fts_short_next*' OR name='messages_fts_short_content' OR sql LIKE '%contentless_unindexed%'",
        [], |r| r.get::<_, i64>(0),
    ).unwrap(), 0);
    store
        .conn
        .execute_batch(
            "INSERT INTO messages_fts_short(messages_fts_short) VALUES ('integrity-check');",
        )
        .unwrap();
}
