use super::SearchFilters;
use crate::db::project_store::apply_project_scope;
use crate::db::store::SESSION_COLUMNS;

const FTS_TRIGRAM_MIN_CHARS: usize = 3;
const MAX_SHORT_CJK_TOKENS: usize = 8;
const MAX_CJK_FALLBACK_TRIGRAMS: usize = 64;

pub(super) fn qualified_session_columns() -> String {
    SESSION_COLUMNS.split(", ").map(|name| format!("s.{name}")).collect::<Vec<_>>().join(", ")
}

pub(super) fn apply_target_path_match(
    sql: &mut String,
    params: &mut Vec<Box<dyn rusqlite::types::ToSql>>,
    param_idx: &mut usize,
    target: &str,
) {
    sql.push_str(&format!(
        " AND e.target IS NOT NULL AND (
            e.target = ?{p}
            OR substr(e.target, -length(?{p}) - 1) IN ('/' || ?{p}, char(92) || ?{p})
            OR substr(?{p}, -length(e.target) - 1) IN ('/' || e.target, char(92) || e.target)
         )",
        p = *param_idx
    ));
    params.push(Box::new(target.to_string()));
    *param_idx += 1;
}

pub(super) fn apply_filters(
    sql: &mut String,
    params: &mut Vec<Box<dyn rusqlite::types::ToSql>>,
    param_idx: &mut usize,
    filters: &SearchFilters,
) {
    if let Some(ref sources) = filters.sources
        && !sources.is_empty()
    {
        let placeholders: Vec<String> =
            (0..sources.len()).map(|offset| format!("?{}", *param_idx + offset)).collect();
        sql.push_str(&format!(" AND s.source IN ({})", placeholders.join(", ")));
        for source in sources {
            params.push(Box::new(source.clone()));
        }
        *param_idx += sources.len();
    }
    if let Some(min_ts) = filters.time_range.millis_ago() {
        sql.push_str(&format!(" AND s.started_at >= ?{}", *param_idx));
        params.push(Box::new(min_ts));
        *param_idx += 1;
    }
    apply_project_scope(sql, params, param_idx, &filters.scope);
    if let Some(thread_role) = filters.thread_role {
        sql.push_str(thread_role.sql_predicate());
    }
    if let Some(excluded_session_id) = filters.excluded_session_id.as_deref() {
        sql.push_str(&format!(" AND s.id != ?{}", *param_idx));
        params.push(Box::new(excluded_session_id.to_string()));
        *param_idx += 1;
    }
}

pub(super) fn tokenize_query(query: &str) -> Vec<String> {
    query
        .split(|c: char| c.is_whitespace() || c.is_control())
        .map(|token| token.trim_matches(|c: char| !c.is_alphanumeric()).to_lowercase())
        .filter(|token| !token.is_empty())
        .collect()
}

fn fts5_term(token: &str, prefix: bool) -> String {
    let mut term = String::from("\"");
    term.push_str(&token.replace('"', "\"\""));
    term.push('"');
    if prefix {
        term.push('*');
    }
    term
}

pub(super) fn trigram_fts5_query(tokens: &[String]) -> String {
    tokens
        .iter()
        .filter(|token| token_uses_trigram(token))
        .map(|token| fts5_term(token, false))
        .collect::<Vec<_>>()
        .join(" OR ")
}

pub(super) fn unicode61_fts5_query(tokens: &[String]) -> String {
    let last = tokens.len().saturating_sub(1);
    tokens
        .iter()
        .enumerate()
        .filter(|(_, token)| !token_uses_trigram(token))
        .map(|(index, token)| {
            let prefix = index == last && token.chars().count() >= 2;
            fts5_term(token, prefix)
        })
        .collect::<Vec<_>>()
        .join(" OR ")
}

pub(super) fn token_uses_trigram(token: &str) -> bool {
    token.chars().count() >= FTS_TRIGRAM_MIN_CHARS && crate::utils::text_needs_trigram(token)
}

pub(super) fn is_short_cjk_token(token: &str) -> bool {
    (1..=2).contains(&token.chars().count()) && crate::utils::text_needs_trigram(token)
}

pub(super) fn short_cjk_tokens(tokens: &[String]) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    tokens
        .iter()
        .filter(|token| is_short_cjk_token(token) && seen.insert(token.as_str()))
        .take(MAX_SHORT_CJK_TOKENS)
        .cloned()
        .collect()
}

pub(super) fn cjk_trigram_fallback(tokens: &[String]) -> String {
    let mut seen = std::collections::HashSet::new();
    let mut terms = Vec::new();
    for token in tokens {
        let chars: Vec<_> = token.chars().collect();
        for run in chars.split(|c| !crate::utils::text_needs_trigram(&c.to_string())) {
            if run.len() < 4 {
                continue;
            }
            for window in run.windows(3) {
                let term: String = window.iter().collect();
                if seen.insert(term.clone()) {
                    terms.push(fts5_term(&term, false));
                    if terms.len() == MAX_CJK_FALLBACK_TRIGRAMS {
                        return terms.join(" OR ");
                    }
                }
            }
        }
    }
    terms.join(" OR ")
}

pub(super) fn apply_short_cjk(
    sql: &mut String,
    params: &mut Vec<Box<dyn rusqlite::types::ToSql>>,
    param_idx: &mut usize,
    tokens: &[String],
) {
    let mut clauses = Vec::new();
    for token in tokens {
        clauses.push(format!("INSTR(LOWER(m.content), ?{}) > 0", *param_idx));
        params.push(Box::new(token.clone()));
        *param_idx += 1;
    }
    sql.push_str(&format!(" AND ({})", clauses.join(" OR ")));
}

pub(super) fn apply_session_candidates(
    sql: &mut String,
    params: &mut Vec<Box<dyn rusqlite::types::ToSql>>,
    param_idx: &mut usize,
    candidates: Option<&[String]>,
) -> anyhow::Result<()> {
    if let Some(candidates) = candidates {
        sql.push_str(&format!(
            " AND m.session_id IN (SELECT value FROM json_each(?{}))",
            *param_idx
        ));
        params.push(Box::new(serde_json::to_string(candidates)?));
        *param_idx += 1;
    }
    Ok(())
}
