use std::collections::HashSet;

use rusqlite::{Connection, types::ValueRef};

pub(super) const MAX_SQL_VARS_PER_BATCH: usize = 900;

pub(super) struct HermesSchema {
    pub(super) session_cols: HashSet<String>,
    pub(super) message_cols: HashSet<String>,
    pub(super) has_usage_table: bool,
    pub(super) has_attempts_table: bool,
}

impl HermesSchema {
    pub(super) fn session_expr(&self, col: &str, alias: &str, fallback: &str) -> String {
        if self.session_cols.contains(col) {
            format!("{alias}.{col}")
        } else {
            fallback.to_string()
        }
    }

    pub(super) fn message_expr(&self, col: &str, alias: &str, fallback: &str) -> String {
        if self.message_cols.contains(col) {
            format!("{alias}.{col}")
        } else {
            fallback.to_string()
        }
    }

    pub(super) fn message_visibility_sql(&self, alias: &str) -> String {
        let mut clauses = Vec::new();
        let has_active = self.message_cols.contains("active");
        let has_compacted = self.message_cols.contains("compacted");
        if has_active && has_compacted {
            clauses.push(format!(
                "(COALESCE({alias}.active, 1) = 1 OR COALESCE({alias}.compacted, 0) = 1)"
            ));
        } else if has_active {
            clauses.push(format!("COALESCE({alias}.active, 1) = 1"));
        }
        if self.message_cols.contains("display_kind") {
            clauses.push(format!(
                "COALESCE({alias}.display_kind, '') NOT IN ('hidden', 'failed_turn')"
            ));
        }
        if self.message_cols.contains("_compressed_summary") {
            clauses.push(format!("COALESCE({alias}._compressed_summary, 0) = 0"));
        }
        if self.message_cols.contains("display_metadata") {
            clauses.push(format!(
                "COALESCE(CASE WHEN json_valid({alias}.display_metadata) THEN json_extract({alias}.display_metadata, '$.model_only') END, 0) NOT IN (1, 'true')"
            ));
        }
        if clauses.is_empty() { "1 = 1".to_string() } else { clauses.join(" AND ") }
    }

    pub(super) fn event_visibility_sql(&self, alias: &str) -> String {
        let has_active = self.message_cols.contains("active");
        let has_compacted = self.message_cols.contains("compacted");
        if has_active && has_compacted {
            format!("(COALESCE({alias}.active, 1) = 1 OR COALESCE({alias}.compacted, 0) = 1)")
        } else if has_active {
            format!("COALESCE({alias}.active, 1) = 1")
        } else {
            "1 = 1".to_string()
        }
    }
}

pub(super) fn inspect_schema(conn: &Connection) -> anyhow::Result<HermesSchema> {
    let session_cols = table_columns(conn, "sessions")?;
    let message_cols = table_columns(conn, "messages")?;
    let has_usage_table = crate::adapters::sqlite_has_table(conn, "session_model_usage")?;
    let has_attempts_table = crate::adapters::sqlite_has_table(conn, "tool_attempts")?;
    Ok(HermesSchema { session_cols, message_cols, has_usage_table, has_attempts_table })
}

fn table_columns(conn: &Connection, table: &str) -> anyhow::Result<HashSet<String>> {
    let mut stmt = conn.prepare(&format!("PRAGMA table_info({table})"))?;
    let names = stmt.query_map([], |row| row.get::<_, String>(1))?;
    Ok(names.collect::<rusqlite::Result<HashSet<_>>>()?)
}

#[derive(Clone, Default)]
pub(super) struct TokenTotals {
    pub(super) input: i64,
    pub(super) output: i64,
    pub(super) cache_read: i64,
    pub(super) cache_write: i64,
    pub(super) reasoning: i64,
}

impl TokenTotals {
    pub(super) fn is_zero(&self) -> bool {
        self.input == 0
            && self.output == 0
            && self.cache_read == 0
            && self.cache_write == 0
            && self.reasoning == 0
    }

    pub(super) fn add(&mut self, other: &Self) {
        self.input = self.input.saturating_add(other.input);
        self.output = self.output.saturating_add(other.output);
        self.cache_read = self.cache_read.saturating_add(other.cache_read);
        self.cache_write = self.cache_write.saturating_add(other.cache_write);
        self.reasoning = self.reasoning.saturating_add(other.reasoning);
    }

    pub(super) fn residual_over(&self, covered: &Self) -> Self {
        Self {
            input: self.input.saturating_sub(covered.input),
            output: self.output.saturating_sub(covered.output),
            cache_read: self.cache_read.saturating_sub(covered.cache_read),
            cache_write: self.cache_write.saturating_sub(covered.cache_write),
            reasoning: self.reasoning.saturating_sub(covered.reasoning),
        }
    }

    pub(super) fn into_disjoint(self) -> (i64, i64, i64, i64, i64) {
        let reasoning = self.reasoning.min(self.output).max(0);
        let output = self.output.saturating_sub(reasoning).max(0);
        (self.input.max(0), output, self.cache_read.max(0), self.cache_write.max(0), reasoning)
    }
}

pub(super) fn nonneg_i64(row: &rusqlite::Row<'_>, idx: usize) -> rusqlite::Result<i64> {
    match row.get_ref(idx)? {
        ValueRef::Integer(value) => Ok(value.max(0)),
        ValueRef::Real(value) if value.is_finite() && value >= 0.0 => {
            Ok(format!("{:.0}", value.trunc()).parse().unwrap_or(0))
        }
        ValueRef::Text(bytes) => Ok(std::str::from_utf8(bytes)
            .ok()
            .and_then(|text| text.trim().parse::<i64>().ok())
            .unwrap_or(0)
            .max(0)),
        _ => Ok(0),
    }
}

pub(super) fn sqlite_ts_ms(row: &rusqlite::Row<'_>, idx: usize) -> rusqlite::Result<Option<i64>> {
    match row.get_ref(idx)? {
        ValueRef::Null | ValueRef::Blob(_) => Ok(None),
        ValueRef::Integer(value) => Ok(Some(normalize_epoch_int(value))),
        ValueRef::Real(value) => Ok(real_epoch_to_ms(value)),
        ValueRef::Text(bytes) => {
            let text = std::str::from_utf8(bytes).unwrap_or("").trim();
            if let Ok(value) = text.parse::<f64>() {
                Ok(real_epoch_to_ms(value))
            } else {
                Ok(crate::adapters::json_util::parse_rfc3339_ms(text))
            }
        }
    }
}

fn normalize_epoch_int(value: i64) -> i64 {
    if value.unsigned_abs() < 1_000_000_000_000 { value.saturating_mul(1000) } else { value }
}

fn real_epoch_to_ms(value: f64) -> Option<i64> {
    if !value.is_finite() {
        return None;
    }
    let scaled = if value.abs() < 1e12 { value * 1000.0 } else { value };
    if !scaled.is_finite() {
        return None;
    }
    format!("{:.0}", scaled.round()).parse().ok()
}

pub(super) fn non_empty(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|text| !text.is_empty())
}
