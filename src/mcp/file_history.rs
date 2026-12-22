mod projection;
mod rollup;

use crate::db::message_store::json_escaped_str_bytes;
#[cfg(test)]
pub(super) use projection::COVERAGE_COLUMNS;
use projection::{
    McpFileHistoryCoverage, McpFileHistoryEvidence, project_coverage, project_evidence,
};
pub(super) use rollup::McpFileHistorySession;
use rollup::build_grouped_event_list;

use super::*;

pub(super) const EVENT_LIMIT_DEFAULT: u32 = 20;
pub(super) const EVENT_LIMIT_MAX: u32 = 50;
pub(super) const FILE_HISTORY_KINDS: [&str; 2] = ["file_write", "file_read"];
pub(super) const PATH_REQUIRED: &str = "path is required.";

#[derive(Debug, Default, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct FileHistoryArgs {
    #[schemars(
        description = "File path, relative or absolute. Matches an event when the shorter of\nthe two is a whole path suffix of the other, so an absolute path also\nfinds events indexed under a project-relative path and vice versa."
    )]
    #[serde(deserialize_with = "deserialize_required_string")]
    pub(super) path: String,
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
    #[serde(default, deserialize_with = "deserialize_opt_string")]
    #[schemars(
        description = "Optional event kind. Defaults to file_write/file_read in legacy mode, or all event kinds with target_project."
    )]
    pub(super) kind: Option<String>,
    #[schemars(
        description = "Maximum events to return. Defaults to 20, capped at 50. When omitted with target_project, pages also shrink to fit an 8800-byte UTF-8 response budget."
    )]
    #[serde(default, deserialize_with = "deserialize_opt_u32")]
    #[schemars(range(min = 1, max = 50))]
    pub(super) limit: Option<u32>,
    #[serde(default, deserialize_with = "deserialize_opt_string")]
    #[schemars(
        description = "Enable structured file evidence for this target repository or directory, independently of the session project. Accepts a local directory, remote URL, or unique indexed target repository name/slug. Mutually exclusive with project."
    )]
    pub(super) target_project: Option<String>,
    #[serde(default, deserialize_with = "deserialize_opt_bool")]
    #[schemars(
        description = "Include command evidence matched by target identity or native absolute path. Inspect match_basis; commands do not prove a modification succeeded. Only valid with target_project."
    )]
    pub(super) include_command_candidates: Option<bool>,
    #[serde(default, deserialize_with = "deserialize_opt_opaque_json")]
    #[schemars(
        description = "Opaque next_cursor from structured file history. Repeat the same path, target_project, source, kind, since/until, and candidate selection; target-relevant index changes invalidate it. Only valid with target_project and event grouping."
    )]
    pub(super) cursor: Option<String>,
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
        description = "Grouping mode: events (default) or session (one summary row per session with counts, latest_event_ref with target_project, and discussion_seq)."
    )]
    pub(super) group_by: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, Deserialize)]
pub(super) struct EventHit {
    pub(super) session_id: String,
    pub(super) source: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) project: Option<String>,
    pub(super) title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) timestamp: Option<String>,
    pub(super) kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) target: Option<String>,
    pub(super) event_seq: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) summary: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) evidence: Option<McpFileHistoryEvidence>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) visibility: Option<EvidenceVisibility>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) is_meta: Option<bool>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, Deserialize)]
pub(super) struct EventList {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) message: Option<String>,
    pub(super) events: Vec<EventHit>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) index_scope: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) total_events: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) total_writes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) total_reads: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) total_sessions: Option<u64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) sessions: Vec<McpFileHistorySession>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) target_file: Option<FileHistoryTarget>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) has_more: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) next_cursor: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) ordering: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) coverage: Option<McpFileHistoryCoverage>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) team_candidates: Vec<EventHit>,
}

pub(super) fn empty_events(message: impl Into<String>) -> EventList {
    EventList { message: Some(message.into()), events: Vec::new(), ..Default::default() }
}

pub(super) fn file_history_ready(
    store: &Store,
    args: &FileHistoryArgs,
) -> std::result::Result<EventList, String> {
    let path = args.path.trim();
    if path.is_empty() {
        return Err(PATH_REQUIRED.to_string());
    }
    let group_by_session = match opt_trimmed(args.group_by.as_deref()) {
        None | Some("events") => false,
        Some("session") => true,
        Some(other) => {
            return Err(format!("invalid group_by '{other}'; expected events or session"));
        }
    };
    if group_by_session && args.cursor.is_some() {
        return Err("cursor cannot be combined with group_by=session".to_string());
    }
    let time_bounds = TimeBounds::parse(args.since.as_deref(), args.until.as_deref())
        .map_err(|e| e.to_string())?;
    if let Some(project) = &args.target_project {
        return target_history(store, args, project, path, time_bounds, group_by_session);
    }
    if args.include_command_candidates.is_some() || args.cursor.is_some() {
        return Err("include_command_candidates and cursor require target_project".to_string());
    }
    let kinds = match opt_trimmed(args.kind.as_deref()) {
        Some(kind) => vec![kind.to_string()],
        None => FILE_HISTORY_KINDS.iter().map(|kind| (*kind).to_string()).collect(),
    };
    let (scope, sources) = resolve_filters(store, args.project.as_deref(), args.source.as_deref())?;
    let limit = clamp_limit(args.limit, EVENT_LIMIT_DEFAULT, EVENT_LIMIT_MAX);
    let local_only = !time_bounds.is_empty() || group_by_session;
    let index_scope = local_only.then(|| "local_only".to_string());
    let query = SessionEventQuery {
        kinds: Some(kinds.as_slice()),
        target: path,
        sources: sources.as_deref(),
        scope: &scope,
        time_bounds,
        limit,
    };
    if group_by_session {
        let summary = SearchEngine::new(&store.conn)
            .list_session_events_grouped(&query)
            .map_err(|error| error.to_string())?;
        return build_grouped_event_list(store, summary, None, args.limit, index_scope);
    }
    let hits = SearchEngine::new(&store.conn)
        .list_session_events(&query)
        .map_err(|error| error.to_string())?;
    let local_ids: Vec<&str> = hits.iter().map(|hit| hit.session.id.as_str()).collect();
    let (team, team_notice) = if local_only {
        (Vec::new(), None)
    } else {
        federated_file_events(
            path,
            crate::team_federation::scope_repo_remote(&scope),
            Some(&scope),
            limit,
            &local_ids,
            sources.as_deref(),
            Some(&kinds),
        )
    };
    let budget = inline_page_budget(args.limit, EVENT_LIMIT_DEFAULT, EVENT_LIMIT_MAX);
    if hits.is_empty() {
        let message = if store_is_empty(store) { EMPTY_INDEX } else { SEARCH_EMPTY };
        let message = match team_notice {
            Some(notice) => format!("{message} {notice}"),
            None => message.to_string(),
        };
        let mut empty = empty_events(message);
        empty.index_scope = index_scope;
        return team::merge_event_hits(empty, team, limit, budget);
    }
    let events = hits.into_iter().map(event_hit).collect();
    let mut list = EventList { events, index_scope, ..Default::default() };
    let reserved = team::serialized_len(&team);
    fit_event_list(&mut list, budget.saturating_sub(reserved));
    team::merge_event_hits(list, team, limit, budget)
}

fn target_history(
    store: &Store,
    args: &FileHistoryArgs,
    project: &str,
    path: &str,
    time_bounds: TimeBounds,
    group_by_session: bool,
) -> Result<EventList, String> {
    if args.project.is_some() {
        return Err("project and target_project cannot be combined".to_string());
    }
    let engine = SearchEngine::new(&store.conn);
    let target =
        engine.resolve_file_history_target(project, path).map_err(|error| error.to_string())?;
    let (_, sources) = resolve_filters(store, None, args.source.as_deref())?;
    let query = FileHistoryQuery {
        target,
        sources,
        kind: opt_trimmed(args.kind.as_deref()).map(str::to_string),
        include_command_candidates: args.include_command_candidates.unwrap_or(false),
        time_bounds,
        time_spec: crate::db::search::FileHistoryTimeSpec::from_raw(
            args.since.as_deref(),
            args.until.as_deref(),
        ),
    };
    let limit = clamp_limit(args.limit, EVENT_LIMIT_DEFAULT, EVENT_LIMIT_MAX);
    let local_only = !time_bounds.is_empty() || group_by_session;
    let index_scope = local_only.then(|| "local_only".to_string());
    if group_by_session {
        let summary =
            engine.file_history_sessions(&query, limit).map_err(|error| error.to_string())?;
        return build_grouped_event_list(
            store,
            summary,
            Some(query.target),
            args.limit,
            index_scope,
        );
    }
    let mut page = engine
        .file_history_page(&query, limit, args.cursor.as_deref())
        .map_err(|error| error.to_string())?;
    let target = query.target;
    let events = page
        .events
        .iter()
        .map(|hit| {
            let mut event = event_hit(hit.hit.clone());
            event.target = event.target.map(|t| truncate_chars(&t, EXCERPT_CHAR_CAP).0);
            event.evidence = Some(project_evidence(
                &hit.evidence,
                event.project.as_deref(),
                event.target.as_deref(),
                &target,
            ));
            event
        })
        .collect::<Vec<_>>();
    let local_ids: Vec<&str> = events.iter().map(|event| event.session_id.as_str()).collect();
    let (team_candidates, team_notice) = if local_only {
        (Vec::new(), None)
    } else {
        match (args.cursor.as_deref(), target.repo_remote.as_deref(), target.path.as_deref()) {
            (None, Some(repo_remote), Some(rel_path)) => federated_file_events(
                rel_path,
                Some(repo_remote),
                None,
                limit,
                &local_ids,
                query.sources.as_deref(),
                query.kind.as_ref().map(std::slice::from_ref),
            ),
            _ => (Vec::new(), None),
        }
    };
    let mut list = EventList {
        target_file: Some(target),
        index_scope,
        coverage: page.coverage.take().map(project_coverage),
        ordering: Some(
            "known_event_timestamp_desc_then_indexed_event_id_desc; unknown_timestamps_last".into(),
        ),
        ..Default::default()
    };
    let budget = inline_page_budget(args.limit, EVENT_LIMIT_DEFAULT, EVENT_LIMIT_MAX);
    if args.limit.is_some() || events.is_empty() {
        list.message = events.is_empty().then(|| match team_notice {
            Some(notice) => format!("No matching file evidence. {notice}"),
            None => "No matching file evidence.".into(),
        });
        list.events = events;
        list.has_more = Some(page.next_cursor.is_some());
        list.next_cursor = page.next_cursor;
        return Ok(team::attach_team_candidates(list, team_candidates, budget));
    }
    let reserve = team::serialized_len(&team_candidates).min(budget / 3);
    let reserved = (reserve > 0).then_some(budget - reserve);
    for local_budget in reserved.into_iter().chain([budget]) {
        for kept in (1..=events.len()).rev() {
            list.next_cursor = if kept < events.len() {
                Some(page.cursor_at(kept - 1).map_err(|error| error.to_string())?)
            } else {
                page.next_cursor.clone()
            };
            list.has_more = Some(list.next_cursor.is_some());
            list.events = events[..kept].to_vec();
            if fit_event_list(&mut list, local_budget) {
                return Ok(team::attach_team_candidates(list, team_candidates, budget));
            }
        }
    }
    Err("File evidence metadata exceeds the inline byte budget. Set an explicit limit to read it."
        .into())
}

fn federated_file_events(
    path: &str,
    repo_remote: Option<&str>,
    scope: Option<&crate::project_scope::ProjectScope>,
    limit: usize,
    local_ids: &[&str],
    sources: Option<&[String]>,
    kinds: Option<&[String]>,
) -> (Vec<EventHit>, Option<String>) {
    let answer = crate::team_federation::file_history(
        path,
        repo_remote,
        u32::try_from(limit).unwrap_or(u32::MAX),
    );
    let hits = match scope {
        Some(scope) => crate::team_federation::filter_hits_for_scope(scope, answer.hits),
        None => answer.hits,
    };
    let filtered = hits
        .into_iter()
        .filter(|hit| sources.is_none_or(|allowed| allowed.iter().any(|src| src == &hit.source)))
        .filter(|hit| {
            kinds.is_none_or(|allowed| {
                hit.event_kind
                    .as_deref()
                    .is_some_and(|kind| allowed.iter().any(|allowed_kind| allowed_kind == kind))
            })
        })
        .collect();
    (team::event_hits(filtered, local_ids, path), answer.notice)
}

pub(super) fn event_hit(hit: crate::db::search::SessionEventHit) -> EventHit {
    EventHit {
        title: session_title(&hit.session),
        session_id: hit.session.id,
        source: hit.session.source,
        project: hit.session.directory,
        timestamp: hit.timestamp.map(iso8601),
        kind: hit.kind,
        name: hit.name,
        target: hit.target,
        event_seq: hit.event_seq,
        summary: hit
            .summary
            .map(|text| truncate_chars(&sanitize_lossy_text(&text), EXCERPT_CHAR_CAP).0),
        evidence: None,
        visibility: hit.visibility,
        is_meta: hit.is_meta,
    }
}

fn fit_event_list(list: &mut EventList, budget: usize) -> bool {
    if enforce_inline_budget(list, budget).is_ok() {
        return true;
    }
    let targeted = list.target_file.is_some();
    let floor = if targeted {
        list.events
            .iter()
            .filter_map(|event| event.summary.as_deref())
            .map(|text| json_escaped_str_bytes(text).min(96))
            .sum()
    } else {
        2_400
    };
    let mut summaries: Vec<Option<String>> =
        list.events.iter_mut().map(|event| event.summary.as_mut().map(std::mem::take)).collect();
    let size = |list: &EventList| serde_json::to_vec(list).map_or(budget, |bytes| bytes.len());
    let mut skeleton = size(list);
    if skeleton.saturating_add(floor) > budget {
        for event in &mut list.events {
            event.title = truncate_json_bytes(&sanitize_lossy_text(&event.title), 120);
        }
        skeleton = size(list);
    }
    if targeted {
        if skeleton >= budget || (list.events.len() > 1 && skeleton.saturating_add(floor) > budget)
        {
            return false;
        }
    } else if skeleton > budget {
        for event in &mut list.events {
            event.title = truncate_json_bytes(&event.title, 36);
            if let Some(project) = event.project.as_mut() {
                *project = truncate_json_bytes(project, 64);
            }
            if let Some(target) = event.target.as_mut() {
                *target = truncate_json_bytes(target, 96);
            }
        }
        skeleton = size(list);
    }
    water_fill_optional(&mut summaries, budget.saturating_sub(skeleton));
    for (event, summary) in list.events.iter_mut().zip(summaries) {
        event.summary = summary;
    }
    !targeted || enforce_inline_budget(list, budget).is_ok()
}
