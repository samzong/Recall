use super::*;

pub(super) fn extract_claude_usage_event(
    row: &Value,
    message: &Value,
    timestamp: i64,
    event_seq: u32,
    message_seq: Option<u32>,
    source_path: &str,
) -> Option<RawUsageEvent> {
    let usage = message.get("usage")?;
    let input_tokens = usage.get("input_tokens").and_then(Value::as_i64).unwrap_or(0).max(0);
    let output_tokens = usage.get("output_tokens").and_then(Value::as_i64).unwrap_or(0).max(0);
    let cache_read_tokens =
        usage.get("cache_read_input_tokens").and_then(Value::as_i64).unwrap_or(0).max(0);
    let cache_write_tokens =
        usage.get("cache_creation_input_tokens").and_then(Value::as_i64).unwrap_or(0).max(0);

    let model = message.get("model").and_then(|v| v.as_str()).filter(|v| !v.trim().is_empty())?;
    let effort = [row.get("perTurnEffort"), row.get("effort"), message.get("effort")]
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .find_map(crate::adapters::usage::normalize_effort);

    let request_id =
        row.get("requestId").or_else(|| row.get("requestRef")).and_then(|v| v.as_str());
    let message_id = message.get("id").and_then(|v| v.as_str());
    let event_key = match (request_id, message_id) {
        (Some(request_id), Some(message_id)) => format!("assistant:{request_id}:{message_id}"),
        (Some(request_id), None) => format!("assistant:{request_id}:line:{event_seq}"),
        (None, Some(message_id)) => format!("assistant:{message_id}:line:{event_seq}"),
        (None, None) => format!("line:{event_seq}"),
    };

    Some(RawUsageEvent {
        message_seq,
        model: model.to_string(),
        provider: "anthropic".to_string(),
        effort,
        input_tokens,
        output_tokens,
        cache_read_tokens,
        cache_write_tokens,
        source_path: Some(source_path.to_string()),
        raw_usage_json: Some(usage.to_string()),
        ..RawUsageEvent::observed(event_key, event_seq, timestamp, USAGE_PARSER_VERSION)
    })
}

pub(super) fn merge_claude_usage_event(existing: &mut RawUsageEvent, next: RawUsageEvent) {
    existing.input_tokens = existing.input_tokens.max(next.input_tokens);
    existing.output_tokens = existing.output_tokens.max(next.output_tokens);
    existing.cache_read_tokens = existing.cache_read_tokens.max(next.cache_read_tokens);
    existing.cache_write_tokens = existing.cache_write_tokens.max(next.cache_write_tokens);
    existing.reasoning_tokens = existing.reasoning_tokens.max(next.reasoning_tokens);
    existing.timestamp = existing.timestamp.max(next.timestamp);
    if existing.message_seq.is_none() {
        existing.message_seq = next.message_seq;
    }
    if next.effort.is_some() {
        existing.effort = next.effort;
    }
    existing.raw_usage_json = next.raw_usage_json;
}
