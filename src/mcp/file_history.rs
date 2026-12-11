use crate::db::message_store::json_escaped_str_bytes;

use super::*;

pub(super) const EVENT_LIMIT_DEFAULT: u32 = 20;
pub(super) const EVENT_LIMIT_MAX: u32 = 50;
pub(super) const FILE_HISTORY_KINDS: [&str; 2] = ["file_write", "file_read"];
pub(super) const PATH_REQUIRED: &str = "path is required.";

#[derive(Debug, Default, Deserialize, schemars::JsonSchema)]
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
    #[serde(default, deserialize_with = "deserialize_opt_cursor")]
    #[schemars(
        description = "Opaque next_cursor from structured file history. Repeat the same path, target_project, source, kind and candidate selection; target-relevant index changes invalidate it. Only valid with target_project."
    )]
    pub(super) cursor: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, Deserialize)]
pub(super) struct EventHit {
    pub(super) session_id: String,
    pub(super) source: String,
    pub(super) project: Option<String>,
    pub(super) title: String,
    pub(super) timestamp: Option<String>,
    pub(super) kind: String,
    pub(super) name: Option<String>,
    pub(super) target: Option<String>,
    pub(super) event_seq: u32,
    pub(super) summary: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) evidence: Option<FileHistoryEvidence>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) visibility: Option<EvidenceVisibility>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) is_meta: Option<bool>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, Deserialize)]
pub(super) struct EventList {
    pub(super) message: Option<String>,
    pub(super) events: Vec<EventHit>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) target_file: Option<FileHistoryTarget>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) has_more: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) next_cursor: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) ordering: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) coverage: Option<FileHistoryCoverage>,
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
    if let Some(project) = &args.target_project {
        if args.project.is_some() {
            return Err("project and target_project cannot be combined".to_string());
        }
        let engine = SearchEngine::new(&store.conn);
        let target =
            engine.resolve_file_history_target(project, path).map_err(|error| error.to_string())?;
        let (_, sources) = resolve_filters(store, None, args.source.as_deref())?;
        let query = FileHistoryQuery {
            target: target.clone(),
            sources,
            kind: opt_trimmed(args.kind.as_deref()).map(str::to_string),
            include_command_candidates: args.include_command_candidates.unwrap_or(false),
        };
        let page = engine
            .file_history_page(
                &query,
                clamp_limit(args.limit, EVENT_LIMIT_DEFAULT, EVENT_LIMIT_MAX),
                args.cursor.as_deref(),
            )
            .map_err(|error| error.to_string())?;
        let events = page
            .events
            .iter()
            .map(|hit| {
                let mut cloned = hit.hit.clone();
                cloned.target =
                    cloned.target.map(|target| truncate_chars(&target, EXCERPT_CHAR_CAP).0);
                let mut event = event_hit(cloned);
                event.evidence = Some(hit.evidence.clone());
                event
            })
            .collect::<Vec<_>>();
        let ordering = Some(
            "known_event_timestamp_desc_then_indexed_event_id_desc; unknown_timestamps_last"
                .to_string(),
        );
        if args.limit.is_some() || events.is_empty() {
            return Ok(EventList {
                message: events.is_empty().then(|| "No matching file evidence.".to_string()),
                events,
                target_file: Some(target),
                has_more: Some(page.next_cursor.is_some()),
                next_cursor: page.next_cursor,
                ordering,
                coverage: page.coverage,
            });
        }
        let total = events.len();
        for kept in (1..=total).rev() {
            let trimmed = kept < total;
            let has_more = trimmed || page.next_cursor.is_some();
            let next_cursor = if trimmed {
                Some(page.cursor_at(kept - 1).map_err(|error| error.to_string())?)
            } else {
                page.next_cursor.clone()
            };
            let mut candidate = EventList {
                message: None,
                events: events[..kept].to_vec(),
                target_file: Some(target.clone()),
                has_more: Some(has_more),
                next_cursor,
                ordering: ordering.clone(),
                coverage: page.coverage.clone(),
            };
            if serde_json::to_vec(&candidate).map_or(0, |bytes| bytes.len()) <= MCP_INLINE_MAX_BYTES
            {
                return Ok(candidate);
            }
            let min_floor: usize = candidate
                .events
                .iter()
                .filter_map(|event| event.summary.as_deref())
                .map(|summary| json_escaped_str_bytes(summary).min(96))
                .sum();
            let mut summaries: Vec<Option<String>> = candidate
                .events
                .iter_mut()
                .map(|event| event.summary.as_mut().map(std::mem::take))
                .collect();
            let mut skeleton = serde_json::to_vec(&candidate)
                .map_or(MCP_INLINE_MAX_BYTES + 1, |bytes| bytes.len());
            if skeleton.saturating_add(min_floor) > MCP_INLINE_MAX_BYTES {
                for event in &mut candidate.events {
                    event.title = truncate_json_bytes(&sanitize_lossy_text(&event.title), 120);
                }
                skeleton = serde_json::to_vec(&candidate)
                    .map_or(MCP_INLINE_MAX_BYTES + 1, |bytes| bytes.len());
            }
            if kept > 1 && skeleton.saturating_add(min_floor) > MCP_INLINE_MAX_BYTES {
                continue;
            }
            if skeleton < MCP_INLINE_MAX_BYTES {
                water_fill_optional(&mut summaries, MCP_INLINE_MAX_BYTES - skeleton);
                for (event, summary) in candidate.events.iter_mut().zip(summaries) {
                    event.summary = summary;
                }
                if enforce_inline_budget(&candidate, MCP_INLINE_MAX_BYTES).is_ok() {
                    return Ok(candidate);
                }
            }
        }
        return Err("File evidence metadata exceeds the inline byte budget. Set an explicit limit to read it.".to_string());
    }
    if args.include_command_candidates.is_some() || args.cursor.is_some() {
        return Err("include_command_candidates and cursor require target_project".to_string());
    }
    let kinds = match opt_trimmed(args.kind.as_deref()) {
        Some(kind) => vec![kind.to_string()],
        None => FILE_HISTORY_KINDS.iter().map(|kind| (*kind).to_string()).collect(),
    };
    let (scope, sources) = resolve_filters(store, args.project.as_deref(), args.source.as_deref())?;
    let hits = SearchEngine::new(&store.conn)
        .list_session_events(&SessionEventQuery {
            kinds: Some(kinds.as_slice()),
            target: path,
            sources: sources.as_deref(),
            scope: &scope,
            limit: clamp_limit(args.limit, EVENT_LIMIT_DEFAULT, EVENT_LIMIT_MAX),
        })
        .map_err(|error| error.to_string())?;
    let repo_hint = crate::team_federation::scope_repo_remote(&scope).map(str::to_string);
    let answer = crate::team_federation::file_history(
        path,
        repo_hint.as_deref(),
        clamp_limit(args.limit, EVENT_LIMIT_DEFAULT, EVENT_LIMIT_MAX) as u32,
    );
    let team = team::event_hits(answer.hits, path);
    let budget = inline_page_budget(args.limit, EVENT_LIMIT_DEFAULT, EVENT_LIMIT_MAX);
    if hits.is_empty() {
        let message = if store_is_empty(store) { EMPTY_INDEX } else { SEARCH_EMPTY };
        let message = match answer.notice {
            Some(notice) => format!("{message} {notice}"),
            None => message.to_string(),
        };
        let list = EventList { message: Some(message), events: Vec::new(), ..Default::default() };
        return team::merge_event_hits(list, team, budget);
    }
    let list = EventList {
        message: None,
        events: hits.into_iter().map(event_hit).collect(),
        ..Default::default()
    };
    let reserved = team::serialized_len(&team);
    let list = fit_event_list(list, budget.saturating_sub(reserved));
    team::merge_event_hits(list, team, budget)
}

pub(super) fn event_hit(hit: crate::db::search::SessionEventHit) -> EventHit {
    EventHit {
        session_id: hit.session.id.clone(),
        source: hit.session.source.clone(),
        project: hit.session.directory.clone(),
        title: session_title(&hit.session),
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

fn fit_event_list(mut list: EventList, budget: usize) -> EventList {
    if serde_json::to_vec(&list).map_or(0, |bytes| bytes.len()) <= budget {
        return list;
    }
    let mut summaries: Vec<Option<String>> =
        list.events.iter_mut().map(|event| event.summary.as_mut().map(std::mem::take)).collect();
    let mut skeleton = serde_json::to_vec(&list).map_or(budget, |bytes| bytes.len());
    if skeleton.saturating_add(2_400) > budget {
        for event in &mut list.events {
            event.title = truncate_json_bytes(&sanitize_lossy_text(&event.title), 120);
        }
        skeleton = serde_json::to_vec(&list).map_or(budget, |bytes| bytes.len());
    }
    if skeleton > budget {
        for event in &mut list.events {
            event.title = truncate_json_bytes(&event.title, 36);
            if let Some(project) = event.project.as_mut() {
                *project = truncate_json_bytes(project, 64);
            }
            if let Some(target) = event.target.as_mut() {
                *target = truncate_json_bytes(target, 96);
            }
        }
        skeleton = serde_json::to_vec(&list).map_or(budget, |bytes| bytes.len());
    }
    water_fill_optional(&mut summaries, budget.saturating_sub(skeleton));
    for (event, summary) in list.events.iter_mut().zip(summaries) {
        event.summary = summary;
    }
    list
}
