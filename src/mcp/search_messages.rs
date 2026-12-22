use super::*;

#[derive(Serialize)]
struct MessageMatchList<'a> {
    matches: Vec<McpMessageMatch>,
    #[serde(skip_serializing_if = "Option::is_none")]
    index_scope: Option<&'static str>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    context_trimmed: bool,
    current_session: &'a CurrentSession,
    current_session_excluded: bool,
}

pub(super) fn search_message_matches(
    index: &IndexState,
    args: &SearchMessagesArgs,
    context: &CurrentSessionContext,
) -> std::result::Result<Value, String> {
    let store = match index {
        IndexState::Ready(store) => store,
        IndexState::Unavailable { message, .. } => return Err(message.clone()),
    };
    if args.session_id.is_some() && args.session_ids.is_some() {
        return Err("session_id and session_ids cannot be combined".to_string());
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
    let match_mode = args
        .r#match
        .as_deref()
        .map(MatchMode::parse_str)
        .transpose()
        .map_err(|e| e.to_string())?
        .unwrap_or_default();
    if let Some(cap) = args.per_session_limit
        && !(1..=5).contains(&cap)
    {
        return Err("per_session_limit must be between 1 and 5".to_string());
    }
    let around = args.around.unwrap_or(0);
    if around > MAX_AROUND_NEIGHBORS {
        return Err(format!("around must be between 0 and {MAX_AROUND_NEIGHBORS}"));
    }

    let mut team_only = false;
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
        per_session_limit: args.per_session_limit,
        around,
        excluded_session_id: if explicit_sessions { None } else { current.session_id.clone() },
    };
    let local_only = filters.has_advanced_filters();
    let index_scope = local_only.then_some("local_only");

    if let Some(id) = args.session_id.as_deref()
        && store.get_session_by_id(id).map_err(|e| e.to_string())?.is_none()
    {
        if local_only || !crate::team_federation::is_installed() {
            return Err(format!("{SESSION_NOT_FOUND} {id}"));
        }
        team_only = true;
    }

    let limit = clamp_limit(args.limit, SEARCH_LIMIT_DEFAULT, SEARCH_LIMIT_MAX);
    let multi_host = index_has_multiple_hosts(store);
    let matches: Vec<McpMessageMatch> = if team_only {
        Vec::new()
    } else {
        SearchEngine::new(&store.conn)
            .search_messages(&args.query, &filters, args.session_id.as_deref(), limit)
            .map_err(|e| e.to_string())?
            .into_iter()
            .map(|hit| McpMessageMatch {
                session_id: hit.session_id,
                source: hit.source,
                project: hit.project,
                title: hit.title,
                seq: hit.seq,
                role: hit.role,
                timestamp: hit.timestamp,
                excerpt: sanitize_lossy_text(&hit.excerpt),
                context_before: sanitize_neighbors(hit.context_before),
                context_after: sanitize_neighbors(hit.context_after),
                host: mcp_host_label(multi_host, &hit.locations),
                alternative_versions: hit.alternative_versions,
            })
            .collect()
    };

    let team_matches = if local_only {
        Vec::new()
    } else {
        let team_answer = crate::team_federation::search_messages(
            &args.query,
            args.session_id.as_deref(),
            u32::try_from(limit).unwrap_or(u32::MAX),
        );
        let team_hits =
            crate::team_federation::filter_hits_for_scope(&filters.scope, team_answer.hits);
        team::message_hits(team_hits)
    };
    if team_only && team_matches.is_empty() {
        return Err(format!(
            "{SESSION_NOT_FOUND} {}",
            args.session_id.as_deref().unwrap_or_default()
        ));
    }

    let full_budget = inline_page_budget(args.limit, SEARCH_LIMIT_DEFAULT, SEARCH_LIMIT_MAX);
    let reserved = team::serialized_len(&team_matches);
    let excluded = filters.excluded_session_id.is_some();
    let (fitted, context_trimmed) = if reserved > 0 {
        fit_local_matches(
            matches.clone(),
            index_scope,
            &current,
            excluded,
            full_budget.saturating_sub(reserved),
        )
        .or_else(|_| fit_local_matches(matches, index_scope, &current, excluded, full_budget))?
    } else {
        fit_local_matches(matches, index_scope, &current, excluded, full_budget)?
    };
    let mut payload = MessageMatchList {
        matches: fitted,
        index_scope,
        context_trimmed,
        current_session: &current,
        current_session_excluded: excluded,
    };
    let local_count = payload.matches.len();
    payload.matches.extend(team_matches);
    payload.matches.truncate(limit.max(local_count.min(1)));
    while payload.matches.len() > local_count
        && enforce_inline_budget(&payload, full_budget).is_err()
    {
        payload.matches.pop();
    }
    enforce_inline_budget(&payload, full_budget)?;
    serde_json::to_value(&payload).map_err(|e| e.to_string())
}

fn sanitize_neighbors(items: Vec<NeighborExcerpt>) -> Vec<NeighborExcerpt> {
    items
        .into_iter()
        .map(|mut item| {
            item.excerpt = sanitize_lossy_text(&item.excerpt);
            item
        })
        .collect()
}

fn fit_local_matches(
    local_matches: Vec<McpMessageMatch>,
    index_scope: Option<&'static str>,
    current: &CurrentSession,
    excluded: bool,
    target: usize,
) -> Result<(Vec<McpMessageMatch>, bool), String> {
    let mut payload = MessageMatchList {
        matches: local_matches,
        index_scope,
        context_trimmed: false,
        current_session: current,
        current_session_excluded: excluded,
    };
    if serde_json::to_vec(&payload).map_or(0, |bytes| bytes.len()) <= target {
        return Ok((payload.matches, false));
    }

    if payload
        .matches
        .iter()
        .any(|hit| !hit.context_before.is_empty() || !hit.context_after.is_empty())
    {
        payload.context_trimmed = true;
        for hit in &mut payload.matches {
            for neighbor in hit.context_before.iter_mut().chain(hit.context_after.iter_mut()) {
                neighbor.excerpt = truncate_json_bytes(&neighbor.excerpt, 80);
            }
        }
        if serde_json::to_vec(&payload).map_or(0, |bytes| bytes.len()) <= target {
            return Ok((payload.matches, true));
        }
        for hit in &mut payload.matches {
            hit.context_before.clear();
            hit.context_after.clear();
        }
        if serde_json::to_vec(&payload).map_or(0, |bytes| bytes.len()) <= target {
            return Ok((payload.matches, true));
        }
    }

    let mut excerpts: Vec<String> =
        payload.matches.iter_mut().map(|hit| std::mem::take(&mut hit.excerpt)).collect();
    let mut skeleton = serde_json::to_vec(&payload).map_or(target, |bytes| bytes.len());
    if skeleton.saturating_add(4_400) > target {
        for hit in &mut payload.matches {
            hit.title = truncate_json_bytes(&sanitize_lossy_text(&hit.title), 160);
        }
        skeleton = serde_json::to_vec(&payload).map_or(target, |bytes| bytes.len());
    }
    if skeleton > target {
        for hit in &mut payload.matches {
            hit.title = truncate_json_bytes(&hit.title, 48);
            if let Some(project) = hit.project.as_mut() {
                *project = truncate_json_bytes(project, 96);
            }
        }
        skeleton = serde_json::to_vec(&payload).map_or(target, |bytes| bytes.len());
    }
    water_fill_strings(&mut excerpts, target.saturating_sub(skeleton));
    for (hit, excerpt) in payload.matches.iter_mut().zip(excerpts) {
        hit.excerpt = excerpt;
    }
    while payload.matches.len() > 1 && enforce_inline_budget(&payload, target).is_err() {
        payload.matches.pop();
    }
    enforce_inline_budget(&payload, target)?;
    Ok((payload.matches, payload.context_trimmed))
}
