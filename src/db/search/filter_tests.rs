use super::filters::{MatchMode, MessageRoleFilter, TimeBounds};
use super::{SearchEngine, SearchFilters};
use crate::db::store::Store;
use crate::project_scope::ProjectScope;
use crate::types::{Message, Role, Session};

fn session(id: &str, source: &str, started_at: i64, updated_at: i64) -> Session {
    Session {
        source: source.to_string(),
        source_id: format!("src-{id}"),
        title: format!("title-{id}"),
        directory: Some("/tmp/repo".to_string()),
        started_at,
        updated_at: Some(updated_at),
        ..crate::types::test_support::session(id)
    }
}

fn msg(session_id: &str, role: Role, content: &str, seq: u32, ts: Option<i64>) -> Message {
    Message { timestamp: ts, ..crate::types::test_support::message(session_id, role, content, seq) }
}

#[test]
fn time_bounds_parses_relative_date_rfc3339_and_rejects_inverted_window() {
    let now: jiff::ZonedDateTime = "2026-04-15T12:00:00[UTC]".parse().unwrap();
    let bounds = TimeBounds::parse_at(Some("2026-04-01"), Some("2026-04-08"), &now).unwrap();
    let apr1: jiff::Timestamp = "2026-04-01T00:00:00Z".parse().unwrap();
    let apr8: jiff::Timestamp = "2026-04-08T00:00:00Z".parse().unwrap();
    assert_eq!(bounds.since_ms, Some(apr1.as_millisecond()));
    assert_eq!(bounds.until_ms, Some(apr8.as_millisecond()));

    let rel = TimeBounds::parse_at(Some("7d"), Some("24h"), &now).unwrap();
    assert_eq!(rel.since_ms, Some(now.timestamp().as_millisecond() - 7 * 86_400_000));
    assert_eq!(rel.until_ms, Some(now.timestamp().as_millisecond() - 24 * 3_600_000));

    assert!(TimeBounds::parse_at(Some("2026-04-10"), Some("2026-04-10"), &now).is_err());
    assert!(TimeBounds::parse_at(Some("2026-04-12"), Some("2026-04-10"), &now).is_err());
}

#[test]
fn short_cjk_indexed_messages_order_newest_first_without_uuid_starvation() {
    let store = Store::open_in_memory().unwrap();
    for i in 0..12_u32 {
        let id = format!("0000-old-{i:02}");
        let ts = 1_000 + i64::from(i) * 10;
        store.insert_session(&session(&id, "codex", ts, ts)).unwrap();
        store.insert_messages(&[msg(&id, Role::User, "预算调整记录", 0, Some(ts))]).unwrap();
    }
    let newest_id = "ffff-newest";
    store.insert_session(&session(newest_id, "codex", 99_000, 99_000)).unwrap();
    store.insert_messages(&[msg(newest_id, Role::User, "预算最新结论", 0, Some(99_000))]).unwrap();
    while store.backfill_short_index_batch().unwrap() {}

    let hits = SearchEngine::new(&store.conn)
        .search_messages("预算", &SearchFilters::new(ProjectScope::Global), None, 5)
        .unwrap();
    assert_eq!(hits.len(), 5);
    assert_eq!(hits[0].session_id, newest_id);
}

#[test]
fn message_filters_cover_role_exclude_time_null_overlap_match_modes_per_session_and_around() {
    let store = Store::open_in_memory().unwrap();
    store.insert_session(&session("s1", "codex", 10_000, 20_000)).unwrap();
    store.insert_session(&session("s2", "cursor", 15_000, 25_000)).unwrap();
    store.insert_session(&session("s3", "claude-code", 10_000, 20_000)).unwrap();
    store
        .insert_messages(&[
            msg("s1", Role::User, "alpha context before", 0, Some(11_000)),
            msg("s1", Role::Assistant, "foo::bar alpha beta clean", 1, Some(12_000)),
            msg("s1", Role::User, "alpha context after", 2, Some(13_000)),
            msg("s1", Role::Assistant, "alpha beta noisy_term", 3, Some(14_000)),
            msg("s1", Role::Assistant, "alpha only second hit", 4, Some(15_000)),
        ])
        .unwrap();
    store.insert_messages(&[msg("s2", Role::User, "alpha beta null timestamp", 0, None)]).unwrap();
    store
        .insert_messages(&[msg("s3", Role::Assistant, "gamma delta alternate", 0, Some(16_000))])
        .unwrap();

    let engine = SearchEngine::new(&store.conn);

    let all_filters = SearchFilters {
        match_mode: MatchMode::All,
        exclude: vec!["NOISY_TERM".to_string()],
        ..SearchFilters::new(ProjectScope::Global)
    };
    let all_hits = engine.search_messages("alpha beta", &all_filters, None, 10).unwrap();
    assert_eq!(all_hits.len(), 2);
    assert!(all_hits.iter().all(|h| !h.excerpt.contains("noisy_term")));

    let literal_filters = SearchFilters {
        match_mode: MatchMode::Literal,
        role: Some(MessageRoleFilter::Assistant),
        ..SearchFilters::new(ProjectScope::Global)
    };
    let lit_hits = engine.search_messages("FOO::BAR", &literal_filters, None, 10).unwrap();
    assert_eq!(lit_hits.len(), 1);
    assert_eq!(lit_hits[0].session_id, "s1");
    assert_eq!(lit_hits[0].seq, 1);

    let cursor_time_filters = SearchFilters {
        time_bounds: TimeBounds { since_ms: Some(14_500), until_ms: Some(26_000) },
        role: Some(MessageRoleFilter::User),
        ..SearchFilters::new(ProjectScope::Global)
    };
    let cursor_hits = engine.search_messages("alpha", &cursor_time_filters, None, 10).unwrap();
    assert_eq!(cursor_hits.len(), 1);
    assert_eq!(cursor_hits[0].session_id, "s2");
    assert_eq!(cursor_hits[0].timestamp, None);

    let per_session_filters = SearchFilters {
        per_session_limit: Some(1),
        around: 1,
        or_queries: vec!["gamma delta".to_string()],
        ..SearchFilters::new(ProjectScope::Global)
    };
    let diverse_hits = engine.search_messages("alpha", &per_session_filters, None, 10).unwrap();
    let s1_hits: Vec<_> = diverse_hits.iter().filter(|h| h.session_id == "s1").collect();
    assert_eq!(s1_hits.len(), 1);
    assert!(diverse_hits.iter().any(|h| h.session_id == "s3"));

    let around_filters = SearchFilters {
        match_mode: MatchMode::Literal,
        around: 1,
        ..SearchFilters::new(ProjectScope::Global)
    };
    let around_hits = engine.search_messages("foo::bar", &around_filters, None, 5).unwrap();
    assert_eq!(around_hits.len(), 1);
    assert_eq!(around_hits[0].context_before.len(), 1);
    assert_eq!(around_hits[0].context_before[0].seq, 0);
    assert_eq!(around_hits[0].context_after.len(), 1);
    assert_eq!(around_hits[0].context_after[0].seq, 2);
}

#[test]
fn v42_migration_rebuilds_covering_message_indexes_idempotently() {
    let store = Store::open_in_memory().unwrap();
    store
        .conn
        .execute_batch(
            "DROP INDEX IF EXISTS idx_messages_search;
             CREATE INDEX idx_messages_search ON messages(id, session_id, seq);
             DROP INDEX IF EXISTS idx_messages_session;
             CREATE INDEX idx_messages_session ON messages(session_id, seq);
             PRAGMA user_version = 41;",
        )
        .unwrap();

    crate::db::schema::init(&store.conn).unwrap();
    let version: i64 = store.conn.query_row("PRAGMA user_version", [], |row| row.get(0)).unwrap();
    assert_eq!(version, crate::db::schema::SCHEMA_VERSION);

    let index_columns = |name: &str| -> Vec<String> {
        let mut stmt = store.conn.prepare(&format!("PRAGMA index_info('{name}')")).unwrap();
        stmt.query_map([], |row| row.get::<_, String>(2))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap()
    };

    assert_eq!(
        index_columns("idx_messages_search"),
        vec!["id", "session_id", "seq", "role", "timestamp"]
    );
    assert_eq!(
        index_columns("idx_messages_session"),
        vec!["session_id", "seq", "role", "timestamp"]
    );

    crate::db::schema::init(&store.conn).unwrap();
    let version: i64 = store.conn.query_row("PRAGMA user_version", [], |row| row.get(0)).unwrap();
    assert_eq!(version, crate::db::schema::SCHEMA_VERSION);
}

#[test]
fn match_all_handles_mixed_short_cjk_latin_word_boundaries_and_diacritics() {
    let store = Store::open_in_memory().unwrap();
    store.insert_session(&session("s-hit", "codex", 10_000, 10_000)).unwrap();
    store.insert_session(&session("s-blog", "codex", 11_000, 11_000)).unwrap();
    store.insert_session(&session("s-cafe", "codex", 12_000, 12_000)).unwrap();
    store
        .insert_messages(&[
            msg("s-hit", Role::User, "查看日志文件 foo log 中文字测试", 0, Some(10_000)),
            msg("s-blog", Role::User, "blog 中文字测试", 0, Some(11_000)),
            msg("s-cafe", Role::User, "café 中文字测试", 0, Some(12_000)),
        ])
        .unwrap();
    while store.backfill_short_index_batch().unwrap() {}

    let engine = SearchEngine::new(&store.conn);
    let all =
        SearchFilters { match_mode: MatchMode::All, ..SearchFilters::new(ProjectScope::Global) };

    let short_mixed_msg = engine.search_messages("日志 foo", &all, None, 10).unwrap();
    assert_eq!(short_mixed_msg.len(), 1);
    assert_eq!(short_mixed_msg[0].session_id, "s-hit");
    let short_mixed_sess = engine.search("日志 foo", &all, 10).unwrap();
    assert_eq!(short_mixed_sess.len(), 1);
    assert_eq!(short_mixed_sess[0].session.id, "s-hit");

    let word_boundary = engine.search_messages("log 中文字", &all, None, 10).unwrap();
    assert_eq!(word_boundary.len(), 1);
    assert_eq!(word_boundary[0].session_id, "s-hit");

    let diacritic = engine.search_messages("cafe 中文字", &all, None, 10).unwrap();
    assert_eq!(diacritic.len(), 1);
    assert_eq!(diacritic[0].session_id, "s-cafe");
}

#[test]
fn per_session_limit_prevents_starvation_and_around_handles_sparse_sequences() {
    let store = Store::open_in_memory().unwrap();
    store.insert_session(&session("s-noisy", "codex", 20_000, 90_000)).unwrap();
    store.insert_session(&session("s-quiet", "codex", 10_000, 10_000)).unwrap();
    let noisy_msgs: Vec<_> = (0..120_u32)
        .map(|seq| {
            msg(
                "s-noisy",
                Role::Assistant,
                "starve_needle repeated",
                seq,
                Some(50_000 + i64::from(seq)),
            )
        })
        .collect();
    store.insert_messages(&noisy_msgs).unwrap();
    store
        .insert_messages(&[
            msg("s-quiet", Role::User, "sparse before", 0, Some(10_000)),
            msg("s-quiet", Role::Assistant, "starve_needle sparse anchor", 2, Some(10_100)),
            msg("s-quiet", Role::User, "sparse after", 5, Some(10_200)),
        ])
        .unwrap();

    let filters = SearchFilters {
        match_mode: MatchMode::Literal,
        per_session_limit: Some(1),
        around: 1,
        ..SearchFilters::new(ProjectScope::Global)
    };
    assert!(filters.has_advanced_filters());
    let hits = SearchEngine::new(&store.conn)
        .search_messages("starve_needle", &filters, None, 10)
        .unwrap();
    assert_eq!(hits.len(), 2);
    let quiet = hits.iter().find(|h| h.session_id == "s-quiet").unwrap();
    assert_eq!(quiet.context_before.len(), 1);
    assert_eq!(quiet.context_before[0].seq, 0);
    assert_eq!(quiet.context_after.len(), 1);
    assert_eq!(quiet.context_after[0].seq, 5);
}
