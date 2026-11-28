mod file_history;
mod fts;
mod query;
mod vec;
pub(crate) use file_history::{
    FileHistoryCoverage, FileHistoryEvidence, FileHistoryQuery, FileHistoryTarget,
};
use query::{apply_filters, apply_target_path_match, qualified_session_columns};

use std::collections::HashMap;

use chrono::{Local, TimeZone};
use rusqlite::Connection;

use crate::db::store::{SESSION_COLUMNS, session_from_row};
use crate::project_scope::ProjectScope;
use crate::types::{MatchSource, SearchResult, Session};

const SQLITE_VEC_MAX_K: usize = 4096;

pub(crate) struct SearchEngine<'a> {
    conn: &'a Connection,
}

#[derive(Debug, Clone)]
pub(crate) struct SearchFilters {
    pub(crate) sources: Option<Vec<String>>,
    pub(crate) time_range: TimeRange,
    pub(crate) scope: ProjectScope,
    pub(crate) thread_role: Option<ThreadRoleFilter>,
    pub(crate) excluded_session_id: Option<String>,
}

#[derive(Debug, Clone)]
pub(crate) struct SessionEventQuery<'a> {
    pub(crate) kinds: Option<&'a [String]>,
    pub(crate) target: &'a str,
    pub(crate) sources: Option<&'a [String]>,
    pub(crate) scope: &'a ProjectScope,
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

/// `Unknown` maps to persisted `thread_role IS NULL` (source could not classify).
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
    pub(crate) fn millis_ago(&self) -> Option<i64> {
        self.cutoff_millis_at(Local::now())
    }

    pub(crate) fn cutoff_millis_at(&self, now: chrono::DateTime<Local>) -> Option<i64> {
        match self {
            TimeRange::Today => now.date_naive().and_hms_opt(0, 0, 0).map(|start| {
                first_valid_local_millis(start, |candidate| {
                    Local
                        .from_local_datetime(&candidate)
                        .earliest()
                        .map(|value| value.timestamp_millis())
                })
            }),
            TimeRange::Week => Some(now.timestamp_millis() - 7 * 24 * 3600 * 1000),
            TimeRange::Month => Some(now.timestamp_millis() - 30 * 24 * 3600 * 1000),
            TimeRange::All => None,
        }
    }
}

pub(crate) fn first_valid_local_millis(
    start: chrono::NaiveDateTime,
    mut resolve: impl FnMut(chrono::NaiveDateTime) -> Option<i64>,
) -> i64 {
    (0_i64..=48 * 60)
        .find_map(|minutes| {
            start.checked_add_signed(chrono::TimeDelta::minutes(minutes)).and_then(&mut resolve)
        })
        .expect("local period boundary resolves within 48 hours")
}

struct Hit {
    session_id: String,
    snippet: Option<String>,
}

#[derive(Debug, serde::Serialize)]
pub(crate) struct MessageHit {
    pub(crate) session_id: String,
    pub(crate) source_session_id: String,
    pub(crate) source: String,
    pub(crate) title: String,
    pub(crate) seq: u32,
    pub(crate) role: String,
    pub(crate) timestamp: Option<i64>,
    pub(crate) excerpt: String,
    pub(crate) locations: Vec<crate::host::Location>,
    pub(crate) alternative_versions: u32,
}

impl<'a> SearchEngine<'a> {
    pub(crate) fn new(conn: &'a Connection) -> Self {
        Self { conn }
    }

    pub(crate) fn hybrid_search(
        &self,
        query: &str,
        embedding: Option<&[f32]>,
        filters: &SearchFilters,
        limit: usize,
        fetch_multiplier: usize,
    ) -> anyhow::Result<Vec<SearchResult>> {
        let fetch_size = limit.saturating_mul(fetch_multiplier).max(1);
        let fts_hits = self.fts_search(query, filters, Some(fetch_size))?;
        let vec_hits = match embedding {
            Some(embedding) => self.vec_search(embedding, filters, fetch_size.saturating_mul(5))?,
            None => vec![],
        };
        self.search_results(fts_hits, vec_hits, 0, Some(limit))
    }

    pub(crate) fn list_session_events(
        &self,
        query: &SessionEventQuery<'_>,
    ) -> anyhow::Result<Vec<SessionEventHit>> {
        let session_cols = qualified_session_columns();
        let mut sql = format!(
            "SELECT {session_cols}, e.kind, e.name, e.target, e.event_seq, e.summary, e.timestamp, e.visibility, e.is_meta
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
            sql.push_str(&format!(" AND e.kind IN ({})", placeholders.join(", ")));
            for kind in kinds {
                params.push(Box::new(kind.clone()));
            }
            param_idx += kinds.len();
        }
        apply_target_path_match(&mut sql, &mut params, &mut param_idx, query.target);

        let filters = SearchFilters {
            sources: query.sources.map(<[String]>::to_vec),
            time_range: TimeRange::All,
            scope: query.scope.clone(),
            thread_role: None,
            excluded_session_id: None,
        };
        apply_filters(&mut sql, &mut params, &mut param_idx, &filters);

        sql.push_str(&format!(
            " ORDER BY COALESCE(e.timestamp, s.updated_at, s.started_at) DESC, e.event_seq DESC
              LIMIT ?{param_idx}"
        ));
        params.push(Box::new(i64::try_from(query.limit).unwrap_or(i64::MAX)));

        let param_refs: Vec<&dyn rusqlite::types::ToSql> =
            params.iter().map(|param| param.as_ref()).collect();
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(param_refs.as_slice(), |row| {
            Ok(SessionEventHit {
                session: session_from_row(row, self.conn)?,
                kind: row.get(17)?,
                name: row.get(18)?,
                target: row.get(19)?,
                event_seq: row.get(20)?,
                summary: row.get(21)?,
                timestamp: row.get(22)?,
                visibility: row
                    .get::<_, Option<String>>(23)?
                    .as_deref()
                    .and_then(crate::types::EvidenceVisibility::parse),
                is_meta: row.get(24)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    pub(crate) fn hybrid_search_page(
        &self,
        query: &str,
        embedding: Option<&[f32]>,
        filters: &SearchFilters,
        limit: Option<usize>,
        offset: usize,
    ) -> anyhow::Result<Vec<SearchResult>> {
        if limit == Some(0) {
            return Ok(vec![]);
        }

        let fts_hits = self.fts_search(query, filters, None)?;
        let vec_hits = match embedding {
            Some(embedding) => self.vec_search(embedding, filters, SQLITE_VEC_MAX_K)?,
            None => vec![],
        };
        self.search_results(fts_hits, vec_hits, offset, limit)
    }

    fn search_results(
        &self,
        fts_hits: Vec<Hit>,
        vec_hits: Vec<Hit>,
        offset: usize,
        limit: Option<usize>,
    ) -> anyhow::Result<Vec<SearchResult>> {
        let merged = rrf_merge(&fts_hits, &vec_hits, 10);
        let snippets: HashMap<_, _> =
            fts_hits.into_iter().map(|hit| (hit.session_id, hit.snippet)).collect();
        let limit = limit.unwrap_or(usize::MAX);
        let session_ids: Vec<&str> =
            merged.iter().skip(offset).take(limit).map(|(id, _, _)| id.as_str()).collect();
        let sessions = self.load_sessions(&session_ids)?;

        let mut results = Vec::new();
        for (session_id, _score, match_source) in merged.into_iter().skip(offset).take(limit) {
            if let Some(session) = sessions.get(&session_id) {
                let snippet = snippets.get(&session_id).cloned().flatten();
                results.push(SearchResult { session: session.clone(), match_source, snippet });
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
            let rows = stmt.query_map(params.as_slice(), |row| session_from_row(row, self.conn))?;

            for row in rows {
                let session = row?;
                map.insert(session.id.clone(), session);
            }
        }
        Ok(map)
    }
}

fn rrf_merge(fts_hits: &[Hit], vec_hits: &[Hit], k: u32) -> Vec<(String, f64, MatchSource)> {
    let mut scores: HashMap<String, (f64, bool, bool)> = HashMap::new();

    for (rank, hit) in fts_hits.iter().enumerate() {
        let entry = scores.entry(hit.session_id.clone()).or_insert((0.0, false, false));
        entry.0 += 1.0 / (k as f64 + rank as f64 + 1.0);
        entry.1 = true;
    }

    for (rank, hit) in vec_hits.iter().enumerate() {
        let entry = scores.entry(hit.session_id.clone()).or_insert((0.0, false, false));
        entry.0 += 1.0 / (k as f64 + rank as f64 + 1.0);
        entry.2 = true;
    }

    let mut results: Vec<(String, f64, MatchSource)> = scores
        .into_iter()
        .map(|(id, (score, in_fts, in_vec))| {
            let source = match (in_fts, in_vec) {
                (true, true) => MatchSource::Hybrid,
                (true, false) => MatchSource::Fts,
                (false, true) => MatchSource::Vector,
                (false, false) => unreachable!(),
            };
            (id, score, source)
        })
        .collect();

    results.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    results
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
mod punctuation_tests;

#[cfg(test)]
mod tests;

#[cfg(test)]
mod usage_boundary_tests {
    use super::*;

    #[test]
    fn today_starts_at_first_valid_time_on_midnight_dst_gap() {
        if std::env::var_os("RECALL_DST_TEST").is_some() {
            let now = Local.with_ymd_and_hms(2018, 11, 4, 12, 0, 0).unwrap();
            let expected = Local.with_ymd_and_hms(2018, 11, 4, 1, 0, 0).unwrap();
            assert!(Local.with_ymd_and_hms(2018, 11, 4, 0, 0, 0).single().is_none());
            assert_eq!(TimeRange::Today.cutoff_millis_at(now), Some(expected.timestamp_millis()));
        } else {
            let result = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "db::search::usage_boundary_tests::today_starts_at_first_valid_time_on_midnight_dst_gap", "--nocapture"])
                .env("TZ", "STD3DST,M11.1.0/0,M2.3.0/0")
                .env("RECALL_DST_TEST", "1")
                .output().unwrap();
            assert!(
                result.status.success(),
                "{}",
                format!(
                    "{}{}",
                    String::from_utf8_lossy(&result.stdout),
                    String::from_utf8_lossy(&result.stderr)
                )
            );
        }
    }
}

#[cfg(test)]
mod cjk_vec_tests;
