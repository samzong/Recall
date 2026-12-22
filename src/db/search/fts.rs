mod messages;
mod prefetch;

use super::filters::{MatchMode, apply_message_filters, normalized_or_queries_for_mode};
use super::neighbors::attach_neighbors;
use super::query::{
    ExtraAllPredicates, apply_extra_all_predicates, apply_session_candidates, apply_short_cjk,
    cjk_trigram_fallback, is_short_cjk_token, short_cjk_tokens, token_uses_trigram, tokenize_query,
    trigram_fts5_query, unicode61_fts5_query,
};
use super::*;
use std::collections::HashSet;

impl SearchEngine<'_> {
    fn ensure_trigram_ready(&self, tokens: &[String]) -> anyhow::Result<()> {
        if tokens.iter().any(|token| token_uses_trigram(token)) {
            let ready: bool = self.conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM background_job_state WHERE job='trigram' AND phase IN ('ready', 'done'))",
                [],
                |row| row.get(0),
            )?;
            anyhow::ensure!(
                ready,
                "Substring search is unavailable while the search index rebuilds in the background. Retry after indexing finishes."
            );
        }
        Ok(())
    }

    pub(super) fn fts_search(
        &self,
        query: &str,
        filters: &SearchFilters,
        limit: Option<usize>,
    ) -> anyhow::Result<Vec<Hit>> {
        if limit == Some(0) {
            return Ok(Vec::new());
        }
        let extra = normalized_or_queries_for_mode(&filters.or_queries, filters.match_mode)?;
        if filters.match_mode == MatchMode::Regex {
            let mut queries = Vec::with_capacity(1 + extra.len());
            queries.push(query);
            for alt in &extra {
                queries.push(alt.as_str());
            }
            return self.regex_session_search(&queries, filters, limit);
        }
        if extra.is_empty() {
            return self.single_session_search(query, filters, limit);
        }
        let leg_limit = limit.map(|l| l.saturating_mul(2).max(20));
        let mut lists = Vec::with_capacity(1 + extra.len());
        lists.push((self.single_session_search(query, filters, leg_limit)?, 1.0));
        for alt in &extra {
            lists.push((self.single_session_search(alt, filters, leg_limit)?, 1.0));
        }
        let mut hits = fuse_sessions(lists);
        if let Some(limit) = limit {
            hits.truncate(limit);
        }
        Ok(hits)
    }

    fn single_session_search(
        &self,
        query: &str,
        filters: &SearchFilters,
        limit: Option<usize>,
    ) -> anyhow::Result<Vec<Hit>> {
        if filters.match_mode == MatchMode::Literal {
            return self.literal_session_search(query, filters, limit);
        }
        let tokens = tokenize_query(query);
        if tokens.is_empty() || limit == Some(0) {
            return Ok(Vec::new());
        }
        self.ensure_trigram_ready(&tokens)?;
        let short = short_cjk_tokens(&tokens);
        if filters.match_mode == MatchMode::All {
            let latin_q = unicode61_fts5_query(&tokens, true);
            let trigram_q = trigram_fts5_query(&tokens, true);
            if !latin_q.is_empty() {
                let extra = ExtraAllPredicates {
                    trigram_fts: (!trigram_q.is_empty()).then_some(trigram_q.as_str()),
                    short_cjk: &short,
                };
                return self.fts_table_search("messages_fts", latin_q, filters, limit, &extra);
            }
            if !trigram_q.is_empty() {
                let extra = ExtraAllPredicates { trigram_fts: None, short_cjk: &short };
                return self.fts_table_search(
                    "messages_fts_trigram",
                    trigram_q,
                    filters,
                    limit,
                    &extra,
                );
            }
            if !short.is_empty() {
                return self.short_cjk_session_search(&short, filters, limit, None, true);
            }
            return Ok(Vec::new());
        }

        let only_short = tokens.iter().all(|token| is_short_cjk_token(token));
        let queries: Vec<_> = [
            ("messages_fts_trigram", trigram_fts5_query(&tokens, false)),
            ("messages_fts", unicode61_fts5_query(&tokens, false)),
        ]
        .into_iter()
        .filter(|(_, query)| !query.is_empty())
        .collect();
        let multiple = queries.len() > 1 || !short.is_empty();
        let candidate_limit = if multiple { None } else { limit.map(|limit| limit.max(5)) };
        let mut lists = Vec::new();
        let no_extra = ExtraAllPredicates::default();
        for (table, match_query) in queries {
            lists.push((
                self.fts_table_search(table, match_query, filters, candidate_limit, &no_extra)?,
                1.0,
            ));
        }
        if !short.is_empty() {
            let candidates: Vec<_> = lists
                .iter()
                .flat_map(|(hits, _)| hits.iter().map(|hit| hit.session_id.clone()))
                .collect::<HashSet<_>>()
                .into_iter()
                .collect();
            let scope = (!only_short && candidates.len() >= 5).then_some(candidates.as_slice());
            lists.push((
                self.short_cjk_session_search(&short, filters, candidate_limit, scope, false)?,
                short_cjk_weight(&short, only_short),
            ));
        }
        let mut hits = if lists.is_empty() {
            Vec::new()
        } else if lists.len() == 1 {
            lists.remove(0).0
        } else {
            fuse_sessions(lists)
        };
        if hits.len() < 5 {
            let fallback = cjk_trigram_fallback(&tokens);
            if !fallback.is_empty() {
                let mut seen: HashSet<_> = hits.iter().map(|hit| hit.session_id.clone()).collect();
                for hit in self.fts_table_search(
                    "messages_fts_trigram",
                    fallback,
                    filters,
                    limit,
                    &no_extra,
                )? {
                    if seen.insert(hit.session_id.clone()) {
                        hits.push(hit);
                    }
                }
            }
        }
        if let Some(limit) = limit {
            hits.truncate(limit);
        }
        Ok(hits)
    }

    fn short_cjk_session_search(
        &self,
        tokens: &[String],
        filters: &SearchFilters,
        limit: Option<usize>,
        candidates: Option<&[String]>,
        require_all: bool,
    ) -> anyhow::Result<Vec<Hit>> {
        if super::super::short_index::ready(self.conn)? {
            return self.indexed_short_sessions(tokens, filters, limit, candidates, require_all);
        }
        let mut sql = String::from(
            "SELECT m.session_id,m.id FROM messages m JOIN sessions s ON s.id=m.session_id WHERE 1=1",
        );
        let mut params: Vec<Box<dyn rusqlite::types::ToSql>> = Vec::new();
        let mut param_idx = 1;
        apply_session_candidates(
            &mut sql,
            &mut params,
            &mut param_idx,
            candidates,
            "m.session_id",
        )?;
        apply_short_cjk(&mut sql, &mut params, &mut param_idx, tokens, require_all);
        apply_filters(&mut sql, &mut params, &mut param_idx, filters);
        apply_message_filters(&mut sql, &mut params, &mut param_idx, filters)?;
        write!(
            sql,
            " GROUP BY m.session_id ORDER BY COUNT(*) DESC, s.started_at DESC, m.session_id LIMIT ?{param_idx}"
        )?;
        params.push(Box::new(i64::try_from(limit.unwrap_or(usize::MAX)).unwrap_or(i64::MAX)));
        let refs: Vec<&dyn rusqlite::types::ToSql> = params.iter().map(AsRef::as_ref).collect();
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(refs.as_slice(), |r| {
            Ok(Hit { session_id: r.get(0)?, message_id: r.get(1)? })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    fn indexed_short_sessions(
        &self,
        tokens: &[String],
        filters: &SearchFilters,
        limit: Option<usize>,
        candidates: Option<&[String]>,
        require_all: bool,
    ) -> anyhow::Result<Vec<Hit>> {
        let metadata = message_metadata(filters);
        let mut sql = format!(
            "SELECT m.session_id,m.id AS message_id,MIN(m.seq),COUNT(*) AS matches,s.started_at
                FROM messages_fts_short JOIN {metadata} ON m.id=messages_fts_short.rowid
                JOIN sessions s ON s.id=m.session_id
                WHERE messages_fts_short MATCH ?1",
        );
        let mut params: Vec<Box<dyn rusqlite::types::ToSql>> =
            vec![Box::new(super::super::short_index::query_mode(tokens, require_all))];
        let mut param_idx = 2;
        apply_session_candidates(
            &mut sql,
            &mut params,
            &mut param_idx,
            candidates,
            "+m.session_id",
        )?;
        apply_filters(&mut sql, &mut params, &mut param_idx, filters);
        apply_message_filters(&mut sql, &mut params, &mut param_idx, filters)?;
        write!(
            sql,
            " GROUP BY m.session_id ORDER BY matches DESC,s.started_at DESC,m.session_id
              LIMIT ?{param_idx}"
        )?;
        params.push(Box::new(i64::try_from(limit.unwrap_or(usize::MAX)).unwrap_or(i64::MAX)));
        let refs: Vec<&dyn rusqlite::types::ToSql> = params.iter().map(AsRef::as_ref).collect();
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(refs.as_slice(), |r| {
            Ok(Hit { session_id: r.get(0)?, message_id: r.get(1)? })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    pub(super) fn fts_table_search(
        &self,
        table: &'static str,
        match_query: String,
        filters: &SearchFilters,
        limit: Option<usize>,
        extra: &ExtraAllPredicates<'_>,
    ) -> anyhow::Result<Vec<Hit>> {
        let metadata = message_metadata(filters);
        let unfiltered = matches!(filters.scope, ProjectScope::Global)
            && filters.sources.is_none()
            && filters.time_range == TimeRange::All
            && filters.time_bounds.is_empty()
            && filters.thread_role.is_none()
            && filters.role.is_none()
            && filters.exclude.is_empty()
            && filters.session_ids.is_none()
            && filters.excluded_session_id.is_none()
            && extra.is_empty();
        if unfiltered && table == "messages_fts" {
            prefetch::dense_search(self.conn, &match_query)?;
        }
        let mut sql = if unfiltered {
            format!(
                "WITH ranked AS MATERIALIZED (
                    SELECT m.session_id,m.id,MIN({table}.rank) AS best_rank
                    FROM {table} JOIN {metadata} ON m.id = {table}.rowid
                    WHERE {table} MATCH ?1 GROUP BY m.session_id
                ) SELECT ranked.session_id,ranked.id,ranked.best_rank
                  FROM ranked JOIN sessions s ON s.id = ranked.session_id
                  ORDER BY ranked.best_rank,ranked.session_id"
            )
        } else {
            format!(
                "SELECT m.session_id,m.id,MIN({table}.rank) AS best_rank
                 FROM {table} JOIN {metadata} ON m.id = {table}.rowid
                 JOIN sessions s ON s.id = m.session_id WHERE {table} MATCH ?1"
            )
        };
        let mut params: Vec<Box<dyn rusqlite::types::ToSql>> = vec![Box::new(match_query)];
        let mut param_idx = 2;
        if !unfiltered {
            apply_extra_all_predicates(self.conn, &mut sql, &mut params, &mut param_idx, extra)?;
            apply_filters(&mut sql, &mut params, &mut param_idx, filters);
            apply_message_filters(&mut sql, &mut params, &mut param_idx, filters)?;
            sql.push_str(" GROUP BY m.session_id ORDER BY best_rank, m.session_id");
        }

        if let Some(limit) = limit {
            let limit = i64::try_from(limit).unwrap_or(i64::MAX);
            write!(sql, " LIMIT {limit}")?;
        }

        let param_refs: Vec<&dyn rusqlite::types::ToSql> =
            params.iter().map(AsRef::as_ref).collect();

        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(param_refs.as_slice(), |row| {
            Ok(Hit { session_id: row.get(0)?, message_id: row.get(1)? })
        })?;

        let mut hits = Vec::new();
        for row in rows {
            hits.push(row?);
        }
        Ok(hits)
    }
}

fn fuse_sessions(lists: Vec<(Vec<Hit>, f64)>) -> Vec<Hit> {
    let mut hits: HashMap<String, (Hit, f64, usize)> = HashMap::new();
    for (list, weight) in lists {
        for (rank, hit) in list.into_iter().enumerate() {
            let entry = hits.entry(hit.session_id.clone()).or_insert((
                Hit { session_id: hit.session_id.clone(), message_id: hit.message_id },
                0.0,
                usize::MAX,
            ));
            entry.1 += weight / (60 + rank) as f64;
            if rank < entry.2 {
                entry.0.message_id = hit.message_id;
                entry.2 = rank;
            }
        }
    }
    let mut hits: Vec<_> = hits.into_values().collect();
    hits.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.session_id.cmp(&b.0.session_id)));
    hits.into_iter().map(|(hit, _, _)| hit).collect()
}

fn short_cjk_weight(tokens: &[String], only_short: bool) -> f64 {
    if only_short {
        1.0
    } else if tokens.iter().any(|token| token.chars().count() == 1) {
        0.02
    } else {
        0.35
    }
}

fn message_metadata(filters: &SearchFilters) -> &'static str {
    if matches!(filters.scope, ProjectScope::Global)
        && filters.sources.is_none()
        && filters.time_range == TimeRange::All
        && filters.thread_role.is_none()
        && filters.exclude.is_empty()
        && filters.session_ids.is_none()
    {
        "messages m INDEXED BY idx_messages_search"
    } else {
        "messages m"
    }
}

#[cfg(test)]
mod batch_query_tests;
