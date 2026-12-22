use super::*;

pub(super) const SEARCH_LIMIT_DEFAULT: u32 = 10;
pub(super) const SEARCH_LIMIT_MAX: u32 = 50;
pub(super) const LIST_LIMIT_DEFAULT: u32 = 10;
pub(super) const LIST_LIMIT_MAX: u32 = 50;

#[derive(Debug, Default, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct SearchSessionsArgs {
    #[schemars(description = "Required free-text query.")]
    #[serde(deserialize_with = "deserialize_required_string")]
    pub(super) query: String,
    #[schemars(
        description = "Optional absolute indexed directory path, or a repo name/owner-repo\nslug/remote URL derived from git identity. A worktree's own directory\nname alone (e.g. \"myrepo--feature\") does not match."
    )]
    #[serde(default, deserialize_with = "deserialize_opt_string")]
    pub(super) project: Option<String>,
    #[schemars(
        description = "Filter by comma-separated source ids or labels, such as claude-code,CUR."
    )]
    #[serde(default, deserialize_with = "deserialize_opt_source")]
    pub(super) source: Option<String>,
    #[schemars(description = "Maximum hits to return. Defaults to 10, capped at 50.")]
    #[serde(default, deserialize_with = "deserialize_opt_u32")]
    #[schemars(range(min = 1, max = 50))]
    pub(super) limit: Option<u32>,
    #[serde(default, deserialize_with = "deserialize_opt_string")]
    #[schemars(
        description = "Optional unique literal copied into this tool call so Recall can verify and exclude the invoking session when no host identity is available. It never affects relevance."
    )]
    pub(super) invocation_nonce: Option<String>,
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
    #[serde(default, deserialize_with = "deserialize_opt_string")]
    #[schemars(description = "Filter by topology thread role: primary, subagent, or unknown.")]
    pub(super) thread_role: Option<String>,
    #[serde(default, deserialize_with = "deserialize_opt_lines_list")]
    #[schemars(
        with = "Option<String>",
        description = "Exclude messages containing any of these terms (newline-separated string)."
    )]
    pub(super) exclude: Option<Vec<String>>,
    #[serde(default, deserialize_with = "deserialize_opt_lines_list")]
    #[schemars(
        with = "Option<String>",
        description = "Additional OR queries fused with the primary query via RRF (newline-separated string, max 8)."
    )]
    pub(super) or_queries: Option<Vec<String>>,
    #[serde(default, rename = "match", deserialize_with = "deserialize_opt_string")]
    #[schemars(description = "Match mode: keywords (default OR), all (AND), literal, or regex.")]
    pub(super) r#match: Option<String>,
}

#[derive(Debug, Default, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct SearchMessagesArgs {
    #[schemars(description = "Required free-text query.")]
    #[serde(deserialize_with = "deserialize_required_string")]
    pub(super) query: String,
    #[schemars(
        description = "Optional absolute indexed directory path, or a repo name/owner-repo\nslug/remote URL derived from git identity. A worktree's own directory\nname alone (e.g. \"myrepo--feature\") does not match."
    )]
    #[serde(default, deserialize_with = "deserialize_opt_string")]
    pub(super) project: Option<String>,
    #[schemars(
        description = "Filter by comma-separated source ids or labels, such as claude-code,CUR."
    )]
    #[serde(default, deserialize_with = "deserialize_opt_source")]
    pub(super) source: Option<String>,
    #[schemars(description = "Maximum hits to return. Defaults to 10, capped at 50.")]
    #[serde(default, deserialize_with = "deserialize_opt_u32")]
    #[schemars(range(min = 1, max = 50))]
    pub(super) limit: Option<u32>,
    #[serde(default, deserialize_with = "deserialize_opt_string")]
    #[schemars(
        description = "Optional unique literal copied into this tool call so Recall can verify and exclude the invoking session when no host identity is available. It never affects relevance."
    )]
    pub(super) invocation_nonce: Option<String>,
    #[serde(default, deserialize_with = "deserialize_opt_string")]
    #[schemars(
        description = "Optional Recall session_id to search exactly this session, including the invoking session. Mutually exclusive with session_ids."
    )]
    pub(super) session_id: Option<String>,
    #[serde(default, deserialize_with = "deserialize_opt_csv_list")]
    #[schemars(
        with = "Option<String>",
        description = "Optional comma-separated Recall session_ids to search only those sessions. Mutually exclusive with session_id."
    )]
    pub(super) session_ids: Option<Vec<String>>,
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
    #[serde(default, deserialize_with = "deserialize_opt_lines_list")]
    #[schemars(
        with = "Option<String>",
        description = "Additional OR queries fused with the primary query via RRF (newline-separated string, max 8)."
    )]
    pub(super) or_queries: Option<Vec<String>>,
    #[serde(default, rename = "match", deserialize_with = "deserialize_opt_string")]
    #[schemars(description = "Match mode: keywords (default OR), all (AND), literal, or regex.")]
    pub(super) r#match: Option<String>,
    #[serde(default, deserialize_with = "deserialize_opt_u32")]
    #[schemars(
        range(min = 1, max = 5),
        description = "Maximum matches returned per session (1-5) so one long session does not crowd out others."
    )]
    pub(super) per_session_limit: Option<u32>,
    #[serde(default, deserialize_with = "deserialize_opt_u32")]
    #[schemars(
        range(min = 0, max = 2),
        description = "Include 1 or 2 neighboring messages before and after each match inline (trimmed first if over byte budget)."
    )]
    pub(super) around: Option<u32>,
}

#[derive(Debug, Default, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct ListRecentSessionsArgs {
    #[schemars(
        description = "Optional absolute indexed directory path, or a repo name/owner-repo\nslug/remote URL derived from git identity. A worktree's own directory\nname alone (e.g. \"myrepo--feature\") does not match."
    )]
    #[serde(default, deserialize_with = "deserialize_opt_string")]
    pub(super) project: Option<String>,
    #[schemars(
        description = "Filter by comma-separated source ids or labels, such as claude-code,CUR."
    )]
    #[serde(default, deserialize_with = "deserialize_opt_source")]
    pub(super) source: Option<String>,
    #[schemars(description = "Maximum hits to return. Defaults to 10, capped at 50.")]
    #[serde(default, deserialize_with = "deserialize_opt_u32")]
    #[schemars(range(min = 1, max = 50))]
    pub(super) limit: Option<u32>,
    #[serde(default, deserialize_with = "deserialize_opt_string")]
    #[schemars(
        description = "Optional unique literal copied into this tool call so Recall can verify and exclude the invoking session when no host identity is available."
    )]
    pub(super) invocation_nonce: Option<String>,
    #[serde(default, deserialize_with = "deserialize_opt_string")]
    #[schemars(
        description = "Inclusive lower active-time bound: today, <N>h, <N>d, week, month, YYYY-MM-DD, or RFC3339."
    )]
    pub(super) since: Option<String>,
    #[serde(default, deserialize_with = "deserialize_opt_string")]
    #[schemars(
        description = "Exclusive upper active-time bound: today, <N>h, <N>d, week, month, YYYY-MM-DD, or RFC3339."
    )]
    pub(super) until: Option<String>,
    #[serde(default, deserialize_with = "deserialize_opt_string")]
    #[schemars(description = "Filter by topology thread role: primary, subagent, or unknown.")]
    pub(super) thread_role: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, Deserialize)]
pub(super) struct SessionHit {
    pub(super) session_id: String,
    pub(super) source: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) project: Option<String>,
    pub(super) title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) excerpt: Option<String>,
    pub(super) timestamp: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) host: Option<String>,
    #[serde(default, skip_serializing_if = "crate::db::remote_store::is_zero")]
    pub(super) alternative_versions: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, Deserialize)]
pub(super) struct HitList {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) message: Option<String>,
    pub(super) hits: Vec<SessionHit>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) index_scope: Option<String>,
    pub(super) current_session: CurrentSession,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, Deserialize)]
pub(super) struct McpMessageMatch {
    pub(super) session_id: String,
    pub(super) source: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) project: Option<String>,
    pub(super) title: String,
    pub(super) seq: u32,
    pub(super) role: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) timestamp: Option<i64>,
    pub(super) excerpt: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) context_before: Vec<NeighborExcerpt>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) context_after: Vec<NeighborExcerpt>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) host: Option<String>,
    #[serde(default, skip_serializing_if = "crate::db::remote_store::is_zero")]
    pub(super) alternative_versions: u32,
}

pub(super) fn search_ready(
    store: &Store,
    args: &SearchSessionsArgs,
    current_session: &CurrentSession,
) -> std::result::Result<HitList, String> {
    let (scope, sources) = resolve_filters(store, args.project.as_deref(), args.source.as_deref())?;
    let time_bounds = TimeBounds::parse(args.since.as_deref(), args.until.as_deref())
        .map_err(|e| e.to_string())?;
    let thread_role = args
        .thread_role
        .as_deref()
        .map(parse_thread_role_str)
        .transpose()
        .map_err(|e| e.to_string())?;
    let match_mode = args
        .r#match
        .as_deref()
        .map(MatchMode::parse_str)
        .transpose()
        .map_err(|e| e.to_string())?
        .unwrap_or_default();
    let limit = clamp_limit(args.limit, SEARCH_LIMIT_DEFAULT, SEARCH_LIMIT_MAX);
    let repo_hint = crate::team_federation::scope_repo_remote(&scope).map(str::to_string);
    let filters = SearchFilters {
        sources,
        time_bounds,
        thread_role,
        exclude: args.exclude.clone().unwrap_or_default(),
        or_queries: args.or_queries.clone().unwrap_or_default(),
        match_mode,
        excluded_session_id: current_session.session_id.clone(),
        ..SearchFilters::new(scope)
    };
    let local_only = filters.has_advanced_filters();
    let index_scope = local_only.then(|| "local_only".to_string());
    let results = SearchEngine::new(&store.conn)
        .search(&args.query, &filters, limit)
        .map_err(|error| error.to_string())?;
    let (team, team_notice) = if local_only {
        (Vec::new(), None)
    } else {
        let answer = crate::team_federation::search_sessions(
            &args.query,
            args.source.as_deref(),
            repo_hint.as_deref(),
            u32::try_from(limit).unwrap_or(u32::MAX),
        );
        let team_hits = crate::team_federation::filter_hits_for_scope(&filters.scope, answer.hits);
        let local_ids: Vec<&str> =
            results.iter().map(|result| result.session.id.as_str()).collect();
        (team::session_hits(team_hits, &local_ids), answer.notice)
    };
    let budget = inline_page_budget(args.limit, SEARCH_LIMIT_DEFAULT, SEARCH_LIMIT_MAX);
    if results.is_empty() {
        let message = if store_is_empty(store) { EMPTY_INDEX } else { SEARCH_EMPTY };
        let message = match team_notice {
            Some(notice) => format!("{message} {notice}"),
            None => message.to_string(),
        };
        let list = HitList {
            message: Some(message),
            hits: Vec::new(),
            index_scope,
            current_session: current_session.clone(),
        };
        return team::merge_session_hits(list, team, limit, budget);
    }
    let multi_host = index_has_multiple_hosts(store);
    let list = HitList {
        message: None,
        index_scope,
        current_session: current_session.clone(),
        hits: results
            .into_iter()
            .map(|result| {
                let excerpt = result
                    .snippet
                    .as_deref()
                    .map(|text| truncate_chars(&sanitize_lossy_text(text), EXCERPT_CHAR_CAP).0);
                session_hit(&result.session, excerpt, multi_host)
            })
            .collect(),
    };
    fit_with_team(list, team, limit, budget)
}

fn fit_with_team(
    list: HitList,
    team: Vec<SessionHit>,
    limit: usize,
    budget: usize,
) -> std::result::Result<HitList, String> {
    let reserved = team::serialized_len(&team);
    match fit_hit_list(list.clone(), budget.saturating_sub(reserved)) {
        Ok(local) => team::merge_session_hits(local, team, limit, budget),
        Err(_) => fit_hit_list(list, budget),
    }
}

pub(super) fn list_ready(
    store: &Store,
    args: &ListRecentSessionsArgs,
    current_session: &CurrentSession,
) -> std::result::Result<HitList, String> {
    let (scope, sources) = resolve_filters(store, args.project.as_deref(), args.source.as_deref())?;
    let time_bounds = TimeBounds::parse(args.since.as_deref(), args.until.as_deref())
        .map_err(|e| e.to_string())?;
    let thread_role = args
        .thread_role
        .as_deref()
        .map(parse_thread_role_str)
        .transpose()
        .map_err(|e| e.to_string())?;
    let local_only = !time_bounds.is_empty() || thread_role.is_some();
    let index_scope = local_only.then(|| "local_only".to_string());
    let limit = clamp_limit(args.limit, LIST_LIMIT_DEFAULT, LIST_LIMIT_MAX);
    let repo_hint = crate::team_federation::scope_repo_remote(&scope).map(str::to_string);
    let sessions = store
        .list_recent_sessions_with_filters(
            sources.as_deref(),
            TimeRange::All,
            time_bounds,
            &scope,
            thread_role,
            current_session.session_id.as_deref(),
            limit,
        )
        .map_err(|error| error.to_string())?;
    let (team, team_notice) = if local_only {
        (Vec::new(), None)
    } else {
        let answer = crate::team_federation::list_sessions(
            repo_hint.as_deref(),
            u32::try_from(limit).unwrap_or(u32::MAX),
        );
        let team_hits = crate::team_federation::filter_hits_for_scope(&scope, answer.hits);
        let local_ids: Vec<&str> = sessions.iter().map(|session| session.id.as_str()).collect();
        (team::session_hits(team_hits, &local_ids), answer.notice)
    };
    let budget = inline_page_budget(args.limit, LIST_LIMIT_DEFAULT, LIST_LIMIT_MAX);
    if sessions.is_empty() {
        let message = if store_is_empty(store) { EMPTY_INDEX } else { SEARCH_EMPTY };
        let message = match team_notice {
            Some(notice) => format!("{message} {notice}"),
            None => message.to_string(),
        };
        let list = HitList {
            message: Some(message),
            hits: Vec::new(),
            index_scope,
            current_session: current_session.clone(),
        };
        return team::merge_session_hits(list, team, limit, budget);
    }
    let multi_host = index_has_multiple_hosts(store);
    let list = HitList {
        message: None,
        index_scope,
        current_session: current_session.clone(),
        hits: sessions
            .into_iter()
            .map(|session| {
                let excerpt = session
                    .summary
                    .as_deref()
                    .map(|text| truncate_chars(&sanitize_lossy_text(text), EXCERPT_CHAR_CAP).0);
                session_hit(&session, excerpt, multi_host)
            })
            .collect(),
    };
    fit_with_team(list, team, limit, budget)
}

fn fit_hit_list(mut list: HitList, budget: usize) -> Result<HitList, String> {
    if serde_json::to_vec(&list).map_or(0, |bytes| bytes.len()) <= budget {
        return Ok(list);
    }
    let mut excerpts: Vec<Option<String>> =
        list.hits.iter_mut().map(|hit| hit.excerpt.as_mut().map(std::mem::take)).collect();
    let mut skeleton = serde_json::to_vec(&list).map_or(budget, |bytes| bytes.len());
    if skeleton.saturating_add(3_200) > budget {
        for hit in &mut list.hits {
            hit.title = truncate_json_bytes(&sanitize_lossy_text(&hit.title), 160);
        }
        skeleton = serde_json::to_vec(&list).map_or(budget, |bytes| bytes.len());
    }
    if skeleton > budget {
        for hit in &mut list.hits {
            hit.title = truncate_json_bytes(&hit.title, 48);
            if let Some(project) = hit.project.as_mut() {
                *project = truncate_json_bytes(project, 96);
            }
        }
        skeleton = serde_json::to_vec(&list).map_or(budget, |bytes| bytes.len());
    }
    water_fill_optional(&mut excerpts, budget.saturating_sub(skeleton));
    for (hit, excerpt) in list.hits.iter_mut().zip(excerpts) {
        hit.excerpt = excerpt;
    }
    while list.hits.len() > 1 && enforce_inline_budget(&list, budget).is_err() {
        list.hits.pop();
    }
    enforce_inline_budget(&list, budget)?;
    Ok(list)
}
