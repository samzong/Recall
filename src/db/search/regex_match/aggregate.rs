use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Write as _;

use jiff::tz::TimeZone;

use super::super::aggregate::{
    AggregateBucket, AggregateGroupBy, MessageAggregation, format_time_bucket_key,
};
use super::super::filters::{
    TimeBounds, apply_message_filters, apply_message_time_bounds, contains_unicode_ci,
};
use super::super::query::apply_filters;
use super::super::{SearchEngine, SearchFilters};
use super::{
    InterruptGuard, RegexScanBudget, ScanTracker, SqlParam, clean_exclude_terms, compile_patterns,
    map_sqlite_interrupt, matches_any_regex,
};

impl SearchEngine<'_> {
    #[expect(
        clippy::too_many_arguments,
        reason = "Internal regex aggregation helper mirroring aggregate_messages inputs"
    )]
    pub(in crate::db::search) fn regex_aggregate_messages(
        &self,
        queries: &[&str],
        base_filters: &SearchFilters,
        session_id: Option<&str>,
        effective_bounds: TimeBounds,
        time_axis: bool,
        group_by: Option<AggregateGroupBy>,
        limit: usize,
    ) -> anyhow::Result<MessageAggregation> {
        self.regex_aggregate_messages_with_budget(
            queries,
            base_filters,
            session_id,
            effective_bounds,
            time_axis,
            group_by,
            limit,
            RegexScanBudget::default(),
        )
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "Internal testable regex aggregation helper with explicit scan budget"
    )]
    pub(super) fn regex_aggregate_messages_with_budget(
        &self,
        queries: &[&str],
        base_filters: &SearchFilters,
        session_id: Option<&str>,
        effective_bounds: TimeBounds,
        time_axis: bool,
        group_by: Option<AggregateGroupBy>,
        limit: usize,
        budget: RegexScanBudget,
    ) -> anyhow::Result<MessageAggregation> {
        let patterns = compile_patterns(queries)?;
        let mut tracker = ScanTracker::new(budget);
        let _interrupt =
            InterruptGuard::start(self.conn.get_interrupt_handle(), budget.max_duration);
        let prefilter = self.select_regex_prefilter(&patterns)?;
        let mut metadata_filters = base_filters.clone();
        let exclude_terms = clean_exclude_terms(&base_filters.exclude);
        metadata_filters.exclude.clear();
        let mut where_sql = String::from("WHERE 1=1");
        let mut params: Vec<SqlParam> = Vec::new();
        let mut param_idx = 1;
        Self::apply_prefilter_sql(&prefilter, &mut where_sql, &mut params, &mut param_idx)?;
        apply_filters(&mut where_sql, &mut params, &mut param_idx, &metadata_filters);
        apply_message_filters(&mut where_sql, &mut params, &mut param_idx, &metadata_filters)?;
        if let Some(id) = session_id {
            write!(where_sql, " AND m.session_id = ?{param_idx}")?;
            params.push(Box::new(id.to_string()));
            param_idx += 1;
        }
        if time_axis {
            apply_message_time_bounds(
                &mut where_sql,
                &mut params,
                &mut param_idx,
                effective_bounds,
            );
        }
        let sql = format!(
            "SELECT m.session_id, s.source, s.directory, s.title, m.role, m.seq, m.timestamp, COALESCE(m.timestamp, s.updated_at, s.started_at), m.content
             FROM sessions s JOIN messages m ON m.session_id = s.id
             {where_sql}"
        );
        let refs: Vec<&dyn rusqlite::types::ToSql> = params.iter().map(AsRef::as_ref).collect();
        let mut stmt = self.conn.prepare(&sql)?;
        let mut rows =
            stmt.query(refs.as_slice()).map_err(|e| map_sqlite_interrupt(e, &tracker))?;
        let tz = TimeZone::system();

        let mut total_messages: u64 = 0;
        let mut total_sessions: HashSet<String> = HashSet::new();
        let mut inferred_messages: u64 = 0;
        let mut inferred_sessions: HashSet<String> = HashSet::new();
        let mut dim_buckets: HashMap<String, (u64, HashSet<String>)> = HashMap::new();
        let mut time_buckets: BTreeMap<String, (u64, HashSet<String>)> = BTreeMap::new();
        let mut session_buckets: HashMap<String, (u64, i64, u32, Option<String>)> = HashMap::new();

        while let Some(row) = rows.next().map_err(|e| map_sqlite_interrupt(e, &tracker))? {
            let content: String = row.get(8)?;
            tracker.charge(content.len().saturating_mul(patterns.len()))?;
            if !exclude_terms.is_empty()
                && exclude_terms.iter().any(|term| contains_unicode_ci(&content, term))
            {
                continue;
            }
            if matches_any_regex(&patterns, &content, &tracker)?.is_none() {
                continue;
            }
            let sid: String = row.get(0)?;
            let timestamp: Option<i64> = row.get(6)?;
            if time_axis && timestamp.is_none() {
                inferred_messages = inferred_messages.saturating_add(1);
                inferred_sessions.insert(sid);
                continue;
            }
            total_messages = total_messages.saturating_add(1);
            total_sessions.insert(sid.clone());
            match group_by {
                None => {}
                Some(AggregateGroupBy::Project) => {
                    let dir: Option<String> = row.get(2)?;
                    let key = dir.filter(|d| !d.is_empty()).unwrap_or_else(|| "(unknown)".into());
                    let entry = dim_buckets.entry(key).or_insert_with(|| (0, HashSet::new()));
                    entry.0 = entry.0.saturating_add(1);
                    entry.1.insert(sid);
                }
                Some(AggregateGroupBy::Source) => {
                    let key: String = row.get(1)?;
                    let entry = dim_buckets.entry(key).or_insert_with(|| (0, HashSet::new()));
                    entry.0 = entry.0.saturating_add(1);
                    entry.1.insert(sid);
                }
                Some(AggregateGroupBy::Role) => {
                    let key: String = row.get(4)?;
                    let entry = dim_buckets.entry(key).or_insert_with(|| (0, HashSet::new()));
                    entry.0 = entry.0.saturating_add(1);
                    entry.1.insert(sid);
                }
                Some(AggregateGroupBy::Session) => {
                    let title: Option<String> = row.get(3)?;
                    let seq: u32 = row.get(5)?;
                    let sort_ts: i64 = row.get(7)?;
                    let entry =
                        session_buckets.entry(sid).or_insert_with(|| (0, sort_ts, seq, title));
                    entry.0 = entry.0.saturating_add(1);
                    entry.1 = entry.1.max(sort_ts);
                    entry.2 = entry.2.max(seq);
                }
                Some(AggregateGroupBy::Day | AggregateGroupBy::Week) => {
                    if let Some(ts_ms) = timestamp {
                        let key = format_time_bucket_key(
                            ts_ms,
                            &tz,
                            matches!(group_by, Some(AggregateGroupBy::Week)),
                        )?;
                        let entry = time_buckets.entry(key).or_insert_with(|| (0, HashSet::new()));
                        entry.0 = entry.0.saturating_add(1);
                        entry.1.insert(sid);
                    }
                }
            }
        }
        tracker.check_elapsed()?;

        let (buckets, buckets_truncated) =
            finalize_regex_buckets(group_by, dim_buckets, time_buckets, session_buckets, limit);

        Ok(MessageAggregation {
            total_messages,
            total_sessions: u64::try_from(total_sessions.len()).unwrap_or(u64::MAX),
            r#match: Some("regex"),
            index_scope: "local_only",
            group_by: group_by.map(AggregateGroupBy::as_str),
            buckets,
            buckets_truncated,
            inferred_timestamp_messages: inferred_messages,
            inferred_timestamp_sessions: u64::try_from(inferred_sessions.len()).unwrap_or(u64::MAX),
        })
    }
}

fn finalize_regex_buckets(
    group_by: Option<AggregateGroupBy>,
    dim_buckets: HashMap<String, (u64, HashSet<String>)>,
    time_buckets: BTreeMap<String, (u64, HashSet<String>)>,
    session_buckets: HashMap<String, (u64, i64, u32, Option<String>)>,
    limit: usize,
) -> (Vec<AggregateBucket>, bool) {
    match group_by {
        None => (Vec::new(), false),
        Some(AggregateGroupBy::Day | AggregateGroupBy::Week) => {
            let truncated = time_buckets.len() > limit;
            let buckets = time_buckets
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
            (buckets, truncated)
        }
        Some(AggregateGroupBy::Session) => {
            let mut entries: Vec<_> = session_buckets.into_iter().collect();
            entries.sort_by(|a, b| {
                b.1.0.cmp(&a.1.0).then_with(|| b.1.1.cmp(&a.1.1)).then_with(|| a.0.cmp(&b.0))
            });
            let truncated = entries.len() > limit;
            let buckets = entries
                .into_iter()
                .take(limit)
                .map(|(key, (messages, _, top_seq, title))| AggregateBucket {
                    key,
                    messages,
                    sessions: 1,
                    title: title.map(|t| t.chars().take(160).collect()),
                    top_seq: Some(top_seq),
                })
                .collect();
            (buckets, truncated)
        }
        Some(AggregateGroupBy::Project | AggregateGroupBy::Source | AggregateGroupBy::Role) => {
            let mut entries: Vec<AggregateBucket> = dim_buckets
                .into_iter()
                .map(|(key, (messages, sessions))| AggregateBucket {
                    key,
                    messages,
                    sessions: u64::try_from(sessions.len()).unwrap_or(u64::MAX),
                    title: None,
                    top_seq: None,
                })
                .collect();
            entries.sort_by(|a, b| {
                b.messages
                    .cmp(&a.messages)
                    .then_with(|| b.sessions.cmp(&a.sessions))
                    .then_with(|| a.key.cmp(&b.key))
            });
            let truncated = entries.len() > limit;
            entries.truncate(limit);
            (entries, truncated)
        }
    }
}
