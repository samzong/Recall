use super::*;

pub(super) struct ClaudeContentEventContext<'a> {
    pub(super) role: Role,
    pub(super) timestamp: Option<i64>,
    pub(super) source_path: &'a str,
    pub(super) line_index: usize,
    pub(super) prior_message_seq: Option<u32>,
    pub(super) current_message_seq: Option<u32>,
    pub(super) is_meta: Option<bool>,
    pub(super) cwd: Option<&'a str>,
    pub(super) visibility: Option<EvidenceVisibility>,
}

pub(super) fn collect_claude_content_events(
    content: Option<&Value>,
    context: &ClaudeContentEventContext<'_>,
    events_out: &mut Vec<RawSessionEvent>,
) {
    let Some(Value::Array(arr)) = content else {
        return;
    };
    let mut message_seq = context.prior_message_seq;
    for (item_index, item) in arr.iter().enumerate() {
        match item.get("type").and_then(|t| t.as_str()) {
            Some("text") => {
                if item.get("text").and_then(Value::as_str).is_some_and(|text| !text.is_empty()) {
                    message_seq = context.current_message_seq;
                }
            }
            Some("tool_use") if context.role == Role::Assistant => {
                let name = item.get("name").and_then(|n| n.as_str()).unwrap_or("tool").to_string();
                let mut event = session_events::tool_call_event(
                    session_events::EventContext {
                        event_seq: crate::adapters::sequence(events_out.len()),
                        timestamp: context.timestamp,
                        source_path: Some(context.source_path.to_string()),
                        source_event_id: Some(format!("{}:{item_index}", context.line_index)),
                        message_seq,
                        parser_version: EVENT_PARSER_VERSION,
                    },
                    name,
                    item.get("input"),
                );
                let operation = match event.name.as_deref() {
                    Some("Read") => Some(FileOperation::Read),
                    Some("Edit" | "Write" | "MultiEdit") => Some(FileOperation::Write),
                    _ => None,
                };
                if let Some(operation) = operation
                    && let Some(path) = item
                        .pointer("/input/file_path")
                        .and_then(Value::as_str)
                        .filter(|path| !path.trim().is_empty())
                {
                    event.files.push(FileEvidence::call(
                        path.to_string(),
                        operation,
                        context.cwd.map(str::to_string),
                    ));
                }
                if event.name.as_deref() == Some("Bash")
                    && let Some(command) = item.pointer("/input/command").and_then(Value::as_str)
                {
                    let (files, status) = session_events::shell_file_evidence(command, context.cwd);
                    event.files = files;
                    event.command_evidence_status = Some(status);
                }
                event.attrs_json = Some(item.to_string());
                event.tool_call_id = claude_tool_call_id(item.get("id"));
                event.is_meta = context.is_meta;
                event.visibility = context.visibility;
                events_out.push(event);
            }
            Some("tool_result") => {
                let summary = item.get("content").map(|content| match content {
                    Value::String(text) => text.clone(),
                    other => other.to_string(),
                });
                let mut event = session_events::tool_result_event(
                    session_events::EventContext {
                        event_seq: crate::adapters::sequence(events_out.len()),
                        timestamp: context.timestamp,
                        source_path: Some(context.source_path.to_string()),
                        source_event_id: Some(format!("{}:{item_index}", context.line_index)),
                        message_seq,
                        parser_version: EVENT_PARSER_VERSION,
                    },
                    item.get("name").and_then(Value::as_str).map(String::from),
                    summary,
                );
                event.status = item
                    .get("is_error")
                    .and_then(Value::as_bool)
                    .map(|is_error| if is_error { "error" } else { "success" }.to_string());
                event.attrs_json = Some(item.to_string());
                event.tool_call_id = claude_tool_call_id(item.get("tool_use_id"));
                event.is_meta = context.is_meta;
                event.visibility = context.visibility;
                events_out.push(event);
            }
            _ => {}
        }
    }
}

fn claude_tool_call_id(value: Option<&Value>) -> Option<String> {
    value.and_then(Value::as_str).map(str::trim).filter(|id| !id.is_empty()).map(String::from)
}

pub(super) fn claude_content_has_visible_text(content: Option<&Value>) -> bool {
    match content {
        Some(Value::String(text)) => !text.is_empty(),
        Some(Value::Array(items)) => items.iter().any(|item| {
            item.get("type").and_then(Value::as_str) == Some("text")
                && item.get("text").and_then(Value::as_str).is_some_and(|text| !text.is_empty())
        }),
        _ => false,
    }
}

pub(super) fn collect_claude_meta_event(
    content: Option<&Value>,
    role: &Role,
    timestamp: Option<i64>,
    source_path: &str,
    line_index: usize,
    events_out: &mut Vec<RawSessionEvent>,
) {
    let summary = claude_visible_content(content);
    if summary.is_empty() {
        return;
    }
    events_out.push(RawSessionEvent {
        summary: Some(session_events::bounded_summary(summary)),
        is_meta: Some(true),
        ..session_events::EventContext {
            event_seq: crate::adapters::sequence(events_out.len()),
            timestamp,
            source_path: Some(source_path.to_string()),
            source_event_id: Some(line_index.to_string()),
            message_seq: None,
            parser_version: EVENT_PARSER_VERSION,
        }
        .event("message", role.as_str())
    });
}

pub(super) fn claude_visible_content(content: Option<&Value>) -> String {
    match content {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Array(items)) => items
            .iter()
            .filter(|item| item.get("type").and_then(Value::as_str) == Some("text"))
            .filter_map(|item| item.get("text").and_then(Value::as_str))
            .filter(|text| !text.is_empty())
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}
