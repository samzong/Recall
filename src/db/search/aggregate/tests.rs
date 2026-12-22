use jiff::Timestamp;

use super::*;
use crate::db::store::Store;
use crate::project_scope::ProjectScope;
use crate::types::{Message, Role, Session};

fn seed_session(store: &Store, id: &str, source: &str, dir: &str, start: i64, end: i64) {
    store
        .insert_session(&Session {
            source: source.to_string(),
            source_id: format!("src-{id}"),
            title: format!("Title {id}"),
            directory: Some(dir.to_string()),
            started_at: start,
            updated_at: Some(end),
            ..crate::types::test_support::session(id)
        })
        .unwrap();
}

fn seed_msg(sid: &str, role: Role, content: &str, seq: u32, ts: Option<i64>) -> Message {
    Message { timestamp: ts, ..crate::types::test_support::message(sid, role, content, seq) }
}

#[test]
fn aggregate_counts_full_corpus_and_separates_null_timestamps_on_time_axis() {
    let store = Store::open_in_memory().unwrap();
    let ts_day1: i64 = "2026-04-10T10:00:00Z".parse::<Timestamp>().unwrap().as_millisecond();
    let ts_day2: i64 = "2026-04-11T10:00:00Z".parse::<Timestamp>().unwrap().as_millisecond();
    seed_session(&store, "s1", "codex", "/repo/a", ts_day1, ts_day2);
    seed_session(&store, "s2", "cursor", "/repo/b", ts_day1, ts_day2);
    store
        .insert_messages(&[
            seed_msg("s1", Role::User, "deploy webhook alpha", 0, Some(ts_day1)),
            seed_msg("s1", Role::Assistant, "deploy webhook beta", 1, Some(ts_day2)),
            seed_msg("s2", Role::User, "deploy webhook cursor", 0, None),
        ])
        .unwrap();

    let engine = SearchEngine::new(&store.conn);
    let mut filters = SearchFilters::new(ProjectScope::Global);
    filters.match_mode = MatchMode::All;

    let no_time = engine
        .aggregate_messages(
            Some("deploy webhook"),
            &filters,
            None,
            Some(AggregateGroupBy::Source),
            20,
        )
        .unwrap();
    assert_eq!(no_time.total_messages, 3);
    assert_eq!(no_time.total_sessions, 2);
    assert_eq!(no_time.inferred_timestamp_messages, 0);
    assert_eq!(no_time.r#match, Some("all"));
    assert_eq!(no_time.buckets.len(), 2);

    let by_day = engine
        .aggregate_messages(Some("deploy webhook"), &filters, None, Some(AggregateGroupBy::Day), 20)
        .unwrap();
    assert_eq!(by_day.total_messages, 2);
    assert_eq!(by_day.total_sessions, 1);
    assert_eq!(by_day.inferred_timestamp_messages, 1);
    assert_eq!(by_day.inferred_timestamp_sessions, 1);

    let by_session = engine
        .aggregate_messages(None, &filters, None, Some(AggregateGroupBy::Session), 20)
        .unwrap();
    assert_eq!(by_session.total_messages, 3);
    assert_eq!(by_session.r#match, None);
    let s1_bucket = by_session.buckets.iter().find(|b| b.key == "s1").unwrap();
    assert_eq!(s1_bucket.top_seq, Some(1));
    assert_eq!(s1_bucket.title.as_deref(), Some("Title s1"));
}
