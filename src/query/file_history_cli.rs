use anyhow::Result;

use crate::adapters;
use crate::cli::search_args::SearchArgs;
use crate::db::search::{
    AggregateGroupBy, FileHistoryQuery, SearchEngine, SessionEventQuery, TimeBounds,
};
use crate::db::store::Store;

use super::{SearchFormat, parse_time_range, resolve_source_filter};

const DEFAULT_KINDS: [&str; 2] = ["file_write", "file_read"];

pub(super) fn run_file_history(args: &SearchArgs) -> Result<()> {
    let path = args
        .file
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| anyhow::anyhow!("--file path cannot be empty"))?;
    let group_by_session = match args.group_by {
        None => false,
        Some(AggregateGroupBy::Session) => true,
        Some(other) => {
            anyhow::bail!("--file supports only --group-by session (got {})", other.as_str())
        }
    };
    if group_by_session && args.cursor.is_some() {
        anyhow::bail!("--cursor cannot be combined with --group-by session");
    }
    let time_range = parse_time_range(args.time.as_deref())?;
    let mut time_bounds = TimeBounds::parse(args.since.as_deref(), args.until.as_deref())?;
    if time_bounds.is_empty()
        && let Some(since_ms) = time_range.millis_ago()
    {
        time_bounds.since_ms = Some(since_ms);
    }

    let store = Store::open_for_read()?;
    let sources = resolve_source_filter(args.source.as_deref(), &adapters::source_labels())?;
    let limit = usize::try_from(args.limit.unwrap_or(20)).unwrap_or(20);
    let engine = SearchEngine::new(&store.conn);

    if let Some(target_project) = args.target_project.as_deref() {
        let target = engine.resolve_file_history_target(target_project, path)?;
        let query = FileHistoryQuery {
            target,
            sources,
            kind: args.kind.as_deref().map(str::trim).filter(|k| !k.is_empty()).map(str::to_string),
            include_command_candidates: args.include_command_candidates,
            time_bounds,
            time_spec: crate::db::search::FileHistoryTimeSpec::from_raw(
                args.since.as_deref().or(args.time.as_deref()),
                args.until.as_deref(),
            ),
        };
        if group_by_session {
            let summary = engine.file_history_sessions(&query, limit)?;
            return emit_grouped_output(args.format, Some(&query.target), &summary);
        }
        let page = engine.file_history_page(&query, limit, args.cursor.as_deref())?;
        return emit_target_events_output(args.format, &query.target, &page);
    }

    let scope = store.resolve_scope(args.project.as_deref())?.announce();
    let kinds: Vec<String> = match args.kind.as_deref().map(str::trim).filter(|k| !k.is_empty()) {
        Some(kind) => vec![kind.to_string()],
        None => DEFAULT_KINDS.iter().map(|kind| (*kind).to_string()).collect(),
    };
    let query = SessionEventQuery {
        kinds: Some(kinds.as_slice()),
        target: path,
        sources: sources.as_deref(),
        scope: &scope,
        time_bounds,
        limit,
    };
    if group_by_session {
        let summary = engine.list_session_events_grouped(&query)?;
        return emit_grouped_output(args.format, None, &summary);
    }
    let hits = engine.list_session_events(&query)?;
    match args.format {
        SearchFormat::Json => {
            let events: Vec<_> = hits
                .into_iter()
                .map(|hit| {
                    serde_json::json!({
                        "session_id": hit.session.id,
                        "source": hit.session.source,
                        "project": hit.session.directory,
                        "title": hit.session.title,
                        "kind": hit.kind,
                        "name": hit.name,
                        "target": hit.target,
                        "event_seq": hit.event_seq,
                        "summary": hit.summary,
                        "timestamp": hit.timestamp,
                        "visibility": hit.visibility,
                        "is_meta": hit.is_meta,
                    })
                })
                .collect();
            println!(
                "{}",
                serde_json::to_string_pretty(&serde_json::json!({
                    "protocol_version": crate::PROTOCOL_VERSION,
                    "events": events,
                }))?
            );
        }
        SearchFormat::Text => {
            if hits.is_empty() {
                println!("No matching file events.");
                return Ok(());
            }
            for hit in &hits {
                println!(
                    "{} #{} [{}] {} {}",
                    hit.session.id,
                    hit.event_seq,
                    hit.kind,
                    hit.target.as_deref().unwrap_or("-"),
                    hit.session.title
                );
            }
        }
    }
    Ok(())
}

fn emit_target_events_output(
    format: SearchFormat,
    target: &crate::db::search::FileHistoryTarget,
    page: &crate::db::search::FileHistoryPage,
) -> Result<()> {
    match format {
        SearchFormat::Json => {
            let events: Vec<_> = page
                .events
                .iter()
                .map(|row| {
                    serde_json::json!({
                        "session_id": row.hit.session.id,
                        "source": row.hit.session.source,
                        "project": row.hit.session.directory,
                        "title": row.hit.session.title,
                        "kind": row.hit.kind,
                        "name": row.hit.name,
                        "target": row.hit.target,
                        "event_seq": row.hit.event_seq,
                        "summary": row.hit.summary,
                        "timestamp": row.hit.timestamp,
                        "evidence": row.evidence,
                    })
                })
                .collect();
            println!(
                "{}",
                serde_json::to_string_pretty(&serde_json::json!({
                    "protocol_version": crate::PROTOCOL_VERSION,
                    "target_file": target,
                    "events": events,
                    "has_more": page.next_cursor.is_some(),
                    "next_cursor": page.next_cursor,
                    "coverage": page.coverage,
                }))?
            );
        }
        SearchFormat::Text => {
            if page.events.is_empty() {
                println!("No matching file evidence.");
                return Ok(());
            }
            for row in &page.events {
                println!(
                    "{} #{} [{}] {} ({})",
                    row.hit.session.id,
                    row.hit.event_seq,
                    row.hit.kind,
                    row.hit.target.as_deref().unwrap_or("-"),
                    row.hit.session.title
                );
                println!("  event_ref: {}", row.evidence.event_ref);
            }
            if let Some(cursor) = &page.next_cursor {
                eprintln!("Continue with --cursor '{}'.", cursor.replace('\'', "'\\''"));
            }
        }
    }
    Ok(())
}

fn emit_grouped_output(
    format: SearchFormat,
    target: Option<&crate::db::search::FileHistoryTarget>,
    summary: &crate::db::search::FileHistorySessionSummary,
) -> Result<()> {
    match format {
        SearchFormat::Json => println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "protocol_version": crate::PROTOCOL_VERSION,
                "index_scope": "local_only",
                "target_file": target,
                "total_events": summary.total_events,
                "total_writes": summary.total_writes,
                "total_reads": summary.total_reads,
                "total_sessions": summary.total_sessions,
                "sessions": summary.sessions,
                "coverage": summary.coverage,
            }))?
        ),
        SearchFormat::Text => {
            println!(
                "Events: {} (writes: {}, reads: {}) across {} sessions",
                summary.total_events,
                summary.total_writes,
                summary.total_reads,
                summary.total_sessions
            );
            for item in &summary.sessions {
                println!(
                    "  {} [{}] writes={} reads={} cmds={} {}",
                    item.session_id,
                    item.source,
                    item.writes,
                    item.reads,
                    item.commands,
                    item.title
                );
            }
        }
    }
    Ok(())
}
