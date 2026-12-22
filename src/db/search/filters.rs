use std::fmt::Write as _;

use jiff::{Timestamp, ZonedDateTime};
use rusqlite::Connection;
use rusqlite::functions::FunctionFlags;

use super::SearchFilters;

pub(crate) const MAX_OR_QUERIES: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub(crate) enum MessageRoleFilter {
    User,
    Assistant,
}

impl MessageRoleFilter {
    pub(crate) fn parse_str(value: &str) -> anyhow::Result<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "user" => Ok(Self::User),
            "assistant" => Ok(Self::Assistant),
            other => anyhow::bail!("invalid role '{other}'; expected user or assistant"),
        }
    }

    pub(crate) fn sql_predicate(self) -> &'static str {
        match self {
            Self::User => " AND m.role = 'user'",
            Self::Assistant => " AND m.role = 'assistant'",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, clap::ValueEnum)]
pub(crate) enum MatchMode {
    #[default]
    Keywords,
    All,
    Literal,
    Regex,
}

impl MatchMode {
    pub(crate) fn parse_str(value: &str) -> anyhow::Result<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "keywords" => Ok(Self::Keywords),
            "all" => Ok(Self::All),
            "literal" => Ok(Self::Literal),
            "regex" => Ok(Self::Regex),
            other => {
                anyhow::bail!(
                    "invalid match mode '{other}'; expected keywords, all, literal, or regex"
                )
            }
        }
    }

    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Keywords => "keywords",
            Self::All => "all",
            Self::Literal => "literal",
            Self::Regex => "regex",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct TimeBounds {
    pub(crate) since_ms: Option<i64>,
    pub(crate) until_ms: Option<i64>,
}

impl TimeBounds {
    pub(crate) fn is_empty(self) -> bool {
        self.since_ms.is_none() && self.until_ms.is_none()
    }

    pub(crate) fn parse(since: Option<&str>, until: Option<&str>) -> anyhow::Result<Self> {
        Self::parse_at(since, until, &ZonedDateTime::now())
    }

    pub(crate) fn parse_at(
        since: Option<&str>,
        until: Option<&str>,
        now: &ZonedDateTime,
    ) -> anyhow::Result<Self> {
        let since_ms = since
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(|value| parse_time_spec_at(value, now))
            .transpose()?;
        let until_ms = until
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(|value| parse_time_spec_at(value, now))
            .transpose()?;
        if let (Some(since_ms), Some(until_ms)) = (since_ms, until_ms) {
            anyhow::ensure!(
                since_ms < until_ms,
                "invalid time bounds: since must be strictly earlier than until"
            );
        }
        Ok(Self { since_ms, until_ms })
    }
}

pub(crate) fn parse_time_spec_at(raw: &str, now: &ZonedDateTime) -> anyhow::Result<i64> {
    let trimmed = raw.trim();
    anyhow::ensure!(!trimmed.is_empty(), "time bound cannot be empty");
    let lower = trimmed.to_ascii_lowercase();
    match lower.as_str() {
        "today" => {
            let start = now
                .start_of_day()
                .map_err(|error| anyhow::anyhow!("cannot resolve start of day: {error}"))?;
            return Ok(start.timestamp().as_millisecond());
        }
        "week" => return Ok(now.timestamp().as_millisecond() - 7 * 86_400_000),
        "month" => return Ok(now.timestamp().as_millisecond() - 30 * 86_400_000),
        _ => {}
    }

    if let Some(days) = lower.strip_suffix('d')
        && !days.is_empty()
        && days.bytes().all(|byte| byte.is_ascii_digit())
    {
        let count: i64 =
            days.parse().map_err(|_| anyhow::anyhow!("invalid day duration '{trimmed}'"))?;
        anyhow::ensure!(
            (1..=36_500).contains(&count),
            "day duration '{trimmed}' must be between 1d and 36500d"
        );
        return Ok(now.timestamp().as_millisecond() - count * 86_400_000);
    }

    if let Some(hours) = lower.strip_suffix('h')
        && !hours.is_empty()
        && hours.bytes().all(|byte| byte.is_ascii_digit())
    {
        let count: i64 =
            hours.parse().map_err(|_| anyhow::anyhow!("invalid hour duration '{trimmed}'"))?;
        anyhow::ensure!(
            (1..=876_000).contains(&count),
            "hour duration '{trimmed}' must be between 1h and 876000h"
        );
        return Ok(now.timestamp().as_millisecond() - count * 3_600_000);
    }

    if trimmed.len() == 10
        && trimmed.as_bytes()[4] == b'-'
        && trimmed.as_bytes()[7] == b'-'
        && let Ok(date) = trimmed.parse::<jiff::civil::Date>()
    {
        let zoned = date
            .at(0, 0, 0, 0)
            .to_zoned_datetime(now.time_zone().clone())
            .map_err(|error| anyhow::anyhow!("invalid local date '{trimmed}': {error}"))?;
        return Ok(zoned.timestamp().as_millisecond());
    }

    if let Ok(timestamp) = trimmed.parse::<Timestamp>() {
        return Ok(timestamp.as_millisecond());
    }

    anyhow::bail!(
        "invalid time value '{trimmed}'; expected today, <N>h, <N>d, week, month, YYYY-MM-DD, or RFC3339 timestamp"
    )
}

pub(crate) fn parse_thread_role_str(value: &str) -> anyhow::Result<super::ThreadRoleFilter> {
    match value.trim().to_ascii_lowercase().as_str() {
        "primary" => Ok(super::ThreadRoleFilter::Primary),
        "subagent" => Ok(super::ThreadRoleFilter::Subagent),
        "unknown" => Ok(super::ThreadRoleFilter::Unknown),
        other => {
            anyhow::bail!("invalid thread_role '{other}'; expected primary, subagent, or unknown")
        }
    }
}

pub(crate) fn register_search_functions(conn: &Connection) -> rusqlite::Result<()> {
    conn.create_scalar_function(
        "recall_contains_ci",
        2,
        FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC,
        |ctx| {
            let haystack = match ctx.get_raw(0) {
                rusqlite::types::ValueRef::Text(bytes) => std::str::from_utf8(bytes).ok(),
                _ => None,
            };
            let needle = match ctx.get_raw(1) {
                rusqlite::types::ValueRef::Text(bytes) => std::str::from_utf8(bytes).ok(),
                _ => None,
            };
            let matched = match (haystack, needle) {
                (Some(haystack), Some(needle)) if !needle.is_empty() => {
                    contains_unicode_ci(haystack, needle)
                }
                _ => false,
            };
            Ok(i64::from(matched))
        },
    )
}

pub(crate) fn contains_unicode_ci(haystack: &str, needle: &str) -> bool {
    if needle.is_empty() {
        return false;
    }
    if haystack.is_ascii() && needle.is_ascii() {
        return haystack
            .as_bytes()
            .windows(needle.len())
            .any(|window| window.eq_ignore_ascii_case(needle.as_bytes()));
    }
    haystack.to_lowercase().contains(&needle.to_lowercase())
}

pub(crate) fn apply_session_time_bounds(
    sql: &mut String,
    params: &mut Vec<Box<dyn rusqlite::types::ToSql>>,
    param_idx: &mut usize,
    bounds: TimeBounds,
) {
    if let Some(since_ms) = bounds.since_ms {
        let _formatted =
            write!(sql, " AND COALESCE(s.updated_at, s.started_at) >= ?{}", *param_idx);
        params.push(Box::new(since_ms));
        *param_idx += 1;
    }
    if let Some(until_ms) = bounds.until_ms {
        let _formatted = write!(sql, " AND COALESCE(s.updated_at, s.started_at) < ?{}", *param_idx);
        params.push(Box::new(until_ms));
        *param_idx += 1;
    }
}

pub(crate) fn apply_message_time_bounds(
    sql: &mut String,
    params: &mut Vec<Box<dyn rusqlite::types::ToSql>>,
    param_idx: &mut usize,
    bounds: TimeBounds,
) {
    if let Some(since_ms) = bounds.since_ms {
        let idx = *param_idx;
        let _formatted = write!(
            sql,
            " AND ((m.timestamp IS NOT NULL AND m.timestamp >= ?{idx}) OR (m.timestamp IS NULL AND COALESCE(s.updated_at, s.started_at) >= ?{idx}))"
        );
        params.push(Box::new(since_ms));
        *param_idx += 1;
    }
    if let Some(until_ms) = bounds.until_ms {
        let idx = *param_idx;
        let _formatted = write!(
            sql,
            " AND ((m.timestamp IS NOT NULL AND m.timestamp < ?{idx}) OR (m.timestamp IS NULL AND s.started_at < ?{idx}))"
        );
        params.push(Box::new(until_ms));
        *param_idx += 1;
    }
}

pub(crate) fn apply_message_filters(
    sql: &mut String,
    params: &mut Vec<Box<dyn rusqlite::types::ToSql>>,
    param_idx: &mut usize,
    filters: &SearchFilters,
) -> anyhow::Result<()> {
    if let Some(role) = filters.role {
        sql.push_str(role.sql_predicate());
    }
    apply_message_time_bounds(sql, params, param_idx, filters.time_bounds);
    if let Some(session_ids) = filters.session_ids.as_deref() {
        super::query::apply_session_candidates(
            sql,
            params,
            param_idx,
            Some(session_ids),
            "m.session_id",
        )?;
    }
    for term in &filters.exclude {
        let trimmed = term.trim();
        if trimmed.is_empty() {
            continue;
        }
        let _formatted = write!(sql, " AND NOT recall_contains_ci(m.content, ?{})", *param_idx);
        params.push(Box::new(trimmed.to_string()));
        *param_idx += 1;
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum CjkPrefilter {
    None,
    Short(String),
    Trigram(String),
}

pub(crate) fn cjk_prefilter_for_literal(needle: &str) -> CjkPrefilter {
    let mut best_run = String::new();
    let mut current = String::new();
    for ch in needle.chars() {
        let mut buf = [0_u8; 4];
        let slice = ch.encode_utf8(&mut buf);
        if crate::utils::text_needs_trigram(slice) {
            current.push(ch);
        } else {
            if current.chars().count() > best_run.chars().count() {
                best_run.clone_from(&current);
            }
            current.clear();
        }
    }
    if current.chars().count() > best_run.chars().count() {
        best_run = current;
    }
    let len = best_run.chars().count();
    if len >= 3 {
        CjkPrefilter::Trigram(best_run)
    } else if len >= 1 {
        CjkPrefilter::Short(best_run)
    } else {
        CjkPrefilter::None
    }
}

pub(crate) fn literal_excerpt(content: &str, needle: &str) -> String {
    let char_offset = find_unicode_ci_char_offset(content, needle).unwrap_or(0);
    let start = char_offset.saturating_sub(160);
    let mut excerpt: String = content.chars().skip(start).take(400).collect();
    if start > 0 {
        excerpt.insert(0, '…');
    }
    excerpt
}

fn find_unicode_ci_char_offset(haystack: &str, needle: &str) -> Option<usize> {
    if needle.is_empty() {
        return None;
    }
    if haystack.is_ascii() && needle.is_ascii() {
        let target = needle.as_bytes();
        return haystack
            .as_bytes()
            .windows(target.len())
            .position(|window| window.eq_ignore_ascii_case(target));
    }
    let needle_lower = needle.to_lowercase();
    let haystack_lower = haystack.to_lowercase();
    let byte_pos = haystack_lower.find(&needle_lower)?;
    Some(haystack_lower[..byte_pos].chars().count())
}

pub(crate) fn normalized_or_queries_for_mode(
    raw: &[String],
    mode: MatchMode,
) -> anyhow::Result<Vec<String>> {
    let cleaned: Vec<String> = raw
        .iter()
        .filter(|item| !item.trim().is_empty())
        .map(|item| if mode == MatchMode::Regex { item.clone() } else { item.trim().to_string() })
        .collect();
    anyhow::ensure!(
        cleaned.len() <= MAX_OR_QUERIES,
        "too many or_queries: maximum is {MAX_OR_QUERIES}"
    );
    Ok(cleaned)
}
