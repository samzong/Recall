use std::collections::HashMap;
use std::fmt::Write as _;

use regex_automata::meta::Regex;
use rusqlite::{OptionalExtension, params};

use super::super::TimeRange;
use super::super::filters::{MatchMode, contains_unicode_ci};
use super::super::regex_match::budget::ScanTracker;
use super::super::regex_match::compile_bounded_regex;
use super::{NextSameTool, ToolCallSearchQuery, ToolCallStatusFilter};
use crate::db::event_store::{EventReference, payload};

type SqlParam = Box<dyn rusqlite::types::ToSql>;

const NEXT_SAME_TOOL_SCAN_LIMIT: i64 = 128;

pub(super) enum TextMatcher {
    Literal(String),
    Regex(Regex),
}

impl TextMatcher {
    pub(super) fn compile(query: Option<&str>, mode: MatchMode) -> anyhow::Result<Option<Self>> {
        let Some(raw) = query else {
            return Ok(None);
        };
        match mode {
            MatchMode::Literal => {
                let trimmed = raw.trim();
                if trimmed.is_empty() {
                    return Ok(None);
                }
                Ok(Some(Self::Literal(trimmed.to_string())))
            }
            MatchMode::Regex => {
                if raw.is_empty() {
                    return Ok(None);
                }
                Ok(Some(Self::Regex(compile_bounded_regex(raw)?)))
            }
            MatchMode::Keywords | MatchMode::All => {
                anyhow::bail!("tool call search supports only match=literal or match=regex")
            }
        }
    }

    pub(super) fn matches(&self, text: &str) -> bool {
        match self {
            Self::Literal(needle) => contains_unicode_ci(text, needle),
            Self::Regex(regex) => regex.is_match(text),
        }
    }
}

#[derive(Clone)]
pub(super) struct PairedCallMeta {
    pub(super) kind: String,
    pub(super) name: Option<String>,
    pub(super) target: Option<String>,
    pub(super) message_seq: Option<u32>,
}

pub(super) fn build_tool_call_sql(query: &ToolCallSearchQuery) -> (String, Vec<SqlParam>) {
    let mut sql = String::from(
        "SELECT e.id, e.session_id, s.source, s.directory,
                COALESCE(NULLIF(TRIM(s.custom_title), ''), s.title),
                e.event_seq, e.timestamp, e.kind, e.name, e.status, e.target,
                e.message_seq, e.tool_call_id, e.summary, e.payload_state
         FROM session_events e
         JOIN sessions s ON s.id = e.session_id
         WHERE COALESCE(e.visibility, 'visible') = 'visible'",
    );
    let mut params: Vec<SqlParam> = Vec::new();
    let mut param_idx = 1;

    match query.status {
        ToolCallStatusFilter::Error => {
            sql.push_str(
                " AND e.status IN ('error', 'failed')
                  AND e.kind IN ('tool_result', 'tool_call', 'command', 'file_change')
                  AND (e.kind = 'tool_result' OR e.tool_call_id IS NULL OR NOT EXISTS (
                      SELECT 1 FROM session_events r
                      WHERE r.session_id = e.session_id
                        AND r.tool_call_id = e.tool_call_id
                        AND r.kind = 'tool_result'
                        AND r.status IN ('error', 'failed')
                  ))",
            );
        }
        ToolCallStatusFilter::Success => {
            sql.push_str(
                " AND e.status IN ('success', 'completed')
                  AND e.kind IN ('tool_result', 'tool_call', 'command', 'file_change')
                  AND (e.kind = 'tool_result' OR e.tool_call_id IS NULL OR NOT EXISTS (
                      SELECT 1 FROM session_events r
                      WHERE r.session_id = e.session_id
                        AND r.tool_call_id = e.tool_call_id
                        AND r.kind = 'tool_result'
                  ))",
            );
        }
        ToolCallStatusFilter::Cancelled => {
            sql.push_str(
                " AND e.status IN ('cancelled', 'canceled')
                  AND e.kind IN ('tool_result', 'tool_call', 'command', 'file_change')
                  AND (e.kind = 'tool_result' OR e.tool_call_id IS NULL OR NOT EXISTS (
                      SELECT 1 FROM session_events r
                      WHERE r.session_id = e.session_id
                        AND r.tool_call_id = e.tool_call_id
                        AND r.kind = 'tool_result'
                  ))",
            );
        }
        ToolCallStatusFilter::Any => {
            sql.push_str(
                " AND (
                      e.kind = 'tool_result'
                      OR (
                          e.kind IN ('tool_call', 'command')
                          AND (e.tool_call_id IS NULL OR NOT EXISTS (
                              SELECT 1 FROM session_events r
                              WHERE r.session_id = e.session_id
                                AND r.tool_call_id = e.tool_call_id
                                AND r.kind = 'tool_result'
                          ))
                      )
                  )",
            );
        }
    }

    crate::db::project_store::apply_scope_filters(
        &mut sql,
        &mut params,
        &mut param_idx,
        query.sources.as_deref(),
        TimeRange::All,
        &query.scope,
    );

    if let Some(thread_role) = query.thread_role {
        sql.push_str(thread_role.sql_predicate());
    }

    if let Some(session_ids) = query.session_ids.as_deref()
        && !session_ids.is_empty()
    {
        let placeholders: Vec<String> =
            (0..session_ids.len()).map(|offset| format!("?{}", param_idx + offset)).collect();
        let _formatted = write!(sql, " AND e.session_id IN ({})", placeholders.join(", "));
        for id in session_ids {
            params.push(Box::new(id.clone()));
        }
        param_idx += session_ids.len();
    }
    if let Some(excluded) = query.excluded_session_id.as_deref() {
        let _formatted = write!(sql, " AND s.id != ?{param_idx}");
        params.push(Box::new(excluded.to_string()));
        param_idx += 1;
    }

    let effective_since = query.time_bounds.since_ms.or_else(|| query.time_range.millis_ago());
    if let Some(since_ms) = effective_since {
        let _formatted =
            write!(sql, " AND e.timestamp IS NOT NULL AND e.timestamp >= ?{param_idx}");
        params.push(Box::new(since_ms));
        param_idx += 1;
    }
    if let Some(until_ms) = query.time_bounds.until_ms {
        let _formatted = write!(sql, " AND e.timestamp IS NOT NULL AND e.timestamp < ?{param_idx}");
        params.push(Box::new(until_ms));
    }

    sql.push_str(" ORDER BY COALESCE(e.timestamp, 0) DESC, e.id DESC");
    (sql, params)
}

pub(super) fn lookup_paired_call(
    conn: &rusqlite::Connection,
    cache: &mut HashMap<(String, String), Option<PairedCallMeta>>,
    session_id: &str,
    tool_call_id: &str,
) -> anyhow::Result<Option<PairedCallMeta>> {
    let key = (session_id.to_string(), tool_call_id.to_string());
    if let Some(cached) = cache.get(&key) {
        return Ok(cached.clone());
    }
    let mut stmt = conn.prepare_cached(
        "SELECT kind, name, target, message_seq
         FROM session_events
         WHERE session_id = ?1 AND tool_call_id = ?2 AND kind != 'tool_result'
         ORDER BY event_seq ASC
         LIMIT 1",
    )?;
    let meta = stmt
        .query_row(params![session_id, tool_call_id], |row| {
            Ok(PairedCallMeta {
                kind: row.get(0)?,
                name: row.get(1)?,
                target: row.get(2)?,
                message_seq: row.get(3)?,
            })
        })
        .optional()?;
    cache.insert(key, meta.clone());
    Ok(meta)
}

pub(super) fn find_next_same_tool(
    conn: &rusqlite::Connection,
    cache: &mut HashMap<(String, String), Option<PairedCallMeta>>,
    session_id: &str,
    after_event_seq: u32,
    current_tool_call_id: Option<&str>,
    tool: &str,
) -> anyhow::Result<Option<NextSameTool>> {
    let mut stmt = conn.prepare_cached(
        "SELECT e.event_seq, e.kind, e.name, e.status, e.tool_call_id
         FROM session_events e
         WHERE e.session_id = ?1 AND e.event_seq > ?2
           AND COALESCE(e.visibility, 'visible') = 'visible'
           AND (
               e.kind = 'tool_result'
               OR (
                   e.kind IN ('tool_call', 'command', 'file_change')
                   AND e.status IS NOT NULL
                   AND (e.tool_call_id IS NULL OR NOT EXISTS (
                       SELECT 1 FROM session_events r
                       WHERE r.session_id = e.session_id
                         AND r.tool_call_id = e.tool_call_id
                         AND r.kind = 'tool_result'
                   ))
               )
           )
         ORDER BY e.event_seq ASC
         LIMIT ?3",
    )?;
    let rows = stmt
        .query_map(params![session_id, after_event_seq, NEXT_SAME_TOOL_SCAN_LIMIT], |row| {
            Ok((
                row.get::<_, u32>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, Option<String>>(3)?,
                row.get::<_, Option<String>>(4)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;

    for (event_seq, kind, name, status, tool_call_id) in rows {
        if current_tool_call_id.is_some() && tool_call_id.as_deref() == current_tool_call_id {
            continue;
        }
        let resolved_name = if kind == "tool_result" {
            if let Some(call_id) = tool_call_id.as_deref() {
                lookup_paired_call(conn, cache, session_id, call_id)?
                    .and_then(|meta| meta.name)
                    .or(name)
            } else {
                name
            }
        } else {
            name
        };
        if resolved_name.as_deref().is_some_and(|candidate| candidate.eq_ignore_ascii_case(tool)) {
            return Ok(Some(NextSameTool {
                status: normalize_status_label(status.as_deref()),
                event_seq,
            }));
        }
    }
    Ok(None)
}

pub(super) enum SummaryLoad {
    Loaded(Option<String>),
    BudgetExceeded,
    Interrupted,
}

pub(super) fn load_event_summary_bounded(
    conn: &rusqlite::Connection,
    event_id: i64,
    payload_state: i64,
    inline_summary: Option<&str>,
    tracker: &mut ScanTracker,
) -> anyhow::Result<SummaryLoad> {
    if payload_state == 0 {
        let bytes = inline_summary.map_or(0, str::len);
        if tracker.charge(bytes).is_err() {
            return Ok(SummaryLoad::BudgetExceeded);
        }
        return Ok(SummaryLoad::Loaded(inline_summary.map(str::to_string)));
    }
    let mut stmt =
        conn.prepare_cached("SELECT raw_bytes FROM session_event_payloads WHERE event_id = ?1")?;
    let raw_bytes: Option<u64> = match stmt.query_row([event_id], |row| row.get(0)).optional() {
        Ok(value) => value,
        Err(err) if is_sqlite_interrupted(&err) => return Ok(SummaryLoad::Interrupted),
        Err(err) => return Err(err.into()),
    };
    let charge_bytes = raw_bytes.map_or(0, |n| usize::try_from(n).unwrap_or(usize::MAX));
    if tracker.charge(charge_bytes).is_err() {
        return Ok(SummaryLoad::BudgetExceeded);
    }
    match payload::read(conn, event_id) {
        Ok((_, summary)) => Ok(SummaryLoad::Loaded(summary)),
        Err(err) if is_sqlite_interrupted(&err) => Ok(SummaryLoad::Interrupted),
        Err(err) => Err(err.into()),
    }
}

pub(super) fn is_anyhow_sqlite_interrupted(err: &anyhow::Error) -> bool {
    err.chain()
        .any(|cause| cause.downcast_ref::<rusqlite::Error>().is_some_and(is_sqlite_interrupted))
}

pub(super) fn resolve_call_kind(kind: &str) -> &'static str {
    if kind == "command" { "command" } else { "tool_call" }
}

pub(super) fn normalize_status_label(status: Option<&str>) -> Option<String> {
    let raw = status?.trim();
    if raw.is_empty() {
        return None;
    }
    let normalized = match raw.to_ascii_lowercase().as_str() {
        "error" | "failed" => "error",
        "success" | "completed" => "success",
        "cancelled" | "canceled" => "cancelled",
        _ => raw,
    };
    Some(normalized.to_string())
}

pub(super) fn encode_event_ref(index_id: Option<&str>, event_id: i64) -> Option<String> {
    let index_id = index_id?;
    serde_json::to_string(&EventReference { version: 1, index_id: index_id.to_string(), event_id })
        .ok()
}

pub(super) fn clean_excerpt(raw: &str, max_chars: usize) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let extracted = if trimmed.starts_with('[')
        && let Ok(serde_json::Value::Array(items)) =
            serde_json::from_str::<serde_json::Value>(trimmed)
    {
        let mut parts: Vec<&str> = items
            .iter()
            .filter_map(|item| item.get("text").and_then(serde_json::Value::as_str))
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .collect();
        if parts.len() > 1
            && (parts[0].starts_with("Script failed") || parts[0].starts_with("Script completed"))
        {
            parts.remove(0);
        }
        if parts.is_empty() { trimmed.to_string() } else { parts.join("\n") }
    } else {
        trimmed.to_string()
    };
    let clean = strip_leading_timestamp_headers(extracted.trim());
    if clean.is_empty() { None } else { Some(truncate_chars_plain(clean, max_chars)) }
}

fn strip_leading_timestamp_headers(mut text: &str) -> &str {
    loop {
        if let Some(rest) =
            text.strip_prefix("Created At:").or_else(|| text.strip_prefix("Completed At:"))
            && let Some((_, after)) = rest.split_once('\n')
        {
            text = after.trim_start();
            continue;
        }
        return text;
    }
}

pub(super) fn truncate_chars_plain(text: &str, max_chars: usize) -> String {
    let mut chars = text.chars();
    let mut kept: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        kept.push('…');
    }
    kept
}

pub(super) fn is_sqlite_interrupted(error: &rusqlite::Error) -> bool {
    matches!(
        error,
        rusqlite::Error::SqliteFailure(err, _)
            if err.code == rusqlite::ErrorCode::OperationInterrupted
    )
}
