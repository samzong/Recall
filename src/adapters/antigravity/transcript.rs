use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::Path;

use serde_json::Value;

use super::subagent::{
    collect_send_message_reports, extract_antigravity_system_body, parse_antigravity_system_message,
};
use super::{EVENT_PARSER_VERSION, METADATA_PARSER_VERSION};
use crate::adapters::events::{
    EventContext, shell_file_evidence, tool_call_event, tool_result_event,
};
use crate::adapters::{RawMessage, RawSession};
use crate::types::{FileEvidence, FileOperation, ParentLink, ParentRelation, Role, ThreadRole};

type ExpectedToolOutputs = HashMap<i64, Vec<(usize, String, String)>>;

pub(super) fn parse_antigravity_transcript(
    path: &Path,
    fallback_id: &str,
    cwd: Option<&str>,
    include_events: bool,
    adapter_id: &str,
) -> anyhow::Result<Option<RawSession>> {
    let file = fs::File::open(path)?;
    let reader = BufReader::new(file);
    parse_antigravity_transcript_reader(
        reader,
        fallback_id,
        path.to_str(),
        cwd,
        include_events,
        adapter_id,
    )
}

pub(super) fn parse_antigravity_transcript_reader<R: BufRead>(
    reader: R,
    fallback_id: &str,
    source_path: Option<&str>,
    cwd: Option<&str>,
    include_events: bool,
    adapter_id: &str,
) -> anyhow::Result<Option<RawSession>> {
    let mut messages = Vec::new();
    let mut events = Vec::new();
    let mut subagent_parent_id: Option<String> = None;
    let mut saw_user_input = false;
    let mut expected_outputs: ExpectedToolOutputs = HashMap::new();
    let mut pending_calls: Vec<(String, String)> = Vec::new();
    let mut answered_calls: HashSet<String> = HashSet::new();

    for (line_index, line) in reader.lines().enumerate() {
        let line = line?;
        let line = line.trim();
        if line.is_empty() {
            continue;
        }

        let v: Value = match serde_json::from_str(line) {
            Ok(v) => v,
            Err(_) => continue,
        };
        let source = v.get("source").and_then(|source| source.as_str()).unwrap_or("");
        let event_type = v.get("type").and_then(|event_type| event_type.as_str()).unwrap_or("");
        let timestamp = parse_created_at(&v);

        if include_events {
            let context = |event_seq, part_index| EventContext {
                event_seq,
                timestamp,
                source_path: source_path.map(str::to_string),
                source_event_id: Some(format!("line:{line_index}:part:{part_index}")),
                message_seq: messages
                    .len()
                    .checked_sub(1)
                    .and_then(|index| u32::try_from(index).ok()),
                parser_version: EVENT_PARSER_VERSION,
            };
            if event_type == "USER_INPUT" {
                pending_calls.clear();
            } else if source == "MODEL" && event_type == "PLANNER_RESPONSE" {
                let mut current_calls = Vec::new();
                for (index, call) in
                    v.get("tool_calls").and_then(Value::as_array).into_iter().flatten().enumerate()
                {
                    let Some(name) = call
                        .get("name")
                        .and_then(Value::as_str)
                        .filter(|name| !name.trim().is_empty())
                    else {
                        continue;
                    };
                    let args = call.get("args");
                    let call_id = format!("line:{line_index}:part:{index}");
                    let mut event = tool_call_event(
                        context(crate::adapters::sequence(events.len()), index),
                        name.to_string(),
                        args,
                    );
                    event.kind = "tool_call".to_string();
                    event.target = None;
                    event.tool_call_id = Some(call_id.clone());
                    let file = match name {
                        "replace_file_content" => Some(("TargetFile", FileOperation::Write)),
                        "view_file" => Some(("AbsolutePath", FileOperation::Read)),
                        _ => None,
                    };
                    if let Some((field, operation)) = file {
                        if let Some(path) = args
                            .and_then(|args| args.get(field))
                            .and_then(Value::as_str)
                            .filter(|path| !path.trim().is_empty())
                        {
                            event.kind = if operation == FileOperation::Read {
                                "file_read"
                            } else {
                                "file_write"
                            }
                            .to_string();
                            event.target = Some(path.to_string());
                            event.files.push(FileEvidence::call(
                                path.to_string(),
                                operation,
                                cwd.map(str::to_string),
                            ));
                        }
                    } else if name == "run_command" {
                        event.kind = "command".to_string();
                        event.target = args
                            .and_then(|args| args.get("CommandLine"))
                            .and_then(Value::as_str)
                            .filter(|command| !command.trim().is_empty())
                            .map(str::to_string);
                        if let Some(command) = event.target.as_deref() {
                            let command_cwd = args
                                .and_then(|args| args.get("Cwd"))
                                .and_then(Value::as_str)
                                .filter(|cwd| !cwd.trim().is_empty());
                            let (files, status) = shell_file_evidence(command, command_cwd);
                            event.files = files;
                            event.command_evidence_status = Some(status);
                        }
                    }
                    event.attrs_json = Some(v.to_string());
                    events.push(event);
                    current_calls.push((call_id, name.to_string()));
                }
                if current_calls.is_empty() {
                    pending_calls.clear();
                } else {
                    if let Some(step_index) = v.get("step_index").and_then(Value::as_i64) {
                        for (idx, (call_id, tool_name)) in current_calls.iter().enumerate() {
                            if let Some(expected_step) = i64::try_from(idx + 1)
                                .ok()
                                .and_then(|offset| step_index.checked_add(offset))
                            {
                                expected_outputs.entry(expected_step).or_default().push((
                                    line_index,
                                    call_id.clone(),
                                    tool_name.clone(),
                                ));
                            }
                        }
                    }
                    pending_calls = current_calls;
                }
            } else if event_type == "GENERIC"
                || (source == "MODEL" && event_type != "PLANNER_RESPONSE")
            {
                let paired = pair_antigravity_tool_output(
                    &v,
                    line_index,
                    &expected_outputs,
                    &pending_calls,
                    &mut answered_calls,
                );
                let summary = antigravity_output_summary(&v);
                let status = antigravity_output_status(&v);
                if let Some((call_id, tool_name)) = paired {
                    let mut event = tool_result_event(
                        context(crate::adapters::sequence(events.len()), 0),
                        Some(tool_name),
                        summary,
                    );
                    event.tool_call_id = Some(call_id);
                    event.status = status;
                    event.attrs_json = Some(v.to_string());
                    events.push(event);
                } else if source == "MODEL" && event_type == "GENERIC" {
                    let mut event = tool_result_event(
                        context(crate::adapters::sequence(events.len()), 0),
                        Some(event_type.to_string()),
                        summary,
                    );
                    event.kind = "native_record".to_string();
                    event.actor = "assistant".to_string();
                    event.status = status;
                    event.attrs_json = Some(v.to_string());
                    events.push(event);
                }
            }
        }
        if event_type == "USER_INPUT" {
            saw_user_input = true;
        }
        let system_message = if source == "SYSTEM" && event_type == "SYSTEM_MESSAGE" {
            v.get("content").and_then(Value::as_str).and_then(parse_antigravity_system_message)
        } else {
            None
        };
        if let Some((sender, _)) = system_message
            && subagent_parent_id.is_none()
            && !saw_user_input
            && sender != fallback_id
            && uuid::Uuid::try_parse(sender).is_ok()
        {
            subagent_parent_id = Some(sender.to_string());
        }
        if v.get("status").and_then(Value::as_str) != Some("DONE") {
            continue;
        }
        match (source, event_type) {
            (_, "USER_INPUT") => {
                let content =
                    v.get("content").and_then(|content| content.as_str()).unwrap_or("").trim();
                let content = extract_user_request(content);
                if !content.is_empty() {
                    messages.push(RawMessage {
                        role: Role::User,
                        content,
                        timestamp,
                        ..Default::default()
                    });
                }
            }
            ("SYSTEM", "SYSTEM_MESSAGE") => {
                if let Some((sender, body)) = system_message
                    && subagent_parent_id.as_deref() == Some(sender)
                {
                    let content = extract_antigravity_system_body(body);
                    if !content.is_empty() {
                        messages.push(RawMessage {
                            role: Role::User,
                            content,
                            timestamp,
                            ..Default::default()
                        });
                    }
                }
            }
            ("MODEL", "PLANNER_RESPONSE") => {
                let content =
                    v.get("content").and_then(|content| content.as_str()).unwrap_or("").trim();
                if !content.is_empty() {
                    messages.push(RawMessage {
                        role: Role::Assistant,
                        content: content.to_string(),
                        timestamp,
                        ..Default::default()
                    });
                }
                if let Some(parent_id) = subagent_parent_id.as_deref() {
                    collect_send_message_reports(&v, parent_id, content, timestamp, &mut messages);
                }
            }
            _ => {}
        }
    }

    if messages.is_empty() && events.is_empty() {
        return Ok(None);
    }

    let started_at = crate::adapters::first_timestamp(None, &messages, &[], &events).unwrap_or(0);
    let (thread_role, parent_links) = match subagent_parent_id {
        Some(parent_id) => (
            Some(ThreadRole::Subagent),
            vec![ParentLink {
                relation: ParentRelation::Spawn,
                source: adapter_id.to_string(),
                source_id: parent_id,
                parent_action_id: None,
            }],
        ),
        None => (Some(ThreadRole::Primary), Vec::new()),
    };

    let mut session = RawSession::search_only(
        fallback_id.to_string(),
        None,
        started_at,
        messages.last().and_then(|message| message.timestamp),
        None,
        messages,
    );
    session.thread_role = thread_role;
    session.parent_links = parent_links;
    session.metadata_parser_version = Some(METADATA_PARSER_VERSION);
    session.refresh_session_on_metadata_backfill = true;
    if include_events {
        session = session.with_events(events, EVENT_PARSER_VERSION);
    }
    Ok(Some(session))
}

pub(super) fn extract_user_request(content: &str) -> String {
    let Some(start) = content.find("<USER_REQUEST>") else {
        return content.trim().to_string();
    };
    let request_start = start + "<USER_REQUEST>".len();
    let Some(end) = content[request_start..].find("</USER_REQUEST>") else {
        return content.trim().to_string();
    };
    content[request_start..request_start + end].trim().to_string()
}

fn pair_antigravity_tool_output(
    v: &Value,
    line_index: usize,
    expected_outputs: &ExpectedToolOutputs,
    pending_calls: &[(String, String)],
    answered_calls: &mut HashSet<String>,
) -> Option<(String, String)> {
    let mut best: Option<(usize, (&str, &str))> = None;
    if let Some(step_index) = v.get("step_index").and_then(Value::as_i64)
        && let Some(candidates) = expected_outputs.get(&step_index)
    {
        for (resp_line, call_id, tool_name) in candidates {
            if answered_calls.contains(call_id) {
                continue;
            }
            let gap = line_index.abs_diff(*resp_line);
            if best.is_none_or(|(best_gap, _)| gap < best_gap) {
                best = Some((gap, (call_id.as_str(), tool_name.as_str())));
            }
        }
    }
    let matched = best
        .map(|(_, (call_id, tool_name))| (call_id.to_string(), tool_name.to_string()))
        .or_else(|| pending_calls.iter().find(|(id, _)| !answered_calls.contains(id)).cloned())?;
    answered_calls.insert(matched.0.clone());
    Some(matched)
}

fn antigravity_has_error_value(v: &Value) -> bool {
    match v.get("error") {
        Some(Value::String(text)) => !text.trim().is_empty(),
        Some(Value::Bool(flag)) => *flag,
        Some(Value::Null) | None => false,
        Some(_) => true,
    }
}

fn antigravity_output_summary(v: &Value) -> Option<String> {
    v.get("error")
        .and_then(Value::as_str)
        .filter(|text| !text.trim().is_empty())
        .or_else(|| v.get("content").and_then(Value::as_str))
        .map(str::to_string)
}

fn antigravity_output_status(v: &Value) -> Option<String> {
    let has_error = antigravity_has_error_value(v);
    let exit_code = v.get("exit_code").and_then(Value::as_i64);
    match v.get("status").and_then(Value::as_str) {
        Some("ERROR" | "INVALID") => Some("error".to_string()),
        Some("CANCELED" | "CANCELLED") => Some("cancelled".to_string()),
        Some("RUNNING") => Some("in_progress".to_string()),
        Some("DONE") => {
            if has_error || exit_code.is_some_and(|code| code != 0) {
                Some("error".to_string())
            } else {
                Some("success".to_string())
            }
        }
        _ => {
            if has_error || exit_code.is_some_and(|code| code != 0) {
                Some("error".to_string())
            } else if exit_code == Some(0) {
                Some("success".to_string())
            } else {
                None
            }
        }
    }
}

fn parse_created_at(v: &Value) -> Option<i64> {
    crate::adapters::json_util::rfc3339_ms(v.get("created_at"))
}
