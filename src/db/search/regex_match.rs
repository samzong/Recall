mod aggregate;
pub(in crate::db::search) mod budget;

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;

use budget::{InterruptGuard, RegexScanBudget, ScanTracker, map_sqlite_interrupt};
use regex_automata::meta::{Config as MetaConfig, Regex};
use regex_automata::util::syntax::Config as SyntaxConfig;
use regex_syntax::ParserBuilder;
use regex_syntax::hir::literal::{ExtractKind, Extractor};

use super::filters::{
    CjkPrefilter, apply_message_filters, cjk_prefilter_for_literal, contains_unicode_ci,
};
use super::query::{apply_filters, fts5_term};
use super::{Hit, MessageHit, SearchEngine, SearchFilters};

type SqlParam = Box<dyn rusqlite::types::ToSql>;

const REGEX_MAX_NFA_BYTES: usize = 2 << 20;
const REGEX_MAX_DFA_BYTES: usize = 10 << 20;
const REGEX_NEST_LIMIT: u32 = 100;
const MAX_PREFILTER_BRANCHES_PER_PATTERN: usize = 4;
const MAX_PREFILTER_TOTAL_BRANCHES: usize = 16;

struct CompiledPattern {
    regex: Regex,
    cjk_branches: Vec<CjkPrefilter>,
}

enum SqlPrefilter {
    None,
    Trigram(String),
    Short(String),
}

pub(in crate::db::search) fn compile_bounded_regex(pattern: &str) -> anyhow::Result<Regex> {
    anyhow::ensure!(!pattern.is_empty(), "regex pattern cannot be empty");
    Regex::builder()
        .syntax(SyntaxConfig::new().nest_limit(REGEX_NEST_LIMIT))
        .configure(
            MetaConfig::new()
                .nfa_size_limit(Some(REGEX_MAX_NFA_BYTES))
                .dfa_size_limit(Some(REGEX_MAX_DFA_BYTES))
                .hybrid_cache_capacity(REGEX_MAX_DFA_BYTES),
        )
        .build(pattern)
        .map_err(|error| anyhow::anyhow!("invalid regex '{pattern}': {error}"))
}

fn compile_patterns(patterns: &[&str]) -> anyhow::Result<Vec<CompiledPattern>> {
    anyhow::ensure!(!patterns.is_empty(), "regex pattern cannot be empty");
    let mut compiled = Vec::with_capacity(patterns.len());
    for pattern in patterns {
        let regex = compile_bounded_regex(pattern)?;
        let cjk_branches = extract_cjk_branches(pattern);
        compiled.push(CompiledPattern { regex, cjk_branches });
    }
    Ok(compiled)
}

fn extract_cjk_branches(pattern: &str) -> Vec<CjkPrefilter> {
    let Ok(hir) = ParserBuilder::new().nest_limit(REGEX_NEST_LIMIT).build().parse(pattern) else {
        return Vec::new();
    };
    for kind in [ExtractKind::Prefix, ExtractKind::Suffix] {
        let seq = Extractor::new().kind(kind).extract(&hir);
        if let Some(branches) = cjk_branches_from_seq(&seq) {
            return branches;
        }
    }
    Vec::new()
}

fn cjk_branches_from_seq(seq: &regex_syntax::hir::literal::Seq) -> Option<Vec<CjkPrefilter>> {
    let literals = seq.literals()?;
    if literals.is_empty() || literals.len() > MAX_PREFILTER_BRANCHES_PER_PATTERN {
        return None;
    }
    let mut branches = Vec::with_capacity(literals.len());
    for literal in literals {
        let text = std::str::from_utf8(literal.as_bytes()).ok()?;
        let prefilter = cjk_prefilter_for_literal(text);
        if prefilter == CjkPrefilter::None {
            return None;
        }
        branches.push(prefilter);
    }
    Some(branches)
}

fn regex_excerpt(content: &str, match_start: usize) -> String {
    let char_offset = content[..match_start].chars().count();
    let start = char_offset.saturating_sub(160);
    let mut excerpt: String = content.chars().skip(start).take(400).collect();
    if start > 0 {
        excerpt.insert(0, '…');
    }
    excerpt
}

fn clean_exclude_terms(raw: &[String]) -> Vec<String> {
    raw.iter().map(|term| term.trim()).filter(|term| !term.is_empty()).map(str::to_string).collect()
}

fn matches_any_regex(
    patterns: &[CompiledPattern],
    content: &str,
    tracker: &ScanTracker,
) -> anyhow::Result<Option<usize>> {
    for item in patterns {
        tracker.check_elapsed()?;
        let matched = item.regex.find(content).map(|m| m.start());
        tracker.check_elapsed()?;
        if matched.is_some() {
            return Ok(matched);
        }
    }
    Ok(None)
}

impl SearchEngine<'_> {
    fn select_regex_prefilter(&self, patterns: &[CompiledPattern]) -> anyhow::Result<SqlPrefilter> {
        if patterns.is_empty() || patterns.iter().any(|p| p.cjk_branches.is_empty()) {
            return Ok(SqlPrefilter::None);
        }
        let total: usize = patterns.iter().map(|p| p.cjk_branches.len()).sum();
        if total == 0 || total > MAX_PREFILTER_TOTAL_BRANCHES {
            return Ok(SqlPrefilter::None);
        }
        let all_trigram = patterns
            .iter()
            .all(|p| p.cjk_branches.iter().all(|b| matches!(b, CjkPrefilter::Trigram(_))));
        if all_trigram && self.trigram_job_ready()? {
            let terms: Vec<String> = patterns
                .iter()
                .flat_map(|p| p.cjk_branches.iter())
                .filter_map(|branch| match branch {
                    CjkPrefilter::Trigram(run) => Some(fts5_term(run, false)),
                    CjkPrefilter::Short(_) | CjkPrefilter::None => None,
                })
                .collect();
            return Ok(SqlPrefilter::Trigram(terms.join(" OR ")));
        }
        if crate::db::short_index::ready(self.conn)? {
            let runs: Vec<String> = patterns
                .iter()
                .flat_map(|p| p.cjk_branches.iter())
                .filter_map(|branch| match branch {
                    CjkPrefilter::Trigram(run) | CjkPrefilter::Short(run) => Some(run.clone()),
                    CjkPrefilter::None => None,
                })
                .collect();
            let query = crate::db::short_index::query_mode(&runs, false);
            if !query.is_empty() {
                return Ok(SqlPrefilter::Short(query));
            }
        }
        Ok(SqlPrefilter::None)
    }

    fn trigram_job_ready(&self) -> anyhow::Result<bool> {
        self.conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM background_job_state WHERE job='trigram' AND phase IN ('ready', 'done'))",
                [],
                |row| row.get(0),
            )
            .map_err(Into::into)
    }

    fn apply_prefilter_sql(
        prefilter: &SqlPrefilter,
        where_sql: &mut String,
        params: &mut Vec<SqlParam>,
        param_idx: &mut usize,
    ) -> anyhow::Result<()> {
        match prefilter {
            SqlPrefilter::None => Ok(()),
            SqlPrefilter::Trigram(fts) => {
                write!(
                    where_sql,
                    " AND m.id IN (SELECT rowid FROM messages_fts_trigram WHERE messages_fts_trigram MATCH ?{})",
                    *param_idx
                )?;
                params.push(Box::new(fts.clone()));
                *param_idx += 1;
                Ok(())
            }
            SqlPrefilter::Short(fts) => {
                write!(
                    where_sql,
                    " AND m.id IN (SELECT rowid FROM messages_fts_short WHERE messages_fts_short MATCH ?{})",
                    *param_idx
                )?;
                params.push(Box::new(fts.clone()));
                *param_idx += 1;
                Ok(())
            }
        }
    }

    pub(super) fn regex_session_search(
        &self,
        queries: &[&str],
        filters: &SearchFilters,
        limit: Option<usize>,
    ) -> anyhow::Result<Vec<Hit>> {
        self.regex_session_search_with_budget(queries, filters, limit, RegexScanBudget::default())
    }

    fn regex_session_search_with_budget(
        &self,
        queries: &[&str],
        filters: &SearchFilters,
        limit: Option<usize>,
        budget: RegexScanBudget,
    ) -> anyhow::Result<Vec<Hit>> {
        let patterns = compile_patterns(queries)?;
        if limit == Some(0) {
            return Ok(Vec::new());
        }
        let mut tracker = ScanTracker::new(budget);
        let _interrupt =
            InterruptGuard::start(self.conn.get_interrupt_handle(), budget.max_duration);
        let prefilter = self.select_regex_prefilter(&patterns)?;
        let from = match prefilter {
            SqlPrefilter::None => {
                "messages m INDEXED BY idx_messages_session JOIN sessions s ON s.id = m.session_id"
            }
            SqlPrefilter::Trigram(_) | SqlPrefilter::Short(_) => {
                "messages m JOIN sessions s ON s.id = m.session_id"
            }
        };
        let mut metadata_filters = filters.clone();
        let exclude_terms = clean_exclude_terms(&filters.exclude);
        metadata_filters.exclude.clear();
        let mut where_sql = String::from("WHERE 1=1");
        let mut params: Vec<SqlParam> = Vec::new();
        let mut param_idx = 1;
        Self::apply_prefilter_sql(&prefilter, &mut where_sql, &mut params, &mut param_idx)?;
        apply_filters(&mut where_sql, &mut params, &mut param_idx, &metadata_filters);
        apply_message_filters(&mut where_sql, &mut params, &mut param_idx, &metadata_filters)?;
        let sql = format!(
            "SELECT m.id, m.session_id
             FROM {from}
             {where_sql}
             ORDER BY COALESCE(m.timestamp, s.updated_at, s.started_at) DESC, m.session_id ASC, m.seq DESC, m.id DESC"
        );
        let refs: Vec<&dyn rusqlite::types::ToSql> = params.iter().map(AsRef::as_ref).collect();
        let mut stmt = self.conn.prepare(&sql)?;
        let mut rows =
            stmt.query(refs.as_slice()).map_err(|e| map_sqlite_interrupt(e, &tracker))?;
        let mut content_stmt =
            self.conn.prepare_cached("SELECT content FROM messages WHERE id = ?1")?;
        let mut seen_sessions = HashSet::new();
        let mut hits = Vec::new();
        while let Some(row) = rows.next().map_err(|e| map_sqlite_interrupt(e, &tracker))? {
            let message_id: i64 = row.get(0)?;
            let session_id: String = row.get(1)?;
            if seen_sessions.contains(&session_id) {
                tracker.tick_skip()?;
                continue;
            }
            let content: String = content_stmt
                .query_row([message_id], |r| r.get(0))
                .map_err(|e| map_sqlite_interrupt(e, &tracker))?;
            tracker.charge(content.len().saturating_mul(patterns.len()))?;
            if !exclude_terms.is_empty()
                && exclude_terms.iter().any(|term| contains_unicode_ci(&content, term))
            {
                continue;
            }
            if matches_any_regex(&patterns, &content, &tracker)?.is_some() {
                seen_sessions.insert(session_id.clone());
                hits.push(Hit { session_id, message_id });
                if limit.is_some_and(|max| hits.len() >= max) {
                    break;
                }
            }
        }
        tracker.check_elapsed()?;
        Ok(hits)
    }

    pub(super) fn regex_message_search(
        &self,
        queries: &[&str],
        filters: &SearchFilters,
        session_id: Option<&str>,
        limit: usize,
    ) -> anyhow::Result<Vec<MessageHit>> {
        self.regex_message_search_with_budget(
            queries,
            filters,
            session_id,
            limit,
            RegexScanBudget::default(),
        )
    }

    fn regex_message_search_with_budget(
        &self,
        queries: &[&str],
        filters: &SearchFilters,
        session_id: Option<&str>,
        limit: usize,
        budget: RegexScanBudget,
    ) -> anyhow::Result<Vec<MessageHit>> {
        let patterns = compile_patterns(queries)?;
        if limit == 0 {
            return Ok(Vec::new());
        }
        let mut tracker = ScanTracker::new(budget);
        let _interrupt =
            InterruptGuard::start(self.conn.get_interrupt_handle(), budget.max_duration);
        let prefilter = self.select_regex_prefilter(&patterns)?;
        let from = match prefilter {
            SqlPrefilter::None => {
                "messages m INDEXED BY idx_messages_session JOIN sessions s ON s.id = m.session_id"
            }
            SqlPrefilter::Trigram(_) | SqlPrefilter::Short(_) => {
                "messages m JOIN sessions s ON s.id = m.session_id"
            }
        };
        let mut metadata_filters = filters.clone();
        let exclude_terms = clean_exclude_terms(&filters.exclude);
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
        }
        let sql = format!(
            "SELECT m.id, m.session_id
             FROM {from}
             {where_sql}
             ORDER BY COALESCE(m.timestamp, s.updated_at, s.started_at) DESC, m.session_id ASC, m.seq DESC, m.id DESC"
        );
        let refs: Vec<&dyn rusqlite::types::ToSql> = params.iter().map(AsRef::as_ref).collect();
        let mut stmt = self.conn.prepare(&sql)?;
        let mut rows =
            stmt.query(refs.as_slice()).map_err(|e| map_sqlite_interrupt(e, &tracker))?;
        let mut content_stmt =
            self.conn.prepare_cached("SELECT content FROM messages WHERE id = ?1")?;
        let mut meta_stmt = self.conn.prepare_cached(
            "SELECT s.source_id, s.source, s.title, m.seq, m.role, m.timestamp, s.directory
             FROM messages m JOIN sessions s ON s.id = m.session_id
             WHERE m.id = ?1",
        )?;
        let per_session_cap =
            filters.per_session_limit.map(|cap| usize::try_from(cap).unwrap_or(5));
        let mut session_counts: HashMap<String, usize> = HashMap::new();
        let mut hits = Vec::with_capacity(limit);
        while let Some(row) = rows.next().map_err(|e| map_sqlite_interrupt(e, &tracker))? {
            let sid: String = row.get(1)?;
            if let Some(cap) = per_session_cap
                && session_counts.get(&sid).copied().unwrap_or(0) >= cap
            {
                tracker.tick_skip()?;
                continue;
            }
            let message_id: i64 = row.get(0)?;
            let content: String = content_stmt
                .query_row([message_id], |r| r.get(0))
                .map_err(|e| map_sqlite_interrupt(e, &tracker))?;
            tracker.charge(content.len().saturating_mul(patterns.len()))?;
            if !exclude_terms.is_empty()
                && exclude_terms.iter().any(|term| contains_unicode_ci(&content, term))
            {
                continue;
            }
            let Some(match_start) = matches_any_regex(&patterns, &content, &tracker)? else {
                continue;
            };
            if per_session_cap.is_some() {
                *session_counts.entry(sid.clone()).or_insert(0) += 1;
            }
            let (source_session_id, source, title, seq, role, timestamp, project): (
                String,
                String,
                String,
                u32,
                String,
                Option<i64>,
                Option<String>,
            ) = meta_stmt
                .query_row([message_id], |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                        r.get(6)?,
                    ))
                })
                .map_err(|e| map_sqlite_interrupt(e, &tracker))?;
            hits.push(MessageHit {
                session_id: sid,
                source_session_id,
                source,
                project,
                title: title.chars().take(200).collect(),
                seq,
                role,
                timestamp,
                excerpt: regex_excerpt(&content, match_start),
                locations: Vec::new(),
                alternative_versions: 0,
                context_before: Vec::new(),
                context_after: Vec::new(),
            });
            if hits.len() >= limit {
                break;
            }
        }
        tracker.check_elapsed()?;
        drop(_interrupt);
        let ids: Vec<_> = hits.iter().map(|hit| hit.session_id.as_str()).collect();
        let locations = crate::host::locations_batch(self.conn, &ids)?;
        let alternatives = crate::db::remote_store::alternative_versions_batch(self.conn, &ids)?;
        for hit in &mut hits {
            hit.locations = locations.get(&hit.session_id).cloned().unwrap_or_default();
            hit.alternative_versions = alternatives.get(&hit.session_id).copied().unwrap_or(0);
        }
        Ok(hits)
    }
}

#[cfg(test)]
mod tests;
