use std::collections::{BTreeMap, HashSet};
use std::fmt::Write as _;

use jiff::Timestamp;
use jiff::tz::TimeZone;

use super::filters::{
    CjkPrefilter, MatchMode, TimeBounds, apply_message_filters, cjk_prefilter_for_literal,
    normalized_or_queries_for_mode,
};
use super::query::{
    apply_filters, apply_short_cjk, fts5_term, short_cjk_tokens, token_uses_trigram,
    tokenize_query, trigram_fts5_query, unicode61_fts5_query,
};
use super::{SearchEngine, SearchFilters, TimeRange};

type SqlParam = Box<dyn rusqlite::types::ToSql>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub(crate) enum AggregateGroupBy {
    Project,
    Source,
    Day,
    Week,
    Session,
    Role,
}

impl AggregateGroupBy {
    pub(crate) fn parse_str(value: &str) -> anyhow::Result<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "project" => Ok(Self::Project),
            "source" => Ok(Self::Source),
            "day" => Ok(Self::Day),
            "week" => Ok(Self::Week),
            "session" => Ok(Self::Session),
            "role" => Ok(Self::Role),
            other => anyhow::bail!(
                "invalid group_by '{other}'; expected project, source, day, week, session, or role"
            ),
        }
    }

    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Project => "project",
            Self::Source => "source",
            Self::Day => "day",
            Self::Week => "week",
            Self::Session => "session",
            Self::Role => "role",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct AggregateBucket {
    pub(crate) key: String,
    pub(crate) messages: u64,
    pub(crate) sessions: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) top_seq: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub(crate) struct MessageAggregation {
    pub(crate) total_messages: u64,
    pub(crate) total_sessions: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) r#match: Option<&'static str>,
    pub(crate) index_scope: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) group_by: Option<&'static str>,
    pub(crate) buckets: Vec<AggregateBucket>,
    pub(crate) buckets_truncated: bool,
    pub(crate) inferred_timestamp_messages: u64,
    pub(crate) inferred_timestamp_sessions: u64,
}

impl SearchEngine<'_> {
    pub(crate) fn aggregate_messages(
        &self,
        query: Option<&str>,
        filters: &SearchFilters,
        session_id: Option<&str>,
        group_by: Option<AggregateGroupBy>,
        limit: usize,
    ) -> anyhow::Result<MessageAggregation> {
        let _snapshot =
            self.conn.is_autocommit().then(|| self.conn.unchecked_transaction()).transpose()?;
        anyhow::ensure!((1..=50).contains(&limit), "limit must be between 1 and 50");
        let trimmed_query = query
            .filter(|q| !q.trim().is_empty())
            .map(|q| if filters.match_mode == MatchMode::Regex { q } else { q.trim() });
        let extra_queries =
            normalized_or_queries_for_mode(&filters.or_queries, filters.match_mode)?;
        if trimmed_query.is_none() && !extra_queries.is_empty() {
            anyhow::bail!("or_queries requires query");
        }

        let effective_bounds = effective_time_bounds(filters.time_range, filters.time_bounds);
        let time_axis = !effective_bounds.is_empty()
            || matches!(group_by, Some(AggregateGroupBy::Day | AggregateGroupBy::Week));

        let mut base_filters = filters.clone();
        base_filters.time_range = TimeRange::All;
        base_filters.time_bounds = TimeBounds::default();

        if filters.match_mode == MatchMode::Regex
            && let Some(primary) = trimmed_query
        {
            let mut all_queries = Vec::with_capacity(1 + extra_queries.len());
            all_queries.push(primary);
            for alt in &extra_queries {
                all_queries.push(alt.as_str());
            }
            return self.regex_aggregate_messages(
                &all_queries,
                &base_filters,
                session_id,
                effective_bounds,
                time_axis,
                group_by,
                limit,
            );
        }

        let from = if trimmed_query.is_none() && filters.exclude.is_empty() {
            "sessions s JOIN messages m INDEXED BY idx_messages_session ON m.session_id = s.id"
        } else {
            "sessions s JOIN messages m ON m.session_id = s.id"
        };
        let mut where_sql = String::from("WHERE 1=1");
        let mut params: Vec<SqlParam> = Vec::new();
        let mut param_idx = 1;

        apply_filters(&mut where_sql, &mut params, &mut param_idx, &base_filters);
        apply_message_filters(&mut where_sql, &mut params, &mut param_idx, &base_filters)?;
        if let Some(id) = session_id {
            write!(where_sql, " AND m.session_id = ?{param_idx}")?;
            params.push(Box::new(id.to_string()));
            param_idx += 1;
        }
        if let Some(primary) = trimmed_query {
            let mut all_queries = Vec::with_capacity(1 + extra_queries.len());
            all_queries.push(primary);
            for alt in &extra_queries {
                all_queries.push(alt.as_str());
            }
            self.apply_query_disjunction(
                &all_queries,
                filters.match_mode,
                &mut where_sql,
                &mut params,
                &mut param_idx,
            )?;
        }

        let (inferred_messages, inferred_sessions) = if time_axis {
            self.count_inferred_null_timestamps(
                from,
                &where_sql,
                &params,
                param_idx,
                effective_bounds,
            )?
        } else {
            (0, 0)
        };

        let mut exact_where = where_sql;
        let mut exact_params = params;
        let mut exact_idx = param_idx;
        if time_axis {
            exact_where.push_str(" AND m.timestamp IS NOT NULL");
            if let Some(since_ms) = effective_bounds.since_ms {
                write!(exact_where, " AND m.timestamp >= ?{exact_idx}")?;
                exact_params.push(Box::new(since_ms));
                exact_idx += 1;
            }
            if let Some(until_ms) = effective_bounds.until_ms {
                write!(exact_where, " AND m.timestamp < ?{exact_idx}")?;
                exact_params.push(Box::new(until_ms));
            }
        }

        let exact_refs: Vec<&dyn rusqlite::types::ToSql> =
            exact_params.iter().map(AsRef::as_ref).collect();
        let (total_messages, total_sessions): (u64, u64) = self.conn.query_row(
            &format!("SELECT COUNT(*), COUNT(DISTINCT m.session_id) FROM {from} {exact_where}"),
            exact_refs.as_slice(),
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;

        let (buckets, buckets_truncated) = match group_by {
            None => (Vec::new(), false),
            Some(AggregateGroupBy::Day | AggregateGroupBy::Week) => self.aggregate_time_buckets(
                from,
                &exact_where,
                exact_refs.as_slice(),
                matches!(group_by, Some(AggregateGroupBy::Week)),
                limit,
            )?,
            Some(group) => {
                self.aggregate_sql_buckets(from, &exact_where, exact_refs.as_slice(), group, limit)?
            }
        };

        Ok(MessageAggregation {
            total_messages,
            total_sessions,
            r#match: trimmed_query.map(|_| filters.match_mode.as_str()),
            index_scope: "local_only",
            group_by: group_by.map(AggregateGroupBy::as_str),
            buckets,
            buckets_truncated,
            inferred_timestamp_messages: inferred_messages,
            inferred_timestamp_sessions: inferred_sessions,
        })
    }

    fn count_inferred_null_timestamps(
        &self,
        from: &str,
        base_where: &str,
        base_params: &[SqlParam],
        mut param_idx: usize,
        bounds: TimeBounds,
    ) -> anyhow::Result<(u64, u64)> {
        let mut sql = format!(
            "SELECT COUNT(*), COUNT(DISTINCT m.session_id) FROM {from} {base_where} AND m.timestamp IS NULL"
        );
        let mut extra_params: Vec<i64> = Vec::new();
        if let Some(since_ms) = bounds.since_ms {
            write!(sql, " AND COALESCE(s.updated_at, s.started_at) >= ?{param_idx}")?;
            extra_params.push(since_ms);
            param_idx += 1;
        }
        if let Some(until_ms) = bounds.until_ms {
            write!(sql, " AND s.started_at < ?{param_idx}")?;
            extra_params.push(until_ms);
        }
        let mut refs: Vec<&dyn rusqlite::types::ToSql> =
            base_params.iter().map(AsRef::as_ref).collect();
        for value in &extra_params {
            refs.push(value);
        }
        self.conn
            .query_row(&sql, refs.as_slice(), |row| Ok((row.get(0)?, row.get(1)?)))
            .map_err(Into::into)
    }

    fn aggregate_sql_buckets(
        &self,
        from: &str,
        where_sql: &str,
        params: &[&dyn rusqlite::types::ToSql],
        group: AggregateGroupBy,
        limit: usize,
    ) -> anyhow::Result<(Vec<AggregateBucket>, bool)> {
        let fetch = i64::try_from(limit.saturating_add(1)).unwrap_or(i64::MAX);
        let sql = match group {
            AggregateGroupBy::Project => format!(
                "SELECT COALESCE(NULLIF(s.directory, ''), '(unknown)') AS k, COUNT(*) AS msgs, COUNT(DISTINCT m.session_id) AS sess, NULL, NULL
                 FROM {from} {where_sql}
                 GROUP BY k
                 ORDER BY msgs DESC, sess DESC, k ASC
                 LIMIT {fetch}"
            ),
            AggregateGroupBy::Source => format!(
                "SELECT s.source AS k, COUNT(*) AS msgs, COUNT(DISTINCT m.session_id) AS sess, NULL, NULL
                 FROM {from} {where_sql}
                 GROUP BY k
                 ORDER BY msgs DESC, sess DESC, k ASC
                 LIMIT {fetch}"
            ),
            AggregateGroupBy::Role => format!(
                "SELECT m.role AS k, COUNT(*) AS msgs, COUNT(DISTINCT m.session_id) AS sess, NULL, NULL
                 FROM {from} {where_sql}
                 GROUP BY k
                 ORDER BY msgs DESC, sess DESC, k ASC
                 LIMIT {fetch}"
            ),
            AggregateGroupBy::Session => format!(
                "SELECT m.session_id AS k, COUNT(*) AS msgs, 1 AS sess, s.title, MAX(m.seq)
                 FROM {from} {where_sql}
                 GROUP BY m.session_id
                 ORDER BY msgs DESC, MAX(COALESCE(m.timestamp, s.updated_at, s.started_at)) DESC, k ASC
                 LIMIT {fetch}"
            ),
            AggregateGroupBy::Day | AggregateGroupBy::Week => return Ok((Vec::new(), false)),
        };
        let mut stmt = self.conn.prepare(&sql)?;
        let mut buckets: Vec<AggregateBucket> = stmt
            .query_map(params, |row| {
                let title: Option<String> = row.get(3)?;
                Ok(AggregateBucket {
                    key: row.get(0)?,
                    messages: row.get(1)?,
                    sessions: row.get(2)?,
                    title: title.map(|t| t.chars().take(160).collect()),
                    top_seq: row.get(4)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let truncated = buckets.len() > limit;
        buckets.truncate(limit);
        Ok((buckets, truncated))
    }

    fn aggregate_time_buckets(
        &self,
        from: &str,
        where_sql: &str,
        params: &[&dyn rusqlite::types::ToSql],
        by_week: bool,
        limit: usize,
    ) -> anyhow::Result<(Vec<AggregateBucket>, bool)> {
        let tz = TimeZone::system();
        let sql = format!("SELECT m.timestamp, m.session_id FROM {from} {where_sql}");
        let mut stmt = self.conn.prepare(&sql)?;
        let mut map: BTreeMap<String, (u64, HashSet<String>)> = BTreeMap::new();
        let rows =
            stmt.query_map(params, |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?)))?;
        for row in rows {
            let (ts_ms, sid) = row?;
            let key = format_time_bucket_key(ts_ms, &tz, by_week)?;
            let entry = map.entry(key).or_insert_with(|| (0, HashSet::new()));
            entry.0 = entry.0.saturating_add(1);
            entry.1.insert(sid);
        }
        let total = map.len();
        let truncated = total > limit;
        let buckets = map
            .into_iter()
            .rev()
            .take(limit)
            .map(|(key, (messages, sessions))| AggregateBucket {
                key,
                messages,
                sessions: u64::try_from(sessions.len()).unwrap_or(u64::MAX),
                title: None,
                top_seq: None,
            })
            .collect();
        Ok((buckets, truncated))
    }

    fn apply_query_disjunction(
        &self,
        queries: &[&str],
        mode: MatchMode,
        sql: &mut String,
        params: &mut Vec<SqlParam>,
        param_idx: &mut usize,
    ) -> anyhow::Result<()> {
        let mut branches = Vec::new();
        for query in queries {
            let clause = self.single_query_predicate(query, mode, params, param_idx)?;
            branches.push(clause);
        }
        if branches.is_empty() {
            sql.push_str(" AND 0");
        } else {
            write!(sql, " AND ({})", branches.join(" OR "))?;
        }
        Ok(())
    }

    fn single_query_predicate(
        &self,
        query: &str,
        mode: MatchMode,
        params: &mut Vec<SqlParam>,
        param_idx: &mut usize,
    ) -> anyhow::Result<String> {
        if mode == MatchMode::Literal {
            let trimmed = query.trim();
            if trimmed.is_empty() {
                return Ok("0".to_string());
            }
            let mut parts = Vec::new();
            match cjk_prefilter_for_literal(trimmed) {
                CjkPrefilter::Trigram(cjk) if self.trigram_ready_check()? => {
                    parts.push(format!(
                        "m.id IN (SELECT rowid FROM messages_fts_trigram WHERE messages_fts_trigram MATCH ?{})",
                        *param_idx
                    ));
                    params.push(Box::new(fts5_term(&cjk, false)));
                    *param_idx += 1;
                }
                CjkPrefilter::Short(cjk) if crate::db::short_index::ready(self.conn)? => {
                    parts.push(format!(
                        "m.id IN (SELECT rowid FROM messages_fts_short WHERE messages_fts_short MATCH ?{})",
                        *param_idx
                    ));
                    params.push(Box::new(crate::db::short_index::query(&[cjk])));
                    *param_idx += 1;
                }
                _ => {}
            }
            parts.push(format!("recall_contains_ci(m.content, ?{})", *param_idx));
            params.push(Box::new(trimmed.to_string()));
            *param_idx += 1;
            return Ok(format!("({})", parts.join(" AND ")));
        }

        let tokens = tokenize_query(query);
        if tokens.is_empty() {
            return Ok("0".to_string());
        }
        if tokens.iter().any(|token| token_uses_trigram(token)) && !self.trigram_ready_check()? {
            anyhow::bail!(
                "Substring search is unavailable while the search index rebuilds in the background. Retry after indexing finishes."
            );
        }
        let require_all = mode == MatchMode::All;
        let latin_q = unicode61_fts5_query(&tokens, require_all);
        let trigram_q = trigram_fts5_query(&tokens, require_all);
        let short = short_cjk_tokens(&tokens);
        let mut parts = Vec::new();
        if !latin_q.is_empty() {
            parts.push(format!(
                "m.id IN (SELECT rowid FROM messages_fts WHERE messages_fts MATCH ?{})",
                *param_idx
            ));
            params.push(Box::new(latin_q));
            *param_idx += 1;
        }
        if !trigram_q.is_empty() {
            parts.push(format!(
                "m.id IN (SELECT rowid FROM messages_fts_trigram WHERE messages_fts_trigram MATCH ?{})",
                *param_idx
            ));
            params.push(Box::new(trigram_q));
            *param_idx += 1;
        }
        if !short.is_empty() {
            if crate::db::short_index::ready(self.conn)? {
                parts.push(format!(
                    "m.id IN (SELECT rowid FROM messages_fts_short WHERE messages_fts_short MATCH ?{})",
                    *param_idx
                ));
                params.push(Box::new(crate::db::short_index::query_mode(&short, require_all)));
                *param_idx += 1;
            } else {
                let mut short_clause = String::from("1=1");
                apply_short_cjk(&mut short_clause, params, param_idx, &short, require_all);
                parts.push(format!("({short_clause})"));
            }
        }
        if parts.is_empty() {
            return Ok("0".to_string());
        }
        let joiner = if require_all { " AND " } else { " OR " };
        Ok(format!("({})", parts.join(joiner)))
    }

    fn trigram_ready_check(&self) -> anyhow::Result<bool> {
        self.conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM background_job_state WHERE job='trigram' AND phase IN ('ready', 'done'))",
                [],
                |row| row.get(0),
            )
            .map_err(Into::into)
    }
}

fn effective_time_bounds(time_range: TimeRange, explicit: TimeBounds) -> TimeBounds {
    if !explicit.is_empty() {
        return explicit;
    }
    TimeBounds { since_ms: time_range.millis_ago(), until_ms: None }
}

pub(super) fn format_time_bucket_key(
    ts_ms: i64,
    tz: &TimeZone,
    by_week: bool,
) -> anyhow::Result<String> {
    let ts = Timestamp::from_millisecond(ts_ms)
        .map_err(|error| anyhow::anyhow!("invalid message timestamp {ts_ms}: {error}"))?;
    let date = ts.to_zoned_datetime(tz.clone()).date();
    let bucket_date = if by_week {
        let offset = i64::from(date.weekday().to_monday_zero_offset());
        date.checked_sub(jiff::Span::new().days(offset))
            .map_err(|error| anyhow::anyhow!("week calculation failed: {error}"))?
    } else {
        date
    };
    Ok(bucket_date.to_string())
}

#[cfg(test)]
mod tests;
