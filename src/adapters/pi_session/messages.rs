use super::*;
use crate::adapters::usage::{disjoint_output_and_reasoning, usage_count};

#[expect(clippy::too_many_arguments, reason = "Pi and rx_agent share the message parser signature")]
pub(in crate::adapters) fn parse_message(
    entry: &Value,
    message: &Value,
    line_index: u32,
    timestamp: i64,
    current_provider: Option<&str>,
    current_model: Option<&str>,
    current_effort: Option<&str>,
    source_path: &str,
    inherited_usage_cutoff: Option<i64>,
    messages: &mut Vec<RawMessage>,
    usage_events: &mut Vec<RawUsageEvent>,
) {
    match message.get("role").and_then(|value| value.as_str()).unwrap_or("") {
        "user" | "custom" => {
            let content = extract_content(message.get("content"));
            if !content.trim().is_empty() {
                messages.push(RawMessage {
                    role: Role::User,
                    content,
                    timestamp: Some(timestamp),
                    ..Default::default()
                });
            }
        }
        "assistant" => {
            let content = extract_content(message.get("content"));
            let message_seq = if content.trim().is_empty() {
                None
            } else {
                Some(crate::adapters::sequence(messages.len()))
            };

            if inherited_usage_cutoff.is_none_or(|cutoff| timestamp > cutoff)
                && let Some(event) = extract_usage_event(
                    entry,
                    message,
                    line_index,
                    timestamp,
                    message_seq,
                    (current_provider, current_model, current_effort),
                    source_path,
                )
            {
                usage_events.push(event);
            }

            if !content.trim().is_empty() {
                messages.push(RawMessage {
                    role: Role::Assistant,
                    content,
                    timestamp: Some(timestamp),
                    ..Default::default()
                });
            }
        }
        _ => {}
    }
}

pub(in crate::adapters) fn extract_usage_event(
    entry: &Value,
    message: &Value,
    event_seq: u32,
    timestamp: i64,
    message_seq: Option<u32>,
    current_context: (Option<&str>, Option<&str>, Option<&str>),
    source_path: &str,
) -> Option<RawUsageEvent> {
    let (current_provider, current_model, current_effort) = current_context;
    let usage = message.get("usage")?;
    let provider = non_empty_str(message.get("provider"))
        .or(current_provider)
        .unwrap_or("unknown")
        .to_string();
    let model =
        non_empty_str(message.get("model")).or(current_model).unwrap_or("unknown").to_string();
    let effort = [entry.get("thinkingLevel"), message.get("thinkingLevel")]
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .find_map(crate::adapters::usage::normalize_effort)
        .or_else(|| current_effort.map(str::to_string));

    let event_key = entry
        .get("id")
        .and_then(|value| value.as_str())
        .filter(|value| !value.trim().is_empty())
        .map_or_else(|| format!("line:{event_seq}"), |id| format!("message:{id}"));

    let input_tokens = usage_count(usage, &["input", "inputTokens", "input_tokens"]);
    let raw_output_tokens = usage_count(usage, &["output", "outputTokens", "output_tokens"]);
    let cache_read_tokens = usage_count(
        usage,
        &[
            "cacheRead",
            "cache_read",
            "cacheReadTokens",
            "cache_read_tokens",
            "cachedInputTokens",
            "cached_input_tokens",
        ],
    );
    let cache_write_tokens = usage_count(
        usage,
        &["cacheWrite", "cache_write", "cacheWriteTokens", "cache_write_tokens"],
    );
    let raw_reasoning_tokens = usage_count(
        usage,
        &[
            "reasoning",
            "reasoningTokens",
            "reasoning_tokens",
            "reasoningOutputTokens",
            "reasoning_output_tokens",
        ],
    );
    let other_tokens =
        input_tokens.saturating_add(cache_read_tokens).saturating_add(cache_write_tokens);
    let (output_tokens, reasoning_tokens) =
        disjoint_output_and_reasoning(usage, raw_output_tokens, raw_reasoning_tokens, other_tokens);

    Some(RawUsageEvent {
        message_seq,
        model,
        provider,
        effort,
        input_tokens,
        output_tokens,
        cache_read_tokens,
        cache_write_tokens,
        reasoning_tokens,
        source_path: Some(source_path.to_string()),
        raw_usage_json: Some(usage.to_string()),
        ..RawUsageEvent::observed(event_key, event_seq, timestamp, USAGE_PARSER_VERSION)
    })
}

pub(super) fn extract_content(content: Option<&Value>) -> String {
    match content {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Array(items)) => items
            .iter()
            .filter(|item| {
                matches!(item.get("type").and_then(Value::as_str), Some("text" | "output_text"))
            })
            .filter_map(|item| item.get("text").and_then(Value::as_str))
            .filter(|text| !text.trim().is_empty())
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

pub(super) fn extract_bash_execution_content(message: &Value) -> String {
    let command = message
        .get("command")
        .and_then(|value| value.as_str())
        .filter(|value| !value.trim().is_empty());
    let output = message
        .get("output")
        .and_then(|value| value.as_str())
        .filter(|value| !value.trim().is_empty());

    match (command, output) {
        (Some(command), Some(output)) => format!("[bash] {command}\n{output}"),
        (Some(command), None) => format!("[bash] {command}"),
        (None, Some(output)) => output.to_string(),
        (None, None) => String::new(),
    }
}
