use std::collections::HashSet;

use serde_json::Value;

use crate::adapters::json_util::{json_i64, usage_json_i64};
use crate::types::RawUsageEvent;

pub(super) const USAGE_PARSER_VERSION: u32 = 1;

fn opt_nonneg_count(value: Option<&Value>) -> Result<i64, ()> {
    match value {
        None | Some(Value::Null) => Ok(0),
        Some(value) => usage_json_i64(Some(value)).filter(|n| *n >= 0).ok_or(()),
    }
}

fn non_empty_str(value: Option<&Value>) -> Option<&str> {
    value.and_then(Value::as_str).map(str::trim).filter(|value| !value.is_empty())
}

fn infer_provider(model: &str) -> &'static str {
    let lower = model.trim().to_ascii_lowercase();
    let tail = lower.rsplit('/').next().unwrap_or(&lower);
    if tail.starts_with("claude") {
        "anthropic"
    } else if tail.starts_with("gpt")
        || tail.starts_with("o1")
        || tail.starts_with("o3")
        || tail.starts_with("o4")
    {
        "openai"
    } else if tail.starts_with("gemini") {
        "google"
    } else if tail.starts_with("grok") {
        "xai"
    } else if tail.starts_with("deepseek") {
        "deepseek"
    } else if tail.starts_with("qwen") {
        "qwen"
    } else {
        "github-copilot"
    }
}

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

    let input_tokens = opt_nonneg_count(input_val).ok()?;
    let output_tokens = opt_nonneg_count(output_val).ok()?;

    let mut reasoning_tokens: i64 = 0;
    if let Some(rounds) =
        request.pointer("/result/metadata/toolCallRounds").and_then(Value::as_array)
    {
        for round in rounds {
            let tokens = opt_nonneg_count(round.pointer("/thinking/tokens")).ok()?;
            reasoning_tokens = reasoning_tokens.saturating_add(tokens);
        }
    }

    if input_tokens == 0 && output_tokens == 0 && reasoning_tokens == 0 {
        return None;
    }

    let event_key = non_empty_str(request.get("requestId"))
        .map(|id| format!("request:{id}"))
        .unwrap_or_else(|| format!("request_index:{request_index}"));
    if !seen_keys.insert(event_key.clone()) {
        return None;
    }

    let resolved = non_empty_str(request.pointer("/result/metadata/resolvedModel"));
    let raw_model =
        non_empty_str(request.get("modelId")).map(|m| m.strip_prefix("copilot/").unwrap_or(m));
    let model = resolved.or(raw_model).unwrap_or("unknown").to_string();
    let provider = infer_provider(&model).to_string();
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

    let mut event =
        RawUsageEvent::observed(event_key, request_index as u32, timestamp, USAGE_PARSER_VERSION);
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
