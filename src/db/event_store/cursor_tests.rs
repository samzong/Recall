use crate::db::search::{FileHistoryQuery, FileHistoryTarget, SearchEngine};
use crate::db::store::Store;
use crate::types::{FileEvidence, FileOperation, test_support};

#[test]
fn middle_cursor_replacement_invalidates_cursor() {
    assert_replacement_invalidates_cursor(1);
}

#[test]
fn global_tail_cursor_replacement_invalidates_cursor() {
    assert_replacement_invalidates_cursor(2);
}

fn assert_replacement_invalidates_cursor(modified_seq: usize) {
    let store = Store::open_in_memory().unwrap();
    let session = test_support::session("cursor");
    store.insert_session(&session).unwrap();
    let mut events = (0..3)
        .map(|event_seq| crate::types::RawSessionEvent {
            event_seq,
            timestamp: Some(100 + i64::from(event_seq)),
            files: vec![FileEvidence::call("/work/a.rs".to_string(), FileOperation::Write, None)],
            ..test_support::session_event("file_write")
        })
        .collect::<Vec<_>>();
    let write = |events: &[_]| {
        let tx = store.conn.unchecked_transaction().unwrap();
        crate::db::event_store::replace_session_events(
            &tx,
            &session.id,
            &session.source,
            &session.source_id,
            events,
            None,
            None,
        )
        .unwrap();
        tx.commit().unwrap();
    };
    write(&events);
    let engine = SearchEngine::new(&store.conn);
    let query = FileHistoryQuery {
        target: FileHistoryTarget {
            requested_path: "/work/a.rs".into(),
            repo_remote: None,
            repo_root: None,
            path: None,
            absolute_path: Some("/work/a.rs".into()),
        },
        sources: None,
        kind: None,
        include_command_candidates: false,
        time_bounds: crate::db::search::TimeBounds::default(),
        time_spec: Default::default(),
    };
    let cursor = engine.file_history_page(&query, 1, None).unwrap().next_cursor.unwrap();
    write(&events);
    assert!(engine.file_history_page(&query, 1, Some(&cursor)).is_ok());
    let max_id = || {
        store
            .conn
            .query_row("SELECT MAX(id) FROM session_events", [], |row| row.get::<_, i64>(0))
            .unwrap()
    };
    let old_max = max_id();
    events[modified_seq].summary = Some("changed".into());
    write(&events);
    assert!(
        engine
            .file_history_page(&query, 1, Some(&cursor))
            .unwrap_err()
            .to_string()
            .contains("file history cursor is stale")
    );
    assert!(max_id() > old_max, "sequence {modified_seq}");
}

#[test]
fn file_history_relative_time_cursor_freezes_resolved_bounds_across_pages() {
    let store = Store::open_in_memory().unwrap();
    let session = test_support::session("relative-cursor");
    store.insert_session(&session).unwrap();
    let events: Vec<_> = (0_u32..3)
        .map(|event_seq| crate::types::RawSessionEvent {
            event_seq,
            timestamp: Some(1_700_000_000_000 + i64::from(event_seq) * 1_000),
            files: vec![FileEvidence::call("/work/rel.rs".to_string(), FileOperation::Write, None)],
            ..test_support::session_event("file_write")
        })
        .collect();
    store
        .persist_session_events_for_existing_session(
            &session.source,
            &session.source_id,
            &events,
            1,
            None,
        )
        .unwrap();
    let engine = SearchEngine::new(&store.conn);
    let target = FileHistoryTarget {
        requested_path: "/work/rel.rs".into(),
        repo_remote: None,
        repo_root: None,
        path: None,
        absolute_path: Some("/work/rel.rs".into()),
    };
    let page1_query = FileHistoryQuery {
        target: target.clone(),
        sources: None,
        kind: None,
        include_command_candidates: false,
        time_bounds: crate::db::search::TimeBounds {
            since_ms: Some(1_700_000_000_000),
            until_ms: None,
        },
        time_spec: crate::db::search::FileHistoryTimeSpec::from_raw(Some("7d"), None),
    };
    let page1 = engine.file_history_page(&page1_query, 1, None).unwrap();
    let cursor = page1.next_cursor.unwrap();

    let page2_query = FileHistoryQuery {
        time_bounds: crate::db::search::TimeBounds {
            since_ms: Some(1_700_000_000_500),
            until_ms: None,
        },
        ..page1_query.clone()
    };
    let page2 = engine.file_history_page(&page2_query, 1, Some(&cursor)).unwrap();
    assert_eq!(page2.events.len(), 1);
    assert_ne!(page2.events[0].hit.event_seq, page1.events[0].hit.event_seq);

    let changed_spec = FileHistoryQuery {
        time_spec: crate::db::search::FileHistoryTimeSpec::from_raw(Some("30d"), None),
        ..page2_query
    };
    assert!(
        engine
            .file_history_page(&changed_spec, 1, Some(&cursor))
            .unwrap_err()
            .to_string()
            .contains("file history cursor does not match this query")
    );
}
