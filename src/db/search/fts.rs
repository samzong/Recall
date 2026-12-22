mod prefetch;

use super::query::{
    apply_session_candidates, apply_short_cjk, cjk_trigram_fallback, is_short_cjk_token,
    short_cjk_tokens, token_uses_trigram, tokenize_query, trigram_fts5_query, unicode61_fts5_query,
};
use super::*;
use std::collections::HashSet;

type MessageRow = (i64, MessageHit);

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
        let tokens = tokenize_query(query);
        if tokens.is_empty() || limit == Some(0) {
            return Ok(Vec::new());
        }
        self.ensure_trigram_ready(&tokens)?;
        let short = short_cjk_tokens(&tokens);
        let only_short = tokens.iter().all(|token| is_short_cjk_token(token));
        let queries: Vec<_> = [
            ("messages_fts_trigram", trigram_fts5_query(&tokens)),
            ("messages_fts", unicode61_fts5_query(&tokens)),
        ]
        .into_iter()
        .filter(|(_, query)| !query.is_empty())
        .collect();
        let multiple = queries.len() > 1 || !short.is_empty();
        let candidate_limit = if multiple { None } else { limit.map(|limit| limit.max(5)) };
        let mut lists = Vec::new();
        for (table, match_query) in queries {
            lists.push((self.fts_table_search(table, match_query, filters, candidate_limit)?, 1.0));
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
                self.short_cjk_session_search(&short, filters, candidate_limit, scope)?,
                short_cjk_weight(&short, only_short),
            ));
        }
        let mut hits = if lists.len() == 1 { lists.remove(0).0 } else { fuse_sessions(lists) };
        if hits.len() < 5 {
            let fallback = cjk_trigram_fallback(&tokens);
            if !fallback.is_empty() {
                let mut seen: HashSet<_> = hits.iter().map(|hit| hit.session_id.clone()).collect();
                for hit in
                    self.fts_table_search("messages_fts_trigram", fallback, filters, limit)?
                {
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
    ) -> anyhow::Result<Vec<Hit>> {
        if super::super::short_index::ready(self.conn)? {
            return self.indexed_short_sessions(tokens, filters, limit, candidates);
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
        apply_short_cjk(&mut sql, &mut params, &mut param_idx, tokens);
        apply_filters(&mut sql, &mut params, &mut param_idx, filters);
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
    ) -> anyhow::Result<Vec<Hit>> {
        let metadata = message_metadata(filters);
        let mut sql = format!(
            "SELECT m.session_id,m.id AS message_id,MIN(m.seq),COUNT(*) AS matches,s.started_at
                FROM messages_fts_short JOIN {metadata} ON m.id=messages_fts_short.rowid
                JOIN sessions s ON s.id=m.session_id
                WHERE messages_fts_short MATCH ?1",
        );
        let mut params: Vec<Box<dyn rusqlite::types::ToSql>> =
            vec![Box::new(super::super::short_index::query(tokens))];
        let mut param_idx = 2;
        apply_session_candidates(
            &mut sql,
            &mut params,
            &mut param_idx,
            candidates,
            "+m.session_id",
        )?;
        apply_filters(&mut sql, &mut params, &mut param_idx, filters);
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

    pub(crate) fn search_messages(
        &self,
        query: &str,
        filters: &SearchFilters,
        session_id: Option<&str>,
        limit: usize,
    ) -> anyhow::Result<Vec<MessageHit>> {
        let _snapshot =
            self.conn.is_autocommit().then(|| self.conn.unchecked_transaction()).transpose()?;
        anyhow::ensure!((1..=50).contains(&limit), "limit must be between 1 and 50");
        let tokens = tokenize_query(query);
        self.ensure_trigram_ready(&tokens)?;
        let short = short_cjk_tokens(&tokens);
        let only_short = tokens.iter().all(|token| is_short_cjk_token(token));
        let mut lists = Vec::new();
        for (table, query) in [
            ("messages_fts", unicode61_fts5_query(&tokens)),
            ("messages_fts_trigram", trigram_fts5_query(&tokens)),
        ] {
            if !query.is_empty() {
                lists.push((
                    self.message_table_search(
                        Some((table, query)),
                        &[],
                        filters,
                        session_id,
                        limit,
                        None,
                    )?,
                    1.0,
                ));
            }
        }
        if !short.is_empty() {
            let primary_count = lists
                .iter()
                .flat_map(|(hits, _)| hits.iter().map(|(id, _)| *id))
                .collect::<HashSet<_>>()
                .len();
            let candidates: Vec<_> = lists
                .iter()
                .flat_map(|(hits, _)| hits.iter().map(|(_, hit)| hit.session_id.clone()))
                .collect::<HashSet<_>>()
                .into_iter()
                .collect();
            let scope = (!only_short && session_id.is_none() && primary_count >= 5)
                .then_some(candidates.as_slice());
            lists.push((
                self.message_table_search(None, &short, filters, session_id, limit, scope)?,
                short_cjk_weight(&short, only_short),
            ));
        }
        let mut hits = fuse_messages(lists);
        if hits.len() < 5 {
            let fallback = cjk_trigram_fallback(&tokens);
            if !fallback.is_empty() {
                let mut seen: HashSet<_> = hits.iter().map(|(id, _)| *id).collect();
                for row in self.message_table_search(
                    Some(("messages_fts_trigram", fallback)),
                    &[],
                    filters,
                    session_id,
                    limit,
                    None,
                )? {
                    if seen.insert(row.0) {
                        hits.push(row);
                    }
                }
            }
        }
        Ok(hits.into_iter().take(limit).map(|(_, hit)| hit).collect())
    }

    fn message_table_search(
        &self,
        fts: Option<(&'static str, String)>,
        short: &[String],
        filters: &SearchFilters,
        session_id: Option<&str>,
        limit: usize,
        candidates: Option<&[String]>,
    ) -> anyhow::Result<Vec<MessageRow>> {
        if fts.is_none() && super::super::short_index::ready(self.conn)? {
            return self.indexed_short_messages(short, filters, session_id, limit, candidates);
        }
        let (from, excerpt, predicate, order) = match &fts {
            Some((table, _)) => (
                format!("{table} JOIN messages m ON m.id={table}.rowid"),
                format!("snippet({table}, 0, char(1), char(2), '…', 48)"),
                format!("{table} MATCH ?1"),
                format!("{table}.rank, "),
            ),
            None => ("messages m".into(), "m.content".into(), "1=1".into(), String::new()),
        };
        let mut sql = format!(
            "SELECT m.id, m.session_id, s.source_id, s.source, s.title, m.seq, m.role, m.timestamp, {excerpt}, s.directory FROM {from} JOIN sessions s ON s.id=m.session_id WHERE {predicate}"
        );
        let mut params: Vec<Box<dyn rusqlite::types::ToSql>> = Vec::new();
        if let Some((_, query)) = fts {
            params.push(Box::new(query));
        }
        let mut param_idx = params.len() + 1;
        apply_session_candidates(
            &mut sql,
            &mut params,
            &mut param_idx,
            candidates,
            "m.session_id",
        )?;
        if !short.is_empty() {
            apply_short_cjk(&mut sql, &mut params, &mut param_idx, short);
        }
        apply_filters(&mut sql, &mut params, &mut param_idx, filters);
        if let Some(id) = session_id {
            write!(sql, " AND m.session_id=?{param_idx}")?;
            params.push(Box::new(id.to_string()));
        }
        write!(sql, " ORDER BY {order}m.session_id, m.seq, m.id LIMIT {limit}")?;
        self.message_rows(&sql, &params)
    }

    fn indexed_short_messages(
        &self,
        tokens: &[String],
        filters: &SearchFilters,
        session_id: Option<&str>,
        limit: usize,
        candidates: Option<&[String]>,
    ) -> anyhow::Result<Vec<MessageRow>> {
        let mut sql = String::from(
            "WITH hits AS MATERIALIZED (
                SELECT m.id,m.session_id,m.seq
                FROM messages m INDEXED BY idx_messages_session JOIN sessions s ON s.id=m.session_id
                WHERE EXISTS (SELECT 1 FROM messages_fts_short WHERE messages_fts_short MATCH ?1)
                  AND m.id IN (SELECT rowid FROM messages_fts_short WHERE messages_fts_short MATCH ?1)",
        );
        let mut params: Vec<Box<dyn rusqlite::types::ToSql>> =
            vec![Box::new(super::super::short_index::query(tokens))];
        let mut param_idx = 2;
        apply_session_candidates(
            &mut sql,
            &mut params,
            &mut param_idx,
            candidates,
            "m.session_id",
        )?;
        apply_filters(&mut sql, &mut params, &mut param_idx, filters);
        if let Some(id) = session_id {
            write!(sql, " AND m.session_id=?{param_idx}")?;
            params.push(Box::new(id.to_string()));
        }
        write!(sql,
            " ORDER BY m.session_id,m.seq,m.id LIMIT {limit}
             ) SELECT m.id,m.session_id,s.source_id,s.source,s.title,m.seq,m.role,m.timestamp,m.content,s.directory
               FROM hits h JOIN messages m ON m.id=h.id JOIN sessions s ON s.id=h.session_id
               ORDER BY h.session_id,h.seq,h.id"
        )?;
        self.message_rows(&sql, &params)
    }

    fn message_rows(
        &self,
        sql: &str,
        params: &[Box<dyn rusqlite::types::ToSql>],
    ) -> anyhow::Result<Vec<MessageRow>> {
        let refs: Vec<&dyn rusqlite::types::ToSql> = params.iter().map(AsRef::as_ref).collect();
        let mut stmt = self.conn.prepare(sql)?;
        let rows = stmt.query_map(refs.as_slice(), |row| {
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
                    excerpt: message_excerpt(&row.get::<_, String>(8)?),
                    locations: Vec::new(),
                    alternative_versions: 0,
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

    pub(super) fn fts_table_search(
        &self,
        table: &'static str,
        match_query: String,
        filters: &SearchFilters,
        limit: Option<usize>,
    ) -> anyhow::Result<Vec<Hit>> {
        let metadata = message_metadata(filters);
        let unfiltered = matches!(filters.scope, ProjectScope::Global)
            && filters.sources.is_none()
            && filters.time_range == TimeRange::All
            && filters.thread_role.is_none()
            && filters.excluded_session_id.is_none();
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
            apply_filters(&mut sql, &mut params, &mut param_idx, filters);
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

fn fuse_messages(lists: Vec<(Vec<MessageRow>, f64)>) -> Vec<MessageRow> {
    let mut hits: HashMap<i64, (MessageHit, f64)> = HashMap::new();
    for (list, weight) in lists {
        for (rank, (id, hit)) in list.into_iter().enumerate() {
            hits.entry(id).or_insert((hit, 0.0)).1 += weight / (60 + rank) as f64;
        }
    }
    let mut hits: Vec<_> = hits.into_iter().collect();
    hits.sort_by(|a, b| {
        b.1.1
            .total_cmp(&a.1.1)
            .then_with(|| a.1.0.session_id.cmp(&b.1.0.session_id))
            .then_with(|| a.1.0.seq.cmp(&b.1.0.seq))
            .then_with(|| a.0.cmp(&b.0))
    });
    hits.into_iter().map(|(id, (hit, _))| (id, hit)).collect()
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
    {
        "messages m INDEXED BY idx_messages_search"
    } else {
        "messages m"
    }
}

#[cfg(test)]
mod batch_query_tests;
