use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;

use serde_json::Value;

use crate::adapters::json_util::{json_i64, rfc3339_ms, usage_json_i64};
use crate::types::RawUsageEvent;

pub(crate) const USAGE_PARSER_VERSION: u32 = 1;
const ROO_GROSS_INPUT_FROM_MS: i64 = 1_762_041_600_000;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum TaskDialect {
    Cline,
    Roo,
}

fn opt_nonneg_count(value: Option<&Value>) -> Result<i64, ()> {
    match value {
        None | Some(Value::Null) => Ok(0),
        Some(value) => usage_json_i64(Some(value)).filter(|n| *n >= 0).ok_or(()),
    }
}

fn non_empty(value: Option<&Value>) -> Option<&str> {
    value.and_then(Value::as_str).map(str::trim).filter(|value| !value.is_empty())
}

fn infer_provider_from_model(model: &str) -> Option<&'static str> {
    if let Some((vendor, rest)) = model.split_once('/')
        && !rest.trim().is_empty()
    {
        let v = vendor.trim().to_ascii_lowercase();
        if let Some(mapped) = match v.as_str() {
            "anthropic" => Some("anthropic"),
            "openai" => Some("openai"),
            "google" | "google-ai" => Some("google"),
            "deepseek" => Some("deepseek"),
            "qwen" => Some("qwen"),
            "moonshot" | "kimi" => Some("moonshot"),
            "minimax" => Some("minimax"),
            "xai" => Some("xai"),
            "bedrock" | "amazon-bedrock" => Some("amazon-bedrock"),
            "openrouter" => Some("openrouter"),
            _ => None,
        } {
            return Some(mapped);
        }
    }
    let lower = model.trim().to_ascii_lowercase();
    let tail = lower.rsplit('/').next().unwrap_or(&lower);
    if tail.starts_with("claude") {
        Some("anthropic")
    } else if tail.starts_with("gpt")
        || tail.starts_with("o1")
        || tail.starts_with("o3")
        || tail.starts_with("o4")
    {
        Some("openai")
    } else if tail.starts_with("gemini") {
        Some("google")
    } else if tail.starts_with("deepseek") {
        Some("deepseek")
    } else if tail.starts_with("qwen") {
        Some("qwen")
    } else if tail.starts_with("kimi") || tail.starts_with("moonshot") {
        Some("moonshot")
    } else if tail.starts_with("minimax") {
        Some("minimax")
    } else if tail.starts_with("grok") {
        Some("xai")
    } else {
        None
    }
}

fn extract_tag_value(block: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = block.find(&open)? + open.len();
    let rest = &block[start..];
    let end = rest.find(&close)?;
    let value = rest[..end].trim();
    (!value.is_empty()).then(|| value.to_string())
}

fn task_fallback_identity(
    api_text: Option<&str>,
    task_dir: &Path,
) -> (Option<String>, Option<String>) {
    let mut last_model = None;
    if let Some(content) = api_text {
        const ENV_START: &str = "<environment_details>";
        const ENV_END: &str = "</environment_details>";
        let mut offset = 0;
        while let Some(rel) = content[offset..].find(ENV_START) {
            let start = offset + rel + ENV_START.len();
            let Some(end_rel) = content[start..].find(ENV_END) else {
                break;
            };
            let block = &content[start..start + end_rel];
            if let Some(model) = extract_tag_value(block, "model") {
                last_model = Some(model);
            }
            offset = start + end_rel + ENV_END.len();
        }
    }
    let mut meta_provider = None;
    if let Ok(text) = fs::read_to_string(task_dir.join("task_metadata.json"))
        && let Ok(meta) = serde_json::from_str::<Value>(&text)
        && let Some(items) = meta.get("model_usage").and_then(Value::as_array)
    {
        for item in items {
            if last_model.is_none()
                && let Some(id) = non_empty(item.get("model_id"))
            {
                last_model = Some(id.to_string());
            }
            if let Some(provider) = non_empty(item.get("model_provider_id")) {
                meta_provider = Some(provider.to_string());
            }
        }
    }
    (last_model, meta_provider)
}

pub(super) struct TaskUsageInput<'a> {
    pub(super) ui_records: Option<&'a [Value]>,
    pub(super) api_text: Option<&'a str>,
    pub(super) task_dir: &'a Path,
    pub(super) dialect: TaskDialect,
    pub(super) started_at: i64,
    pub(super) mtime_ms: i64,
    pub(super) ui_path: &'a Path,
    pub(super) message_seqs: &'a HashMap<usize, u32>,
}

pub(super) fn extract_task_usage(input: TaskUsageInput<'_>) -> Vec<RawUsageEvent> {
    let TaskUsageInput {
        ui_records,
        api_text,
        task_dir,
        dialect,
        started_at,
        mtime_ms,
        ui_path,
        message_seqs,
    } = input;
    let Some(records) = ui_records else {
        return Vec::new();
    };
    let (fallback_model, fallback_provider) = task_fallback_identity(api_text, task_dir);
    let source_path = ui_path.to_str().map(str::to_string);
    let fallback_ts = if started_at > 0 { started_at } else { mtime_ms };
    let mut events = Vec::new();

    for (index, entry) in records.iter().enumerate() {
        if entry.get("type").and_then(Value::as_str) != Some("say") {
            continue;
        }
        let say = entry.get("say").and_then(Value::as_str).unwrap_or("");
        let matches_say = match dialect {
            TaskDialect::Cline => {
                matches!(say, "api_req_started" | "deleted_api_reqs" | "subagent_usage")
            }
            TaskDialect::Roo => say == "api_req_started",
        };
        if !matches_say {
            continue;
        }
        let Some(text) = entry.get("text").and_then(Value::as_str) else {
            continue;
        };
        let Ok(payload) = serde_json::from_str::<Value>(text) else {
            continue;
        };
        if !payload.is_object() {
            continue;
        }

        let (Ok(raw_in), Ok(output_tokens), Ok(cache_read_tokens), Ok(cache_write_tokens)) = (
            opt_nonneg_count(payload.get("tokensIn")),
            opt_nonneg_count(payload.get("tokensOut")),
            opt_nonneg_count(payload.get("cacheReads")),
            opt_nonneg_count(payload.get("cacheWrites")),
        ) else {
            continue;
        };

        let timestamp = json_i64(entry.get("ts"))
            .or_else(|| rfc3339_ms(entry.get("ts")))
            .unwrap_or(fallback_ts);
        let api_protocol = non_empty(payload.get("apiProtocol"));

        let input_tokens = match dialect {
            TaskDialect::Cline => raw_in,
            TaskDialect::Roo => {
                let gross = timestamp >= ROO_GROSS_INPUT_FROM_MS
                    || api_protocol
                        .and_then(|p| p.rsplit('/').next())
                        .is_some_and(|p| p.eq_ignore_ascii_case("openai"));
                if gross {
                    raw_in
                        .saturating_sub(cache_read_tokens)
                        .saturating_sub(cache_write_tokens)
                        .max(0)
                } else {
                    raw_in
                }
            }
        };

        if input_tokens == 0
            && output_tokens == 0
            && cache_read_tokens == 0
            && cache_write_tokens == 0
        {
            continue;
        }

        let model = non_empty(entry.pointer("/modelInfo/modelId"))
            .or_else(|| non_empty(entry.pointer("/modelInfo/id")))
            .map(str::to_string)
            .or_else(|| fallback_model.clone())
            .unwrap_or_else(|| "unknown".to_string());

        let provider = api_protocol
            .filter(|protocol| protocol.contains('/'))
            .or_else(|| non_empty(entry.pointer("/modelInfo/providerId")))
            .or_else(|| non_empty(entry.pointer("/modelInfo/provider")))
            .map(str::to_string)
            .or_else(|| infer_provider_from_model(&model).map(str::to_string))
            .or_else(|| api_protocol.map(str::to_string))
            .or_else(|| fallback_provider.clone())
            .unwrap_or_else(|| "unknown".to_string());

        let event_key = format!("ui_messages:{index}:{timestamp}");
        let mut event = RawUsageEvent::observed(
            event_key,
            events.len() as u32,
            timestamp,
            USAGE_PARSER_VERSION,
        );
        event.message_seq = message_seqs.get(&index).copied();
        event.model = model;
        event.provider = provider;
        event.input_tokens = input_tokens;
        event.output_tokens = output_tokens;
        event.cache_read_tokens = cache_read_tokens;
        event.cache_write_tokens = cache_write_tokens;
        event.source_path = source_path.clone();
        event.raw_usage_json = Some(payload.to_string());
        events.push(event);
    }

    events
}

pub(super) fn extract_cli_usage(
    root: &Value,
    manifest: Option<&Value>,
    messages_path: &Path,
    message_seqs: &HashMap<usize, u32>,
    mtime_ms: i64,
) -> Vec<RawUsageEvent> {
    let Some(messages) = root.get("messages").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut current_model =
        manifest.and_then(|m| non_empty(m.get("model"))).unwrap_or("unknown").to_string();
    let mut current_provider =
        manifest.and_then(|m| non_empty(m.get("provider"))).unwrap_or("unknown").to_string();
    let source_path = messages_path.to_str().map(str::to_string);
    let mut seen_keys = HashSet::new();
    let mut events = Vec::new();

    for (index, message) in messages.iter().enumerate() {
        if message.get("role").and_then(Value::as_str) != Some("assistant") {
            continue;
        }
        if let Some(model) = non_empty(message.pointer("/modelInfo/id")) {
            current_model = model.to_string();
        }
        if let Some(provider) = non_empty(message.pointer("/modelInfo/provider")) {
            current_provider = provider.to_string();
        }
        let Some(metrics) = message.get("metrics").filter(|v| v.is_object()) else {
            continue;
        };
        let (Ok(raw_in), Ok(output_tokens), Ok(cache_read_tokens), Ok(cache_write_tokens)) = (
            opt_nonneg_count(metrics.get("inputTokens")),
            opt_nonneg_count(metrics.get("outputTokens")),
            opt_nonneg_count(metrics.get("cacheReadTokens")),
            opt_nonneg_count(metrics.get("cacheWriteTokens")),
        ) else {
            continue;
        };
        let input_tokens =
            raw_in.saturating_sub(cache_read_tokens).saturating_sub(cache_write_tokens).max(0);
        if input_tokens == 0
            && output_tokens == 0
            && cache_read_tokens == 0
            && cache_write_tokens == 0
        {
            continue;
        }
        let event_key = non_empty(message.get("id"))
            .map(|id| format!("cli_msg:{id}"))
            .unwrap_or_else(|| format!("cli_idx:{index}"));
        if !seen_keys.insert(event_key.clone()) {
            continue;
        }
        let timestamp = json_i64(message.get("ts"))
            .or_else(|| rfc3339_ms(message.get("ts")))
            .unwrap_or(mtime_ms);
        let resolved_provider = if current_provider == "unknown" {
            infer_provider_from_model(&current_model).unwrap_or("unknown").to_string()
        } else {
            current_provider.clone()
        };
        let mut event = RawUsageEvent::observed(
            event_key,
            events.len() as u32,
            timestamp,
            USAGE_PARSER_VERSION,
        );
        event.message_seq = message_seqs.get(&index).copied();
        event.model = current_model.clone();
        event.provider = resolved_provider;
        event.input_tokens = input_tokens;
        event.output_tokens = output_tokens;
        event.cache_read_tokens = cache_read_tokens;
        event.cache_write_tokens = cache_write_tokens;
        event.source_path = source_path.clone();
        event.raw_usage_json = Some(metrics.to_string());
        events.push(event);
    }

    events
}
