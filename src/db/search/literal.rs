use std::fmt::Write as _;

use super::filters::{
    CjkPrefilter, apply_message_filters, cjk_prefilter_for_literal, literal_excerpt,
};
use super::query::{apply_filters, fts5_term};
use super::{Hit, MessageHit, SearchEngine, SearchFilters};

type MessageRow = (i64, MessageHit);
type SqlParam = Box<dyn rusqlite::types::ToSql>;
type LiteralSource = (&'static str, &'static str, Vec<SqlParam>);

impl SearchEngine<'_> {
    fn trigram_index_ready(&self) -> anyhow::Result<bool> {
        self.conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM background_job_state WHERE job='trigram' AND phase IN ('ready', 'done'))",
                [],
                |row| row.get(0),
            )
            .map_err(Into::into)
    }

    pub(super) fn literal_session_search(
        &self,
        needle: &str,
        filters: &SearchFilters,
        limit: Option<usize>,
    ) -> anyhow::Result<Vec<Hit>> {
        let trimmed = needle.trim();
        if trimmed.is_empty() || limit == Some(0) {
            return Ok(Vec::new());
        }
        let (from, predicate, mut params) = self.literal_source_clause(trimmed)?;
        let mut sql = format!(
            "SELECT m.session_id, m.id, MAX(COALESCE(m.timestamp, s.updated_at, s.started_at)) AS latest_ts
             FROM {from}
             JOIN sessions s ON s.id = m.session_id
             WHERE {predicate}"
        );
        let mut param_idx = params.len() + 1;
        apply_filters(&mut sql, &mut params, &mut param_idx, filters);
        apply_message_filters(&mut sql, &mut params, &mut param_idx, filters)?;
        write!(sql, " AND recall_contains_ci(m.content, ?{param_idx})")?;
        params.push(Box::new(trimmed.to_string()));
        param_idx += 1;
        sql.push_str(" GROUP BY m.session_id ORDER BY latest_ts DESC, m.session_id ASC");
        if let Some(limit) = limit {
            write!(sql, " LIMIT ?{param_idx}")?;
            params.push(Box::new(i64::try_from(limit).unwrap_or(i64::MAX)));
        }
        let refs: Vec<&dyn rusqlite::types::ToSql> = params.iter().map(AsRef::as_ref).collect();
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(refs.as_slice(), |row| {
            Ok(Hit { session_id: row.get(0)?, message_id: row.get(1)? })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    pub(super) fn literal_message_search(
        &self,
        needle: &str,
        filters: &SearchFilters,
        session_id: Option<&str>,
        limit: usize,
    ) -> anyhow::Result<Vec<MessageRow>> {
        let trimmed = needle.trim();
        if trimmed.is_empty() || limit == 0 {
            return Ok(Vec::new());
        }
        let (from, predicate, mut params) = self.literal_source_clause(trimmed)?;
        let mut where_sql = format!("WHERE {predicate}");
        let mut param_idx = params.len() + 1;
        apply_filters(&mut where_sql, &mut params, &mut param_idx, filters);
        apply_message_filters(&mut where_sql, &mut params, &mut param_idx, filters)?;
        if let Some(id) = session_id {
            write!(where_sql, " AND m.session_id = ?{param_idx}")?;
            params.push(Box::new(id.to_string()));
            param_idx += 1;
        }
        write!(where_sql, " AND recall_contains_ci(m.content, ?{param_idx})")?;
        params.push(Box::new(trimmed.to_string()));
        param_idx += 1;
        let sql = if let (Some(cap), None) = (filters.per_session_limit, session_id) {
            format!(
                "WITH ranked AS (
                    SELECT m.id, m.session_id, s.source_id, s.source, s.title, m.seq, m.role, m.timestamp, m.content, s.directory,
                           COALESCE(m.timestamp, s.updated_at, s.started_at) AS sort_ts,
                           ROW_NUMBER() OVER (PARTITION BY m.session_id ORDER BY COALESCE(m.timestamp, s.updated_at, s.started_at) DESC, m.session_id ASC, m.seq DESC, m.id DESC) AS session_rn
                    FROM {from}
                    JOIN sessions s ON s.id = m.session_id
                    {where_sql}
                 )
                 SELECT id, session_id, source_id, source, title, seq, role, timestamp, content, directory
                 FROM ranked
                 WHERE session_rn <= {cap}
                 ORDER BY sort_ts DESC, session_id ASC, seq DESC, id DESC
                 LIMIT ?{param_idx}"
            )
        } else {
            format!(
                "SELECT m.id, m.session_id, s.source_id, s.source, s.title, m.seq, m.role, m.timestamp, m.content, s.directory
                 FROM {from}
                 JOIN sessions s ON s.id = m.session_id
                 {where_sql}
                 ORDER BY COALESCE(m.timestamp, s.updated_at, s.started_at) DESC, m.session_id ASC, m.seq DESC, m.id DESC LIMIT ?{param_idx}"
            )
        };
        params.push(Box::new(i64::try_from(limit).unwrap_or(i64::MAX)));
        let refs: Vec<&dyn rusqlite::types::ToSql> = params.iter().map(AsRef::as_ref).collect();
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(refs.as_slice(), |row| {
            let content: String = row.get(8)?;
            Ok((
                row.get(0)?,
                MessageHit {
                    session_id: row.get(1)?,
                    source_session_id: row.get(2)?,
                    source: row.get(3)?,
                    project: row.get(9)?,
                    title: row.get::<_, String>(4)?.chars().take(200).collect(),
                    seq: row.get(5)?,
                    role: row.get(6)?,
                    timestamp: row.get(7)?,
                    excerpt: literal_excerpt(&content, trimmed),
                    locations: Vec::new(),
                    alternative_versions: 0,
                    context_before: Vec::new(),
                    context_after: Vec::new(),
                },
            ))
        })?;
        let mut hits = rows.collect::<Result<Vec<_>, _>>()?;
        let ids: Vec<_> = hits.iter().map(|(_, hit)| hit.session_id.as_str()).collect();
        let locations = crate::host::locations_batch(self.conn, &ids)?;
        let alternatives = crate::db::remote_store::alternative_versions_batch(self.conn, &ids)?;
        for (_, hit) in &mut hits {
            hit.locations = locations.get(&hit.session_id).cloned().unwrap_or_default();
            hit.alternative_versions = alternatives.get(&hit.session_id).copied().unwrap_or(0);
        }
        Ok(hits)
    }

    fn literal_source_clause(&self, needle: &str) -> anyhow::Result<LiteralSource> {
        match cjk_prefilter_for_literal(needle) {
            CjkPrefilter::Trigram(cjk) if self.trigram_index_ready()? => Ok((
                "messages_fts_trigram JOIN messages m ON m.id = messages_fts_trigram.rowid",
                "messages_fts_trigram MATCH ?1",
                vec![Box::new(fts5_term(&cjk, false))],
            )),
            CjkPrefilter::Short(cjk) if super::super::short_index::ready(self.conn)? => Ok((
                "messages_fts_short JOIN messages m ON m.id = messages_fts_short.rowid",
                "messages_fts_short MATCH ?1",
                vec![Box::new(super::super::short_index::query(&[cjk]))],
            )),
            _ => Ok(("messages m", "1=1", Vec::new())),
        }
    }
}
