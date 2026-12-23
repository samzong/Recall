mod excerpt;
mod sql;
mod types;

use std::collections::{BTreeMap, HashMap, HashSet};

use rusqlite::OptionalExtension;

use self::excerpt::{clean_excerpt, truncate_chars_plain};
use self::sql::{
    PairedCallMeta, SummaryLoad, TextMatcher, build_tool_call_sql, encode_event_ref,
    find_next_same_tool, is_anyhow_sqlite_interrupted, is_sqlite_interrupted,
    load_event_summary_bounded, lookup_paired_call, normalize_status_label, resolve_call_kind,
};
pub(crate) use self::types::{
    NextSameTool, ToolCallGroupBy, ToolCallHit, ToolCallKindFilter, ToolCallSearchQuery,
    ToolCallSearchResult, ToolCallSessionBucket, ToolCallStatusFilter, ToolCallToolBucket,
};
use super::SearchEngine;
use super::neighbors::{MAX_AROUND_NEIGHBORS, load_neighbors};
use super::regex_match::budget::{InterruptGuard, RegexScanBudget, ScanTracker};

const TARGET_EXCERPT_CHARS: usize = 200;
const ERROR_EXCERPT_CHARS: usize = 200;

struct RawCandidate {
    event_id: i64,
    session_id: String,
    source: String,
    project: Option<String>,
    title: String,
    event_seq: u32,
    timestamp: Option<i64>,
    kind: String,
    name: Option<String>,
    status: Option<String>,
    target: Option<String>,
    message_seq: Option<u32>,
    tool_call_id: Option<String>,
    summary: Option<String>,
    payload_state: i64,
}

impl SearchEngine<'_> {
    pub(crate) fn search_tool_calls(
        &self,
        query: &ToolCallSearchQuery,
    ) -> anyhow::Result<ToolCallSearchResult> {
        self.search_tool_calls_with_budget(query, RegexScanBudget::default())
    }

    pub(in crate::db::search) fn search_tool_calls_with_budget(
        &self,
        query: &ToolCallSearchQuery,
        budget: RegexScanBudget,
    ) -> anyhow::Result<ToolCallSearchResult> {
        anyhow::ensure!((1..=50).contains(&query.limit), "limit must be between 1 and 50");
        anyhow::ensure!(
            query.around <= MAX_AROUND_NEIGHBORS,
            "around must be between 0 and {MAX_AROUND_NEIGHBORS}"
        );
        if query.around > 0 && query.group_by != ToolCallGroupBy::Events {
            anyhow::bail!("around is only supported when group_by=events");
        }
        let matcher = TextMatcher::compile(query.query.as_deref(), query.match_mode)?;
        let scan_payloads = matcher.is_some()
            && (query.status == ToolCallStatusFilter::Error
                || query.session_ids.as_ref().is_some_and(|ids| !ids.is_empty()));
        let search_scope =
            matcher.as_ref().map(|_| if scan_payloads { "payload" } else { "metadata_only" });

        let _snapshot =
            self.conn.is_autocommit().then(|| self.conn.unchecked_transaction()).transpose()?;
        let index_id: Option<String> = self
            .conn
            .query_row("SELECT index_id FROM file_history_state WHERE id = 1", [], |row| row.get(0))
            .optional()?;

        let normalized_tools: HashSet<String> = query
            .tools
            .iter()
            .map(|t| t.trim().to_ascii_lowercase())
            .filter(|t| !t.is_empty())
            .collect();

        let (sql_text, params) = build_tool_call_sql(query);
        let mut tracker = ScanTracker::new(budget);
        let _interrupt =
            InterruptGuard::start(self.conn.get_interrupt_handle(), budget.max_duration);
        let mut stmt = self.conn.prepare(&sql_text)?;
        let param_refs: Vec<&dyn rusqlite::types::ToSql> =
            params.iter().map(std::convert::AsRef::as_ref).collect();
        let mut rows = match stmt.query(param_refs.as_slice()) {
            Ok(rows) => rows,
            Err(err) if is_sqlite_interrupted(&err) => {
                return Ok(empty_incomplete_result(query, search_scope));
            }
            Err(err) => return Err(err.into()),
        };

        let mut pair_cache: HashMap<(String, String), Option<PairedCallMeta>> = HashMap::new();
        let mut scan_complete = true;
        let mut calls: Vec<ToolCallHit> = Vec::new();
        let mut tool_agg: BTreeMap<String, (u64, HashSet<String>, Vec<String>)> = BTreeMap::new();
        let mut session_agg: HashMap<String, ToolCallSessionBucket> = HashMap::new();
        let mut total_calls: u64 = 0;
        let mut unique_sessions: HashSet<String> = HashSet::new();

        loop {
            let row = match rows.next() {
                Ok(Some(row)) => row,
                Ok(None) => break,
                Err(err) if is_sqlite_interrupted(&err) => {
                    scan_complete = false;
                    break;
                }
                Err(err) => return Err(err.into()),
            };

            let candidate = RawCandidate {
                event_id: row.get(0)?,
                session_id: row.get(1)?,
                source: row.get(2)?,
                project: row.get(3)?,
                title: row.get(4)?,
                event_seq: row.get(5)?,
                timestamp: row.get(6)?,
                kind: row.get(7)?,
                name: row.get(8)?,
                status: row.get(9)?,
                target: row.get(10)?,
                message_seq: row.get(11)?,
                tool_call_id: row.get(12)?,
                summary: row.get(13)?,
                payload_state: row.get(14)?,
            };

            let paired = if candidate.kind == "tool_result" {
                if let Some(call_id) = candidate.tool_call_id.as_deref() {
                    match lookup_paired_call(
                        self.conn,
                        &mut pair_cache,
                        &candidate.session_id,
                        call_id,
                    ) {
                        Ok(meta) => meta,
                        Err(err) if is_anyhow_sqlite_interrupted(&err) => {
                            scan_complete = false;
                            break;
                        }
                        Err(err) => return Err(err),
                    }
                } else {
                    None
                }
            } else {
                None
            };

            let tool = paired
                .as_ref()
                .and_then(|meta| meta.name.as_deref())
                .or(candidate.name.as_deref())
                .filter(|name| !name.trim().is_empty())
                .unwrap_or("unknown")
                .to_string();

            if !normalized_tools.is_empty()
                && !normalized_tools.contains(&tool.to_ascii_lowercase())
            {
                if tracker.tick_skip().is_err() {
                    scan_complete = false;
                    break;
                }
                continue;
            }

            let resolved_kind = resolve_call_kind(
                paired.as_ref().map_or(candidate.kind.as_str(), |meta| meta.kind.as_str()),
            );
            if let Some(wanted_kind) = query.kind
                && resolved_kind != wanted_kind.as_str()
            {
                if tracker.tick_skip().is_err() {
                    scan_complete = false;
                    break;
                }
                continue;
            }

            let target =
                paired.as_ref().and_then(|meta| meta.target.clone()).or(candidate.target.clone());
            let message_seq =
                candidate.message_seq.or_else(|| paired.as_ref().and_then(|meta| meta.message_seq));

            let mut loaded_summary: Option<Option<String>> = None;
            if let Some(text_matcher) = &matcher {
                let mut matched = text_matcher.matches(&tool)
                    || target.as_deref().is_some_and(|t| text_matcher.matches(t));
                if !matched && scan_payloads {
                    let summary_text = match load_event_summary_bounded(
                        self.conn,
                        candidate.event_id,
                        candidate.payload_state,
                        candidate.summary.as_deref(),
                        &mut tracker,
                    )? {
                        SummaryLoad::Loaded(text) => text,
                        SummaryLoad::BudgetExceeded | SummaryLoad::Interrupted => {
                            scan_complete = false;
                            break;
                        }
                    };
                    if let Some(ref text) = summary_text {
                        matched = text_matcher.matches(text);
                    }
                    loaded_summary = Some(summary_text);
                } else if tracker.tick_skip().is_err() {
                    scan_complete = false;
                    break;
                }
                if !matched {
                    continue;
                }
            } else if tracker.tick_skip().is_err() {
                scan_complete = false;
                break;
            }

            let normalized_status = normalize_status_label(candidate.status.as_deref());
            let event_ref = encode_event_ref(index_id.as_deref(), candidate.event_id);

            match query.group_by {
                ToolCallGroupBy::Events => {
                    let raw_summary = match loaded_summary {
                        Some(text) => text,
                        None => match load_event_summary_bounded(
                            self.conn,
                            candidate.event_id,
                            candidate.payload_state,
                            candidate.summary.as_deref(),
                            &mut tracker,
                        )? {
                            SummaryLoad::Loaded(text) => text,
                            SummaryLoad::BudgetExceeded | SummaryLoad::Interrupted => {
                                scan_complete = false;
                                break;
                            }
                        },
                    };
                    let prefer_tail = normalized_status.as_deref() == Some("error");
                    let error_excerpt = raw_summary
                        .as_deref()
                        .and_then(|text| clean_excerpt(text, ERROR_EXCERPT_CHARS, prefer_tail));
                    let next_same_tool = match find_next_same_tool(
                        self.conn,
                        &mut pair_cache,
                        &candidate.session_id,
                        candidate.event_seq,
                        candidate.tool_call_id.as_deref(),
                        &tool,
                    ) {
                        Ok(next) => next,
                        Err(err) if is_anyhow_sqlite_interrupted(&err) => {
                            scan_complete = false;
                            break;
                        }
                        Err(err) => return Err(err),
                    };
                    let (context_before, context_after) = match (query.around, message_seq) {
                        (around, Some(seq)) if around > 0 => {
                            match load_neighbors(self.conn, &candidate.session_id, seq, around) {
                                Ok(neighbors) => neighbors,
                                Err(err) if is_anyhow_sqlite_interrupted(&err) => {
                                    scan_complete = false;
                                    break;
                                }
                                Err(err) => return Err(err),
                            }
                        }
                        _ => (Vec::new(), Vec::new()),
                    };
                    calls.push(ToolCallHit {
                        session_id: candidate.session_id,
                        source: candidate.source,
                        project: candidate.project,
                        title: candidate.title,
                        timestamp: candidate.timestamp,
                        event_seq: candidate.event_seq,
                        tool,
                        kind: resolved_kind.to_string(),
                        target: target
                            .as_deref()
                            .map(|t| truncate_chars_plain(t, TARGET_EXCERPT_CHARS)),
                        status: normalized_status,
                        error_excerpt,
                        event_ref,
                        message_seq,
                        next_same_tool,
                        context_before,
                        context_after,
                    });
                    if calls.len() >= query.limit {
                        break;
                    }
                }
                ToolCallGroupBy::Tool => {
                    total_calls += 1;
                    unique_sessions.insert(candidate.session_id.clone());
                    let entry =
                        tool_agg.entry(tool).or_insert_with(|| (0, HashSet::new(), Vec::new()));
                    entry.0 += 1;
                    if entry.1.insert(candidate.session_id.clone()) && entry.2.len() < 3 {
                        entry.2.push(candidate.session_id);
                    }
                }
                ToolCallGroupBy::Session => {
                    total_calls += 1;
                    unique_sessions.insert(candidate.session_id.clone());
                    session_agg
                        .entry(candidate.session_id.clone())
                        .and_modify(|bucket| {
                            bucket.count += 1;
                        })
                        .or_insert_with(|| ToolCallSessionBucket {
                            session_id: candidate.session_id,
                            source: candidate.source,
                            project: candidate.project,
                            title: candidate.title,
                            count: 1,
                            last_timestamp: candidate.timestamp,
                            latest_event_ref: event_ref,
                        });
                }
            }
        }

        let (tool_buckets, session_buckets, buckets_truncated, total_calls_opt, total_sessions_opt) =
            match query.group_by {
                ToolCallGroupBy::Events => (Vec::new(), Vec::new(), false, None, None),
                ToolCallGroupBy::Tool => {
                    let mut buckets: Vec<ToolCallToolBucket> = tool_agg
                        .into_iter()
                        .map(|(tool, (count, sessions, top_session_ids))| ToolCallToolBucket {
                            tool,
                            count,
                            sessions: sessions.len() as u64,
                            top_session_ids,
                        })
                        .collect();
                    buckets.sort_by(|a, b| {
                        b.count
                            .cmp(&a.count)
                            .then_with(|| b.sessions.cmp(&a.sessions))
                            .then_with(|| a.tool.cmp(&b.tool))
                    });
                    let truncated = buckets.len() > query.limit;
                    buckets.truncate(query.limit);
                    (
                        buckets,
                        Vec::new(),
                        truncated,
                        Some(total_calls),
                        Some(unique_sessions.len() as u64),
                    )
                }
                ToolCallGroupBy::Session => {
                    let mut buckets: Vec<ToolCallSessionBucket> =
                        session_agg.into_values().collect();
                    buckets.sort_by(|a, b| {
                        b.last_timestamp
                            .cmp(&a.last_timestamp)
                            .then_with(|| b.count.cmp(&a.count))
                            .then_with(|| a.session_id.cmp(&b.session_id))
                    });
                    let truncated = buckets.len() > query.limit;
                    buckets.truncate(query.limit);
                    (
                        Vec::new(),
                        buckets,
                        truncated,
                        Some(total_calls),
                        Some(unique_sessions.len() as u64),
                    )
                }
            };

        Ok(ToolCallSearchResult {
            index_scope: "local_only",
            status: query.status.as_str(),
            group_by: query.group_by.as_str(),
            search_scope,
            scan_complete,
            total_calls: total_calls_opt,
            total_sessions: total_sessions_opt,
            buckets_truncated,
            calls,
            tool_buckets,
            session_buckets,
        })
    }
}

fn empty_incomplete_result(
    query: &ToolCallSearchQuery,
    search_scope: Option<&'static str>,
) -> ToolCallSearchResult {
    ToolCallSearchResult {
        index_scope: "local_only",
        status: query.status.as_str(),
        group_by: query.group_by.as_str(),
        search_scope,
        scan_complete: false,
        total_calls: (query.group_by != ToolCallGroupBy::Events).then_some(0),
        total_sessions: (query.group_by != ToolCallGroupBy::Events).then_some(0),
        buckets_truncated: false,
        calls: Vec::new(),
        tool_buckets: Vec::new(),
        session_buckets: Vec::new(),
    }
}

#[cfg(test)]
mod tests;
