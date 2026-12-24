use std::collections::{HashMap, HashSet};
use std::path::Path;

use rusqlite::{Connection, params_from_iter};
use serde_json::Value;
use tracing::warn;

use super::events::{ChunkMessages, load_messages_and_events_chunk};
use super::schema::{
    HermesSchema, MAX_SQL_VARS_PER_BATCH, TokenTotals, non_empty, nonneg_i64, sqlite_ts_ms,
};
use super::usage::{append_summary_usage, load_model_usage_chunk};
use super::{EVENT_PARSER_VERSION, METADATA_PARSER_VERSION, SOURCE_ID, USAGE_PARSER_VERSION};
use crate::adapters::{RawSession, first_timestamp, last_timestamp};
use crate::types::{ParentLink, ParentRelation, RawUsageEvent, ThreadRole};

const RESET_END_REASONS: &[&str] =
    &["session_reset", "session_switch", "idle", "daily", "suspended", "resume_pending_expired"];

pub(super) struct SessionRow {
    pub(super) id: String,
    source: String,
    created_source: Option<String>,
    session_key: Option<String>,
    cwd: Option<String>,
    pub(super) model: Option<String>,
    model_config: Option<String>,
    pub(super) billing_provider: Option<String>,
    pub(super) billing_base_url: Option<String>,
    pub(super) billing_mode: Option<String>,
    parent_session_id: Option<String>,
    parent_end_reason: Option<String>,
    parent_ended_at: Option<i64>,
    parent_session_key: Option<String>,
    pub(super) started_at: Option<i64>,
    ended_at: Option<i64>,
    last_activity_at: Option<i64>,
    max_msg_ts: Option<i64>,
    max_usage_ts: Option<i64>,
    title: Option<String>,
    pub(super) tokens: TokenTotals,
    pub(super) api_call_count: i64,
}

impl SessionRow {
    pub(super) fn effective_updated_at(&self) -> Option<i64> {
        [self.started_at, self.ended_at, self.last_activity_at, self.max_msg_ts, self.max_usage_ts]
            .into_iter()
            .flatten()
            .max()
    }
}

pub(super) fn load_live_session_ids(
    conn: &Connection,
    schema: &HermesSchema,
) -> anyhow::Result<HashSet<String>> {
    let source_filter = if schema.session_cols.contains("source") {
        "WHERE COALESCE(source, '') != 'tool'"
    } else {
        ""
    };
    let mut stmt = conn.prepare(&format!("SELECT id FROM sessions {source_filter}"))?;
    let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
    Ok(rows.collect::<rusqlite::Result<HashSet<_>>>()?)
}

pub(super) fn load_session_rows(
    conn: &Connection,
    schema: &HermesSchema,
    since_ts: Option<i64>,
    target: Option<&str>,
) -> anyhow::Result<(Vec<SessionRow>, u32)> {
    let source_filter = if schema.session_cols.contains("source") {
        "AND COALESCE(s.source, '') != 'tool'"
    } else {
        ""
    };
    let usage_ts_expr = if schema.has_usage_table {
        "(SELECT MAX(COALESCE(u.last_seen, u.first_seen)) FROM session_model_usage u WHERE u.session_id = s.id)"
    } else {
        "NULL"
    };
    let msg_vis = schema.event_visibility_sql("m");
    let sql = format!(
        "SELECT
            s.id,
            {source},
            {created_source},
            {session_key},
            {cwd},
            {model},
            {model_config},
            {billing_provider},
            {billing_base_url},
            {billing_mode},
            {parent_id},
            {parent_end_reason},
            {parent_ended_at},
            {parent_session_key},
            {started_at},
            {ended_at},
            {last_activity_at},
            (SELECT MAX(m.timestamp) FROM messages m WHERE m.session_id = s.id AND {msg_vis}),
            {usage_ts_expr},
            {title},
            {input_tokens},
            {output_tokens},
            {cache_read_tokens},
            {cache_write_tokens},
            {reasoning_tokens},
            {api_call_count}
         FROM sessions s
         LEFT JOIN sessions p ON p.id = {parent_join}
         WHERE (?1 IS NULL OR s.id = ?1)
         {source_filter}
         ORDER BY s.id",
        source = schema.session_expr("source", "s", "'unknown'"),
        created_source = schema.session_expr("created_source", "s", "NULL"),
        session_key = schema.session_expr("session_key", "s", "NULL"),
        cwd = schema.session_expr("cwd", "s", "NULL"),
        model = schema.session_expr("model", "s", "NULL"),
        model_config = schema.session_expr("model_config", "s", "NULL"),
        billing_provider = schema.session_expr("billing_provider", "s", "NULL"),
        billing_base_url = schema.session_expr("billing_base_url", "s", "NULL"),
        billing_mode = schema.session_expr("billing_mode", "s", "NULL"),
        parent_id = schema.session_expr("parent_session_id", "s", "NULL"),
        parent_end_reason = schema.session_expr("end_reason", "p", "NULL"),
        parent_ended_at = schema.session_expr("ended_at", "p", "NULL"),
        parent_session_key = schema.session_expr("session_key", "p", "NULL"),
        started_at = schema.session_expr("started_at", "s", "NULL"),
        ended_at = schema.session_expr("ended_at", "s", "NULL"),
        last_activity_at = schema.session_expr("last_activity_at", "s", "NULL"),
        title = schema.session_expr("title", "s", "NULL"),
        input_tokens = schema.session_expr("input_tokens", "s", "0"),
        output_tokens = schema.session_expr("output_tokens", "s", "0"),
        cache_read_tokens = schema.session_expr("cache_read_tokens", "s", "0"),
        cache_write_tokens = schema.session_expr("cache_write_tokens", "s", "0"),
        reasoning_tokens = schema.session_expr("reasoning_tokens", "s", "0"),
        api_call_count = schema.session_expr("api_call_count", "s", "0"),
        parent_join = schema.session_expr("parent_session_id", "s", "NULL"),
    );

    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map([target], map_session_row)?;
    let mut sessions = Vec::new();
    for row in rows {
        match row {
            Ok(session) => sessions.push(session),
            Err(error) => warn!("skipping malformed Hermes session row: {error}"),
        }
    }

    let Some(cutoff) = since_ts else {
        return Ok((sessions, 0));
    };
    let before = sessions.len();
    sessions.retain(|row| row.effective_updated_at().is_none_or(|ts| ts >= cutoff));
    let filtered = u32::try_from(before.saturating_sub(sessions.len())).unwrap_or(u32::MAX);
    Ok((sessions, filtered))
}

fn map_session_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<SessionRow> {
    Ok(SessionRow {
        id: row.get(0)?,
        source: row.get::<_, Option<String>>(1)?.unwrap_or_else(|| "unknown".to_string()),
        created_source: row.get(2)?,
        session_key: row.get(3)?,
        cwd: row.get(4)?,
        model: row.get(5)?,
        model_config: row.get(6)?,
        billing_provider: row.get(7)?,
        billing_base_url: row.get(8)?,
        billing_mode: row.get(9)?,
        parent_session_id: row.get(10)?,
        parent_end_reason: row.get(11)?,
        parent_ended_at: sqlite_ts_ms(row, 12)?,
        parent_session_key: row.get(13)?,
        started_at: sqlite_ts_ms(row, 14)?,
        ended_at: sqlite_ts_ms(row, 15)?,
        last_activity_at: sqlite_ts_ms(row, 16)?,
        max_msg_ts: sqlite_ts_ms(row, 17)?,
        max_usage_ts: sqlite_ts_ms(row, 18)?,
        title: row.get(19)?,
        tokens: TokenTotals {
            input: nonneg_i64(row, 20)?,
            output: nonneg_i64(row, 21)?,
            cache_read: nonneg_i64(row, 22)?,
            cache_write: nonneg_i64(row, 23)?,
            reasoning: nonneg_i64(row, 24)?,
        },
        api_call_count: nonneg_i64(row, 25)?,
    })
}

pub(super) fn load_visible_message_counts(
    conn: &Connection,
    schema: &HermesSchema,
    session_ids: &[String],
) -> anyhow::Result<HashMap<String, u32>> {
    let mut counts = HashMap::new();
    let visibility = schema.message_visibility_sql("m");
    for chunk in session_ids.chunks(MAX_SQL_VARS_PER_BATCH) {
        let placeholders = std::iter::repeat_n("?", chunk.len()).collect::<Vec<_>>().join(", ");
        let sql = format!(
            "SELECT m.session_id, COUNT(*)
             FROM messages m
             WHERE m.session_id IN ({placeholders})
               AND m.role IN ('user', 'assistant')
               AND {visibility}
               AND NULLIF(TRIM(COALESCE(m.content, ''), char(9, 10, 11, 12, 13, 32)), '') IS NOT NULL
             GROUP BY m.session_id"
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(chunk.iter()), |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
        })?;
        for row in rows {
            let (sid, count) = row?;
            counts.insert(sid, u32::try_from(count.max(0)).unwrap_or(u32::MAX));
        }
    }
    Ok(counts)
}

pub(super) fn build_raw_sessions(
    conn: &Connection,
    db_path: &Path,
    schema: &HermesSchema,
    sessions: Vec<SessionRow>,
    include_events: bool,
) -> anyhow::Result<Vec<RawSession>> {
    if sessions.is_empty() {
        return Ok(Vec::new());
    }
    let session_ids: Vec<String> = sessions.iter().map(|s| s.id.clone()).collect();
    let source_path = db_path.to_str().map(str::to_string);
    let mut output = ChunkMessages { messages: HashMap::new(), events: HashMap::new() };
    let mut usage_map: HashMap<String, Vec<RawUsageEvent>> = HashMap::new();
    let mut main_usage_totals: HashMap<String, TokenTotals> = HashMap::new();
    let session_cwds: HashMap<&str, Option<&str>> =
        sessions.iter().map(|s| (s.id.as_str(), non_empty(s.cwd.as_deref()))).collect();
    let session_map: HashMap<&str, &SessionRow> =
        sessions.iter().map(|s| (s.id.as_str(), s)).collect();

    for chunk in session_ids.chunks(MAX_SQL_VARS_PER_BATCH) {
        load_messages_and_events_chunk(
            conn,
            schema,
            chunk,
            source_path.as_deref(),
            &session_cwds,
            include_events,
            &mut output,
        )?;
        if schema.has_usage_table {
            load_model_usage_chunk(
                conn,
                chunk,
                source_path.as_deref(),
                &session_map,
                &mut usage_map,
                &mut main_usage_totals,
            )?;
        }
    }

    let mut out = Vec::new();
    for session in sessions {
        let messages = output.messages.remove(&session.id).unwrap_or_default();
        let events = output.events.remove(&session.id).unwrap_or_default();
        let mut usage_events = usage_map.remove(&session.id).unwrap_or_default();
        let covered_main = main_usage_totals.remove(&session.id);
        append_summary_usage(&session, source_path.as_deref(), covered_main, &mut usage_events);

        if messages.is_empty() && usage_events.is_empty() && events.is_empty() {
            continue;
        }

        let updated_at = session.effective_updated_at();
        let first = first_timestamp(session.started_at, &messages, &usage_events, &events);
        let started_at = first.unwrap_or(0);
        let last = last_timestamp(
            session.ended_at.or(session.last_activity_at),
            &messages,
            &usage_events,
            &events,
        );
        let duration_minutes = match (first, last) {
            (Some(start), Some(end)) if end >= start => {
                u32::try_from(end.abs_diff(start) / 60_000).ok()
            }
            _ => None,
        };
        let entrypoint = session_entrypoint(&session);
        let (thread_role, parent_links) = classify_topology(&session);

        let mut raw = RawSession::search_only(
            session.id,
            non_empty(session.cwd.as_deref()).map(str::to_string),
            started_at,
            updated_at,
            entrypoint,
            messages,
        )
        .with_usage(usage_events, USAGE_PARSER_VERSION);
        raw.source_updated_at = updated_at;
        raw.source_file_path.clone_from(&source_path);
        raw.custom_title = non_empty(session.title.as_deref()).map(str::to_string);
        raw.duration_minutes = duration_minutes;
        raw.thread_role = thread_role;
        raw.parent_links = parent_links;
        raw.metadata_parser_version = Some(METADATA_PARSER_VERSION);
        raw.refresh_session_on_metadata_backfill = true;
        if include_events {
            raw = raw.with_events(events, EVENT_PARSER_VERSION);
        }
        out.push(raw);
    }

    Ok(out)
}

fn session_entrypoint(session: &SessionRow) -> Option<String> {
    let source = non_empty(Some(session.source.as_str()));
    let created = non_empty(session.created_source.as_deref());
    let chosen = match source {
        Some("local") => created.or(source),
        Some(other) => Some(other),
        None => created,
    };
    chosen.map(str::to_string)
}

fn classify_topology(session: &SessionRow) -> (Option<ThreadRole>, Vec<ParentLink>) {
    let config: Option<Value> =
        session.model_config.as_deref().and_then(|text| serde_json::from_str(text).ok());
    let config_str = |key: &str| {
        config
            .as_ref()
            .and_then(|value| value.get(key))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|id| !id.is_empty() && *id != session.id)
    };
    let parent_id = non_empty(session.parent_session_id.as_deref()).filter(|id| {
        if *id == session.id {
            warn!(session_id = %session.id, "ignoring self-referential Hermes parent_session_id");
            false
        } else {
            true
        }
    });
    let branched_from = config_str("_branched_from");
    let reset_from = config_str("_reset_from");
    let delegate_from = config_str("_delegate_from");
    let is_subagent_source = session.source == "subagent";

    if let Some(target) = branched_from.or_else(|| {
        let parent = parent_id?;
        let ended_branch = session.parent_end_reason.as_deref() == Some("branched");
        let after_parent = match (session.started_at, session.parent_ended_at) {
            (Some(started), Some(ended)) => started >= ended,
            _ => false,
        };
        (ended_branch && after_parent).then_some(parent)
    }) {
        return (
            None,
            vec![ParentLink {
                relation: ParentRelation::Fork,
                source: SOURCE_ID.to_string(),
                source_id: target.to_string(),
                parent_action_id: None,
            }],
        );
    }

    if let Some(target) = reset_from.or_else(|| {
        let parent = parent_id?;
        let reset_reason = session
            .parent_end_reason
            .as_deref()
            .is_some_and(|reason| RESET_END_REASONS.contains(&reason));
        let same_key = non_empty(session.session_key.as_deref()).is_some()
            && non_empty(session.session_key.as_deref())
                == non_empty(session.parent_session_key.as_deref());
        (reset_reason && same_key).then_some(parent)
    }) {
        return (
            None,
            vec![ParentLink {
                relation: ParentRelation::Fork,
                source: SOURCE_ID.to_string(),
                source_id: target.to_string(),
                parent_action_id: None,
            }],
        );
    }

    if let Some(target) = delegate_from {
        return (
            Some(ThreadRole::Subagent),
            vec![ParentLink {
                relation: ParentRelation::Spawn,
                source: SOURCE_ID.to_string(),
                source_id: target.to_string(),
                parent_action_id: None,
            }],
        );
    }

    if let Some(parent) = parent_id {
        if session.parent_end_reason.as_deref() == Some("compression") {
            let role = is_subagent_source.then_some(ThreadRole::Subagent);
            return (
                role,
                vec![ParentLink {
                    relation: ParentRelation::Resume,
                    source: SOURCE_ID.to_string(),
                    source_id: parent.to_string(),
                    parent_action_id: None,
                }],
            );
        }
        return (
            Some(ThreadRole::Subagent),
            vec![ParentLink {
                relation: ParentRelation::Spawn,
                source: SOURCE_ID.to_string(),
                source_id: parent.to_string(),
                parent_action_id: None,
            }],
        );
    }

    (Some(if is_subagent_source { ThreadRole::Subagent } else { ThreadRole::Primary }), Vec::new())
}
