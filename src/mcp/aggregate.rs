use super::*;
use crate::db::search::{AggregateBucket, AggregateGroupBy};

const AGGREGATE_LIMIT_DEFAULT: u32 = 20;
const AGGREGATE_LIMIT_MAX: u32 = 50;

#[derive(Debug, Default, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct AggregateMessagesArgs {
    #[serde(default, deserialize_with = "deserialize_opt_string")]
    #[schemars(
        description = "Optional search query. When omitted, aggregates all local messages matching the metadata filters."
    )]
    pub(super) query: Option<String>,
    #[serde(default, deserialize_with = "deserialize_opt_lines_list")]
    #[schemars(
        with = "Option<String>",
        description = "Optional additional OR queries (newline-separated string, max 8). Requires query."
    )]
    pub(super) or_queries: Option<Vec<String>>,
    #[serde(default, rename = "match", deserialize_with = "deserialize_opt_string")]
    #[schemars(
        description = "Match mode when query is provided: all (default AND), keywords (OR), literal, or regex."
    )]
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
    #[schemars(description = "Filter by message speaker role: user or assistant.")]
    pub(super) role: Option<String>,
    #[serde(default, deserialize_with = "deserialize_opt_string")]
    #[schemars(description = "Filter by topology thread role: primary, subagent, or unknown.")]
    pub(super) thread_role: Option<String>,
    #[serde(default, deserialize_with = "deserialize_opt_string")]
    #[schemars(
        description = "Inclusive lower time bound: today, <N>h, <N>d, week, month, YYYY-MM-DD, or RFC3339."
    )]
    pub(super) since: Option<String>,
    #[serde(default, deserialize_with = "deserialize_opt_string")]
    #[schemars(
        description = "Exclusive upper time bound: today, <N>h, <N>d, week, month, YYYY-MM-DD, or RFC3339."
    )]
    pub(super) until: Option<String>,
    #[serde(default, deserialize_with = "deserialize_opt_lines_list")]
    #[schemars(
        with = "Option<String>",
        description = "Exclude messages containing any of these terms (newline-separated string)."
    )]
    pub(super) exclude: Option<Vec<String>>,
    #[serde(default, deserialize_with = "deserialize_opt_string")]
    #[schemars(
        description = "Optional Recall session_id to aggregate within one session. Mutually exclusive with session_ids."
    )]
    pub(super) session_id: Option<String>,
    #[serde(default, deserialize_with = "deserialize_opt_csv_list")]
    #[schemars(
        with = "Option<String>",
        description = "Optional comma-separated Recall session_ids. Mutually exclusive with session_id."
    )]
    pub(super) session_ids: Option<Vec<String>>,
    #[serde(default, deserialize_with = "deserialize_opt_string")]
    #[schemars(
        description = "Optional bucket dimension: project, source, day, week, session, or role."
    )]
    pub(super) group_by: Option<String>,
    #[serde(default, deserialize_with = "deserialize_opt_u32")]
    #[schemars(
        range(min = 1, max = 50),
        description = "Maximum buckets to return when group_by is set. Defaults to 20, capped at 50."
    )]
    pub(super) limit: Option<u32>,
    #[serde(default, deserialize_with = "deserialize_opt_string")]
    #[schemars(
        description = "Optional unique literal copied into this tool call so Recall can verify and exclude the invoking session."
    )]
    pub(super) invocation_nonce: Option<String>,
}

#[derive(Serialize)]
struct AggregateResponse<'a> {
    total_messages: u64,
    total_sessions: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    r#match: Option<&'static str>,
    index_scope: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    group_by: Option<&'static str>,
    buckets: Vec<AggregateBucket>,
    buckets_truncated: bool,
    inferred_timestamp_messages: u64,
    inferred_timestamp_sessions: u64,
    current_session: &'a CurrentSession,
    current_session_excluded: bool,
}

pub(super) fn aggregate_messages_ready(
    index: &IndexState,
    args: &AggregateMessagesArgs,
    context: &CurrentSessionContext,
) -> std::result::Result<Value, String> {
    let store = match index {
        IndexState::Ready(store) => store,
        IndexState::Unavailable { message, .. } => return Err(message.clone()),
    };
    if args.session_id.is_some() && args.session_ids.is_some() {
        return Err("session_id and session_ids cannot be combined".to_string());
    }
    let match_mode = args
        .r#match
        .as_deref()
        .map(MatchMode::parse_str)
        .transpose()
        .map_err(|e| e.to_string())?
        .unwrap_or(MatchMode::All);
    let query = args
        .query
        .as_deref()
        .filter(|q| !q.trim().is_empty())
        .map(|q| if match_mode == MatchMode::Regex { q } else { q.trim() });
    if query.is_none() && args.r#match.is_some() {
        return Err("match requires query".to_string());
    }
    let time_bounds = TimeBounds::parse(args.since.as_deref(), args.until.as_deref())
        .map_err(|e| e.to_string())?;
    let role = args
        .role
        .as_deref()
        .map(MessageRoleFilter::parse_str)
        .transpose()
        .map_err(|e| e.to_string())?;
    let thread_role = args
        .thread_role
        .as_deref()
        .map(parse_thread_role_str)
        .transpose()
        .map_err(|e| e.to_string())?;
    let group_by = args
        .group_by
        .as_deref()
        .map(AggregateGroupBy::parse_str)
        .transpose()
        .map_err(|e| e.to_string())?;
    if let Some(id) = args.session_id.as_deref()
        && store.get_session_by_id(id).map_err(|e| e.to_string())?.is_none()
    {
        return Err(format!("{SESSION_NOT_FOUND} {id}"));
    }

    let explicit_sessions = args.session_id.is_some() || args.session_ids.is_some();
    let current = context.resolve(store, args.invocation_nonce.as_deref());
    let (scope, sources) = resolve_filters(store, args.project.as_deref(), args.source.as_deref())?;
    let filters = SearchFilters {
        sources,
        scope,
        time_range: TimeRange::All,
        time_bounds,
        thread_role,
        role,
        exclude: args.exclude.clone().unwrap_or_default(),
        match_mode,
        session_ids: args.session_ids.clone(),
        or_queries: args.or_queries.clone().unwrap_or_default(),
        per_session_limit: None,
        around: 0,
        excluded_session_id: if explicit_sessions { None } else { current.session_id.clone() },
    };
    let limit = clamp_limit(args.limit, AGGREGATE_LIMIT_DEFAULT, AGGREGATE_LIMIT_MAX);
    let agg = SearchEngine::new(&store.conn)
        .aggregate_messages(query, &filters, args.session_id.as_deref(), group_by, limit)
        .map_err(|e| e.to_string())?;

    let mut payload = AggregateResponse {
        total_messages: agg.total_messages,
        total_sessions: agg.total_sessions,
        r#match: agg.r#match,
        index_scope: agg.index_scope,
        group_by: agg.group_by,
        buckets: agg.buckets,
        buckets_truncated: agg.buckets_truncated,
        inferred_timestamp_messages: agg.inferred_timestamp_messages,
        inferred_timestamp_sessions: agg.inferred_timestamp_sessions,
        current_session: &current,
        current_session_excluded: filters.excluded_session_id.is_some(),
    };
    let budget = inline_page_budget(args.limit, AGGREGATE_LIMIT_DEFAULT, AGGREGATE_LIMIT_MAX);
    if enforce_inline_budget(&payload, budget).is_err() {
        for bucket in &mut payload.buckets {
            if let Some(title) = bucket.title.as_mut() {
                *title = truncate_json_bytes(&sanitize_lossy_text(title), 64);
            }
        }
        while payload.buckets.len() > 1 && enforce_inline_budget(&payload, budget).is_err() {
            payload.buckets.pop();
            payload.buckets_truncated = true;
        }
    }
    enforce_inline_budget(&payload, budget)?;
    serde_json::to_value(&payload).map_err(|e| e.to_string())
}
