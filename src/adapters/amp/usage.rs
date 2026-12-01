use std::collections::{HashMap, HashSet};
use std::path::Path;

use serde_json::Value;

use crate::adapters::json_util::{json_i64, rfc3339_ms, usage_json_i64};
use crate::types::RawUsageEvent;

pub(super) const USAGE_PARSER_VERSION: u32 = 1;

struct LedgerRecord {
    event_id: Option<String>,
    to_message_id: Option<String>,
    model: Option<String>,
    timestamp: Option<i64>,
    input: i64,
    output: i64,
    cache_read: i64,
    cache_write: i64,
    raw_json: String,
    index: usize,
}

struct MessageUsageRecord {
    message_id: Option<String>,
    message_seq: Option<u32>,
    model: Option<String>,
    timestamp: Option<i64>,
    input: i64,
    output: i64,
    cache_read: i64,
    cache_write: i64,
    reasoning: i64,
    raw_json: String,
    index: usize,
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

fn normalized_id(value: Option<&Value>) -> Option<String> {
    match value {
        Some(Value::String(s)) => {
            let trimmed = s.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_string())
        }
        Some(Value::Number(n)) => n
            .as_i64()
            .or_else(|| n.as_u64().and_then(|u| i64::try_from(u).ok()))
            .map(|v| v.to_string()),
        _ => None,
    }
}

fn timestamp_ms(item: &Value) -> Option<i64> {
    json_i64(item.get("timestamp"))
        .or_else(|| rfc3339_ms(item.get("timestamp")))
        .or_else(|| json_i64(item.get("created")))
        .or_else(|| rfc3339_ms(item.get("created")))
        .or_else(|| json_i64(item.pointer("/meta/sentAt")))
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
        "unknown"
    }
}

fn models_compatible(a: Option<&str>, b: Option<&str>) -> bool {
    match (a, b) {
        (Some(x), Some(y)) => x.eq_ignore_ascii_case(y),
        _ => true,
    }
}

fn extract_ledger_records(doc: &Value, root: &Value) -> Vec<LedgerRecord> {
    let items = doc
        .pointer("/usageLedger/events")
        .or_else(|| root.pointer("/usageLedger/events"))
        .and_then(Value::as_array);
    let Some(items) = items else {
        return Vec::new();
    };
    let mut records = Vec::new();
    for (index, item) in items.iter().enumerate() {
        let tokens = item.get("tokens").filter(|v| v.is_object());
        let input_v = tokens
            .and_then(|t| t.get("input").or_else(|| t.get("inputTokens")))
            .or_else(|| item.get("inputTokens"));
        let output_v = tokens
            .and_then(|t| t.get("output").or_else(|| t.get("outputTokens")))
            .or_else(|| item.get("outputTokens"));
        let cache_read_v = tokens
            .and_then(|t| t.get("cacheReadInputTokens"))
            .or_else(|| item.get("cacheReadInputTokens"));
        let cache_write_v = tokens
            .and_then(|t| t.get("cacheCreationInputTokens"))
            .or_else(|| item.get("cacheCreationInputTokens"));
        let (Ok(input), Ok(output), Ok(cache_read), Ok(cache_write)) = (
            opt_nonneg_count(input_v),
            opt_nonneg_count(output_v),
            opt_nonneg_count(cache_read_v),
            opt_nonneg_count(cache_write_v),
        ) else {
            continue;
        };
        if input == 0 && output == 0 && cache_read == 0 && cache_write == 0 {
            continue;
        }
        records.push(LedgerRecord {
            event_id: normalized_id(item.get("id")),
            to_message_id: normalized_id(item.get("toMessageId")),
            model: non_empty(item.get("model")).map(str::to_string),
            timestamp: timestamp_ms(item),
            input,
            output,
            cache_read,
            cache_write,
            raw_json: item.to_string(),
            index,
        });
    }
    records
}

fn extract_message_records(
    messages_value: Option<&Value>,
    msg_seqs: &HashMap<usize, u32>,
) -> Vec<MessageUsageRecord> {
    let Some(items) = messages_value.and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut records = Vec::new();
    for (index, item) in items.iter().enumerate() {
        let role = item.get("role").and_then(Value::as_str).unwrap_or("");
        if !matches!(role, "agent" | "assistant") {
            continue;
        }
        let Some(usage) = item.get("usage").filter(|v| v.is_object()) else {
            continue;
        };
        let input_v = usage
            .get("inputTokens")
            .or_else(|| usage.get("maxInputTokens"))
            .or_else(|| usage.get("input"));
        let output_v = usage.get("outputTokens").or_else(|| usage.get("output"));
        let cache_read_v = usage.get("cacheReadInputTokens");
        let cache_write_v = usage.get("cacheCreationInputTokens");
        let reasoning_v = usage.get("reasoningTokens").or_else(|| usage.get("thinkingTokens"));
        let (Ok(input), Ok(output), Ok(cache_read), Ok(cache_write), Ok(reasoning)) = (
            opt_nonneg_count(input_v),
            opt_nonneg_count(output_v),
            opt_nonneg_count(cache_read_v),
            opt_nonneg_count(cache_write_v),
            opt_nonneg_count(reasoning_v),
        ) else {
            continue;
        };
        if input == 0 && output == 0 && cache_read == 0 && cache_write == 0 && reasoning == 0 {
            continue;
        }
        let model = non_empty(usage.get("model"))
            .or_else(|| non_empty(item.get("model")))
            .map(str::to_string);
        records.push(MessageUsageRecord {
            message_id: normalized_id(item.get("messageId")),
            message_seq: msg_seqs.get(&index).copied(),
            model,
            timestamp: timestamp_ms(item),
            input,
            output,
            cache_read,
            cache_write,
            reasoning,
            raw_json: usage.to_string(),
            index,
        });
    }
    records
}

struct UsageEventDraft {
    event_key: String,
    timestamp: i64,
    message_seq: Option<u32>,
    model: String,
    counts: (i64, i64, i64, i64, i64),
    raw_json: String,
}

fn push_event(
    events: &mut Vec<RawUsageEvent>,
    seen_keys: &mut HashSet<String>,
    source_path: &Option<String>,
    draft: UsageEventDraft,
) {
    let (input, output, cache_read, cache_write, reasoning) = draft.counts;
    if input == 0 && output == 0 && cache_read == 0 && cache_write == 0 && reasoning == 0 {
        return;
    }
    if !seen_keys.insert(draft.event_key.clone()) {
        return;
    }
    let provider = infer_provider(&draft.model).to_string();
    let mut event = RawUsageEvent::observed(
        draft.event_key,
        events.len() as u32,
        draft.timestamp,
        USAGE_PARSER_VERSION,
    );
    event.message_seq = draft.message_seq;
    event.model = draft.model;
    event.provider = provider;
    event.input_tokens = input;
    event.output_tokens = output;
    event.cache_read_tokens = cache_read;
    event.cache_write_tokens = cache_write;
    event.reasoning_tokens = reasoning;
    event.source_path = source_path.clone();
    event.raw_usage_json = Some(draft.raw_json);
    events.push(event);
}

pub(super) struct UsageExtractInput<'a> {
    pub(super) doc: &'a Value,
    pub(super) root: &'a Value,
    pub(super) messages_value: Option<&'a Value>,
    pub(super) msg_seqs: &'a HashMap<usize, u32>,
    pub(super) msg_id_seqs: &'a HashMap<String, u32>,
    pub(super) created: Option<i64>,
    pub(super) fallback_mtime: Option<i64>,
    pub(super) path: &'a Path,
}

pub(super) fn extract_usage_events(
    input: UsageExtractInput<'_>,
) -> (Vec<RawUsageEvent>, Option<i64>) {
    let UsageExtractInput {
        doc,
        root,
        messages_value,
        msg_seqs,
        msg_id_seqs,
        created,
        fallback_mtime,
        path,
    } = input;
    let ledger = extract_ledger_records(doc, root);
    let messages = extract_message_records(messages_value, msg_seqs);
    let source_path = path.to_str().map(str::to_string);
    let mut paired_msg = vec![false; messages.len()];
    let mut matched_msg_for_ledger: Vec<Option<usize>> = vec![None; ledger.len()];

    for (li, l) in ledger.iter().enumerate() {
        let Some(ref target_id) = l.to_message_id else {
            continue;
        };
        if let Some(mi) = messages.iter().enumerate().position(|(mi, m)| {
            !paired_msg[mi]
                && m.message_id.as_ref() == Some(target_id)
                && m.input == l.input
                && m.output == l.output
        }) {
            paired_msg[mi] = true;
            matched_msg_for_ledger[li] = Some(mi);
        } else if ledger
            .iter()
            .filter(|other| other.to_message_id.as_ref() == Some(target_id))
            .count()
            == 1
            && let Some(mi) = messages.iter().enumerate().position(|(mi, m)| {
                !paired_msg[mi]
                    && m.message_id.as_ref() == Some(target_id)
                    && models_compatible(m.model.as_deref(), l.model.as_deref())
            })
        {
            paired_msg[mi] = true;
            matched_msg_for_ledger[li] = Some(mi);
        }
    }

    for (li, l) in ledger.iter().enumerate() {
        if matched_msg_for_ledger[li].is_some() {
            continue;
        }
        if let Some(mi) = messages.iter().enumerate().position(|(mi, m)| {
            !paired_msg[mi]
                && m.input == l.input
                && m.output == l.output
                && (l.cache_read == 0 || l.cache_read == m.cache_read)
                && (l.cache_write == 0 || l.cache_write == m.cache_write)
                && models_compatible(m.model.as_deref(), l.model.as_deref())
        }) {
            paired_msg[mi] = true;
            matched_msg_for_ledger[li] = Some(mi);
        }
    }

    let mut events = Vec::new();
    let mut seen_keys = HashSet::new();
    let mut max_explicit_ts: Option<i64> = None;

    for (li, l) in ledger.iter().enumerate() {
        if let Some(ts) = l.timestamp {
            max_explicit_ts = Some(max_explicit_ts.map_or(ts, |prev| prev.max(ts)));
        }
        if let Some(mi) = matched_msg_for_ledger[li] {
            let m = &messages[mi];
            if let Some(ts) = m.timestamp {
                max_explicit_ts = Some(max_explicit_ts.map_or(ts, |prev| prev.max(ts)));
            }
            let event_key = l
                .event_id
                .as_ref()
                .map(|id| format!("ledger:{id}"))
                .or_else(|| m.message_id.as_ref().map(|id| format!("msg:{id}")))
                .unwrap_or_else(|| format!("ledger_idx:{}", l.index));
            let model = m
                .model
                .clone()
                .or_else(|| l.model.clone())
                .unwrap_or_else(|| "unknown".to_string());
            let ts = m.timestamp.or(l.timestamp).or(created).or(fallback_mtime).unwrap_or(0);
            let counts = (
                m.input,
                m.output,
                m.cache_read.max(l.cache_read),
                m.cache_write.max(l.cache_write),
                m.reasoning,
            );
            push_event(
                &mut events,
                &mut seen_keys,
                &source_path,
                UsageEventDraft {
                    event_key,
                    timestamp: ts,
                    message_seq: m.message_seq,
                    model,
                    counts,
                    raw_json: l.raw_json.clone(),
                },
            );
        } else {
            let event_key = l
                .event_id
                .as_ref()
                .map(|id| format!("ledger:{id}"))
                .unwrap_or_else(|| format!("ledger_idx:{}", l.index));
            let message_seq =
                l.to_message_id.as_deref().and_then(|id| msg_id_seqs.get(id).copied());
            let model = l.model.clone().unwrap_or_else(|| "unknown".to_string());
            let ts = l.timestamp.or(created).or(fallback_mtime).unwrap_or(0);
            push_event(
                &mut events,
                &mut seen_keys,
                &source_path,
                UsageEventDraft {
                    event_key,
                    timestamp: ts,
                    message_seq,
                    model,
                    counts: (l.input, l.output, l.cache_read, l.cache_write, 0),
                    raw_json: l.raw_json.clone(),
                },
            );
        }
    }

    for (mi, m) in messages.iter().enumerate() {
        if paired_msg[mi] {
            continue;
        }
        if let Some(ts) = m.timestamp {
            max_explicit_ts = Some(max_explicit_ts.map_or(ts, |prev| prev.max(ts)));
        }
        let event_key = m
            .message_id
            .as_ref()
            .map(|id| format!("msg:{id}"))
            .unwrap_or_else(|| format!("msg_idx:{}", m.index));
        let model = m.model.clone().unwrap_or_else(|| "unknown".to_string());
        let ts = m.timestamp.or(created).or(fallback_mtime).unwrap_or(0);
        push_event(
            &mut events,
            &mut seen_keys,
            &source_path,
            UsageEventDraft {
                event_key,
                timestamp: ts,
                message_seq: m.message_seq,
                model,
                counts: (m.input, m.output, m.cache_read, m.cache_write, m.reasoning),
                raw_json: m.raw_json.clone(),
            },
        );
    }

    (events, max_explicit_ts)
}
