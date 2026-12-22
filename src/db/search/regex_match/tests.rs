use std::time::Duration;

use clap::Parser;
use jiff::Timestamp;

use super::*;
use crate::db::search::{AggregateGroupBy, MatchMode, TimeBounds};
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
fn regex_matches_punctuation_code_cjk_prefilter_per_session_and_aggregation() {
    let store = Store::open_in_memory().unwrap();
    let t1 = "2026-04-10T10:00:00Z".parse::<Timestamp>().unwrap().as_millisecond();
    let t2 = "2026-04-11T10:00:00Z".parse::<Timestamp>().unwrap().as_millisecond();
    let t3 = "2026-04-12T10:00:00Z".parse::<Timestamp>().unwrap().as_millisecond();
    seed_session(&store, "s1", "codex", "/repo/a", t1, t3);
    seed_session(&store, "s2", "claude-code", "/repo/b", t1, t3);
    seed_session(&store, "s3", "cursor", "/repo/c", t1, t3);
    store
        .insert_messages(&[
            seed_msg("s1", Role::User, "fn parse_config(x: u32) -> v1.3.0-rc.1", 0, Some(t1)),
            seed_msg("s1", Role::Assistant, "fn build_index() -> v1.3.0-rc.2", 1, Some(t2)),
            seed_msg("s1", Role::Assistant, "预算控制 8800 字节", 2, Some(t3)),
            seed_msg("s2", Role::User, "fn run_query() -> v1.3.0-rc.3 noise", 0, Some(t2)),
            seed_msg("s2", Role::Assistant, "预算上限 4096 字节", 1, Some(t3)),
            seed_msg("s3", Role::User, "fn unstamped_fn() -> v1.3.0-rc.4", 0, None),
        ])
        .unwrap();

    let engine = SearchEngine::new(&store.conn);
    let mut filters = SearchFilters::new(ProjectScope::Global);
    filters.match_mode = MatchMode::Regex;
    filters.per_session_limit = Some(1);
    filters.around = 1;

    let code_hits = engine.search_messages(r"fn\s+[a-z_]+\(", &filters, None, 10).unwrap();
    assert_eq!(code_hits.len(), 3);
    let s1_hits: Vec<_> = code_hits.iter().filter(|h| h.session_id == "s1").collect();
    assert_eq!(s1_hits.len(), 1);
    assert_eq!(s1_hits[0].seq, 1);
    assert!(!s1_hits[0].context_before.is_empty());

    let mut excl_filters = SearchFilters::new(ProjectScope::Global);
    excl_filters.match_mode = MatchMode::Regex;
    excl_filters.exclude = vec!["noise".into()];
    let session_hits = engine.search(r"v1\.3\.0-rc\.[0-9]+", &excl_filters, 10).unwrap();
    assert_eq!(session_hits.len(), 2);
    assert!(session_hits.iter().all(|hit| hit.session.id != "s2"));

    let mut cjk_filters = SearchFilters::new(ProjectScope::Global);
    cjk_filters.match_mode = MatchMode::Regex;
    let cjk_hits = engine.search_messages(r"预算.*[0-9]+", &cjk_filters, None, 10).unwrap();
    assert_eq!(cjk_hits.len(), 2);

    let mut or_filters = SearchFilters::new(ProjectScope::Global);
    or_filters.match_mode = MatchMode::Regex;
    or_filters.or_queries = vec![r"预算控制".into()];
    let agg = engine
        .aggregate_messages(
            Some(r"v1\.3\.0-rc\.[0-9]+"),
            &or_filters,
            None,
            Some(AggregateGroupBy::Day),
            20,
        )
        .unwrap();
    assert_eq!(agg.r#match, Some("regex"));
    assert_eq!(agg.total_messages, 4);
    assert_eq!(agg.total_sessions, 2);
    assert_eq!(agg.inferred_timestamp_messages, 1);
    assert_eq!(agg.inferred_timestamp_sessions, 1);
}

#[test]
fn regex_prefilter_avoids_false_negatives_on_mixed_or_optional_patterns() {
    assert!(!extract_cjk_branches(r"预算.*[0-9]+").is_empty());
    assert!(!extract_cjk_branches(r"[0-9]+.*预算").is_empty());
    assert!(!extract_cjk_branches(r"预算|成本").is_empty());
    assert!(extract_cjk_branches(r"预算|ascii").is_empty());
    assert!(extract_cjk_branches(r"(?:预算)?foo").is_empty());
    assert!(extract_cjk_branches(r"fn\s+[a-z_]+\(").is_empty());
}

#[test]
fn regex_rejects_invalid_syntax_and_fails_closed_on_scan_budget() {
    let store = Store::open_in_memory().unwrap();
    let t1 = "2026-04-10T10:00:00Z".parse::<Timestamp>().unwrap().as_millisecond();
    seed_session(&store, "s1", "codex", "/repo/a", t1, t1);
    store
        .insert_messages(&[
            seed_msg("s1", Role::User, &"a".repeat(2048), 0, Some(t1)),
            seed_msg("s1", Role::Assistant, &"b".repeat(2048), 1, Some(t1)),
        ])
        .unwrap();

    let engine = SearchEngine::new(&store.conn);
    let mut filters = SearchFilters::new(ProjectScope::Global);
    filters.match_mode = MatchMode::Regex;

    let bad = engine.search_messages("[unclosed", &filters, None, 10);
    assert!(bad.is_err());
    assert!(bad.unwrap_err().to_string().contains("invalid regex"));

    let tiny_budget = RegexScanBudget { max_bytes: 1024, max_duration: Duration::from_secs(5) };
    let exceeded = engine.regex_message_search_with_budget(
        &[r"zzz_never_matches"],
        &filters,
        None,
        10,
        tiny_budget,
    );
    assert!(exceeded.is_err());
    let msg = exceeded.unwrap_err().to_string();
    assert!(msg.contains("regex scan budget exceeded"), "unexpected error: {msg}");
    assert!(msg.contains("Narrow the search"), "unexpected error: {msg}");

    let agg_exceeded = engine.regex_aggregate_messages_with_budget(
        &[r"zzz_never_matches"],
        &filters,
        None,
        TimeBounds::default(),
        false,
        None,
        10,
        tiny_budget,
    );
    assert!(agg_exceeded.is_err());

    let zero_time = RegexScanBudget { max_bytes: 1024 * 1024, max_duration: Duration::ZERO };
    assert!(
        engine.regex_message_search_with_budget(&[r"a+"], &filters, None, 10, zero_time).is_err(),
        "zero time budget must fail closed rather than returning empty or partial results"
    );
    assert!(
        engine.regex_session_search_with_budget(&[r"a+"], &filters, Some(10), zero_time).is_err()
    );

    let mut single_session_capped = SearchFilters::new(ProjectScope::Global);
    single_session_capped.match_mode = MatchMode::Regex;
    single_session_capped.per_session_limit = Some(1);
    let capped = engine.search_messages(r"[ab]+", &single_session_capped, Some("s1"), 10).unwrap();
    assert_eq!(capped.len(), 1);

    let mut space_filters = SearchFilters::new(ProjectScope::Global);
    space_filters.match_mode = MatchMode::Regex;
    let space_hits = engine.search_messages("zzznomatch| ", &space_filters, None, 10).unwrap();
    assert!(space_hits.is_empty(), "trailing space alternation must not match non-space rows");
}

#[derive(Parser)]
struct TestSearchCli {
    #[command(flatten)]
    args: crate::cli::search_args::SearchArgs,
}

#[test]
fn cli_match_regex_sets_match_mode_and_rejects_removed_regex_flag() {
    let parsed =
        TestSearchCli::try_parse_from(["search", "foo.*", "--messages", "--match", "regex"]);
    assert!(parsed.is_ok(), "expected --match regex to parse");
    if let Ok(cli) = parsed {
        assert_eq!(cli.args.effective_match_mode(MatchMode::Keywords), MatchMode::Regex);
        assert!(cli.args.has_explicit_match_mode());
    }

    let removed = TestSearchCli::try_parse_from(["search", "foo.*", "--messages", "--regex"]);
    assert!(removed.is_err(), "expected removed --regex flag to fail");
}
