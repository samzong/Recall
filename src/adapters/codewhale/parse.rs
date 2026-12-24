use std::collections::{HashMap, HashSet};
use std::fs;

use anyhow::Result;
use serde_json::Value;
use tracing::warn;

use super::PARSER_VERSION;
use crate::adapters::events::{
    EventContext, shell_file_evidence, tool_call_event, tool_result_event,
};
use crate::adapters::file_scan::FileScanEntry;
use crate::adapters::json_util::{block_text, rfc3339_ms, usage_json_i64};
use crate::adapters::{RawMessage, RawSession};
use crate::types::{FileEvidence, FileOperation, RawSessionEvent, RawUsageEvent, Role};

pub(super) fn session(
    entry: &FileScanEntry,
    mtime: i64,
    include_events: bool,
) -> Result<Option<RawSession>> {
    let path = &entry.stat_target;
    let Some(data) = crate::adapters::session_file(path, fs::read(path))? else {
        return Ok(None);
    };
    let value: Value = match serde_json::from_slice(&data) {
        Ok(value) => value,
        Err(error) => {
            warn!("skipping CodeWhale session {}: {error}", path.display());
            return Ok(None);
        }
    };
    let Some(metadata) = value.get("metadata").filter(|meta| meta.is_object()) else {
        return Ok(None);
    };
    if metadata.get("id").and_then(Value::as_str) != Some(entry.session_id.as_str()) {
        warn!("skipping CodeWhale session {}: metadata ID does not match filename", path.display());
        return Ok(None);
    }
    let cwd = metadata.get("workspace").and_then(Value::as_str);
    let source_path = path.to_string_lossy().into_owned();
    let mut messages = Vec::new();
    let mut events = Vec::new();
    let mut tool_names = HashMap::new();
    for (message, timestamp, native_id) in active_messages(&value) {
        let role = match message.get("role").and_then(Value::as_str) {
            Some("user") => Role::User,
            Some("assistant") => Role::Assistant,
            _ => continue,
        };
        let content = &message["content"];
        let blocks = content.as_array().map_or_default(Vec::as_slice);
        let metadata_index = (role == Role::User).then(|| turn_metadata_index(blocks)).flatten();
        if let Some(index) = metadata_index {
            let text = block_text(&blocks[index]).unwrap_or_default();
            let provenance = text.lines().any(|line| line.trim().starts_with("Input provenance: "));
            if provenance
                && (text.contains(" (non-authoritative)")
                    || text.lines().any(|line| line.trim() == "Input authority: non_authoritative"))
            {
                continue;
            }
        }
        let text = if let Some(text) = content.as_str() {
            text.trim().to_string()
        } else {
            blocks
                .iter()
                .enumerate()
                .filter(|(index, _)| Some(*index) != metadata_index)
                .filter_map(|(_, block)| block_text(block))
                .collect::<Vec<_>>()
                .join("\n")
        };
        let message_seq = if text.is_empty() {
            None
        } else {
            let seq = crate::adapters::sequence(messages.len());
            messages.push(RawMessage {
                role: role.clone(),
                content: text,
                timestamp,
                ..Default::default()
            });
            Some(seq)
        };
        if !include_events {
            continue;
        }
        for (index, block) in blocks.iter().enumerate() {
            let context = EventContext {
                event_seq: crate::adapters::sequence(events.len()),
                timestamp,
                source_path: Some(source_path.clone()),
                source_event_id: native_id.as_ref().map(|id| format!("{id}:{index}")),
                message_seq,
                parser_version: super::EVENT_PARSER_VERSION,
            };
            match block.get("type").and_then(Value::as_str) {
                Some("tool_use") if role == Role::Assistant => {
                    let Some(name) = block.get("name").and_then(Value::as_str) else { continue };
                    let mut event = tool_call_event(context, name.to_string(), block.get("input"));
                    event.tool_call_id =
                        block.get("id").and_then(Value::as_str).map(str::to_string);
                    if let Some(id) = &event.tool_call_id {
                        tool_names.insert(id.clone(), name.to_string());
                    }
                    attach_files(&mut event, &block["input"], cwd);
                    events.push(event);
                }
                Some("tool_result") if role == Role::User => {
                    let id = block.get("tool_use_id").and_then(Value::as_str);
                    let result = &block["content"];
                    let summary = result.as_str().map(str::to_string).or_else(|| {
                        result.as_array().map(|blocks| {
                            blocks.iter().filter_map(block_text).collect::<Vec<_>>().join("\n")
                        })
                    });
                    let mut event = tool_result_event(
                        context,
                        id.and_then(|id| tool_names.get(id)).cloned(),
                        summary,
                    );
                    event.tool_call_id = id.map(str::to_string);
                    event.status = Some(
                        if block["is_error"].as_bool().unwrap_or(false) {
                            "error"
                        } else {
                            "success"
                        }
                        .to_string(),
                    );
                    events.push(event);
                }
                _ => {}
            }
        }
    }
    let started_at = rfc3339_ms(metadata.get("created_at")).unwrap_or(mtime);
    let mut raw = RawSession::search_only(
        entry.session_id.clone(),
        cwd.map(str::to_string),
        started_at,
        rfc3339_ms(metadata.get("updated_at")).or(Some(mtime)),
        Some("codewhale".to_string()),
        messages,
    )
    .with_usage(usage_events(metadata, &source_path, started_at), PARSER_VERSION);
    raw.source_file_path = Some(source_path);
    raw.source_updated_at = Some(mtime);
    raw.refresh_session_metadata = true;
    raw.custom_title = metadata
        .get("title")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(str::to_string);
    if include_events {
        raw = raw.with_events(events, super::EVENT_PARSER_VERSION);
        raw.metadata_parser_version = Some(PARSER_VERSION);
    }
    Ok(Some(raw))
}

fn active_messages(value: &Value) -> Vec<(Value, Option<i64>, Option<String>)> {
    if let Some(entries) = value.pointer("/journal/entries").and_then(Value::as_array)
        && let Some(leaf) = value
            .get("leaf_id")
            .and_then(Value::as_str)
            .or_else(|| value.pointer("/journal/leaf_id").and_then(Value::as_str))
    {
        let by_id: HashMap<_, _> =
            entries.iter().filter_map(|entry| Some((entry["id"].as_str()?, entry))).collect();
        let mut path = Vec::new();
        let mut cursor = Some(leaf);
        let mut seen = HashSet::new();
        while let Some(id) = cursor {
            let Some(entry) = by_id.get(id).filter(|_| seen.insert(id)) else {
                return projected_messages(value);
            };
            path.push(*entry);
            cursor = entry.get("parent_id").and_then(Value::as_str);
        }
        path.reverse();
        return path
            .into_iter()
            .filter_map(|entry| {
                let message = match entry["kind"].as_str()? {
                    "message" => entry.get("message")?.clone(),
                    role @ ("user" | "assistant") => {
                        serde_json::json!({"role":role,"content":entry["text"]})
                    }
                    _ => return None,
                };
                Some((
                    message,
                    rfc3339_ms(entry.get("created_at")),
                    entry["id"].as_str().map(str::to_string),
                ))
            })
            .collect();
    }
    projected_messages(value)
}

fn projected_messages(value: &Value) -> Vec<(Value, Option<i64>, Option<String>)> {
    value["messages"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|message| (message.clone(), None, None))
        .collect()
}

fn turn_metadata_index(blocks: &[Value]) -> Option<usize> {
    if blocks.len() < 2 {
        return None;
    }
    let is_meta = |block: &Value| {
        block.get("cache_control").is_none_or(Value::is_null)
            && block_text(block).is_some_and(|text| {
                text.strip_prefix("<turn_meta>")
                    .and_then(|body| body.split_once("</turn_meta>"))
                    .is_some_and(|(_, tail)| tail.is_empty())
            })
    };
    if is_meta(blocks.last()?) {
        return Some(blocks.len() - 1);
    }
    (is_meta(&blocks[0])
        && blocks.last().is_some_and(|last| block_text(last).is_some() && !is_meta(last)))
    .then_some(0)
}

fn attach_files(event: &mut RawSessionEvent, input: &Value, cwd: Option<&str>) {
    match event.name.as_deref() {
        Some("read" | "write" | "edit") => {
            if let Some(path) =
                input.get("path").and_then(Value::as_str).filter(|path| !path.trim().is_empty())
            {
                let operation = if event.name.as_deref() == Some("read") {
                    FileOperation::Read
                } else {
                    FileOperation::Write
                };
                event.files.push(FileEvidence::call(
                    path.to_string(),
                    operation,
                    cwd.map(str::to_string),
                ));
            }
        }
        Some("bash") => {
            if let Some(command) = input.get("command").and_then(Value::as_str) {
                let (files, status) = shell_file_evidence(command, cwd);
                event.files = files;
                event.command_evidence_status = Some(status);
            }
        }
        _ => {}
    }
}

fn usage_events(metadata: &Value, path: &str, fallback_time: i64) -> Vec<RawUsageEvent> {
    let Some(records) =
        metadata.pointer("/cost/accounted_usage_sources").and_then(Value::as_object)
    else {
        return Vec::new();
    };
    records
        .iter()
        .filter_map(|(key, record)| {
            let observed = record.pointer("/record/usage")?;
            let usage = observed.get("usage")?;
            let count = |key| match usage.get(key).filter(|value| !value.is_null()) {
                Some(value) => usage_json_i64(Some(value)).filter(|value| *value >= 0),
                None => Some(0),
            };
            let input = count("input_tokens")?;
            let output = count("output_tokens")?;
            let read = count("prompt_cache_hit_tokens")?.min(input);
            let write = count("prompt_cache_write_tokens")?.min(input - read);
            let reasoning = count("reasoning_tokens")?.min(output);
            if input.checked_add(output)? == 0 {
                return None;
            }
            let route = &observed["route"];
            let timestamp = rfc3339_ms(route.get("dispatched_at")).unwrap_or(fallback_time);
            let mut event = RawUsageEvent::observed(key.clone(), 0, timestamp, PARSER_VERSION);
            event.input_tokens = input - read - write;
            event.output_tokens = output - reasoning;
            event.cache_read_tokens = read;
            event.cache_write_tokens = write;
            event.reasoning_tokens = reasoning;
            event.provider = route
                .get("provider_identity")
                .or_else(|| route.get("provider"))
                .and_then(Value::as_str)
                .unwrap_or("unknown")
                .to_string();
            event.model =
                route.get("model").and_then(Value::as_str).unwrap_or("unknown").to_string();
            event.source_path = Some(path.to_string());
            event.raw_usage_json = Some(usage.to_string());
            Some(event)
        })
        .enumerate()
        .map(|(index, mut event)| {
            event.event_seq = crate::adapters::sequence(index);
            event
        })
        .collect()
}
