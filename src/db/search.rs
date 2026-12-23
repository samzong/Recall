use std::fmt::Write as _;
mod aggregate;
mod file_history;
mod filters;
mod fts;
mod literal;
mod neighbors;
mod query;
mod regex_match;
mod tool_calls;
pub(crate) use aggregate::{AggregateBucket, AggregateGroupBy};
#[cfg(test)]
pub(crate) use file_history::FileHistoryMatch;
pub(crate) use file_history::{
    FileHistoryCoverage, FileHistoryEvidence, FileHistoryPage, FileHistoryQuery,
    FileHistorySessionSummary, FileHistoryTarget, FileHistoryTimeSpec,
};
pub(crate) use filters::{
    MatchMode, MessageRoleFilter, TimeBounds, apply_session_time_bounds, parse_thread_role_str,
    register_search_functions,
};
pub(crate) use neighbors::{MAX_AROUND_NEIGHBORS, NeighborExcerpt};
use query::{apply_filters, apply_target_path_match, qualified_session_columns};
pub(crate) use tool_calls::{
    ToolCallGroupBy, ToolCallHit, ToolCallKindFilter, ToolCallSearchQuery, ToolCallSessionBucket,
    ToolCallStatusFilter, ToolCallToolBucket,
};

use std::collections::HashMap;

use jiff::ZonedDateTime;
use rusqlite::Connection;

use crate::db::store::{SESSION_COLUMNS, hydrate_sessions, session_base_from_row};
use crate::project_scope::ProjectScope;
use crate::types::{SearchResult, Session};

pub(crate) struct SearchEngine<'a> {
    conn: &'a Connection,
}

#[derive(Debug, Clone)]
pub(crate) struct SearchFilters {
    pub(crate) sources: Option<Vec<String>>,
    pub(crate) time_range: TimeRange,
    pub(crate) time_bounds: TimeBounds,
    pub(crate) scope: ProjectScope,
    pub(crate) thread_role: Option<ThreadRoleFilter>,
    pub(crate) role: Option<MessageRoleFilter>,
    pub(crate) exclude: Vec<String>,
    pub(crate) match_mode: MatchMode,
    pub(crate) session_ids: Option<Vec<String>>,
    pub(crate) or_queries: Vec<String>,
    pub(crate) per_session_limit: Option<u32>,
    pub(crate) around: u32,
    pub(crate) excluded_session_id: Option<String>,
}

impl SearchFilters {
    pub(crate) fn new(scope: ProjectScope) -> Self {
        Self {
            scope,
            sources: None,
            time_range: TimeRange::All,
            time_bounds: TimeBounds::default(),
            thread_role: None,
            role: None,
            exclude: Vec::new(),
            match_mode: MatchMode::Keywords,
            session_ids: None,
            or_queries: Vec::new(),
            per_session_limit: None,
            around: 0,
            excluded_session_id: None,
        }
    }

    pub(crate) fn has_advanced_filters(&self) -> bool {
        !self.time_bounds.is_empty()
            || self.role.is_some()
            || self.thread_role.is_some()
            || !self.exclude.is_empty()
            || self.match_mode != MatchMode::Keywords
            || self.session_ids.is_some()
            || !self.or_queries.is_empty()
            || self.per_session_limit.is_some()
            || self.around > 0
    }
}

#[derive(Debug, Clone)]
pub(crate) struct SessionEventQuery<'a> {
    pub(crate) kinds: Option<&'a [String]>,
    pub(crate) target: &'a str,
    pub(crate) sources: Option<&'a [String]>,
    pub(crate) scope: &'a ProjectScope,
    pub(crate) time_bounds: TimeBounds,
    pub(crate) limit: usize,
}

#[derive(Debug, Clone)]
pub(crate) struct SessionEventHit {
    pub(crate) session: Session,
    pub(crate) kind: String,
    pub(crate) name: Option<String>,
    pub(crate) target: Option<String>,
    pub(crate) event_seq: u32,
    pub(crate) summary: Option<String>,
    pub(crate) timestamp: Option<i64>,
    pub(crate) visibility: Option<crate::types::EvidenceVisibility>,
    pub(crate) is_meta: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum RepoFilter {
    Remote(String),
    Slug(String),
    Name(String),
}

impl RepoFilter {
    pub(crate) fn column_and_value(&self) -> (&'static str, &str) {
        match self {
            RepoFilter::Remote(remote) => ("repo_remote", remote),
            RepoFilter::Slug(slug) => ("repo_slug", slug),
            RepoFilter::Name(name) => ("repo_name", name),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub(crate) enum ThreadRoleFilter {
    Primary,
    Subagent,
    Unknown,
}

impl ThreadRoleFilter {
    pub(crate) fn sql_predicate(self) -> &'static str {
        match self {
            ThreadRoleFilter::Primary => " AND s.thread_role = 'primary'",
            ThreadRoleFilter::Subagent => " AND s.thread_role = 'subagent'",
            ThreadRoleFilter::Unknown => " AND s.thread_role IS NULL",
        }
    }

    pub(crate) fn as_str(self) -> &'static str {
        match self {
            ThreadRoleFilter::Primary => "primary",
            ThreadRoleFilter::Subagent => "subagent",
            ThreadRoleFilter::Unknown => "unknown",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TimeRange {
    Today,
    Week,
    Month,
    All,
}

impl TimeRange {
    pub(crate) fn millis_ago(self) -> Option<i64> {
        self.cutoff_millis_at(&ZonedDateTime::now())
    }

    pub(crate) fn cutoff_millis_at(self, now: &ZonedDateTime) -> Option<i64> {
        match self {
            TimeRange::Today => {
                now.start_of_day().ok().map(|start| start.timestamp().as_millisecond())
            }
            TimeRange::Week => Some(now.timestamp().as_millisecond() - 7 * 24 * 3600 * 1000),
            TimeRange::Month => Some(now.timestamp().as_millisecond() - 30 * 24 * 3600 * 1000),
            TimeRange::All => None,
        }
    }
}

struct Hit {
    session_id: String,
    message_id: i64,
}

#[derive(Debug, Clone, serde::Serialize)]
pub(crate) struct MessageHit {
    pub(crate) session_id: String,
    pub(crate) source_session_id: String,
    pub(crate) source: String,
    #[serde(skip)]
    pub(crate) project: Option<String>,
    pub(crate) title: String,
    pub(crate) seq: u32,
    pub(crate) role: String,
    pub(crate) timestamp: Option<i64>,
    pub(crate) excerpt: String,
    pub(crate) locations: Vec<crate::host::Location>,
    pub(crate) alternative_versions: u32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) context_before: Vec<NeighborExcerpt>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) context_after: Vec<NeighborExcerpt>,
}

impl<'a> SearchEngine<'a> {
    fn trigram_index_ready(&self) -> anyhow::Result<bool> {
        self.conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM background_job_state WHERE job='trigram' AND phase IN ('ready', 'done'))",
                [],
                |row| row.get(0),
            )
            .map_err(Into::into)
    }

    pub(crate) fn new(conn: &'a Connection) -> Self {
        Self { conn }
    }

    pub(crate) fn search(
        &self,
        query: &str,
        filters: &SearchFilters,
        limit: usize,
    ) -> anyhow::Result<Vec<SearchResult>> {
        if limit == 0 {
            return Ok(vec![]);
        }
        let _snapshot =
            self.conn.is_autocommit().then(|| self.conn.unchecked_transaction()).transpose()?;
        let fts_hits = self.fts_search(query, filters, Some(limit))?;
        self.search_results(fts_hits, 0, Some(limit))
    }

    pub(crate) fn list_session_events(
        &self,
        query: &SessionEventQuery<'_>,
    ) -> anyhow::Result<Vec<SessionEventHit>> {
        let _snapshot =
            self.conn.is_autocommit().then(|| self.conn.unchecked_transaction()).transpose()?;
        let session_cols = qualified_session_columns();
        let mut sql = format!(
            "SELECT {session_cols}, e.kind, e.name, e.target, e.event_seq, e.summary, e.timestamp, e.visibility, e.is_meta, e.id
             FROM session_events e
             JOIN sessions s ON s.id = e.session_id
             WHERE 1=1"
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
        file_history::apply_event_time_bounds(
            &mut sql,
            &mut params,
            &mut param_idx,
            query.time_bounds,
        );

        write!(
            sql,
            " ORDER BY COALESCE(e.timestamp, s.updated_at, s.started_at) DESC, e.event_seq DESC
              LIMIT ?{param_idx}"
        )?;
        params.push(Box::new(i64::try_from(query.limit).unwrap_or(i64::MAX)));

        let param_refs: Vec<&dyn rusqlite::types::ToSql> =
            params.iter().map(AsRef::as_ref).collect();
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(param_refs.as_slice(), |row| {
            Ok(SessionEventHit {
                session: session_base_from_row(row)?,
                kind: row.get(17)?,
                name: row.get(18)?,
                target: row.get(19)?,
                event_seq: row.get(20)?,
                summary: super::event_store::payload::read(self.conn, row.get(25)?)?.1,
                timestamp: row.get(22)?,
                visibility: row
                    .get::<_, Option<String>>(23)?
                    .as_deref()
                    .and_then(crate::types::EvidenceVisibility::parse),
                is_meta: row.get(24)?,
            })
        })?;
        let mut hits = rows.collect::<Result<Vec<_>, _>>()?;
        let mut sessions: Vec<_> = hits.iter().map(|hit| hit.session.clone()).collect();
        hydrate_sessions(self.conn, &mut sessions)?;
        for (hit, session) in hits.iter_mut().zip(sessions) {
            hit.session = session;
        }
        Ok(hits)
    }

    pub(crate) fn search_page(
        &self,
        query: &str,
        filters: &SearchFilters,
        limit: Option<usize>,
        offset: usize,
    ) -> anyhow::Result<Vec<SearchResult>> {
        if limit == Some(0) {
            return Ok(vec![]);
        }

        let _snapshot =
            self.conn.is_autocommit().then(|| self.conn.unchecked_transaction()).transpose()?;
        let fts_hits =
            self.fts_search(query, filters, limit.map(|limit| offset.saturating_add(limit)))?;
        self.search_results(fts_hits, offset, limit)
    }

    fn search_results(
        &self,
        fts_hits: Vec<Hit>,
        offset: usize,
        limit: Option<usize>,
    ) -> anyhow::Result<Vec<SearchResult>> {
        let limit = limit.unwrap_or(usize::MAX);
        let page: Vec<Hit> = fts_hits.into_iter().skip(offset).take(limit).collect();
        let session_ids: Vec<&str> = page.iter().map(|hit| hit.session_id.as_str()).collect();
        let sessions = self.load_sessions(&session_ids)?;

        let mut results = Vec::new();
        for hit in page {
            if let Some(session) = sessions.get(&hit.session_id) {
                let snippet = self
                    .conn
                    .prepare_cached("SELECT SUBSTR(content,1,200) FROM messages WHERE id=?1")?
                    .query_row([hit.message_id], |r| r.get(0))?;
                results.push(SearchResult { session: session.clone(), snippet });
            }
        }
        Ok(results)
    }

    fn load_sessions(&self, ids: &[&str]) -> anyhow::Result<HashMap<String, Session>> {
        const SESSION_LOAD_CHUNK_SIZE: usize = 900;

        let mut map = HashMap::new();
        for ids in ids.chunks(SESSION_LOAD_CHUNK_SIZE) {
            let placeholders: Vec<String> = (1..=ids.len()).map(|i| format!("?{i}")).collect();
            let sql = format!(
                "SELECT {SESSION_COLUMNS}
                 FROM sessions WHERE id IN ({})",
                placeholders.join(", ")
            );
            let params: Vec<&dyn rusqlite::types::ToSql> =
                ids.iter().map(|id| id as &dyn rusqlite::types::ToSql).collect();
            let mut stmt = self.conn.prepare(&sql)?;
            let rows = stmt.query_map(params.as_slice(), session_base_from_row)?;

            let mut sessions = rows.collect::<rusqlite::Result<Vec<_>>>()?;
            hydrate_sessions(self.conn, &mut sessions)?;
            for session in sessions {
                map.insert(session.id.clone(), session);
            }
        }
        Ok(map)
    }
}

fn message_excerpt(marked: &str) -> String {
    let hit = marked.find('\u{1}').map_or(0, |position| marked[..position].chars().count());
    let start = hit.saturating_sub(160);
    let mut excerpt: String =
        marked.chars().filter(|c| !matches!(c, '\u{1}' | '\u{2}')).skip(start).take(400).collect();
    if start > 0 {
        excerpt.insert(0, '…');
    }
    excerpt
}

#[cfg(test)]
mod filter_tests;

#[cfg(test)]
mod punctuation_tests;

#[cfg(test)]
mod tests;

#[cfg(test)]
mod usage_boundary_tests {
    use super::*;

    #[test]
    fn today_starts_at_first_valid_time_on_midnight_dst_gap() {
        let zone = jiff::tz::TimeZone::get("America/Sao_Paulo").unwrap();
        let now = jiff::civil::date(2018, 11, 4).at(12, 0, 0, 0).to_zoned_datetime(zone).unwrap();
        assert_eq!(TimeRange::Today.cutoff_millis_at(&now), Some(1_541_300_400_000));
    }

    #[test]
    fn today_uses_the_first_midnight_in_a_fold() {
        let now: ZonedDateTime = "2024-11-03T12:00[America/Havana]".parse().unwrap();
        let first: jiff::Timestamp = "2024-11-03T00:00:00-04:00".parse().unwrap();
        assert_eq!(TimeRange::Today.cutoff_millis_at(&now), Some(first.as_millisecond()));
        assert_eq!(
            TimeRange::Week.cutoff_millis_at(&now),
            Some(now.timestamp().as_millisecond() - 604_800_000)
        );
    }
}

#[cfg(test)]
mod cjk_tests;
