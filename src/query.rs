mod aggregate_cli;
mod file_history_cli;
mod tool_calls_cli;

use anyhow::Result;

use crate::adapters;
use crate::cli::search_args::{SearchArgs, SearchMode};
use crate::db::search::{MessageHit, SearchEngine, SearchFilters, TimeBounds, TimeRange};
use crate::db::store::Store;
use crate::session::{self, SessionListFormat, SessionSort};
use crate::types::SearchResult;
use crate::utils;

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub(crate) enum SearchFormat {
    Text,
    Json,
}

fn expand_session_ids(raw: &[String]) -> Result<Vec<String>> {
    if raw.is_empty() {
        return Ok(Vec::new());
    }
    let mut ids = Vec::new();
    for item in raw {
        for part in item.split(',') {
            let trimmed = part.trim();
            if !trimmed.is_empty() && !ids.iter().any(|existing| existing == trimmed) {
                ids.push(trimmed.to_string());
            }
        }
    }
    anyhow::ensure!(!ids.is_empty(), "--session-id must contain at least one non-empty session id");
    Ok(ids)
}

fn resolve_excluded_session(
    store: &Store,
    exclude_session: Option<&str>,
    invocation_nonce: Option<&str>,
) -> Option<String> {
    if let Some(id) = exclude_session.map(str::trim).filter(|id| !id.is_empty()) {
        return Some(id.to_string());
    }
    if invocation_nonce.is_some() {
        return crate::mcp::resolve_invocation_nonce(store, invocation_nonce);
    }
    None
}

pub(crate) fn run_search_args(args: &SearchArgs) -> Result<()> {
    match args.resolve_mode()? {
        SearchMode::FileHistory => file_history_cli::run_file_history(args),
        SearchMode::ToolCalls => tool_calls_cli::run_tool_calls(args),
        SearchMode::MessageAggregate => aggregate_cli::run_aggregate(args),
        SearchMode::Messages => {
            let match_mode = args.effective_match_mode(crate::db::search::MatchMode::Keywords);
            let query =
                args.query
                    .as_deref()
                    .filter(|q| !q.trim().is_empty())
                    .map(|q| {
                        if match_mode == crate::db::search::MatchMode::Regex { q } else { q.trim() }
                    })
                    .ok_or_else(|| anyhow::anyhow!("query is required for message search"))?;
            run_message_search(args, query)
        }
        SearchMode::Sessions => {
            let match_mode = args.effective_match_mode(crate::db::search::MatchMode::Keywords);
            let query =
                args.query
                    .as_deref()
                    .filter(|q| !q.trim().is_empty())
                    .map(|q| {
                        if match_mode == crate::db::search::MatchMode::Regex { q } else { q.trim() }
                    })
                    .ok_or_else(|| anyhow::anyhow!("query is required for session search"))?;
            run_search(args, query)
        }
    }
}

fn run_message_search(args: &SearchArgs, query: &str) -> Result<()> {
    let store = Store::open_for_read()?;
    let session_ids = expand_session_ids(&args.session_id)?;
    let single_session = if session_ids.len() == 1 { Some(session_ids[0].as_str()) } else { None };
    let multi_sessions = if session_ids.len() > 1 { Some(session_ids.clone()) } else { None };
    let limit = usize::try_from(args.limit.unwrap_or(10)).unwrap_or(10);
    let time_range = parse_time_range(args.time.as_deref())?;
    let time_bounds = TimeBounds::parse(args.since.as_deref(), args.until.as_deref())?;
    let scope = if !session_ids.is_empty() && args.project.is_none() {
        crate::project_scope::ProjectScope::Global
    } else {
        store.resolve_scope(args.project.as_deref())?.announce()
    };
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
        match_mode: args.effective_match_mode(crate::db::search::MatchMode::Keywords),
        session_ids: multi_sessions,
        or_queries: args.or_query.clone(),
        per_session_limit: args.per_session_limit,
        around: args.around.unwrap_or(0),
        excluded_session_id,
        ..SearchFilters::new(scope)
    };
    let local_only = args.local_only || filters.has_advanced_filters();

    let mut team_only = false;
    if let Some(id) = single_session
        && store.get_session_by_id(id)?.is_none()
    {
        anyhow::ensure!(
            !local_only && crate::team_federation::is_installed(),
            "session not found: {id}"
        );
        team_only = true;
    }

    let mut matches = if team_only {
        Vec::new()
    } else {
        SearchEngine::new(&store.conn).search_messages(query, &filters, single_session, limit)?
    };

    if !local_only {
        let team = crate::team_federation::search_messages(
            query,
            single_session,
            u32::try_from(limit).unwrap_or(u32::MAX),
        );
        team.emit_notice();
        let team_hits = crate::team_federation::filter_hits_for_scope(&filters.scope, team.hits);
        for hit in team_hits {
            if filters.excluded_session_id.as_deref() == Some(hit.session_id.as_str()) {
                continue;
            }
            if matches.len() >= limit {
                break;
            }
            let session = hit.to_session();
            matches.push(MessageHit {
                session_id: hit.session_id.clone(),
                source_session_id: session.source_id.clone(),
                source: hit.source.clone(),
                project: session.directory.clone(),
                title: session.title.clone(),
                seq: hit.message_seq.unwrap_or(0),
                role: hit.role.clone().unwrap_or_else(|| "assistant".to_string()),
                timestamp: None,
                excerpt: hit.excerpt.clone().unwrap_or_default(),
                locations: session.locations,
                alternative_versions: 0,
                context_before: Vec::new(),
                context_after: Vec::new(),
            });
        }
    }
    if team_only && matches.is_empty() {
        anyhow::bail!("session not found: {}", single_session.unwrap_or_default());
    }

    match args.format {
        SearchFormat::Json => println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "protocol_version": crate::PROTOCOL_VERSION,
                "matches": matches,
            }))?
        ),
        SearchFormat::Text => {
            for hit in &matches {
                println!(
                    "{} #{} [{}] {}\n  {}",
                    hit.session_id, hit.seq, hit.role, hit.title, hit.excerpt
                );
                for neighbor in &hit.context_before {
                    println!(
                        "  before #{} [{}]: {}",
                        neighbor.seq, neighbor.role, neighbor.excerpt
                    );
                }
                for neighbor in &hit.context_after {
                    println!(
                        "  after  #{} [{}]: {}",
                        neighbor.seq, neighbor.role, neighbor.excerpt
                    );
                }
                println!("  host: {}", crate::host::label(&hit.locations));
                if hit.alternative_versions > 0 {
                    println!("  alternative versions: {}", hit.alternative_versions);
                }
            }
            if matches.is_empty() {
                println!("No matching messages.");
            }
        }
    }
    Ok(())
}

fn run_search(args: &SearchArgs, query: &str) -> Result<()> {
    let session_ids = expand_session_ids(&args.session_id)?;
    let match_mode = args.effective_match_mode(crate::db::search::MatchMode::Keywords);
    let has_extra_session_filters = !session_ids.is_empty()
        || !args.exclude.is_empty()
        || !args.or_query.is_empty()
        || args.thread_role.is_some()
        || match_mode != crate::db::search::MatchMode::Keywords
        || args.exclude_session.is_some()
        || args.invocation_nonce.is_some();

    if matches!(args.format, SearchFormat::Json) && !has_extra_session_filters {
        return session::run_session_list(&session::SessionListArgs {
            query: Some(query.to_string()),
            source: args.source.clone(),
            time: args.time.clone(),
            since: args.since.clone(),
            until: args.until.clone(),
            project: args.project.clone(),
            thread_role: args.thread_role,
            limit: usize::try_from(args.limit.unwrap_or(20)).unwrap_or(20),
            offset: 0,
            all: false,
            sync: false,
            local_only: args.local_only,
            sort: Some(SessionSort::Relevance),
            format: SessionListFormat::Json,
        });
    }

    let time_range = parse_time_range(args.time.as_deref())?;
    let time_bounds = TimeBounds::parse(args.since.as_deref(), args.until.as_deref())?;
    let limit = usize::try_from(args.limit.unwrap_or(20)).unwrap_or(20);
    let store = Store::open_for_read()?;
    let engine = SearchEngine::new(&store.conn);
    let sources = adapters::source_labels();
    let resolved_source = resolve_source_filter(args.source.as_deref(), &sources)?;
    let scope = if !session_ids.is_empty() && args.project.is_none() {
        crate::project_scope::ProjectScope::Global
    } else {
        store.resolve_scope(args.project.as_deref())?.announce()
    };
    let excluded_session_id = resolve_excluded_session(
        &store,
        args.exclude_session.as_deref(),
        args.invocation_nonce.as_deref(),
    );

    let filters = SearchFilters {
        sources: resolved_source,
        time_range,
        time_bounds,
        thread_role: args.thread_role,
        exclude: args.exclude.clone(),
        match_mode: args.effective_match_mode(crate::db::search::MatchMode::Keywords),
        session_ids: (!session_ids.is_empty()).then_some(session_ids),
        or_queries: args.or_query.clone(),
        excluded_session_id,
        ..SearchFilters::new(scope)
    };
    let local_only = args.local_only || filters.has_advanced_filters();

    let mut results = engine.search(query, &filters, limit)?;
    if !local_only {
        let repo_hint =
            crate::team_federation::scope_repo_remote(&filters.scope).map(str::to_string);
        let team = crate::team_federation::search_sessions(
            query,
            args.source.as_deref(),
            repo_hint.as_deref(),
            u32::try_from(limit).unwrap_or(u32::MAX),
        );
        team.emit_notice();
        let mut team_hits =
            crate::team_federation::filter_hits_for_scope(&filters.scope, team.hits);
        if let Some(excluded) = filters.excluded_session_id.as_deref() {
            team_hits.retain(|hit| hit.session_id != excluded);
        }
        let local_ids: Vec<&str> =
            results.iter().map(|result| result.session.id.as_str()).collect();
        let unseen = crate::team_federation::merge_unseen(&local_ids, team_hits);
        if !unseen.is_empty() {
            let team_results = unseen
                .iter()
                .map(|hit| SearchResult { session: hit.to_session(), snippet: hit.excerpt.clone() })
                .collect();
            results = crate::team_federation::interleave(results, team_results);
            results.truncate(limit);
        }
    }

    if matches!(args.format, SearchFormat::Json) {
        return session::print_search_results_json(
            &store,
            &results,
            &sources,
            args,
            &filters.scope,
            limit,
        );
    }

    if results.is_empty() {
        println!("No results found.");
        return Ok(());
    }

    for (i, result) in results.iter().enumerate() {
        let s = &result.session;
        let age = utils::format_age(s.started_at);
        let dir = s.directory.as_deref().unwrap_or("-");
        let source_label = sources
            .iter()
            .find(|(id, _)| id == &s.source)
            .map_or(s.source.as_str(), |(_, l)| l.as_str());
        println!("{:>2}. [{source_label}] {age:>5}  {}", i + 1, s.title);
        if let Some(snippet) = &result.snippet {
            let short: String = snippet.chars().take(120).collect();
            println!("    {short}");
        }
        println!("    dir: {dir}");
        println!("    host: {}", crate::host::label(&s.locations));
        if s.alternative_versions > 0 {
            println!("    alternative versions: {}", s.alternative_versions);
        }
        println!();
    }

    Ok(())
}

pub(crate) fn resolve_source_filter(
    source_filter: Option<&str>,
    sources: &[(String, String)],
) -> Result<Option<Vec<String>>> {
    source_filter
        .map(|source| {
            let mut resolved = Vec::new();
            for value in source.split(',') {
                let id = resolve_source_id(value.trim(), sources)?;
                if !resolved.contains(&id) {
                    resolved.push(id);
                }
            }
            Ok(resolved)
        })
        .transpose()
}

pub(crate) fn resolve_source_id(source: &str, sources: &[(String, String)]) -> Result<String> {
    let lower = source.to_lowercase();
    sources
        .iter()
        .find(|(id, label)| id == &lower || label.to_lowercase() == lower)
        .map(|(id, _)| id.clone())
        .ok_or_else(|| anyhow::anyhow!("unknown source: {source}"))
}

pub(crate) fn parse_time_range_arg(value: &str) -> std::result::Result<String, String> {
    parse_time_range(Some(value)).map(|_| value.to_owned()).map_err(|error| error.to_string())
}

pub(crate) fn parse_time_range(time_filter: Option<&str>) -> Result<TimeRange> {
    let Some(value) = time_filter else {
        return Ok(TimeRange::All);
    };
    match value.to_lowercase().as_str() {
        "today" => Ok(TimeRange::Today),
        "7d" | "week" => Ok(TimeRange::Week),
        "30d" | "month" => Ok(TimeRange::Month),
        "all" => Ok(TimeRange::All),
        _ => anyhow::bail!(
            "unknown time range: {value}; expected today, 7d, week, 30d, month, or all"
        ),
    }
}
