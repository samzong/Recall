use super::*;
use crate::adapters::events::{
    EventContext, patch_file_evidence, shell_file_evidence, tool_call_event, tool_result_event,
};
use crate::types::{CommandEvidenceStatus, EvidenceVisibility, FileEvidence, FileOperation};

pub(in crate::adapters) fn extract_events(
    entry: &Value,
    line_index: usize,
    timestamp: i64,
    (source_path, message_seq): (&str, Option<u32>),
    cwd: Option<&str>,
    format: Format,
    events: &mut Vec<RawSessionEvent>,
) {
    let message = &entry["message"];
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
    let start = events.len();
    match message["role"].as_str() {
        Some("assistant") => {
            let Some(parts) = message["content"].as_array() else { return };
            for (index, part) in parts.iter().enumerate() {
                if matches!(part["type"].as_str(), Some("toolCall" | "tool_call" | "function_call"))
                    && let Some(name) = non_empty_str(part.get("name"))
                {
                    let ctx = context(crate::adapters::sequence(events.len()), index);
                    events.push(assistant_call(ctx, part, name, cwd, format));
                }
            }
        }
        Some("toolResult" | "bashExecution") => {
            events.push(result_event(
                context(crate::adapters::sequence(start), 0),
                message,
                cwd,
                format,
            ));
            if format == Format::Senpi
                && message["toolName"] == "eval"
                && let Some(calls) = message.pointer("/details/toolCalls").and_then(Value::as_array)
            {
                for (index, call) in calls.iter().enumerate() {
                    if call["name"] == "bash"
                        && let Some(command) = call["args"]["command"].as_str()
                    {
                        let ctx = context(crate::adapters::sequence(events.len()), index + 1);
                        let mut event = tool_call_event(ctx, "bash".into(), call.get("args"));
                        event.kind = "command".into();
                        shell(&mut event, command, cwd, call["argsTruncated"] == true);
                        event.tool_call_id = non_empty_str(call.get("callId")).map(String::from);
                        event.status = call["ok"].as_bool().map(status);
                        events.push(event);
                    }
                }
            }
        }
        _ => {}
    }
    for event in &mut events[start..] {
        event.attrs_json = Some(entry.to_string());
    }
}

fn assistant_call(
    ctx: EventContext,
    part: &Value,
    name: &str,
    cwd: Option<&str>,
    format: Format,
) -> RawSessionEvent {
    let raw = part.get("arguments").or_else(|| part.get("input"));
    let decoded = raw.and_then(Value::as_str).and_then(|s| serde_json::from_str::<Value>(s).ok());
    let args = decoded.as_ref().or(raw);
    let arg = |key: &str| non_empty_str(args?.get(key));
    let mut event = tool_call_event(ctx, name.into(), args);
    event.tool_call_id = non_empty_str(part.get("id")).map(String::from);
    event.target = None;
    let kind = match (name, arg("path")) {
        ("read", Some(path)) if format != Format::Gjc => {
            file(&mut event, path, FileOperation::Read, cwd);
            "file_read"
        }
        ("read_file", Some(path)) if format == Format::StepCode => {
            file(&mut event, path, FileOperation::Read, cwd);
            "file_read"
        }
        ("write" | "edit", Some(path)) if format != Format::Omp => {
            file(&mut event, path, FileOperation::Write, cwd);
            "file_write"
        }
        ("write_file" | "edit_file", Some(path)) if format == Format::StepCode => {
            file(&mut event, path, FileOperation::Write, cwd);
            "file_write"
        }
        ("edit", _) if format == Format::Gjc => {
            event.files = arg("input").map_or_default(patch_file_evidence);
            for file in &mut event.files {
                file.cwd = cwd.map(String::from);
            }
            event.target = event.files.first().map(|file| file.path.clone());
            if event.target.is_some() { "file_write" } else { "tool_call" }
        }
        ("apply_patch", _) if format == Format::StepCode => {
            event.files = arg("input").map_or_default(patch_file_evidence);
            for file in &mut event.files {
                file.cwd = cwd.map(String::from);
            }
            event.target = event.files.first().map(|file| file.path.clone());
            if event.target.is_some() { "file_write" } else { "tool_call" }
        }
        ("bash", _) => {
            if let Some(command) = arg("command") {
                let absolute = |path: &&str| crate::utils::recorded_absolute(path);
                let dir = match format {
                    Format::Gjc | Format::StepCode => arg("cwd").filter(absolute).or(cwd),
                    Format::Omp => arg("cwd").filter(absolute),
                    _ => cwd,
                };
                shell(&mut event, command, dir, false);
            }
            "command"
        }
        ("run_command", _) if format == Format::StepCode => {
            if let Some(command) = arg("command") {
                let absolute = |path: &&str| crate::utils::recorded_absolute(path);
                let dir = arg("cwd").filter(absolute).or(cwd);
                shell(&mut event, command, dir, false);
            }
            "command"
        }
        ("grep", _) => {
            event.target = arg("pattern").map(String::from);
            "search"
        }
        ("search_files", _) if format == Format::StepCode => {
            event.target = arg("pattern").map(String::from);
            "search"
        }
        _ => "tool_call",
    };
    event.kind = kind.into();
    event
}

fn result_event(
    ctx: EventContext,
    message: &Value,
    cwd: Option<&str>,
    format: Format,
) -> RawSessionEvent {
    if message["role"] == "bashExecution" {
        let output = extract_bash_execution_content(message);
        let mut event = tool_result_event(ctx, Some("bash".into()), Some(output));
        if let Some(command) = non_empty_str(message.get("command")) {
            shell(&mut event, command, if format == Format::Omp { None } else { cwd }, false);
        }
        event.status = if message["cancelled"] == true {
            Some("cancelled".into())
        } else {
            json_i64(message.get("exitCode")).map(|code| status(code == 0))
        };
        if message["excludeFromContext"] == true {
            event.visibility = Some(EvidenceVisibility::Hidden);
            event.message_seq = None;
        }
        return event;
    }
    let name = non_empty_str(message.get("toolName")).map(String::from);
    let mut event = tool_result_event(ctx, name, Some(extract_content(message.get("content"))));
    event.tool_call_id = non_empty_str(message.get("toolCallId")).map(String::from);
    event.status = message["isError"].as_bool().map(|error| status(!error));
    if format == Format::Gjc
        && message["toolName"] == "read"
        && let Some(source) = message.pointer("/details/meta/source")
        && source["type"] == "path"
        && let Some(path) = non_empty_str(source.get("value"))
    {
        file(&mut event, path, FileOperation::Read, cwd);
    }
    event
}

fn file(event: &mut RawSessionEvent, path: &str, operation: FileOperation, cwd: Option<&str>) {
    event.target = Some(path.into());
    event.files.push(FileEvidence::call(path.into(), operation, cwd.map(String::from)));
}

fn shell(event: &mut RawSessionEvent, command: &str, cwd: Option<&str>, truncated: bool) {
    event.target = Some(command.into());
    let (files, status) = if truncated {
        (Vec::new(), CommandEvidenceStatus::Unsupported)
    } else {
        shell_file_evidence(command, cwd)
    };
    event.files = files;
    event.command_evidence_status = Some(status);
}

fn status(ok: bool) -> String {
    if ok { "success" } else { "error" }.into()
}
