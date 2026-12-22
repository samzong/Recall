use anyhow::Result;

use crate::adapters;
use crate::db::search::{MessageHit, SearchEngine, SearchFilters, TimeRange};
use crate::db::store::Store;
use crate::session::{self, SessionListFormat, SessionSort};
use crate::types::SearchResult;
use crate::utils;

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub(crate) enum SearchFormat {
    Text,
    Json,
}

pub(crate) fn run_message_search(
    query: &str,
    source: Option<&str>,
    time: Option<&str>,
    project: Option<&str>,
    session_id: Option<&str>,
    limit: usize,
    format: SearchFormat,
) -> Result<()> {
    let store = Store::open()?;
    let mut team_only = false;
    if let Some(id) = session_id
        && store.get_session_by_id(id)?.is_none()
    {
        anyhow::ensure!(crate::team_federation::is_installed(), "session not found: {id}");
        team_only = true;
    }
    let scope = if session_id.is_some() && project.is_none() {
        crate::project_scope::ProjectScope::Global
    } else {
        store.resolve_scope(project)?.announce()
    };
    let filters = SearchFilters {
        sources: resolve_source_filter(source, &adapters::source_labels())?,
        time_range: parse_time_range(time)?,
        ..SearchFilters::new(scope)
    };
    let mut matches = if team_only {
        Vec::new()
    } else {
        SearchEngine::new(&store.conn).search_messages(query, &filters, session_id, limit)?
    };
    let team = crate::team_federation::search_messages(
        query,
        session_id,
        u32::try_from(limit).unwrap_or(u32::MAX),
    );
    team.emit_notice();
    let team_hits = crate::team_federation::filter_hits_for_scope(&filters.scope, team.hits);
    for hit in team_hits {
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
        });
    }
    if team_only && matches.is_empty() {
        anyhow::bail!("session not found: {}", session_id.unwrap_or_default());
    }
    match format {
        SearchFormat::Json => println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "protocol_version": crate::PROTOCOL_VERSION, "matches": matches,
            }))?
        ),
        SearchFormat::Text => {
            for hit in &matches {
                println!(
                    "{} #{} [{}] {}\n  {}",
                    hit.session_id, hit.seq, hit.role, hit.title, hit.excerpt
                );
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

pub(crate) fn run_search(
    query: &str,
    source_filter: Option<&str>,
    time_filter: Option<&str>,
    project_filter: Option<&str>,
    format: SearchFormat,
) -> Result<()> {
    if matches!(format, SearchFormat::Json) {
        return session::run_session_list(&session::SessionListArgs {
            query: Some(query.into()),
            source: source_filter.map(str::to_string),
            time: time_filter.map(str::to_string),
            project: project_filter.map(str::to_string),
            thread_role: None,
            limit: 20,
            offset: 0,
            all: false,
            sync: false,
            local_only: false,
            sort: Some(SessionSort::Relevance),
            format: SessionListFormat::Json,
        });
    }

    let time_range = parse_time_range(time_filter)?;
    let store = Store::open()?;
    let engine = SearchEngine::new(&store.conn);
    let sources = adapters::source_labels();
    let resolved_source = resolve_source_filter(source_filter, &sources)?;
    let scope = store.resolve_scope(project_filter)?.announce();

    let filters =
        SearchFilters { sources: resolved_source, time_range, ..SearchFilters::new(scope) };

    let mut results = engine.search(query, &filters, 20)?;
    let repo_hint = crate::team_federation::scope_repo_remote(&filters.scope).map(str::to_string);
    let team =
        crate::team_federation::search_sessions(query, source_filter, repo_hint.as_deref(), 20);
    team.emit_notice();
    let team_hits = crate::team_federation::filter_hits_for_scope(&filters.scope, team.hits);
    let local_ids: Vec<&str> = results.iter().map(|result| result.session.id.as_str()).collect();
    let unseen = crate::team_federation::merge_unseen(&local_ids, team_hits);
    if !unseen.is_empty() {
        let team_results = unseen
            .iter()
            .map(|hit| SearchResult { session: hit.to_session(), snippet: hit.excerpt.clone() })
            .collect();
        results = crate::team_federation::interleave(results, team_results);
        results.truncate(20);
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
