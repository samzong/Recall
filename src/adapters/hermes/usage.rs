use std::collections::HashMap;

use rusqlite::{Connection, params_from_iter};
use serde_json::json;

use super::USAGE_PARSER_VERSION;
use super::parse::SessionRow;
use super::schema::{TokenTotals, non_empty, nonneg_i64, sqlite_ts_ms};
use crate::types::RawUsageEvent;

pub(super) fn load_model_usage_chunk(
    conn: &Connection,
    session_ids: &[String],
    source_path: Option<&str>,
    session_map: &HashMap<&str, &SessionRow>,
    usage_map: &mut HashMap<String, Vec<RawUsageEvent>>,
    main_usage_totals: &mut HashMap<String, TokenTotals>,
) -> anyhow::Result<()> {
    let placeholders = std::iter::repeat_n("?", session_ids.len()).collect::<Vec<_>>().join(", ");
    let sql = format!(
        "SELECT
            session_id,
            model,
            billing_provider,
            billing_base_url,
            billing_mode,
            task,
            api_call_count,
            input_tokens,
            output_tokens,
            cache_read_tokens,
            cache_write_tokens,
            reasoning_tokens,
            estimated_cost_usd,
            actual_cost_usd,
            first_seen,
            last_seen
         FROM session_model_usage
         WHERE session_id IN ({placeholders})
         ORDER BY session_id, COALESCE(last_seen, first_seen, 0), task, model"
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(params_from_iter(session_ids.iter()), |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, Option<String>>(1)?,
            row.get::<_, Option<String>>(2)?,
            row.get::<_, Option<String>>(3)?,
            row.get::<_, Option<String>>(4)?,
            row.get::<_, Option<String>>(5)?,
            nonneg_i64(row, 6)?,
            TokenTotals {
                input: nonneg_i64(row, 7)?,
                output: nonneg_i64(row, 8)?,
                cache_read: nonneg_i64(row, 9)?,
                cache_write: nonneg_i64(row, 10)?,
                reasoning: nonneg_i64(row, 11)?,
            },
            row.get::<_, Option<f64>>(12)?,
            row.get::<_, Option<f64>>(13)?,
            sqlite_ts_ms(row, 14)?,
            sqlite_ts_ms(row, 15)?,
        ))
    })?;
    for row in rows {
        let (
            session_id,
            model,
            provider,
            base_url,
            billing_mode,
            task,
            api_call_count,
            totals,
            estimated_cost_usd,
            actual_cost_usd,
            first_seen,
            last_seen,
        ) = row?;
        if totals.is_zero() {
            continue;
        }
        let session_ts = session_map
            .get(session_id.as_str())
            .and_then(|session| session.effective_updated_at().or(session.started_at))
            .unwrap_or(0);
        let timestamp = last_seen.or(first_seen).unwrap_or(session_ts);
        let model = non_empty(model.as_deref()).unwrap_or("unknown").to_string();
        let provider = non_empty(provider.as_deref()).unwrap_or("unknown").to_string();
        let base_url = base_url.unwrap_or_default();
        let billing_mode = billing_mode.unwrap_or_default();
        let task = task.unwrap_or_default();
        let event_key = format!("model_usage:{model}:{provider}:{base_url}:{billing_mode}:{task}");
        let raw_usage_json = json!({
            "model": model,
            "billing_provider": provider,
            "billing_base_url": base_url,
            "billing_mode": billing_mode,
            "task": task,
            "api_call_count": api_call_count,
            "input_tokens": totals.input,
            "output_tokens": totals.output,
            "cache_read_tokens": totals.cache_read,
            "cache_write_tokens": totals.cache_write,
            "reasoning_tokens": totals.reasoning,
            "estimated_cost_usd": estimated_cost_usd,
            "actual_cost_usd": actual_cost_usd,
        })
        .to_string();
        let raw_totals = totals.clone();
        let (input_tokens, output_tokens, cache_read_tokens, cache_write_tokens, reasoning_tokens) =
            totals.into_disjoint();
        if task.is_empty() {
            main_usage_totals.entry(session_id.clone()).or_default().add(&raw_totals);
        }
        let list = usage_map.entry(session_id).or_default();
        let event_seq = u32::try_from(list.len()).unwrap_or(u32::MAX);
        list.push(RawUsageEvent {
            model,
            provider,
            input_tokens,
            output_tokens,
            cache_read_tokens,
            cache_write_tokens,
            reasoning_tokens,
            source_path: source_path.map(str::to_string),
            raw_usage_json: Some(raw_usage_json),
            ..RawUsageEvent::observed(event_key, event_seq, timestamp, USAGE_PARSER_VERSION)
        });
    }
    Ok(())
}

pub(super) fn append_summary_usage(
    session: &SessionRow,
    source_path: Option<&str>,
    covered_main: Option<TokenTotals>,
    usage_events: &mut Vec<RawUsageEvent>,
) {
    if session.tokens.is_zero() {
        return;
    }

    let (tokens, is_derived, event_key) = if let Some(covered) = covered_main {
        let residual = session.tokens.residual_over(&covered);
        if residual.is_zero() {
            return;
        }
        (residual, true, format!("session_summary_residual:{}", session.id))
    } else {
        (session.tokens.clone(), false, format!("session_summary:{}", session.id))
    };

    let raw_input = tokens.input;
    let raw_output = tokens.output;
    let raw_cache_read = tokens.cache_read;
    let raw_cache_write = tokens.cache_write;
    let raw_reasoning = tokens.reasoning;
    let (input_tokens, output_tokens, cache_read_tokens, cache_write_tokens, reasoning_tokens) =
        tokens.into_disjoint();
    if input_tokens == 0
        && output_tokens == 0
        && cache_read_tokens == 0
        && cache_write_tokens == 0
        && reasoning_tokens == 0
    {
        return;
    }

    let timestamp = session.effective_updated_at().or(session.started_at).unwrap_or(0);
    let model = non_empty(session.model.as_deref()).unwrap_or("unknown").to_string();
    let provider = non_empty(session.billing_provider.as_deref()).unwrap_or("unknown").to_string();
    let raw_usage_json = json!({
        "model": model,
        "billing_provider": provider,
        "billing_base_url": session.billing_base_url,
        "billing_mode": session.billing_mode,
        "api_call_count": session.api_call_count,
        "input_tokens": raw_input,
        "output_tokens": raw_output,
        "cache_read_tokens": raw_cache_read,
        "cache_write_tokens": raw_cache_write,
        "reasoning_tokens": raw_reasoning,
        "source": if is_derived { "sessions_residual" } else { "sessions_summary" },
    })
    .to_string();
    let event_seq = u32::try_from(usage_events.len()).unwrap_or(u32::MAX);
    let base = if is_derived {
        RawUsageEvent::derived(event_key, event_seq, timestamp, USAGE_PARSER_VERSION)
    } else {
        RawUsageEvent::observed(event_key, event_seq, timestamp, USAGE_PARSER_VERSION)
    };
    usage_events.push(RawUsageEvent {
        model,
        provider,
        input_tokens,
        output_tokens,
        cache_read_tokens,
        cache_write_tokens,
        reasoning_tokens,
        source_path: source_path.map(str::to_string),
        raw_usage_json: Some(raw_usage_json),
        ..base
    });
}
