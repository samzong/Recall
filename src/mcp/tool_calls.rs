use super::*;
use crate::db::search::{
    ToolCallGroupBy, ToolCallHit, ToolCallKindFilter, ToolCallSearchQuery, ToolCallSessionBucket,
    ToolCallStatusFilter, ToolCallToolBucket,
};

const TOOL_CALLS_EVENTS_DEFAULT: u32 = 10;
const TOOL_CALLS_AROUND_DEFAULT: u32 = 5;
const TOOL_CALLS_GROUPED_DEFAULT: u32 = 20;
const TOOL_CALLS_LIMIT_MAX: u32 = 50;

#[derive(Debug, Default, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct SearchToolCallsArgs {
    #[serde(default, deserialize_with = "deserialize_opt_string")]
    #[schemars(
        description = "Outcome filter: error, success, cancelled, or any (default). Use status=error for failures."
    )]
    pub(super) status: Option<String>,
    #[serde(default, deserialize_with = "deserialize_opt_csv_list")]
    #[schemars(
        with = "Option<String>",
        description = "Optional comma-separated tool names to match (case-insensitive), such as bash,exec_command."
    )]
    pub(super) tool: Option<Vec<String>>,
    #[serde(default, deserialize_with = "deserialize_opt_string")]
    #[schemars(description = "Optional invocation kind filter: tool_call or command.")]
    pub(super) kind: Option<String>,
    #[serde(default, deserialize_with = "deserialize_opt_string")]
    #[schemars(
        description = "Optional query matched against tool name and target, plus output/error payload when status=error or session_id/session_ids is set."
    )]
    pub(super) query: Option<String>,
    #[serde(default, rename = "match", deserialize_with = "deserialize_opt_string")]
    #[schemars(description = "Match mode when query is set: literal (default) or regex.")]
    pub(super) r#match: Option<String>,
    #[serde(default, deserialize_with = "deserialize_opt_string")]
    #[schemars(
        description = "Optional absolute indexed directory path, or a repo name/owner-repo slug/remote URL derived from git identity."
    )]
    pub(super) project: Option<String>,
    #[serde(default, deserialize_with = "deserialize_opt_source")]
    #[schemars(
        description = "Filter by comma-separated source ids or labels, such as claude-code,CUR."
    )]
    pub(super) source: Option<String>,
    #[serde(default, deserialize_with = "deserialize_opt_string")]
    #[schemars(
        description = "Inclusive lower event-time bound: today, <N>h, <N>d, week, month, YYYY-MM-DD, or RFC3339."
    )]
    pub(super) since: Option<String>,
    #[serde(default, deserialize_with = "deserialize_opt_string")]
    #[schemars(
        description = "Exclusive upper event-time bound: today, <N>h, <N>d, week, month, YYYY-MM-DD, or RFC3339."
    )]
    pub(super) until: Option<String>,
    #[serde(default, deserialize_with = "deserialize_opt_string")]
    #[schemars(
        description = "Optional Recall session_id to search within one session. Mutually exclusive with session_ids."
    )]
    pub(super) session_id: Option<String>,
    #[serde(default, deserialize_with = "deserialize_opt_csv_list")]
    #[schemars(
        with = "Option<String>",
        description = "Optional comma-separated Recall session_ids. Mutually exclusive with session_id."
    )]
    pub(super) session_ids: Option<Vec<String>>,
    #[serde(default, deserialize_with = "deserialize_opt_string")]
    #[schemars(description = "Filter by topology thread role: primary, subagent, or unknown.")]
    pub(super) thread_role: Option<String>,
    #[serde(default, deserialize_with = "deserialize_opt_string")]
    #[schemars(
        description = "Grouping mode: events (default), tool (counts per tool), or session (counts per session)."
    )]
    pub(super) group_by: Option<String>,
    #[serde(default, deserialize_with = "deserialize_opt_u32")]
    #[schemars(
        range(min = 0, max = 2),
        description = "Include 1 or 2 neighboring messages before and after message_seq when group_by=events (defaults to 0)."
    )]
    pub(super) around: Option<u32>,
    #[serde(default, deserialize_with = "deserialize_opt_u32")]
    #[schemars(
        range(min = 1, max = 50),
        description = "Maximum hits or buckets to return (capped at 50; defaults to 10 for events, 5 when around>0, or 20 when grouped)."
    )]
    pub(super) limit: Option<u32>,
    #[serde(default, deserialize_with = "deserialize_opt_string")]
    #[schemars(
        description = "Optional unique literal copied into this tool call so Recall can verify and exclude the invoking session."
    )]
    pub(super) invocation_nonce: Option<String>,
}

#[derive(Serialize)]
struct ToolCallResponse<'a> {
    index_scope: &'static str,
    status: &'static str,
    group_by: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    search_scope: Option<&'static str>,
    scan_complete: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    context_trimmed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    total_calls: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    total_sessions: Option<u64>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    buckets_truncated: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    calls_truncated: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    calls: Option<Vec<ToolCallHit>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tool_buckets: Option<Vec<ToolCallToolBucket>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    session_buckets: Option<Vec<ToolCallSessionBucket>>,
    current_session: &'a CurrentSession,
    current_session_excluded: bool,
}

pub(super) fn search_tool_calls_ready(
    index: &IndexState,
    args: &SearchToolCallsArgs,
    context: &CurrentSessionContext,
) -> std::result::Result<Value, String> {
    let store = match index {
        IndexState::Ready(store) => store,
        IndexState::Unavailable { message, .. } => return Err(message.clone()),
    };
    if args.session_id.is_some() && args.session_ids.is_some() {
        return Err("session_id and session_ids cannot be combined".to_string());
    }
    let status = args
        .status
        .as_deref()
        .map(ToolCallStatusFilter::parse_str)
        .transpose()
        .map_err(|e| e.to_string())?
        .unwrap_or_default();
    let kind = args
        .kind
        .as_deref()
        .map(ToolCallKindFilter::parse_str)
        .transpose()
        .map_err(|e| e.to_string())?;
    let group_by = args
        .group_by
        .as_deref()
        .map(ToolCallGroupBy::parse_str)
        .transpose()
        .map_err(|e| e.to_string())?
        .unwrap_or_default();
    let match_mode = args
        .r#match
        .as_deref()
        .map(MatchMode::parse_str)
        .transpose()
        .map_err(|e| e.to_string())?
        .unwrap_or(MatchMode::Literal);
    if !matches!(match_mode, MatchMode::Literal | MatchMode::Regex) {
        return Err("search_tool_calls supports only match=literal or match=regex".to_string());
    }
    let query_text =
        args.query.as_deref().filter(|q| !q.trim().is_empty()).map(|q| {
            if match_mode == MatchMode::Regex { q.to_string() } else { q.trim().to_string() }
        });
    if query_text.is_none() && args.r#match.is_some() {
        return Err("match requires query".to_string());
    }
    let around = args.around.unwrap_or(0);
    if around > MAX_AROUND_NEIGHBORS {
        return Err(format!("around must be between 0 and {MAX_AROUND_NEIGHBORS}"));
    }
    if around > 0 && group_by != ToolCallGroupBy::Events {
        return Err("around is only supported when group_by=events".to_string());
    }
    let time_bounds = TimeBounds::parse(args.since.as_deref(), args.until.as_deref())
        .map_err(|e| e.to_string())?;
    let thread_role = args
        .thread_role
        .as_deref()
        .map(parse_thread_role_str)
        .transpose()
        .map_err(|e| e.to_string())?;

    let session_ids = if let Some(id) = args.session_id.as_deref() {
        if store.get_session_by_id(id).map_err(|e| e.to_string())?.is_none() {
            return Err(format!("{SESSION_NOT_FOUND} {id}"));
        }
        Some(vec![id.to_string()])
    } else {
        args.session_ids.clone()
    };

    let explicit_sessions = session_ids.as_ref().is_some_and(|ids| !ids.is_empty());
    let current = context.resolve(store, args.invocation_nonce.as_deref());
    let (scope, sources) = resolve_filters(store, args.project.as_deref(), args.source.as_deref())?;
    let default_limit = match (group_by, around) {
        (ToolCallGroupBy::Events, a) if a > 0 => TOOL_CALLS_AROUND_DEFAULT,
        (ToolCallGroupBy::Events, _) => TOOL_CALLS_EVENTS_DEFAULT,
        _ => TOOL_CALLS_GROUPED_DEFAULT,
    };
    let limit = clamp_limit(args.limit, default_limit, TOOL_CALLS_LIMIT_MAX);
    let excluded_session_id = if explicit_sessions { None } else { current.session_id.clone() };
    let excluded = excluded_session_id.is_some();

    let result = SearchEngine::new(&store.conn)
        .search_tool_calls(&ToolCallSearchQuery {
            status,
            tools: args.tool.clone().unwrap_or_default(),
            kind,
            query: query_text,
            match_mode,
            sources,
            scope,
            time_range: TimeRange::All,
            time_bounds,
            session_ids,
            thread_role,
            excluded_session_id,
            group_by,
            around,
            limit,
        })
        .map_err(|e| e.to_string())?;

    let mut calls = result.calls;
    for hit in &mut calls {
        hit.title = sanitize_lossy_text(&hit.title);
        hit.tool = sanitize_lossy_text(&hit.tool);
        if let Some(target) = hit.target.as_mut() {
            *target = sanitize_lossy_text(target);
        }
        if let Some(excerpt) = hit.error_excerpt.as_mut() {
            *excerpt = sanitize_lossy_text(excerpt);
        }
        for neighbor in hit.context_before.iter_mut().chain(hit.context_after.iter_mut()) {
            neighbor.excerpt = sanitize_lossy_text(&neighbor.excerpt);
        }
    }
    let mut tool_buckets = result.tool_buckets;
    for bucket in &mut tool_buckets {
        bucket.tool = sanitize_lossy_text(&bucket.tool);
    }
    let mut session_buckets = result.session_buckets;
    for bucket in &mut session_buckets {
        bucket.title = sanitize_lossy_text(&bucket.title);
    }

    let mut payload = ToolCallResponse {
        index_scope: result.index_scope,
        status: result.status,
        group_by: result.group_by,
        search_scope: result.search_scope,
        scan_complete: result.scan_complete,
        context_trimmed: false,
        total_calls: result.total_calls,
        total_sessions: result.total_sessions,
        buckets_truncated: result.buckets_truncated,
        calls_truncated: false,
        calls: (group_by == ToolCallGroupBy::Events).then_some(calls),
        tool_buckets: (group_by == ToolCallGroupBy::Tool).then_some(tool_buckets),
        session_buckets: (group_by == ToolCallGroupBy::Session).then_some(session_buckets),
        current_session: &current,
        current_session_excluded: excluded,
    };

    let budget = inline_page_budget(args.limit, default_limit, TOOL_CALLS_LIMIT_MAX);
    fit_tool_calls_payload(&mut payload, budget)?;
    serde_json::to_value(&payload).map_err(|e| e.to_string())
}

fn fit_tool_calls_payload(payload: &mut ToolCallResponse<'_>, budget: usize) -> Result<(), String> {
    if enforce_inline_budget(payload, budget).is_ok() {
        return Ok(());
    }
    if let Some(calls) = payload.calls.as_mut()
        && calls.iter().any(|hit| !hit.context_before.is_empty() || !hit.context_after.is_empty())
    {
        payload.context_trimmed = true;
        for hit in calls.iter_mut() {
            for neighbor in hit.context_before.iter_mut().chain(hit.context_after.iter_mut()) {
                neighbor.excerpt = truncate_json_bytes(&neighbor.excerpt, 80);
            }
        }
        if enforce_inline_budget(payload, budget).is_ok() {
            return Ok(());
        }
        if let Some(calls) = payload.calls.as_mut() {
            for hit in calls.iter_mut() {
                hit.context_before.clear();
                hit.context_after.clear();
            }
        }
        if enforce_inline_budget(payload, budget).is_ok() {
            return Ok(());
        }
    }
    if let Some(calls) = payload.calls.as_mut() {
        for hit in calls.iter_mut() {
            hit.title = truncate_json_bytes(&hit.title, 96);
            hit.tool = truncate_json_bytes(&hit.tool, 96);
            if let Some(target) = hit.target.as_mut() {
                *target = truncate_json_bytes(target, 120);
            }
            if let Some(excerpt) = hit.error_excerpt.as_mut() {
                *excerpt = if hit.status.as_deref() == Some("error") {
                    truncate_json_bytes_head_tail(excerpt, 160)
                } else {
                    truncate_json_bytes(excerpt, 160)
                };
            }
        }
    }
    if let Some(buckets) = payload.session_buckets.as_mut() {
        for bucket in buckets.iter_mut() {
            bucket.title = truncate_json_bytes(&bucket.title, 96);
        }
    }
    if let Some(buckets) = payload.tool_buckets.as_mut() {
        for bucket in buckets.iter_mut() {
            bucket.tool = truncate_json_bytes(&bucket.tool, 96);
        }
    }
    while payload.calls.as_ref().is_some_and(|items| items.len() > 1)
        && enforce_inline_budget(payload, budget).is_err()
    {
        if let Some(items) = payload.calls.as_mut() {
            items.pop();
        }
        payload.calls_truncated = true;
    }
    while payload.session_buckets.as_ref().is_some_and(|items| items.len() > 1)
        && enforce_inline_budget(payload, budget).is_err()
    {
        if let Some(items) = payload.session_buckets.as_mut() {
            items.pop();
        }
        payload.buckets_truncated = true;
    }
    while payload.tool_buckets.as_ref().is_some_and(|items| items.len() > 1)
        && enforce_inline_budget(payload, budget).is_err()
    {
        if let Some(items) = payload.tool_buckets.as_mut() {
            items.pop();
        }
        payload.buckets_truncated = true;
    }
    enforce_inline_budget(payload, budget)
}
