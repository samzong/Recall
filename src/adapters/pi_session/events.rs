use super::*;
use crate::adapters::events::{EventContext, tool_call_event, tool_result_event};
use crate::types::{CommandEvidenceStatus, EvidenceVisibility, FileEvidence, FileOperation};

#[allow(clippy::too_many_arguments)]
pub(in crate::adapters) fn extract_events(
    entry: &Value,
    message: &Value,
    line_index: usize,
    timestamp: i64,
    (source_path, message_seq): (&str, Option<u32>),
    cwd: Option<&str>,
    format: Format,
    events: &mut Vec<RawSessionEvent>,
) {
    let context = |event_seq, part_index| EventContext {
        event_seq,
        timestamp: Some(timestamp),
        source_path: Some(source_path.to_string()),
        source_event_id: Some(format!(
            "{}:line:{line_index}:part:{part_index}",
            non_empty_str(entry.get("id")).unwrap_or("message")
        )),
        message_seq,
        parser_version: format.event_parser_version(),
    };
    match message.get("role").and_then(Value::as_str) {
        Some("assistant") => {
            let Some(parts) = message.get("content").and_then(Value::as_array) else {
                return;
            };
            for (part_index, part) in parts.iter().enumerate() {
                if !matches!(
                    part.get("type").and_then(Value::as_str),
                    Some("toolCall" | "tool_call" | "function_call")
                ) {
                    continue;
                }
                let Some(name) = non_empty_str(part.get("name")) else {
                    continue;
                };
                let raw_args = part.get("arguments").or_else(|| part.get("input"));
                let decoded = raw_args
                    .and_then(Value::as_str)
                    .and_then(|text| serde_json::from_str::<Value>(text).ok());
                let args = decoded.as_ref().or(raw_args);
                let mut event = tool_call_event(
                    context(events.len() as u32, part_index),
                    name.to_string(),
                    args,
                );
                event.kind = "tool_call".to_string();
                event.target = None;
                let operation = match (name, format) {
                    ("read", Format::Gjc) => None,
                    ("read", _) => Some(FileOperation::Read),
                    (
                        "edit" | "write",
                        Format::Pi
                        | Format::PrimeAgent
                        | Format::Gjc
                        | Format::Kimchi
                        | Format::Senpi,
                    ) => Some(FileOperation::Write),
                    _ => None,
                };
                if let Some(operation) = operation
                    && let Some(path) = args.and_then(|args| non_empty_str(args.get("path")))
                {
                    event.kind =
                        if operation == FileOperation::Read { "file_read" } else { "file_write" }
                            .to_string();
                    event.target = Some(path.to_string());
                    event.files.push(FileEvidence::call(
                        path.to_string(),
                        operation,
                        cwd.map(str::to_string),
                    ));
                } else if name == "edit" && format == Format::Gjc {
                    if let Some(patch) = args.and_then(|args| non_empty_str(args.get("input"))) {
                        event.files = crate::adapters::events::patch_file_evidence(patch);
                        for file in &mut event.files {
                            file.cwd = cwd.map(str::to_string);
                        }
                        if !event.files.is_empty() {
                            event.kind = "file_write".to_string();
                            event.target = event.files.first().map(|file| file.path.clone());
                        }
                    }
                } else if name == "bash" {
                    event.kind = "command".to_string();
                    event.target = args
                        .and_then(|args| non_empty_str(args.get("command")))
                        .map(str::to_string);
                    if let Some(command) = event.target.as_deref() {
                        let shell_cwd = match format {
                            Format::Pi | Format::PrimeAgent | Format::Kimchi | Format::Senpi => cwd,
                            Format::Gjc => args
                                .and_then(|args| non_empty_str(args.get("cwd")))
                                .filter(|path| Path::new(path).is_absolute())
                                .or(cwd),
                            Format::Omp => args
                                .and_then(|args| args.get("cwd"))
                                .and_then(Value::as_str)
                                .filter(|cwd| Path::new(cwd).is_absolute()),
                        };
                        let (files, status) =
                            crate::adapters::events::shell_file_evidence(command, shell_cwd);
                        event.files = files;
                        event.command_evidence_status = Some(status);
                    }
                } else if name == "grep" {
                    event.kind = "search".to_string();
                    event.target = args
                        .and_then(|args| non_empty_str(args.get("pattern")))
                        .map(str::to_string);
                }
                event.tool_call_id = non_empty_str(part.get("id")).map(str::to_string);
                event.attrs_json = Some(entry.to_string());
                events.push(event);
            }
        }
        Some("toolResult" | "bashExecution") => {
            let bash = message.get("role").and_then(Value::as_str) == Some("bashExecution");
            let mut event = tool_result_event(
                context(events.len() as u32, 0),
                if bash {
                    Some("bash".to_string())
                } else {
                    non_empty_str(message.get("toolName")).map(str::to_string)
                },
                Some(if bash {
                    extract_bash_execution_content(message)
                } else {
                    extract_content(message.get("content"))
                }),
            );
            if bash {
                event.target = non_empty_str(message.get("command")).map(str::to_string);
                if let Some(command) = event.target.as_deref() {
                    let (files, status) = crate::adapters::events::shell_file_evidence(
                        command,
                        (format != Format::Omp).then_some(cwd).flatten(),
                    );
                    event.files = files;
                    event.command_evidence_status = Some(status);
                }
                event.status = if message.get("cancelled").and_then(Value::as_bool) == Some(true) {
                    Some("cancelled".to_string())
                } else {
                    json_i64(message.get("exitCode"))
                        .map(|code| if code == 0 { "success" } else { "error" }.to_string())
                };
                if message.get("excludeFromContext").and_then(Value::as_bool) == Some(true) {
                    event.visibility = Some(EvidenceVisibility::Hidden);
                    event.message_seq = None;
                }
            } else {
                event.tool_call_id = non_empty_str(message.get("toolCallId")).map(str::to_string);
                event.status = message
                    .get("isError")
                    .and_then(Value::as_bool)
                    .map(|is_error| if is_error { "error" } else { "success" }.to_string());
            }
            if format == Format::Gjc
                && event.name.as_deref() == Some("read")
                && let Some(source) = message.pointer("/details/meta/source")
                && source.get("type").and_then(Value::as_str) == Some("path")
                && let Some(path) = non_empty_str(source.get("value"))
            {
                event.target = Some(path.to_string());
                event.files.push(FileEvidence::call(
                    path.to_string(),
                    FileOperation::Read,
                    cwd.map(str::to_string),
                ));
            }
            event.attrs_json = Some(entry.to_string());
            events.push(event);
            if format == Format::Senpi
                && message.get("toolName").and_then(Value::as_str) == Some("eval")
                && let Some(calls) = message.pointer("/details/toolCalls").and_then(Value::as_array)
            {
                for (index, call) in calls.iter().enumerate() {
                    if call.get("name").and_then(Value::as_str) != Some("bash") {
                        continue;
                    }
                    let Some(command) = call.pointer("/args/command").and_then(Value::as_str)
                    else {
                        continue;
                    };
                    let mut event = tool_call_event(
                        context(events.len() as u32, index + 1),
                        "bash".to_string(),
                        call.get("args"),
                    );
                    event.kind = "command".to_string();
                    event.target = Some(command.to_string());
                    let (files, status) =
                        if call.get("argsTruncated").and_then(Value::as_bool) == Some(true) {
                            (Vec::new(), CommandEvidenceStatus::Unsupported)
                        } else {
                            crate::adapters::events::shell_file_evidence(command, cwd)
                        };
                    event.files = files;
                    event.command_evidence_status = Some(status);
                    event.tool_call_id = non_empty_str(call.get("callId")).map(str::to_string);
                    event.status = call
                        .get("ok")
                        .and_then(Value::as_bool)
                        .map(|ok| if ok { "success" } else { "error" }.to_string());
                    event.attrs_json = Some(entry.to_string());
                    events.push(event);
                }
            }
        }
        _ => {}
    }
}
