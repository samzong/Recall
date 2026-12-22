use std::collections::HashMap;
use std::fmt::Write as _;

use super::{
    FileHistoryCoverage, FileHistoryQuery, SearchEngine, apply_event_time_bounds,
    file_history_parameters, file_history_predicate,
};
use crate::db::search::query::{apply_filters, apply_target_path_match};
use crate::db::search::{SearchFilters, SessionEventQuery};

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct FileHistorySessionRollup {
    pub(crate) session_id: String,
    pub(crate) source: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) project: Option<String>,
    pub(crate) title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) first_timestamp: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) last_timestamp: Option<i64>,
    pub(crate) writes: u64,
    pub(crate) reads: u64,
    pub(crate) commands: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) latest_event_ref: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) discussion_seq: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FileHistorySessionSummary {
    pub(crate) total_events: u64,
    pub(crate) total_writes: u64,
    pub(crate) total_reads: u64,
    pub(crate) total_sessions: u64,
    pub(crate) sessions: Vec<FileHistorySessionRollup>,
    pub(crate) coverage: Option<FileHistoryCoverage>,
}

struct RollupAccumulator {
    session_id: String,
    source: String,
    project: Option<String>,
    title: String,
    first_ts: Option<i64>,
    last_ts: Option<i64>,
    writes: u64,
    reads: u64,
    commands: u64,
    latest_event_id: i64,
    latest_event_ts: Option<i64>,
    discussion_seq: Option<u32>,
}

impl SearchEngine<'_> {
    pub(crate) fn file_history_sessions(
        &self,
        query: &FileHistoryQuery,
        limit: usize,
    ) -> anyhow::Result<FileHistorySessionSummary> {
        anyhow::ensure!((1..=50).contains(&limit), "file history limit must be between 1 and 50");
        let tx = self.conn.unchecked_transaction()?;
        let mut parameters = file_history_parameters(query);
        let mut filter = format!(
            "e.id IN (SELECT f.event_id FROM event_files f WHERE {})",
            file_history_predicate()
        );
        if let Some(kind) = &query.kind {
            parameters.push(Box::new(kind.clone()));
            write!(filter, " AND e.kind = ?{}", parameters.len())?;
        }
        if let Some(sources) = &query.sources {
            if sources.is_empty() {
                filter.push_str(" AND 0");
            } else {
                let placeholders = sources
                    .iter()
                    .map(|source| {
                        parameters.push(Box::new(source.clone()));
                        format!("?{}", parameters.len())
                    })
                    .collect::<Vec<_>>();
                write!(filter, " AND e.source IN ({})", placeholders.join(","))?;
            }
        }
        let mut param_idx = parameters.len() + 1;
        apply_event_time_bounds(&mut filter, &mut parameters, &mut param_idx, query.time_bounds);

        let sql = format!(
            "SELECT e.id, e.session_id, s.source, s.directory, s.title, s.custom_title, e.kind, e.timestamp, e.message_seq
             FROM session_events e NOT INDEXED
             JOIN sessions s ON s.id = e.session_id
             WHERE {filter}
             ORDER BY (e.timestamp IS NULL), COALESCE(e.timestamp, 0) DESC, e.id DESC"
        );
        let refs: Vec<&dyn rusqlite::types::ToSql> = parameters.iter().map(AsRef::as_ref).collect();
        let mut stmt = tx.prepare(&sql)?;
        let rows = stmt.query_map(refs.as_slice(), |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, Option<String>>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, Option<String>>(5)?,
                row.get::<_, String>(6)?,
                row.get::<_, Option<i64>>(7)?,
                row.get::<_, Option<u32>>(8)?,
            ))
        })?;
        let mut acc = HashMap::<String, RollupAccumulator>::new();
        let mut total_events = 0_u64;
        let mut total_writes = 0_u64;
        let mut total_reads = 0_u64;
        for row in rows {
            let (event_id, session_id, source, project, title, custom_title, kind, ts, message_seq) =
                row?;
            total_events += 1;
            match kind.as_str() {
                "file_write" => total_writes += 1,
                "file_read" => total_reads += 1,
                _ => {}
            }
            let display_title = custom_title
                .as_deref()
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .unwrap_or(&title)
                .to_string();
            let entry = acc.entry(session_id.clone()).or_insert_with(|| RollupAccumulator {
                session_id,
                source,
                project,
                title: display_title,
                first_ts: ts,
                last_ts: ts,
                writes: 0,
                reads: 0,
                commands: 0,
                latest_event_id: event_id,
                latest_event_ts: ts,
                discussion_seq: message_seq,
            });
            match kind.as_str() {
                "file_write" => entry.writes += 1,
                "file_read" => entry.reads += 1,
                "command" => entry.commands += 1,
                _ => {}
            }
            if let Some(ts) = ts {
                entry.first_ts = Some(entry.first_ts.map_or(ts, |prev| prev.min(ts)));
                entry.last_ts = Some(entry.last_ts.map_or(ts, |prev| prev.max(ts)));
            }
            if entry.discussion_seq.is_none() && message_seq.is_some() {
                entry.discussion_seq = message_seq;
            }
        }
        drop(stmt);

        let total_sessions = u64::try_from(acc.len()).unwrap_or(u64::MAX);
        let mut ordered: Vec<RollupAccumulator> = acc.into_values().collect();
        ordered.sort_by(|a, b| {
            b.last_ts
                .cmp(&a.last_ts)
                .then_with(|| b.latest_event_id.cmp(&a.latest_event_id))
                .then_with(|| a.session_id.cmp(&b.session_id))
        });
        ordered.truncate(limit);

        let mut sessions = Vec::with_capacity(ordered.len());
        for item in ordered {
            let event_ref = serde_json::to_string(&crate::db::event_store::event_reference(
                &tx,
                item.latest_event_id,
            )?)?;
            let _ = item.latest_event_ts;
            sessions.push(FileHistorySessionRollup {
                session_id: item.session_id,
                source: item.source,
                project: item.project,
                title: item.title,
                first_timestamp: item.first_ts,
                last_timestamp: item.last_ts,
                writes: item.writes,
                reads: item.reads,
                commands: item.commands,
                latest_event_ref: Some(event_ref),
                discussion_seq: item.discussion_seq,
            });
        }
        let coverage =
            Some(SearchEngine::new(&tx).file_history_coverage(query.sources.as_deref())?);
        Ok(FileHistorySessionSummary {
            total_events,
            total_writes,
            total_reads,
            total_sessions,
            sessions,
            coverage,
        })
    }

    pub(crate) fn list_session_events_grouped(
        &self,
        query: &SessionEventQuery<'_>,
    ) -> anyhow::Result<FileHistorySessionSummary> {
        let _snapshot =
            self.conn.is_autocommit().then(|| self.conn.unchecked_transaction()).transpose()?;
        let mut sql = String::from(
            "SELECT e.id, e.session_id, s.source, s.directory, s.title, s.custom_title, e.kind, e.timestamp, e.message_seq
             FROM session_events e
             JOIN sessions s ON s.id = e.session_id
             WHERE 1=1",
        );
        let mut params: Vec<Box<dyn rusqlite::types::ToSql>> = Vec::new();
        let mut param_idx = 1;
        if let Some(kinds) = query.kinds
            && !kinds.is_empty()
        {
            let placeholders: Vec<String> =
                (0..kinds.len()).map(|offset| format!("?{}", param_idx + offset)).collect();
            write!(sql, " AND e.kind IN ({})", placeholders.join(", "))?;
            for kind in kinds {
                params.push(Box::new(kind.clone()));
            }
            param_idx += kinds.len();
        }
        apply_target_path_match(&mut sql, &mut params, &mut param_idx, query.target);
        let filters = SearchFilters {
            sources: query.sources.map(<[String]>::to_vec),
            ..SearchFilters::new(query.scope.clone())
        };
        apply_filters(&mut sql, &mut params, &mut param_idx, &filters);
        apply_event_time_bounds(&mut sql, &mut params, &mut param_idx, query.time_bounds);
        sql.push_str(
            " ORDER BY COALESCE(e.timestamp, s.updated_at, s.started_at) DESC, e.event_seq DESC",
        );

        let refs: Vec<&dyn rusqlite::types::ToSql> = params.iter().map(AsRef::as_ref).collect();
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(refs.as_slice(), |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, Option<String>>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, Option<String>>(5)?,
                row.get::<_, String>(6)?,
                row.get::<_, Option<i64>>(7)?,
                row.get::<_, Option<u32>>(8)?,
            ))
        })?;
        let mut acc = HashMap::<String, RollupAccumulator>::new();
        let mut total_events = 0_u64;
        let mut total_writes = 0_u64;
        let mut total_reads = 0_u64;
        for row in rows {
            let (event_id, session_id, source, project, title, custom_title, kind, ts, message_seq) =
                row?;
            total_events += 1;
            match kind.as_str() {
                "file_write" => total_writes += 1,
                "file_read" => total_reads += 1,
                _ => {}
            }
            let display_title = custom_title
                .as_deref()
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .unwrap_or(&title)
                .to_string();
            let entry = acc.entry(session_id.clone()).or_insert_with(|| RollupAccumulator {
                session_id,
                source,
                project,
                title: display_title,
                first_ts: ts,
                last_ts: ts,
                writes: 0,
                reads: 0,
                commands: 0,
                latest_event_id: event_id,
                latest_event_ts: ts,
                discussion_seq: message_seq,
            });
            match kind.as_str() {
                "file_write" => entry.writes += 1,
                "file_read" => entry.reads += 1,
                "command" => entry.commands += 1,
                _ => {}
            }
            if let Some(ts) = ts {
                entry.first_ts = Some(entry.first_ts.map_or(ts, |prev| prev.min(ts)));
                entry.last_ts = Some(entry.last_ts.map_or(ts, |prev| prev.max(ts)));
            }
            if entry.discussion_seq.is_none() && message_seq.is_some() {
                entry.discussion_seq = message_seq;
            }
        }
        let total_sessions = u64::try_from(acc.len()).unwrap_or(u64::MAX);
        let mut ordered: Vec<RollupAccumulator> = acc.into_values().collect();
        ordered.sort_by(|a, b| {
            b.last_ts
                .cmp(&a.last_ts)
                .then_with(|| b.latest_event_id.cmp(&a.latest_event_id))
                .then_with(|| a.session_id.cmp(&b.session_id))
        });
        ordered.truncate(query.limit);
        let sessions = ordered
            .into_iter()
            .map(|item| FileHistorySessionRollup {
                session_id: item.session_id,
                source: item.source,
                project: item.project,
                title: item.title,
                first_timestamp: item.first_ts,
                last_timestamp: item.last_ts,
                writes: item.writes,
                reads: item.reads,
                commands: item.commands,
                latest_event_ref: None,
                discussion_seq: item.discussion_seq,
            })
            .collect();
        Ok(FileHistorySessionSummary {
            total_events,
            total_writes,
            total_reads,
            total_sessions,
            sessions,
            coverage: None,
        })
    }
}
