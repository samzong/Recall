use std::collections::HashSet;

use serde_json::Value;

use crate::adapters::RawMessage;
use crate::adapters::events::{
    EventContext, patch_file_evidence, shell_file_evidence, tool_call_event, tool_result_event,
};
use crate::adapters::json_util::json_i64;
use crate::adapters::paths::file_uri_to_path;
use crate::types::{
    CommandEvidenceStatus, EvidenceVisibility, FileEvidence, FileEvidenceKind, FileOperation,
    RawSessionEvent, RawUsageEvent, Role,
};

use super::EVENT_PARSER_VERSION;
use super::usage::extract_request_usage;

pub(super) struct ParsedChat {
    pub(super) messages: Vec<RawMessage>,
    pub(super) events: Vec<RawSessionEvent>,
    pub(super) usage_events: Vec<RawUsageEvent>,
    pub(super) custom_title: Option<String>,
    pub(super) started_at: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ChatProvider {
    Copilot,
    Other,
    Unknown,
}

pub(super) fn classify_chat_provider(session: &Value) -> ChatProvider {
    let responder = session
        .get("responderUsername")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|name| !name.is_empty());
    if responder.is_some_and(|name| name.eq_ignore_ascii_case("github copilot")) {
        return ChatProvider::Copilot;
    }
    let mut saw_other = responder.is_some();
    for id in session
        .get("requests")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|request| {
            request
                .pointer("/agent/extensionId/value")
                .or_else(|| request.pointer("/agent/extensionId"))
                .and_then(Value::as_str)
        })
        .map(str::trim)
        .filter(|id| !id.is_empty())
    {
        if id.to_ascii_lowercase().starts_with("github.copilot") {
            return ChatProvider::Copilot;
        }
        saw_other = true;
    }
    if saw_other { ChatProvider::Other } else { ChatProvider::Unknown }
}

pub(super) fn messages_from_doc(
    doc: &Value,
    mtime_ms: i64,
    source_path: Option<&str>,
) -> ParsedChat {
    let custom_title = doc
        .get("customTitle")
        .and_then(|value| value.as_str())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    let started_at = json_i64(doc.get("creationDate"));
    let mut messages = Vec::new();
    let mut events = Vec::new();
    let mut usage_events = Vec::new();
    let mut seen_usage_keys = HashSet::new();
    let Some(requests) = doc.get("requests").and_then(|value| value.as_array()) else {
        return ParsedChat { messages, events, usage_events, custom_title, started_at };
    };
    for (request_index, request) in requests.iter().enumerate() {
        let hidden = request.get("hiddenFromTranscript").and_then(Value::as_bool) == Some(true)
            || request.get("isHidden").and_then(Value::as_bool) == Some(true);
        let timestamp = json_i64(request.get("timestamp"))
            .or_else(|| json_i64(request.get("responseTimestamp")));
        let text = request_text(request.get("message"));
        if !hidden && !text.is_empty() {
            messages.push(RawMessage {
                role: Role::User,
                content: text,
                timestamp,
                ..Default::default()
            });
        }
        for (response_index, part) in
            request.get("response").and_then(Value::as_array).into_iter().flatten().enumerate()
        {
            let context = || EventContext {
                event_seq: crate::adapters::sequence(events.len()),
                timestamp,
                source_path: source_path.map(str::to_string),
                source_event_id: request
                    .get("requestId")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                message_seq: messages.len().checked_sub(1).map(crate::adapters::sequence),
                parser_version: EVENT_PARSER_VERSION,
            };
            let mut extracted = Vec::new();
            match part.get("kind").and_then(Value::as_str) {
                Some("toolInvocationSerialized") => {
                    let name = part.get("toolId").and_then(Value::as_str).unwrap_or("");
                    let data = part.get("toolSpecificData");
                    let input = data
                        .filter(|data| data.get("kind").and_then(Value::as_str) == Some("input"))
                        .and_then(|data| data.get("rawInput"));
                    let parsed_input = input
                        .and_then(Value::as_str)
                        .and_then(|input| serde_json::from_str::<Value>(input).ok());
                    let input = parsed_input.as_ref().or(input);
                    let mut call = tool_call_event(context(), name.to_string(), input.or(data));
                    call.kind = "tool_call".to_string();
                    call.target = None;
                    call.tool_call_id =
                        part.get("toolCallId").and_then(Value::as_str).map(str::to_string);
                    call.files = copilot_tool_files(name, input);
                    let confirmation = part.get("isConfirmed");
                    call.status = if confirmation.and_then(Value::as_bool) == Some(false)
                        || confirmation.and_then(|value| value.get("type")).and_then(Value::as_u64)
                            == Some(0)
                    {
                        Some("denied".to_string())
                    } else if confirmation
                        .and_then(|value| value.get("type"))
                        .and_then(Value::as_u64)
                        == Some(5)
                    {
                        Some("skipped".to_string())
                    } else {
                        None
                    };
                    let terminal = data.filter(|data| {
                        data.get("kind").and_then(Value::as_str) == Some("terminal")
                    });
                    if terminal.is_some() || name == "run_in_terminal" {
                        call.kind = "command".to_string();
                        let command = terminal
                            .and_then(|data| {
                                ["userEdited", "toolEdited", "original"]
                                    .into_iter()
                                    .find_map(|key| {
                                        data.get("commandLine")
                                            .and_then(|line| line.get(key))
                                            .and_then(Value::as_str)
                                    })
                                    .or_else(|| data.get("command").and_then(Value::as_str))
                            })
                            .or_else(|| {
                                input.and_then(|input| input.get("command")).and_then(Value::as_str)
                            });
                        let raw_cwd = terminal.and_then(|data| data.get("cwd"));
                        let cwd = raw_cwd
                            .and_then(copilot_file_uri)
                            .filter(|cwd| crate::utils::recorded_absolute(cwd));
                        let (files, mut status) = command
                            .map_or((Vec::new(), CommandEvidenceStatus::Unsupported), |command| {
                                shell_file_evidence(command, cwd.as_deref())
                            });
                        if raw_cwd.is_some()
                            && cwd.is_none()
                            && status != CommandEvidenceStatus::LimitExceeded
                        {
                            status = CommandEvidenceStatus::Unsupported;
                        }
                        call.files = files;
                        call.command_evidence_status = Some(status);
                    }
                    let result = part.get("resultDetails").filter(|result| !result.is_null());
                    let terminal_output =
                        terminal.and_then(|data| data.get("terminalCommandOutput"));
                    let exit_code = terminal
                        .and_then(|data| data.pointer("/terminalCommandState/exitCode"))
                        .and_then(Value::as_i64);
                    let call_id = call.tool_call_id.clone();
                    extracted.push(call);
                    if result.is_some() || terminal_output.is_some() || exit_code.is_some() {
                        let mut outcome = tool_result_event(
                            context(),
                            Some(name.to_string()),
                            result.or(terminal_output).map(Value::to_string),
                        );
                        outcome.tool_call_id = call_id;
                        outcome.status = result
                            .and_then(|result| result.get("isError"))
                            .and_then(Value::as_bool)
                            .map(|error| if error { "error" } else { "success" }.to_string())
                            .or_else(|| {
                                exit_code.map(|code| {
                                    if code == 0 { "success" } else { "error" }.to_string()
                                })
                            });
                        extracted.push(outcome);
                    }
                }
                Some("textEditGroup") => {
                    let mut event =
                        tool_call_event(context(), "textEditGroup".to_string(), Some(part));
                    event.kind = "file_write".to_string();
                    event.target = None;
                    if let Some(path) = part.get("uri").and_then(copilot_file_uri) {
                        event.files.push(FileEvidence {
                            path,
                            operation: FileOperation::Write,
                            kind: FileEvidenceKind::Observation,
                            cwd: None,
                            target: None,
                        });
                    }
                    extracted.push(event);
                }
                _ => {}
            }
            for mut event in extracted {
                event.event_seq = crate::adapters::sequence(events.len());
                event.visibility = Some(
                    if hidden
                        || part.get("presentation").and_then(Value::as_str) == Some("hidden")
                        || (part.get("presentation").and_then(Value::as_str)
                            == Some("hiddenAfterComplete")
                            && part.get("isComplete").and_then(Value::as_bool) == Some(true))
                    {
                        EvidenceVisibility::Hidden
                    } else {
                        EvidenceVisibility::Visible
                    },
                );
                if event.visibility == Some(EvidenceVisibility::Hidden) {
                    event.message_seq = None;
                }
                event.attrs_json = Some(
                    serde_json::json!({
                        "requestId": request.get("requestId"),
                        "request_index": request_index,
                        "response_index": response_index,
                        "hiddenFromTranscript": request.get("hiddenFromTranscript"),
                        "isHidden": request.get("isHidden"),
                        "part": part
                    })
                    .to_string(),
                );
                events.push(event);
            }
        }
        let assistant = response_text(request.get("response"));
        let mut assistant_seq = None;
        if !hidden && !assistant.is_empty() {
            assistant_seq = u32::try_from(messages.len()).ok();
            messages.push(RawMessage {
                role: Role::Assistant,
                content: assistant,
                timestamp,
                ..Default::default()
            });
        }
        let usage_message_seq = if hidden {
            None
        } else {
            assistant_seq
                .or_else(|| messages.len().checked_sub(1).and_then(|s| u32::try_from(s).ok()))
        };
        if let Some(usage) = extract_request_usage(
            request_index,
            request,
            started_at,
            mtime_ms,
            usage_message_seq,
            source_path,
            &mut seen_usage_keys,
        ) {
            usage_events.push(usage);
        }
    }
    ParsedChat { messages, events, usage_events, custom_title, started_at }
}

fn copilot_tool_files(name: &str, input: Option<&Value>) -> Vec<FileEvidence> {
    let Some(input) = input else {
        return Vec::new();
    };
    if name == "copilot_applyPatch" {
        return input.get("input").and_then(Value::as_str).map_or_default(patch_file_evidence);
    }
    let (paths, operation) = match name {
        "copilot_readFile" => (vec![input.get("filePath")], FileOperation::Read),
        "copilot_createFile" | "copilot_insertEdit" | "copilot_replaceString" => {
            (vec![input.get("filePath")], FileOperation::Write)
        }
        "copilot_multiReplaceString" => (
            input
                .get("replacements")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .map(|replacement| replacement.get("filePath"))
                .collect(),
            FileOperation::Write,
        ),
        _ => return Vec::new(),
    };
    paths
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter(|path| !path.trim().is_empty())
        .map(|path| FileEvidence::call(path.to_string(), operation.clone(), None))
        .collect()
}

fn copilot_file_uri(value: &Value) -> Option<String> {
    if let Some(uri) = value.as_str() {
        return file_uri_to_path(uri);
    }
    if value.get("scheme").and_then(Value::as_str) != Some("file") {
        return None;
    }
    let path = value.get("path").and_then(Value::as_str).filter(|path| !path.trim().is_empty())?;
    let authority = value.get("authority").and_then(Value::as_str).unwrap_or("");
    if authority.is_empty() { Some(path.to_string()) } else { Some(format!("//{authority}{path}")) }
}

fn request_text(message: Option<&Value>) -> String {
    let Some(message) = message else {
        return String::new();
    };
    if let Some(text) = message.as_str().map(str::trim).filter(|text| !text.is_empty()) {
        return text.to_string();
    }
    if let Some(text) =
        message.get("text").and_then(Value::as_str).map(str::trim).filter(|text| !text.is_empty())
    {
        return text.to_string();
    }
    let Some(parts) = message.get("parts").and_then(Value::as_array) else {
        return String::new();
    };
    parts
        .iter()
        .filter_map(|part| part.get("text").and_then(Value::as_str))
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .collect::<Vec<_>>()
        .join("")
}

fn response_text(response: Option<&Value>) -> String {
    let Some(items) = response.and_then(|value| value.as_array()) else {
        return String::new();
    };
    let mut parts = Vec::new();
    for item in items {
        let Some(object) = item.as_object() else {
            continue;
        };
        match object.get("kind").and_then(|value| value.as_str()) {
            None | Some("markdownContent") => {
                if let Some(text) = object
                    .get("value")
                    .and_then(|value| value.as_str())
                    .map(str::trim)
                    .filter(|text| !text.is_empty())
                {
                    parts.push(text.to_string());
                }
            }
            _ => {}
        }
    }
    parts.join("\n")
}
