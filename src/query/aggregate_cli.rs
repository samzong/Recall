use anyhow::Result;

use crate::adapters;
use crate::cli::search_args::{SearchArgs, SearchGroupBy};
use crate::db::search::{MatchMode, SearchEngine, SearchFilters, TimeBounds};
use crate::db::store::Store;

use super::{
    SearchFormat, expand_session_ids, parse_time_range, resolve_excluded_session,
    resolve_source_filter,
};

pub(super) fn run_aggregate(args: &SearchArgs) -> Result<()> {
    anyhow::ensure!(
        args.per_session_limit.is_none() && args.around.is_none(),
        "--per-session-limit and --around cannot be combined with --count or --group-by"
    );
    let match_mode = args.effective_match_mode(MatchMode::All);
    let query = args
        .query
        .as_deref()
        .filter(|q| !q.trim().is_empty())
        .map(|q| if match_mode == MatchMode::Regex { q } else { q.trim() });
    if query.is_none() && args.has_explicit_match_mode() {
        anyhow::bail!("--match requires a query");
    }
    let group_by = args.group_by.map(SearchGroupBy::to_aggregate).transpose()?;
    let store = Store::open_for_read()?;
    let session_ids = expand_session_ids(&args.session_id)?;
    let single_session = if session_ids.len() == 1 { Some(session_ids[0].as_str()) } else { None };
    let multi_sessions = if session_ids.len() > 1 { Some(session_ids.clone()) } else { None };
    if let Some(id) = single_session {
        anyhow::ensure!(store.get_session_by_id(id)?.is_some(), "session not found: {id}");
    }
    let scope = if !session_ids.is_empty() && args.project.is_none() {
        crate::project_scope::ProjectScope::Global
    } else {
        store.resolve_scope(args.project.as_deref())?.announce()
    };
    let time_range = parse_time_range(args.time.as_deref())?;
    let time_bounds = TimeBounds::parse(args.since.as_deref(), args.until.as_deref())?;
    let excluded_session_id = if session_ids.is_empty() {
        resolve_excluded_session(
            &store,
            args.exclude_session.as_deref(),
            args.invocation_nonce.as_deref(),
        )
    } else {
        args.exclude_session
            .as_deref()
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .map(str::to_string)
    };
    let filters = SearchFilters {
        sources: resolve_source_filter(args.source.as_deref(), &adapters::source_labels())?,
        time_range,
        time_bounds,
        thread_role: args.thread_role,
        role: args.role,
        exclude: args.exclude.clone(),
        match_mode: args.effective_match_mode(MatchMode::All),
        session_ids: multi_sessions,
        or_queries: args.or_query.clone(),
        per_session_limit: None,
        around: 0,
        excluded_session_id,
        ..SearchFilters::new(scope)
    };
    let limit = usize::try_from(args.limit.unwrap_or(20)).unwrap_or(20);
    let agg = SearchEngine::new(&store.conn).aggregate_messages(
        query,
        &filters,
        single_session,
        group_by,
        limit,
    )?;

    match args.format {
        SearchFormat::Json => {
            let mut value = serde_json::to_value(&agg)?;
            value["protocol_version"] = crate::PROTOCOL_VERSION.into();
            println!("{}", serde_json::to_string_pretty(&value)?);
        }
        SearchFormat::Text => {
            println!(
                "Messages: {} | Sessions: {} (scope: {})",
                agg.total_messages, agg.total_sessions, agg.index_scope
            );
            if agg.inferred_timestamp_messages > 0 {
                println!(
                    "Unstamped (excluded from time bounds): {} messages in {} sessions",
                    agg.inferred_timestamp_messages, agg.inferred_timestamp_sessions
                );
            }
            for bucket in &agg.buckets {
                match (&bucket.title, bucket.top_seq) {
                    (Some(title), Some(seq)) => println!(
                        "  {}  msgs={}  top_seq={}  {}",
                        bucket.key, bucket.messages, seq, title
                    ),
                    _ => println!(
                        "  {}  msgs={}  sessions={}",
                        bucket.key, bucket.messages, bucket.sessions
                    ),
                }
            }
            if agg.buckets_truncated {
                println!("  ... (truncated to limit {limit})");
            }
        }
    }
    Ok(())
}
