use std::collections::HashSet;

use serde_json::Value;

use crate::adapters::json_util::json_i64;
use crate::adapters::usage::{model_provider, non_empty, opt_nonneg_count};
use crate::types::RawUsageEvent;

pub(super) const USAGE_PARSER_VERSION: u32 = 1;

pub(super) fn extract_request_usage(
    request_index: usize,
    request: &Value,
    started_at: Option<i64>,
    mtime_ms: i64,
    message_seq: Option<u32>,
    source_path: Option<&str>,
    seen_keys: &mut HashSet<String>,
) -> Option<RawUsageEvent> {
    let input_val = request
        .get("promptTokens")
        .filter(|v| !v.is_null())
        .or_else(|| request.pointer("/result/metadata/promptTokens"));
    let output_val = request
        .get("completionTokens")
        .filter(|v| !v.is_null())
        .or_else(|| request.pointer("/result/metadata/outputTokens"));

    let input_tokens = opt_nonneg_count(input_val)?;
    let output_tokens = opt_nonneg_count(output_val)?;

    let mut reasoning_tokens: i64 = 0;
    if let Some(rounds) =
        request.pointer("/result/metadata/toolCallRounds").and_then(Value::as_array)
    {
        for round in rounds {
            let tokens = opt_nonneg_count(round.pointer("/thinking/tokens"))?;
            reasoning_tokens = reasoning_tokens.saturating_add(tokens);
        }
    }

    if input_tokens == 0 && output_tokens == 0 && reasoning_tokens == 0 {
        return None;
    }

    let event_key = non_empty(request.get("requestId"))
        .map_or_else(|| format!("request_index:{request_index}"), |id| format!("request:{id}"));
    if !seen_keys.insert(event_key.clone()) {
        return None;
    }

    let resolved = non_empty(request.pointer("/result/metadata/resolvedModel"));
    let raw_model =
        non_empty(request.get("modelId")).map(|m| m.strip_prefix("copilot/").unwrap_or(m));
    let model = resolved.or(raw_model).unwrap_or("unknown").to_string();
    let provider = model_provider(&model).unwrap_or("github-copilot").to_string();
    let timestamp = json_i64(request.get("timestamp"))
        .or_else(|| json_i64(request.get("responseTimestamp")))
        .or(started_at)
        .unwrap_or(mtime_ms);

    let raw_usage_json = request.pointer("/result/metadata").map(Value::to_string).or_else(|| {
        Some(
            serde_json::json!({
                "promptTokens": input_tokens,
                "completionTokens": output_tokens,
            })
            .to_string(),
        )
    });

    let mut event = RawUsageEvent::observed(
        event_key,
        crate::adapters::sequence(request_index),
        timestamp,
        USAGE_PARSER_VERSION,
    );
    event.message_seq = message_seq;
    event.model = model;
    event.provider = provider;
    event.input_tokens = input_tokens;
    event.output_tokens = output_tokens;
    event.reasoning_tokens = reasoning_tokens;
    event.source_path = source_path.map(str::to_string);
    event.raw_usage_json = raw_usage_json;
    Some(event)
}
