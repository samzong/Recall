use super::*;
use crate::db::store::Store;
use crate::types::{Role, test_support};

fn filters() -> SearchFilters {
    SearchFilters::new(ProjectScope::Global)
}

fn insert(store: &Store, id: &str, text: &str) {
    let mut session = test_support::session(id);
    session.source_id = id.into();
    store.insert_session(&session).unwrap();
    store.insert_messages(&[test_support::message(id, Role::User, text, 0)]).unwrap();
}

#[test]
fn multi_route_ranking_keeps_a_shared_candidate_beyond_fifty() {
    let store = Store::open_in_memory().unwrap();
    for i in 0..51 {
        insert(&store, &format!("english-{i:02}"), &"needle ".repeat(30));
        insert(&store, &format!("chinese-{i:02}"), &"技术路线 ".repeat(30));
    }
    insert(&store, "shared", "needle 技术路线");
    let engine = SearchEngine::new(&store.conn);
    let unbounded = engine.fts_search("needle 技术路线", &filters(), None).unwrap();
    assert_eq!(unbounded[0].session_id, "shared");
    let bounded = engine.fts_search("needle 技术路线", &filters(), Some(1)).unwrap();
    assert_eq!(bounded[0].session_id, "shared");
    let page = engine.search_page("needle 技术路线", &filters(), Some(1), 0).unwrap();
    assert_eq!(page[0].session.id, "shared");
}

#[test]
fn aggregate_join_matches_legacy_ties_filters_orphans_and_pages() {
    let store = Store::open_in_memory().unwrap();
    for i in 0..12 {
        insert(&store, &format!("session-{i:02}"), "needle");
    }
    store
        .insert_messages(&[test_support::message("session-00", Role::Assistant, "needle", 1)])
        .unwrap();
    store
        .conn
        .execute_batch(
            "PRAGMA foreign_keys=OFF;
         INSERT INTO messages(session_id,role,content,seq) VALUES ('orphan','user','needle',0);",
        )
        .unwrap();
    let engine = SearchEngine::new(&store.conn);
    let mut variants = vec![filters()];
    let mut excluded = filters();
    excluded.excluded_session_id = Some("session-00".into());
    variants.push(excluded);
    let mut source = filters();
    source.sources = Some(vec!["claude-code".into()]);
    variants.push(source);
    let mut role = filters();
    role.thread_role = Some(ThreadRoleFilter::Unknown);
    variants.push(role);
    for filter in variants {
        let mut sql = String::from(
            "SELECT m.session_id,m.id,MIN(messages_fts.rank) AS best_rank FROM messages_fts
             JOIN messages m INDEXED BY idx_messages_search ON m.id=messages_fts.rowid
             JOIN sessions s ON s.id=m.session_id WHERE messages_fts MATCH ?1",
        );
        let mut params: Vec<Box<dyn rusqlite::types::ToSql>> = vec![Box::new("\"needle\"*")];
        apply_filters(&mut sql, &mut params, &mut 2, &filter);
        sql.push_str(" GROUP BY m.session_id ORDER BY best_rank,m.session_id");
        let refs: Vec<_> = params.iter().map(AsRef::as_ref).collect();
        let expected = store
            .conn
            .prepare(&sql)
            .unwrap()
            .query_map(refs.as_slice(), |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)))
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap();
        let actual = engine
            .fts_table_search(
                "messages_fts",
                "\"needle\"*".into(),
                &filter,
                None,
                &ExtraAllPredicates::default(),
            )
            .unwrap();
        assert_eq!(
            expected,
            actual.iter().map(|hit| (hit.session_id.clone(), hit.message_id)).collect::<Vec<_>>()
        );
        for limit in [1, 2, 4, 5, 20] {
            for offset in [0, 1, 5, 11, 12, 20] {
                let page = engine.search_page("needle", &filter, Some(limit), offset).unwrap();
                assert_eq!(
                    page.iter().map(|hit| hit.session.id.as_str()).collect::<Vec<_>>(),
                    expected
                        .iter()
                        .skip(offset)
                        .take(limit)
                        .map(|(id, _)| id.as_str())
                        .collect::<Vec<_>>()
                );
            }
        }
    }
}
