use std::collections::HashMap;
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::Path;

use serde_json::Value;

use crate::adapters::events::{self, EventContext};
use crate::adapters::json_util::{block_text, jsonl_indexed, rfc3339_ms, usage_json_i64};
use crate::adapters::{RawMessage, RawUsageEvent};
use crate::types::{FileEvidence, FileOperation, RawSessionEvent, Role};

use super::{EVENT_PARSER_VERSION, USAGE_PARSER_VERSION};

#[derive(Default)]
pub(super) struct Transcript {
    pub(super) messages: Vec<RawMessage>,
    pub(super) events: Vec<RawSessionEvent>,
}

pub(super) fn text(value: Option<&Value>) -> Option<String> {
    value.and_then(Value::as_str).filter(|s| !s.trim().is_empty()).map(str::to_string)
}

fn content(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(blocks)) => {
            blocks.iter().filter_map(block_text).collect::<Vec<_>>().join("\n")
        }
        _ => String::new(),
    }
}

impl Transcript {
    fn message(&mut self, entry: &Value, timestamp: Option<i64>) {
        if entry["injected"] == true {
            return;
        }
        let role = match entry["role"].as_str() {
            Some("user") => Role::User,
            Some("assistant") => Role::Assistant,
            _ => return,
        };
        let content = content(entry.get("content"));
        if !content.trim().is_empty() {
            self.messages.push(RawMessage { role, content, timestamp, ..Default::default() });
        }
    }

    fn context(&self, timestamp: Option<i64>, path: &Path, id: String) -> EventContext {
        EventContext {
            event_seq: u32::try_from(self.events.len()).unwrap_or(u32::MAX),
            timestamp,
            source_path: path.to_str().map(str::to_string),
            source_event_id: Some(id),
            message_seq: self.messages.len().checked_sub(1).and_then(|n| u32::try_from(n).ok()),
            parser_version: EVENT_PARSER_VERSION,
        }
    }

    pub(super) fn modern(
        &mut self,
        state: &Value,
        cwd: Option<&str>,
        path: &Path,
        include_events: bool,
    ) {
        let Some(entries) = state.pointer("/history/entries").and_then(Value::as_array) else {
            return;
        };
        for (index, entry) in entries.iter().enumerate() {
            let timestamp = entry["createdAt"].as_i64();
            match entry["type"].as_str() {
                Some("message") => self.message(entry, timestamp),
                Some("effect") if include_events => {
                    let Some(name) = text(entry.pointer("/detail/toolName")) else { continue };
                    let id = text(entry.get("id")).unwrap_or_else(|| format!("entry:{index}"));
                    let context = self.context(timestamp, path, format!("{id}:call"));
                    let mut call = tool_call(context, &name, entry.pointer("/detail/input"), cwd);
                    call.tool_call_id = text(entry.get("toolCallId"));
                    let call_id = call.tool_call_id.clone();
                    call.attrs_json = Some(entry.to_string());
                    self.events.push(call);
                    if let Some(output) = entry.pointer("/state/output") {
                        let timestamp = entry["updatedAt"].as_i64().or(timestamp);
                        let context = self.context(timestamp, path, format!("{id}:result"));
                        let mut result = events::tool_result_event(
                            context,
                            Some(name),
                            text(entry.pointer("/state/outputText")),
                        );
                        result.tool_call_id = call_id;
                        result.status = output["type"]
                            .as_str()
                            .map(|s| if s == "success" { "success" } else { "error" }.to_string());
                        result.attrs_json = Some(output.to_string());
                        self.events.push(result);
                    }
                }
                _ => {}
            }
        }
    }

    pub(super) fn legacy(
        &mut self,
        path: &Path,
        cwd: Option<&str>,
        include_events: bool,
    ) -> anyhow::Result<()> {
        let mut names = HashMap::new();
        for line in jsonl_indexed(BufReader::new(File::open(path)?).lines()) {
            let (index, entry) = line?;
            let timestamp = rfc3339_ms(entry.get("timestamp"));
            self.message(&entry, timestamp);
            if !include_events {
                continue;
            }
            if entry["role"] == "assistant" {
                for (call_index, call) in
                    entry["tool_calls"].as_array().into_iter().flatten().enumerate()
                {
                    let Some(name) = text(call.pointer("/function/name")) else { continue };
                    let context =
                        self.context(timestamp, path, format!("line:{index}:call:{call_index}"));
                    let args = call.pointer("/function/arguments");
                    let parsed = args
                        .and_then(Value::as_str)
                        .and_then(|s| serde_json::from_str::<Value>(s).ok());
                    let mut event = tool_call(context, &name, parsed.as_ref().or(args), cwd);
                    event.tool_call_id = text(call.get("id"));
                    if let Some(id) = &event.tool_call_id {
                        names.insert(id.clone(), name);
                    }
                    event.attrs_json = Some(call.to_string());
                    self.events.push(event);
                }
            } else if entry["role"] == "tool" {
                let call_id = text(entry.get("tool_call_id"));
                let name = text(entry.get("name"))
                    .or_else(|| call_id.as_ref().and_then(|id| names.get(id)).cloned());
                let context = self.context(timestamp, path, format!("line:{index}:result"));
                let mut event =
                    events::tool_result_event(context, name, text(entry.get("content")));
                event.tool_call_id = call_id;
                event.attrs_json = Some(entry.to_string());
                event.status = entry
                    .pointer("/tool_result/error")
                    .and_then(Value::as_bool)
                    .map(|error| if error { "error" } else { "success" }.to_string());
                self.events.push(event);
            }
        }
        Ok(())
    }
}

fn tool_call(
    context: EventContext,
    name: &str,
    args: Option<&Value>,
    cwd: Option<&str>,
) -> RawSessionEvent {
    let mut event = events::tool_call_event(context, name.to_owned(), args);
    let native_name = name.strip_prefix("file_system.").unwrap_or(name);
    let operation = match native_name {
        "read_file" => Some(FileOperation::Read),
        "write_file" | "edit" | "search_replace" => Some(FileOperation::Write),
        _ => None,
    };
    if let Some(operation) = operation {
        event.kind =
            if operation == FileOperation::Read { "file_read" } else { "file_write" }.to_string();
        if let Some(path) =
            args.and_then(|v| text(v.get("path")).or_else(|| text(v.get("file_path"))))
        {
            event.target = Some(path.clone());
            event.files.push(FileEvidence::call(path, operation, cwd.map(str::to_string)));
        }
    } else if native_name == "bash" {
        event.kind = "command".to_string();
        if let Some(command) = args.and_then(|v| v.get("command")).and_then(Value::as_str) {
            let (files, status) = events::shell_file_evidence(command, cwd);
            event.target = Some(command.to_string());
            event.files = files;
            event.command_evidence_status = Some(status);
        }
    }
    event
}

pub(super) fn usage(
    value: &Value,
    modern: bool,
    timestamp: i64,
    path: &Path,
) -> Option<RawUsageEvent> {
    let (input_key, output_key, cache_key) = if modern {
        ("inputTokens", "outputTokens", "cachedInputTokens")
    } else {
        ("session_prompt_tokens", "session_completion_tokens", "session_cached_tokens")
    };
    let input = usage_json_i64(value.get(input_key)).filter(|n| *n >= 0)?;
    let output = usage_json_i64(value.get(output_key)).filter(|n| *n >= 0)?;
    let cache = match value.get(cache_key) {
        None | Some(Value::Null) => 0,
        Some(v) => usage_json_i64(Some(v)).filter(|n| *n >= 0)?,
    };
    let total = input.checked_add(output)?;
    if cache > input || total == 0 {
        return None;
    }
    let mut event =
        RawUsageEvent::observed("session-total".into(), 0, timestamp, USAGE_PARSER_VERSION);
    event.input_tokens = input - cache;
    event.output_tokens = output;
    event.cache_read_tokens = cache;
    event.source_path = path.to_str().map(str::to_string);
    event.raw_usage_json = Some(value.to_string());
    Some(event)
}
