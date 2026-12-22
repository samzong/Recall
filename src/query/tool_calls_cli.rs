use anyhow::Result;

use crate::adapters;
use crate::cli::search_args::SearchArgs;
use crate::db::search::{
    MatchMode, SearchEngine, TimeBounds, ToolCallGroupBy, ToolCallKindFilter, ToolCallSearchQuery,
};
use crate::db::store::Store;

use super::{
    SearchFormat, expand_session_ids, parse_time_range, resolve_excluded_session,
    resolve_source_filter,
};

pub(super) fn run_tool_calls(args: &SearchArgs) -> Result<()> {
    let status = args.effective_tool_call_status();
    let group_by = match args.group_by {
        Some(dim) => dim.to_tool_calls()?,
        None => ToolCallGroupBy::Events,
    };
    let kind = args.kind.as_deref().map(ToolCallKindFilter::parse_str).transpose()?;
    let match_mode = args.effective_match_mode(MatchMode::Literal);
    let query =
        args.query.as_deref().filter(|q| !q.trim().is_empty()).map(|q| {
            if match_mode == MatchMode::Regex { q.to_string() } else { q.trim().to_string() }
        });
    let tools: Vec<String> = args.tool.as_deref().map_or_default(|raw| {
        raw.split(',').map(str::trim).filter(|item| !item.is_empty()).map(str::to_string).collect()
    });

    let store = Store::open_for_read()?;
    let session_ids = expand_session_ids(&args.session_id)?;
    if session_ids.len() == 1 {
        let id = &session_ids[0];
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
    let default_limit = match group_by {
        ToolCallGroupBy::Events => 10,
        ToolCallGroupBy::Tool | ToolCallGroupBy::Session => 20,
    };
    let limit =
        usize::try_from(args.limit.unwrap_or(default_limit)).unwrap_or(default_limit as usize);

    let result = SearchEngine::new(&store.conn).search_tool_calls(&ToolCallSearchQuery {
        status,
        tools,
        kind,
        query,
        match_mode,
        sources: resolve_source_filter(args.source.as_deref(), &adapters::source_labels())?,
        scope,
        time_range,
        time_bounds,
        session_ids: (!session_ids.is_empty()).then_some(session_ids),
        thread_role: args.thread_role,
        excluded_session_id,
        group_by,
        around: args.around.unwrap_or(0),
        limit,
    })?;

    match args.format {
        SearchFormat::Json => {
            let mut value = serde_json::to_value(&result)?;
            value["protocol_version"] = crate::PROTOCOL_VERSION.into();
            println!("{}", serde_json::to_string_pretty(&value)?);
        }
        SearchFormat::Text => match group_by {
            ToolCallGroupBy::Events => {
                if result.calls.is_empty() {
                    println!("No matching tool calls.");
                    return Ok(());
                }
                for hit in &result.calls {
                    let status_label = hit.status.as_deref().unwrap_or("unknown");
                    let target = hit.target.as_deref().unwrap_or("");
                    let next = match &hit.next_same_tool {
                        Some(next) => format!(
                            " next={}#{}",
                            next.status.as_deref().unwrap_or("unknown"),
                            next.event_seq
                        ),
                        None => String::new(),
                    };
                    let seq_note = match hit.message_seq {
                        Some(seq) => format!(" msg#{seq}"),
                        None => String::new(),
                    };
                    println!(
                        "[{}] {} ({}) {} [{}]{}{}  {}",
                        hit.source,
                        hit.tool,
                        hit.kind,
                        status_label,
                        hit.session_id,
                        seq_note,
                        next,
                        target
                    );
                    if let Some(excerpt) = hit.error_excerpt.as_deref() {
                        println!("  {}", excerpt.replace('\n', " "));
                    }
                    for neighbor in &hit.context_before {
                        println!(
                            "  before[{}][{}]: {}",
                            neighbor.seq, neighbor.role, neighbor.excerpt
                        );
                    }
                    for neighbor in &hit.context_after {
                        println!(
                            "  after[{}][{}]: {}",
                            neighbor.seq, neighbor.role, neighbor.excerpt
                        );
                    }
                }
                if !result.scan_complete {
                    println!("  ... (scan budget reached; narrow with --project/--source/--since)");
                }
            }
            ToolCallGroupBy::Tool => {
                println!(
                    "Tool calls: {} | Sessions: {} (status: {}, scope: {})",
                    result.total_calls.unwrap_or(0),
                    result.total_sessions.unwrap_or(0),
                    result.status,
                    result.index_scope
                );
                for bucket in &result.tool_buckets {
                    println!(
                        "  {}  calls={}  sessions={}  top=[{}]",
                        bucket.tool,
                        bucket.count,
                        bucket.sessions,
                        bucket.top_session_ids.join(", ")
                    );
                }
                if result.buckets_truncated {
                    println!("  ... (truncated to limit {limit})");
                }
            }
            ToolCallGroupBy::Session => {
                println!(
                    "Tool calls: {} | Sessions: {} (status: {}, scope: {})",
                    result.total_calls.unwrap_or(0),
                    result.total_sessions.unwrap_or(0),
                    result.status,
                    result.index_scope
                );
                for bucket in &result.session_buckets {
                    println!(
                        "  [{}] {}  calls={}  {}",
                        bucket.source, bucket.session_id, bucket.count, bucket.title
                    );
                }
                if result.buckets_truncated {
                    println!("  ... (truncated to limit {limit})");
                }
            }
        },
    }
    Ok(())
}
