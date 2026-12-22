use super::*;

type MessageRow = (i64, MessageHit);

impl SearchEngine<'_> {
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
        if let Some(cap) = filters.per_session_limit {
            anyhow::ensure!((1..=5).contains(&cap), "per_session_limit must be between 1 and 5");
        }
        anyhow::ensure!(
            filters.around <= super::super::MAX_AROUND_NEIGHBORS,
            "around must be between 0 and {}",
            super::super::MAX_AROUND_NEIGHBORS
        );
        let extra = normalized_or_queries_for_mode(&filters.or_queries, filters.match_mode)?;
        if filters.match_mode == MatchMode::Regex {
            let mut queries = Vec::with_capacity(1 + extra.len());
            queries.push(query);
            for alt in &extra {
                queries.push(alt.as_str());
            }
            let mut hits = self.regex_message_search(&queries, filters, session_id, limit)?;
            attach_neighbors(self.conn, &mut hits, filters.around)?;
            return Ok(hits);
        }
        let fetch_limit =
            if extra.is_empty() { limit } else { limit.saturating_mul(2).clamp(20, 100) };
        let rows = if extra.is_empty() {
            self.single_message_search(query, filters, session_id, fetch_limit)?
        } else {
            let mut lists = Vec::with_capacity(1 + extra.len());
            lists.push((self.single_message_search(query, filters, session_id, fetch_limit)?, 1.0));
            for alt in &extra {
                lists.push((
                    self.single_message_search(alt, filters, session_id, fetch_limit)?,
                    1.0,
                ));
            }
            fuse_messages(lists)
        };
        let mut final_hits: Vec<MessageHit> = if let Some(cap) = filters.per_session_limit {
            let cap = usize::try_from(cap).unwrap_or(5);
            let mut counts: HashMap<String, usize> = HashMap::new();
            let mut kept = Vec::with_capacity(limit);
            for (_, hit) in rows {
                let seen = counts.entry(hit.session_id.clone()).or_insert(0);
                if *seen < cap {
                    *seen += 1;
                    kept.push(hit);
                    if kept.len() == limit {
                        break;
                    }
                }
            }
            kept
        } else {
            rows.into_iter().take(limit).map(|(_, hit)| hit).collect()
        };
        attach_neighbors(self.conn, &mut final_hits, filters.around)?;
        Ok(final_hits)
    }

    fn single_message_search(
        &self,
        query: &str,
        filters: &SearchFilters,
        session_id: Option<&str>,
        limit: usize,
    ) -> anyhow::Result<Vec<MessageRow>> {
        if filters.match_mode == MatchMode::Literal {
            return self.literal_message_search(query, filters, session_id, limit);
        }
        let tokens = tokenize_query(query);
        if tokens.is_empty() {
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
                return self.message_table_search(
                    Some(("messages_fts", latin_q)),
                    &[],
                    filters,
                    session_id,
                    limit,
                    None,
                    true,
                    &extra,
                );
            }
            if !trigram_q.is_empty() {
                let extra = ExtraAllPredicates { trigram_fts: None, short_cjk: &short };
                return self.message_table_search(
                    Some(("messages_fts_trigram", trigram_q)),
                    &[],
                    filters,
                    session_id,
                    limit,
                    None,
                    true,
                    &extra,
                );
            }
            if !short.is_empty() {
                let no_extra = ExtraAllPredicates::default();
                return self.message_table_search(
                    None, &short, filters, session_id, limit, None, true, &no_extra,
                );
            }
            return Ok(Vec::new());
        }

        let only_short = tokens.iter().all(|token| is_short_cjk_token(token));
        let active_fts: Vec<_> = [
            ("messages_fts", unicode61_fts5_query(&tokens, false)),
            ("messages_fts_trigram", trigram_fts5_query(&tokens, false)),
        ]
        .into_iter()
        .filter(|(_, q)| !q.is_empty())
        .collect();
        let no_extra = ExtraAllPredicates::default();
        let mut lists = Vec::new();
        for (table, fts_query) in active_fts {
            lists.push((
                self.message_table_search(
                    Some((table, fts_query)),
                    &[],
                    filters,
                    session_id,
                    limit,
                    None,
                    false,
                    &no_extra,
                )?,
                1.0,
            ));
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
                self.message_table_search(
                    None, &short, filters, session_id, limit, scope, false, &no_extra,
                )?,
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
                    false,
                    &no_extra,
                )? {
                    if seen.insert(row.0) {
                        hits.push(row);
                    }
                }
            }
        }
        Ok(hits)
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "Internal query dispatch with optional FTS leg and mode"
    )]
    fn message_table_search(
        &self,
        fts: Option<(&'static str, String)>,
        short: &[String],
        filters: &SearchFilters,
        session_id: Option<&str>,
        limit: usize,
        candidates: Option<&[String]>,
        require_all: bool,
        extra: &ExtraAllPredicates<'_>,
    ) -> anyhow::Result<Vec<MessageRow>> {
        if fts.is_none() && crate::db::short_index::ready(self.conn)? {
            return self.indexed_short_messages(
                short,
                filters,
                session_id,
                limit,
                candidates,
                require_all,
            );
        }
        let fts_table = fts.as_ref().map(|(table, _)| *table);
        let (from, excerpt, predicate, rank_col, order_prefix) = match fts_table {
            Some(table) => (
                format!("{table} JOIN messages m ON m.id={table}.rowid"),
                format!("snippet({table}, 0, char(1), char(2), '…', 48)"),
                format!("{table} MATCH ?1"),
                format!("{table}.rank AS sort_rank, "),
                "sort_rank, ",
            ),
            None => ("messages m".into(), "m.content".into(), "1=1".into(), String::new(), ""),
        };
        let mut where_sql = format!("WHERE {predicate}");
        let mut params: Vec<Box<dyn rusqlite::types::ToSql>> = Vec::new();
        if let Some((_, query)) = fts {
            params.push(Box::new(query));
        }
        let mut param_idx = params.len() + 1;
        apply_session_candidates(
            &mut where_sql,
            &mut params,
            &mut param_idx,
            candidates,
            "m.session_id",
        )?;
        if !short.is_empty() {
            apply_short_cjk(&mut where_sql, &mut params, &mut param_idx, short, require_all);
        }
        apply_extra_all_predicates(self.conn, &mut where_sql, &mut params, &mut param_idx, extra)?;
        apply_filters(&mut where_sql, &mut params, &mut param_idx, filters);
        apply_message_filters(&mut where_sql, &mut params, &mut param_idx, filters)?;
        if let Some(id) = session_id {
            write!(where_sql, " AND m.session_id=?{param_idx}")?;
            params.push(Box::new(id.to_string()));
        }
        let sql = if let (Some(cap), None) = (filters.per_session_limit, session_id) {
            let cap_order = if order_prefix.is_empty() {
                "COALESCE(m.timestamp, s.updated_at, s.started_at) DESC, m.session_id ASC, m.seq DESC, m.id DESC".to_string()
            } else {
                format!(
                    "{}COALESCE(m.timestamp, s.updated_at, s.started_at) DESC, m.session_id ASC, m.seq DESC, m.id DESC",
                    rank_col.trim_end_matches(" AS sort_rank, ").to_string() + ", "
                )
            };
            let outer_excerpt = match fts_table {
                Some(table) => format!(
                    "(SELECT snippet({table}, 0, char(1), char(2), '…', 48) FROM {table} WHERE {table}.rowid = m.id AND {table} MATCH ?1)"
                ),
                None => "m.content".to_string(),
            };
            format!(
                "WITH ranked AS (
                    SELECT m.id, m.session_id, m.seq,
                           {rank_col}COALESCE(m.timestamp, s.updated_at, s.started_at) AS sort_ts,
                           ROW_NUMBER() OVER (PARTITION BY m.session_id ORDER BY {cap_order}) AS session_rn
                    FROM {from} JOIN sessions s ON s.id=m.session_id {where_sql}
                 ),
                 hits AS MATERIALIZED (
                    SELECT id, session_id, seq, {order_prefix}sort_ts
                    FROM ranked
                    WHERE session_rn <= {cap}
                    ORDER BY {order_prefix}sort_ts DESC, session_id ASC, seq DESC, id DESC
                    LIMIT {limit}
                 )
                 SELECT m.id, m.session_id, s.source_id, s.source, s.title, m.seq, m.role, m.timestamp, {outer_excerpt}, s.directory
                 FROM hits h JOIN messages m ON m.id=h.id JOIN sessions s ON s.id=m.session_id
                 ORDER BY {order_prefix}h.sort_ts DESC, h.session_id ASC, h.seq DESC, h.id DESC"
            )
        } else {
            let tail_order = if order_prefix.is_empty() {
                "COALESCE(m.timestamp, s.updated_at, s.started_at) DESC, m.session_id ASC, m.seq DESC, m.id DESC".to_string()
            } else {
                format!(
                    "{}COALESCE(m.timestamp, s.updated_at, s.started_at) DESC, m.session_id ASC, m.seq DESC, m.id DESC",
                    rank_col.trim_end_matches(" AS sort_rank, ").to_string() + ", "
                )
            };
            format!(
                "SELECT m.id, m.session_id, s.source_id, s.source, s.title, m.seq, m.role, m.timestamp, {excerpt}, s.directory
                 FROM {from} JOIN sessions s ON s.id=m.session_id {where_sql}
                 ORDER BY {tail_order} LIMIT {limit}"
            )
        };
        self.message_rows(&sql, &params)
    }

    fn indexed_short_messages(
        &self,
        tokens: &[String],
        filters: &SearchFilters,
        session_id: Option<&str>,
        limit: usize,
        candidates: Option<&[String]>,
        require_all: bool,
    ) -> anyhow::Result<Vec<MessageRow>> {
        let mut where_sql = String::from(
            "WHERE EXISTS (SELECT 1 FROM messages_fts_short WHERE messages_fts_short MATCH ?1)
               AND m.id IN (SELECT rowid FROM messages_fts_short WHERE messages_fts_short MATCH ?1)",
        );
        let mut params: Vec<Box<dyn rusqlite::types::ToSql>> =
            vec![Box::new(crate::db::short_index::query_mode(tokens, require_all))];
        let mut param_idx = 2;
        apply_session_candidates(
            &mut where_sql,
            &mut params,
            &mut param_idx,
            candidates,
            "m.session_id",
        )?;
        apply_filters(&mut where_sql, &mut params, &mut param_idx, filters);
        apply_message_filters(&mut where_sql, &mut params, &mut param_idx, filters)?;
        if let Some(id) = session_id {
            write!(where_sql, " AND m.session_id=?{param_idx}")?;
            params.push(Box::new(id.to_string()));
        }
        let sql = if let (Some(cap), None) = (filters.per_session_limit, session_id) {
            format!(
                "WITH ranked AS (
                    SELECT m.id, m.session_id, m.seq,
                           COALESCE(m.timestamp, s.updated_at, s.started_at) AS sort_ts,
                           ROW_NUMBER() OVER (PARTITION BY m.session_id ORDER BY COALESCE(m.timestamp, s.updated_at, s.started_at) DESC, m.session_id ASC, m.seq DESC, m.id DESC) AS session_rn
                    FROM messages m INDEXED BY idx_messages_session JOIN sessions s ON s.id=m.session_id
                    {where_sql}
                 ),
                 hits AS MATERIALIZED (
                    SELECT id, session_id, seq, sort_ts
                    FROM ranked
                    WHERE session_rn <= {cap}
                    ORDER BY sort_ts DESC, session_id ASC, seq DESC, id DESC
                    LIMIT {limit}
                 )
                 SELECT m.id,m.session_id,s.source_id,s.source,s.title,m.seq,m.role,m.timestamp,m.content,s.directory
                 FROM hits h JOIN messages m ON m.id=h.id JOIN sessions s ON s.id=h.session_id
                 ORDER BY h.sort_ts DESC,h.session_id ASC,h.seq DESC,h.id DESC"
            )
        } else {
            format!(
                "WITH hits AS MATERIALIZED (
                    SELECT m.id,m.session_id,m.seq,COALESCE(m.timestamp, s.updated_at, s.started_at) AS sort_ts
                    FROM messages m INDEXED BY idx_messages_session JOIN sessions s ON s.id=m.session_id
                    {where_sql}
                    ORDER BY sort_ts DESC,m.session_id ASC,m.seq DESC,m.id DESC LIMIT {limit}
                 ) SELECT m.id,m.session_id,s.source_id,s.source,s.title,m.seq,m.role,m.timestamp,m.content,s.directory
                   FROM hits h JOIN messages m ON m.id=h.id JOIN sessions s ON s.id=h.session_id
                   ORDER BY h.sort_ts DESC,h.session_id ASC,h.seq DESC,h.id DESC"
            )
        };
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
            .then_with(|| b.1.0.timestamp.cmp(&a.1.0.timestamp))
            .then_with(|| a.1.0.session_id.cmp(&b.1.0.session_id))
            .then_with(|| a.1.0.seq.cmp(&b.1.0.seq))
            .then_with(|| a.0.cmp(&b.0))
    });
    hits.into_iter().map(|(id, (hit, _))| (id, hit)).collect()
}
