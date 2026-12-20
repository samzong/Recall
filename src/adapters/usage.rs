use serde_json::Value;

pub(super) use crate::adapters::json_util::usage_json_count as usage_count;
use crate::adapters::json_util::usage_json_i64;
use crate::types::{RawUsageEvent, TokenSource};

impl RawUsageEvent {
    pub(crate) fn observed(
        event_key: String,
        event_seq: u32,
        timestamp: i64,
        parser_version: u32,
    ) -> Self {
        Self::with_source(event_key, event_seq, timestamp, parser_version, TokenSource::Observed)
    }

    pub(crate) fn derived(
        event_key: String,
        event_seq: u32,
        timestamp: i64,
        parser_version: u32,
    ) -> Self {
        Self::with_source(event_key, event_seq, timestamp, parser_version, TokenSource::Derived)
    }

    fn with_source(
        event_key: String,
        event_seq: u32,
        timestamp: i64,
        parser_version: u32,
        token_source: TokenSource,
    ) -> Self {
        Self {
            event_key,
            event_seq,
            message_seq: None,
            timestamp,
            model: "unknown".to_string(),
            provider: "unknown".to_string(),
            effort: None,
            input_tokens: 0,
            output_tokens: 0,
            cache_read_tokens: 0,
            cache_write_tokens: 0,
            reasoning_tokens: 0,
            token_source,
            parser_version,
            source_path: None,
            raw_usage_json: None,
        }
    }
}

pub(crate) fn normalize_effort(value: &str) -> Option<String> {
    let trimmed = value.trim();
    (!trimmed.is_empty() && !trimmed.eq_ignore_ascii_case("unknown")).then(|| trimmed.to_string())
}

pub(super) fn opt_nonneg_count(value: Option<&Value>) -> Option<i64> {
    match value {
        None | Some(Value::Null) => Some(0),
        Some(value) => usage_json_i64(Some(value)).filter(|n| *n >= 0),
    }
}

pub(super) fn non_empty(value: Option<&Value>) -> Option<&str> {
    value.and_then(Value::as_str).map(str::trim).filter(|value| !value.is_empty())
}

pub(super) fn model_provider(model: &str) -> Option<&'static str> {
    let tail = model.trim().rsplit('/').next()?.to_ascii_lowercase();
    [
        ("claude", "anthropic"),
        ("gpt", "openai"),
        ("o1", "openai"),
        ("o3", "openai"),
        ("o4", "openai"),
        ("gemini", "google"),
        ("grok", "xai"),
        ("deepseek", "deepseek"),
        ("qwen", "qwen"),
    ]
    .into_iter()
    .find_map(|(prefix, provider)| tail.starts_with(prefix).then_some(provider))
}

pub(crate) fn disjoint_output_and_reasoning(
    usage: &Value,
    output_tokens: i64,
    reasoning_tokens: i64,
    other_tokens: i64,
) -> (i64, i64) {
    let reported_total = ["totalTokens", "total_tokens"]
        .iter()
        .find_map(|key| usage_json_i64(usage.get(*key)))
        .filter(|total| *total >= 0);
    if reasoning_tokens > 0 && reported_total == Some(other_tokens.saturating_add(output_tokens)) {
        let disjoint_reasoning = reasoning_tokens.min(output_tokens);
        (output_tokens - disjoint_reasoning, disjoint_reasoning)
    } else {
        (output_tokens, reasoning_tokens)
    }
}
