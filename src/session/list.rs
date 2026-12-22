use super::*;

struct SessionListRow {
    session: Session,
    snippet: Option<String>,
    is_team: bool,
}

pub(crate) fn run_session_list(args: &SessionListArgs) -> Result<()> {
    let query = args.query.as_deref();
    let source_filter = args.source.as_deref();
    let time_filter = args.time.as_deref();
    let project_filter = args.project.as_deref();
    let (thread_role, limit, offset, all, sync, sort, format) =
        (args.thread_role, args.limit, args.offset, args.all, args.sync, args.sort, args.format);
    anyhow::ensure!(limit > 0, "--limit must be greater than 0");

    let sources = adapters::source_labels();
    let resolved_source = resolve_source_filter(source_filter, &sources)?;
    let time_range = parse_time_range(time_filter)?;
    let time_bounds =
        crate::db::search::TimeBounds::parse(args.since.as_deref(), args.until.as_deref())?;

    let store = if sync { Store::open()? } else { Store::open_for_read()? };
    let scope = store.resolve_scope(project_filter)?.announce();

    if sync {
        run_sync_job_inner(SyncRunOptions {
            sources: resolved_source.clone(),
            ..SyncRunOptions::new(scope.clone())
        })?;
    }

    let query = query.filter(|q| !q.trim().is_empty());
    let effective_limit = if all { None } else { Some(limit) };
    let rows: Vec<SessionListRow> = if let Some(query) = query {
        let engine = SearchEngine::new(&store.conn);
        let filters = SearchFilters {
            sources: resolved_source.clone(),
            time_range,
            time_bounds,
            thread_role,
            ..SearchFilters::new(scope.clone())
        };
        let results = engine.search_page(query, &filters, effective_limit, offset)?;
        results
            .into_iter()
            .map(|result| SessionListRow {
                session: result.session,
                snippet: result.snippet,
                is_team: false,
            })
            .collect::<Vec<_>>()
    } else {
        let sort = match sort.unwrap_or(SessionSort::Newest) {
            SessionSort::Newest | SessionSort::Relevance => SessionListSort::Newest,
            SessionSort::Oldest => SessionListSort::Oldest,
            SessionSort::Updated => SessionListSort::Updated,
        };
        store
            .list_indexed_sessions_with_bounds(
                resolved_source.as_deref(),
                time_range,
                time_bounds,
                &scope,
                thread_role,
                effective_limit,
                offset,
                sort,
            )?
            .into_iter()
            .map(|session| SessionListRow { session, snippet: None, is_team: false })
            .collect::<Vec<_>>()
    };

    let rows = if time_bounds.is_empty() {
        merge_team_rows(rows, query, &scope, source_filter, args, effective_limit)
    } else {
        rows
    };

    match format {
        SessionListFormat::Table => print_session_list_table(&rows, &sources),
        SessionListFormat::Json => print_session_list_json(&store, &rows, &sources, args, &scope)?,
        SessionListFormat::Jsonl => {
            for row in &rows {
                println!(
                    "{}",
                    serde_json::to_string(&session_list_row_json(&store, row, &sources)?)?
                );
            }
        }
    }
    Ok(())
}

fn merge_team_rows(
    rows: Vec<SessionListRow>,
    query: Option<&str>,
    scope: &ProjectScope,
    source_filter: Option<&str>,
    args: &SessionListArgs,
    effective_limit: Option<usize>,
) -> Vec<SessionListRow> {
    if args.local_only
        || args.offset > 0
        || args.thread_role.is_some()
        || (query.is_none() && args.sort == Some(SessionSort::Oldest))
    {
        return rows;
    }
    let repo_hint = crate::team_federation::scope_repo_remote(scope);
    let team_limit =
        effective_limit.and_then(|limit| u32::try_from(limit).ok()).unwrap_or(200).min(200);
    let answer = match query {
        Some(query) => {
            crate::team_federation::search_sessions(query, source_filter, repo_hint, team_limit)
        }
        None => crate::team_federation::list_sessions(repo_hint, team_limit),
    };
    answer.emit_notice();
    let team_hits = crate::team_federation::filter_hits_for_scope(scope, answer.hits);
    let local_ids: Vec<&str> = rows.iter().map(|row| row.session.id.as_str()).collect();
    let unseen = crate::team_federation::merge_unseen(&local_ids, team_hits);
    if unseen.is_empty() {
        return rows;
    }
    let team_rows: Vec<SessionListRow> = unseen
        .iter()
        .map(|hit| SessionListRow {
            session: hit.to_session(),
            snippet: hit.excerpt.clone(),
            is_team: true,
        })
        .collect();
    let mut merged = if query.is_some() {
        crate::team_federation::interleave(rows, team_rows)
    } else {
        let mut merged = rows;
        merged.extend(team_rows);
        let updated = args.sort == Some(SessionSort::Updated);
        merged.sort_by_key(|row| {
            let session = &row.session;
            let stamp = if updated {
                session.updated_at.unwrap_or(session.started_at)
            } else {
                session.started_at
            };
            std::cmp::Reverse((stamp, session.started_at))
        });
        merged
    };
    if let Some(limit) = effective_limit {
        merged.truncate(limit);
    }
    merged
}

fn print_session_list_table(rows: &[SessionListRow], sources: &[(String, String)]) {
    println!("{:<36}  {:<4}  {:<20}  {:<10}  title", "id", "src", "source_id", "messages");
    for row in rows {
        let session = &row.session;
        let label = source_label_for(&session.source, sources);
        let source_id = truncate_middle(&session.source_id);
        println!(
            "{:<36}  {:<4}  {:<20}  {:>8}  {}",
            session.id, label, source_id, session.message_count, session.title
        );
        if let Some(directory) = &session.directory {
            println!("  project: {directory}");
        }
        println!("  host: {}", crate::host::label(&session.locations));
        if session.alternative_versions > 0 {
            println!("  alternative versions: {}", session.alternative_versions);
        }
        if let Some(snippet) = &row.snippet {
            println!("  match: {}", snippet.chars().take(160).collect::<String>());
        }
    }
}

pub(crate) fn print_search_results_json(
    store: &Store,
    results: &[crate::types::SearchResult],
    sources: &[(String, String)],
    args: &crate::cli::search_args::SearchArgs,
    scope: &ProjectScope,
    limit: usize,
) -> Result<()> {
    let rows: Vec<SessionListRow> = results
        .iter()
        .map(|result| SessionListRow {
            session: result.session.clone(),
            snippet: result.snippet.clone(),
            is_team: false,
        })
        .collect();
    let list_args = SessionListArgs {
        query: Some(args.query.clone()),
        source: args.source.clone(),
        time: args.time.clone(),
        since: args.since.clone(),
        until: args.until.clone(),
        project: args.project.clone(),
        thread_role: args.thread_role,
        limit,
        offset: 0,
        all: false,
        sync: false,
        local_only: args.local_only,
        sort: Some(SessionSort::Relevance),
        format: SessionListFormat::Json,
    };
    print_session_list_json(store, &rows, sources, &list_args, scope)
}

fn print_session_list_json(
    store: &Store,
    rows: &[SessionListRow],
    sources: &[(String, String)],
    args: &SessionListArgs,
    scope: &ProjectScope,
) -> Result<()> {
    let sessions = rows
        .iter()
        .map(|row| session_list_row_json(store, row, sources))
        .collect::<Result<Vec<_>>>()?;
    let output = serde_json::json!({
        "filters": {
            "query": args.query,
            "source": args.source,
            "project": args.project,
            "effective_scope": {
                "kind": scope.kind(),
                "value": scope.value()
            },
            "time": args.time.as_deref().unwrap_or("all"),
            "thread_role": args.thread_role.map(super::super::db::search::ThreadRoleFilter::as_str),
            "limit": if args.all { serde_json::Value::Null } else { serde_json::json!(args.limit) },
            "offset": args.offset,
            "sort": args.sort.map(session_sort_label)
        },
        "sessions": sessions,
        "next_offset": if args.all || rows.len() < args.limit {
            serde_json::Value::Null
        } else {
            serde_json::json!(args.offset.saturating_add(rows.len()))
        }
    });
    println!("{}", serde_json::to_string_pretty(&output)?);
    Ok(())
}

fn session_list_row_json(
    store: &Store,
    row: &SessionListRow,
    sources: &[(String, String)],
) -> Result<serde_json::Value> {
    let session = &row.session;
    let topology = store.session_topology(&session.id)?;
    let meta = store.team_meta(&session.id)?;
    let native_bound =
        !row.is_team && !session.is_import && store.has_native_binding(&session.id)?;
    let mut value = serde_json::json!({
        "id": session.id,
        "source": session.source,
        "source_label": source_label_for(&session.source, sources),
        "source_id": session.source_id,
        "title": session.title,
        "project": session.directory,
        "repo_remote": session.repo_remote,
        "repo_slug": session.repo_slug,
        "repo_name": session.repo_name,
        "started_at": session.started_at,
        "updated_at": session.updated_at,
        "message_count": session.message_count,
        "entrypoint": session.entrypoint,
        "custom_title": session.custom_title,
        "summary": session.summary,
        "duration_minutes": session.duration_minutes,
        "source_file_path": session.source_file_path,
        "is_import": session.is_import,
        "native_bound": native_bound,
        "locations": session.locations,
        "alternative_versions": session.alternative_versions,
        "topology": topology,
        "snippet": row.snippet
    });
    if let Some(branch) = meta.git_branch {
        value["git_branch"] = serde_json::json!(branch);
    }
    if let Some(commit) = meta.head_commit {
        value["head_commit"] = serde_json::json!(commit);
    }
    if meta.team_retracted {
        value["local_only"] = serde_json::json!(true);
    }
    Ok(value)
}

fn session_sort_label(sort: SessionSort) -> &'static str {
    match sort {
        SessionSort::Newest => "newest",
        SessionSort::Oldest => "oldest",
        SessionSort::Updated => "updated",
        SessionSort::Relevance => "relevance",
    }
}

fn truncate_middle(value: &str) -> String {
    const MAX_CHARS: usize = 20;
    if value.chars().count() <= MAX_CHARS {
        return value.to_string();
    }
    let keep = MAX_CHARS - 3;
    let head = keep / 2;
    let tail = keep - head;
    let prefix: String = value.chars().take(head).collect();
    let suffix: String =
        value.chars().rev().take(tail).collect::<Vec<_>>().into_iter().rev().collect();
    format!("{prefix}...{suffix}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::Role;

    #[test]
    fn list_row_json_reports_native_bound_for_local_imported_and_team_rows() {
        let store = Store::open_in_memory().unwrap();
        let sources = vec![("codex".to_string(), "CDX".to_string())];
        let native = Session {
            id: "native-1".into(),
            source: "codex".into(),
            source_id: "native-src".into(),
            title: "Native".into(),
            message_count: 1,
            started_at: 100,
            is_import: false,
            ..crate::types::test_support::session("native-1")
        };
        store
            .persist_session_with_usage(
                &native,
                &[crate::types::test_support::message("native-1", Role::User, "hi", 0)],
                &[],
                None,
            )
            .unwrap();
        let native_row = SessionListRow {
            session: store.get_session_by_id("native-1").unwrap().unwrap(),
            snippet: None,
            is_team: false,
        };
        let native_json = session_list_row_json(&store, &native_row, &sources).unwrap();
        assert_eq!(native_json["is_import"], serde_json::json!(false));
        assert_eq!(native_json["native_bound"], serde_json::json!(true));

        let imported = Session {
            id: "import-1".into(),
            source: "codex".into(),
            source_id: "import-src".into(),
            title: "Imported".into(),
            message_count: 1,
            started_at: 200,
            is_import: true,
            ..crate::types::test_support::session("import-1")
        };
        store
            .persist_session_with_usage(
                &imported,
                &[crate::types::test_support::message("import-1", Role::User, "hi", 0)],
                &[],
                None,
            )
            .unwrap();
        let imported_row = SessionListRow {
            session: store.get_session_by_id("import-1").unwrap().unwrap(),
            snippet: None,
            is_team: false,
        };
        let imported_json = session_list_row_json(&store, &imported_row, &sources).unwrap();
        assert_eq!(imported_json["is_import"], serde_json::json!(true));
        assert_eq!(imported_json["native_bound"], serde_json::json!(false));

        let provisional = Session {
            id: "provisional-1".into(),
            source: "codex".into(),
            source_id: "provisional-src".into(),
            title: "Provisional".into(),
            message_count: 1,
            started_at: 250,
            is_import: false,
            ..crate::types::test_support::session("provisional-1")
        };
        store
            .persist_session_with_usage(
                &provisional,
                &[crate::types::test_support::message("provisional-1", Role::User, "hi", 0)],
                &[],
                None,
            )
            .unwrap();
        store
            .conn
            .execute(
                "UPDATE native_bindings SET confirmed = 0 WHERE session_id = 'provisional-1'",
                [],
            )
            .unwrap();
        let provisional_row = SessionListRow {
            session: store.get_session_by_id("provisional-1").unwrap().unwrap(),
            snippet: None,
            is_team: false,
        };
        let provisional_json = session_list_row_json(&store, &provisional_row, &sources).unwrap();
        assert_eq!(provisional_json["is_import"], serde_json::json!(false));
        assert_eq!(provisional_json["native_bound"], serde_json::json!(false));

        let hit = crate::team_federation::TeamHit {
            session_id: "team-1".into(),
            source: "codex".into(),
            title: Some("Team".into()),
            author: Some("alice".into()),
            source_id: Some("team-src".into()),
            started_at: Some(300),
            ..Default::default()
        };
        let team_row = SessionListRow { session: hit.to_session(), snippet: None, is_team: true };
        let team_json = session_list_row_json(&store, &team_row, &sources).unwrap();
        assert_eq!(team_json["is_import"], serde_json::json!(true));
        assert_eq!(team_json["native_bound"], serde_json::json!(false));
    }
}
