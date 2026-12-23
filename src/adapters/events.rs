use serde_json::Value;

use crate::types::{FileEvidence, FileOperation, RawSessionEvent};

mod command;

pub(crate) use command::{command_file_evidence, shell_file_evidence};

pub(super) fn command_directory(base: Option<&str>, path: &str) -> Option<String> {
    if crate::utils::recorded_absolute(path) {
        return Some(path.to_owned());
    }
    let base = base.filter(|base| crate::utils::recorded_absolute(base))?;
    if cfg!(windows) && !std::path::Path::new(base).is_absolute() {
        let separator = if base.ends_with('/') { "" } else { "/" };
        let joined = format!("{base}{separator}{path}");
        return (!std::path::Path::new(&joined).is_absolute()).then_some(joined);
    }
    std::path::Path::new(base).join(path).to_str().map(str::to_owned)
}

const EVENT_SUMMARY_MAX_BYTES: usize = 4096;
const EVENT_RESULT_HEAD_BYTES: usize = 1024;
const HEAD_TAIL_SEPARATOR: &str = "\n…\n";

pub(crate) struct EventContext {
    pub(crate) event_seq: u32,
    pub(crate) timestamp: Option<i64>,
    pub(crate) source_path: Option<String>,
    pub(crate) source_event_id: Option<String>,
    pub(crate) message_seq: Option<u32>,
    pub(crate) parser_version: u32,
}

impl EventContext {
    pub(crate) fn event(self, kind: &str, actor: &str) -> RawSessionEvent {
        RawSessionEvent {
            command_evidence_status: None,
            files: Vec::new(),
            event_seq: self.event_seq,
            timestamp: self.timestamp,
            kind: kind.into(),
            actor: actor.into(),
            name: None,
            status: None,
            target: None,
            message_seq: self.message_seq,
            summary: None,
            source_path: self.source_path,
            source_event_id: self.source_event_id,
            tool_call_id: None,
            is_meta: None,
            visibility: None,
            attrs_json: None,
            parser_version: self.parser_version,
        }
    }
}

pub(crate) fn tool_call_event(
    context: EventContext,
    name: String,
    args: Option<&Value>,
) -> RawSessionEvent {
    let target = args.and_then(target_from_value);
    let kind = infer_tool_kind(&name, target.as_deref());
    let summary = args.map(|value| match value {
        Value::String(text) if text.trim().is_empty() => format!("[{name}]"),
        Value::String(text) => format!("[{name}] {text}"),
        other => format!("[{name}] {other}"),
    });
    RawSessionEvent {
        name: Some(name),
        target,
        summary: summary.map(bounded_summary),
        attrs_json: args.map(ToString::to_string),
        ..context.event(kind, "assistant")
    }
}

pub(crate) fn tool_call_event_from_text(
    context: EventContext,
    name: String,
    args: Option<&str>,
) -> RawSessionEvent {
    let parsed = args.and_then(|text| serde_json::from_str::<Value>(text).ok());
    let target =
        parsed.as_ref().and_then(target_from_value).or_else(|| command_target(&name, args));
    let kind = infer_tool_kind(&name, target.as_deref());
    let summary = args.map(|text| {
        if text.trim().is_empty() { format!("[{name}]") } else { format!("[{name}] {text}") }
    });
    RawSessionEvent {
        name: Some(name),
        target,
        summary: summary.map(bounded_summary),
        attrs_json: parsed.map(|value| value.to_string()),
        ..context.event(kind, "assistant")
    }
}

pub(crate) fn tool_result_event(
    context: EventContext,
    name: Option<String>,
    summary: Option<String>,
) -> RawSessionEvent {
    RawSessionEvent {
        name,
        summary: summary.map(bounded_tool_result_summary),
        ..context.event("tool_result", "tool")
    }
}

pub(crate) fn file_write_event(
    context: EventContext,
    name: String,
    target: String,
) -> RawSessionEvent {
    let summary = format!("[{name}] {target}");
    RawSessionEvent {
        name: Some(name),
        target: Some(target),
        summary: Some(bounded_summary(summary)),
        ..context.event("file_write", "assistant")
    }
}

pub(crate) fn patch_file_evidence(text: &str) -> Vec<FileEvidence> {
    let text = text.trim();
    if text.lines().next() != Some("*** Begin Patch")
        || text.lines().last() != Some("*** End Patch")
    {
        return Vec::new();
    }
    let mut files: Vec<FileEvidence> = Vec::new();
    let mut update = None;
    for line in text.lines() {
        let parsed = if let Some(path) = line.strip_prefix("*** Update File: ") {
            update = Some(files.len());
            Some((path, FileOperation::Write))
        } else if let Some(path) = line.strip_prefix("*** Add File: ") {
            update = None;
            Some((path, FileOperation::Write))
        } else if let Some(path) = line.strip_prefix("*** Delete File: ") {
            update = None;
            Some((path, FileOperation::Delete))
        } else if let Some(path) =
            line.strip_prefix("*** Move to: ").filter(|path| !path.trim().is_empty())
        {
            if let Some(index) = update.take() {
                if let Some(file) = files.get_mut(index) {
                    file.operation = FileOperation::MoveFrom;
                    Some((path, FileOperation::MoveTo))
                } else {
                    None
                }
            } else {
                None
            }
        } else {
            None
        };
        if let Some((path, operation)) = parsed
            && !path.trim().is_empty()
        {
            files.push(FileEvidence::call(path.into(), operation, None));
        }
    }
    files
}

pub(crate) fn target_from_value(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => non_empty(text),
        Value::Array(values) => command_target_from_array(values),
        Value::Object(map) => {
            for key in [
                "path",
                "file_path",
                "filePath",
                "target",
                "command",
                "cmd",
                "query",
                "pattern",
                "glob",
                "glob_pattern",
                "regex",
                "url",
            ] {
                if let Some(text) = map.get(key).and_then(target_from_value) {
                    return Some(text);
                }
            }
            None
        }
        _ => None,
    }
}

fn command_target_from_array(values: &[Value]) -> Option<String> {
    let parts: Option<Vec<&str>> = values.iter().map(|value| value.as_str()).collect();
    let parts = parts?;
    if parts.is_empty() {
        return None;
    }
    if parts.len() >= 3
        && matches!(parts[0], "bash" | "sh" | "zsh")
        && matches!(parts[1], "-c" | "-lc")
    {
        return non_empty(parts[2]);
    }
    non_empty(&parts.join(" "))
}

fn command_target(name: &str, args: Option<&str>) -> Option<String> {
    let lower = name.to_ascii_lowercase();
    if lower.contains("bash") || lower.contains("shell") || lower.contains("exec") {
        return args.and_then(non_empty);
    }
    None
}

fn infer_tool_kind(name: &str, target: Option<&str>) -> &'static str {
    let lower = name.to_ascii_lowercase();
    if lower.contains("bash") || lower.contains("shell") || lower.contains("exec") {
        return "command";
    }
    if lower.contains("grep")
        || lower.contains("search")
        || lower.contains("glob")
        || lower.contains("find")
    {
        return "search";
    }
    if target.is_some()
        && (lower.contains("edit")
            || lower.contains("write")
            || lower.contains("patch")
            || lower.contains("delete"))
    {
        return "file_write";
    }
    if target.is_some()
        && (lower.contains("read") || lower.contains("open") || lower.contains("view"))
    {
        return "file_read";
    }
    "tool_call"
}

fn non_empty(text: &str) -> Option<String> {
    let trimmed = text.trim();
    if trimmed.is_empty() { None } else { Some(trimmed.to_string()) }
}

pub(crate) fn value_summary(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Array(items) => extract_text_blocks(items).unwrap_or_else(|| value.to_string()),
        other => other.to_string(),
    }
}

fn extract_text_blocks(items: &[Value]) -> Option<String> {
    let mut parts: Vec<&str> = Vec::new();
    for item in items {
        if let Some(text) = item.as_str() {
            let trimmed = text.trim();
            if !trimmed.is_empty() {
                parts.push(trimmed);
            }
            continue;
        }
        let obj = item.as_object()?;
        if let Some(kind) = obj.get("type").and_then(Value::as_str)
            && !matches!(kind, "text" | "input_text" | "output_text")
        {
            continue;
        }
        let Some(text) = obj.get("text").or_else(|| obj.get("Text")).and_then(Value::as_str) else {
            if obj.contains_key("type") {
                continue;
            }
            return None;
        };
        let trimmed = text.trim();
        if !trimmed.is_empty() {
            parts.push(trimmed);
        }
    }
    if parts.is_empty() {
        return None;
    }
    if parts.len() > 1
        && (parts[0].starts_with("Script failed") || parts[0].starts_with("Script completed"))
    {
        parts.remove(0);
    }
    Some(parts.join("\n"))
}

pub(crate) fn bounded_tool_result_summary(summary: String) -> String {
    if summary.len() <= EVENT_SUMMARY_MAX_BYTES {
        return summary;
    }
    let mut head_end = EVENT_RESULT_HEAD_BYTES.min(summary.len());
    while head_end > 0 && !summary.is_char_boundary(head_end) {
        head_end -= 1;
    }
    let tail_budget = EVENT_SUMMARY_MAX_BYTES.saturating_sub(head_end + HEAD_TAIL_SEPARATOR.len());
    let mut tail_start = summary.len().saturating_sub(tail_budget);
    while tail_start < summary.len() && !summary.is_char_boundary(tail_start) {
        tail_start += 1;
    }
    if tail_start <= head_end {
        return summary;
    }
    let head = summary[..head_end].trim_end_matches(['\r', '\n']);
    let tail = summary[tail_start..].trim_start_matches(['\r', '\n']);
    let mut out = String::with_capacity(head.len() + HEAD_TAIL_SEPARATOR.len() + tail.len());
    out.push_str(head);
    out.push_str(HEAD_TAIL_SEPARATOR);
    out.push_str(tail);
    out
}

pub(crate) fn bounded_summary(summary: String) -> String {
    if summary.len() <= EVENT_SUMMARY_MAX_BYTES {
        return summary;
    }
    let mut end = EVENT_SUMMARY_MAX_BYTES;
    while !summary.is_char_boundary(end) {
        end -= 1;
    }
    let mut capped = summary[..end].to_string();
    capped.push('…');
    capped
}

#[cfg(test)]
mod tests;
