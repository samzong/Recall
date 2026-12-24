use super::*;

const SUMMARY_MAX_BYTES: usize = 4096;
const ERROR_MAX_BYTES: usize = 1024;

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
    pub(super) tool_use_result: Option<&'a Value>,
}

pub(super) fn trimmed_json_str(value: Option<&Value>) -> Option<&str> {
    value.and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty())
}

pub(super) fn truncation_meta(values: &[&Value]) -> (bool, Option<u64>) {
    let bytes = values.iter().find_map(|v| {
        ["persistedOutputSize", "originalBytes", "original_bytes"]
            .into_iter()
            .find_map(|k| v.get(k).and_then(Value::as_u64))
    });
    let truncated = bytes.is_some()
        || values.iter().any(|v| {
            ["truncated", "isTruncated"]
                .into_iter()
                .any(|k| v.get(k).and_then(Value::as_bool) == Some(true))
        });
    (truncated, bytes)
}

pub(super) fn collect_claude_content_events(
    content: Option<&Value>,
    context: &ClaudeContentEventContext<'_>,
    events_out: &mut Vec<RawSessionEvent>,
) {
    let Some(Value::Array(arr)) = content else {
        return;
    };
    let single_meta = (arr
        .iter()
        .filter(|item| item.get("type").and_then(Value::as_str) == Some("tool_result"))
        .count()
        == 1)
        .then_some(context.tool_use_result)
        .flatten();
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
                event.started_at = context.timestamp;
                let native_trunc = item
                    .get("input")
                    .map_or_else(|| truncation_meta(&[item]), |i| truncation_meta(&[item, i]));
                apply_truncation(&mut event, None, native_trunc);
                event.attrs_json = Some(item.to_string());
                event.tool_call_id = claude_tool_call_id(item.get("id"));
                event.is_meta = context.is_meta;
                event.visibility = context.visibility;
                events_out.push(event);
            }
            Some("tool_result") => {
                let summary = item.get("content").map(session_events::value_summary);
                let raw_len = summary.as_ref().map(String::len);
                let explicit_err = item.get("is_error").and_then(Value::as_bool);
                let exit_code = claude_exit_code(
                    item,
                    single_meta,
                    (explicit_err == Some(true)).then_some(summary.as_deref()).flatten(),
                );
                let errored = explicit_err == Some(true)
                    || (explicit_err != Some(false)
                        && (exit_code.is_some_and(|c| c != 0)
                            || single_meta.is_some_and(|m| {
                                m.get("is_error").and_then(Value::as_bool) == Some(true)
                                    || m.get("interrupted").and_then(Value::as_bool) == Some(true)
                                    || (m.get("timedOutAfterMs").and_then(Value::as_i64).is_some()
                                        && trimmed_json_str(m.get("backgroundTaskId")).is_none())
                                    || trimmed_json_str(m.get("error")).is_some()
                            })));
                let error_message = errored
                    .then(|| claude_error_message(item, single_meta, summary.as_deref()))
                    .flatten();
                let native_trunc = single_meta
                    .map_or_else(|| truncation_meta(&[item]), |m| truncation_meta(&[item, m]));
                let dur = single_meta.and_then(|m| {
                    ["durationMs", "duration_ms", "totalDurationMs"]
                        .into_iter()
                        .find_map(|k| m.get(k).and_then(Value::as_i64))
                        .filter(|&d| d >= 0)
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
                event.status = if errored {
                    Some("error".to_string())
                } else if explicit_err == Some(false) || exit_code == Some(0) {
                    Some("success".to_string())
                } else {
                    None
                };
                event.exit_code = exit_code;
                event.ended_at = context.timestamp;
                event.started_at = context.timestamp.zip(dur).map(|(end, d)| end.saturating_sub(d));
                event.error_message = error_message;
                apply_truncation(&mut event, raw_len, native_trunc);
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

fn apply_truncation(
    event: &mut RawSessionEvent,
    raw_len: Option<usize>,
    native: (bool, Option<u64>),
) {
    let summary_bytes = raw_len.filter(|&len| len > SUMMARY_MAX_BYTES).map(|len| len as u64);
    if summary_bytes.is_some() || native.0 {
        event.truncated = true;
        event.original_bytes = summary_bytes.into_iter().chain(native.1).max();
    }
}

fn claude_exit_code(item: &Value, meta: Option<&Value>, text: Option<&str>) -> Option<i64> {
    let structured = [
        item.get("exit_code"),
        item.get("exitCode"),
        meta.and_then(|m| m.get("exit_code")),
        meta.and_then(|m| m.get("exitCode")),
        meta.and_then(|m| m.pointer("/metadata/exit_code")),
    ]
    .into_iter()
    .flatten()
    .find_map(Value::as_i64);
    structured.or_else(|| text.and_then(parse_exit_code_text))
}

fn parse_exit_code_text(text: &str) -> Option<i64> {
    for line in text.trim_start().lines().take(4) {
        let line = line.trim();
        for prefix in [
            "Exit code:",
            "Exit code ",
            "Process exited with code ",
            "Command exited with code ",
            "Command exited with status ",
        ] {
            if let Some(rest) = line.strip_prefix(prefix) {
                let tok = rest
                    .trim_start()
                    .split(|c: char| !(c.is_ascii_digit() || c == '-'))
                    .next()
                    .unwrap_or("");
                if let Ok(code) = tok.parse::<i64>() {
                    return Some(code);
                }
            }
        }
    }
    None
}

fn claude_error_message(item: &Value, meta: Option<&Value>, raw: Option<&str>) -> Option<String> {
    let msg = trimmed_json_str(item.get("error"))
        .or_else(|| {
            meta.and_then(|m| {
                trimmed_json_str(m.get("error"))
                    .or_else(|| trimmed_json_str(m.get("stderr")))
                    .or_else(|| trimmed_json_str(Some(m)))
            })
        })
        .or_else(|| raw.map(str::trim).filter(|s| !s.is_empty()))
        .or_else(|| meta.and_then(|m| trimmed_json_str(m.get("returnCodeInterpretation"))));
    if let Some(text) = msg {
        if text.len() <= ERROR_MAX_BYTES {
            return Some(text.to_string());
        }
        let mut end = ERROR_MAX_BYTES.saturating_sub('…'.len_utf8()).min(text.len());
        while end > 0 && !text.is_char_boundary(end) {
            end -= 1;
        }
        return Some(format!("{}…", text[..end].trim_end()));
    }
    if let Some(ms) = meta.and_then(|m| m.get("timedOutAfterMs").and_then(Value::as_i64)) {
        return Some(format!("Timed out after {ms} ms"));
    }
    (meta.and_then(|m| m.get("interrupted").and_then(Value::as_bool)) == Some(true))
        .then(|| "Interrupted".to_string())
}

pub(super) fn collect_claude_compact_boundary(
    row: &Value,
    timestamp: Option<i64>,
    source_path: &str,
    line_index: usize,
    events_out: &mut Vec<RawSessionEvent>,
) {
    let meta = row.get("compactMetadata");
    let trigger = meta
        .and_then(|m| trimmed_json_str(m.get("trigger")))
        .map(|t| if t == "auto" { "limit" } else { t });
    let before = meta.and_then(|m| {
        ["preTokens", "tokensBefore", "tokens_before"]
            .into_iter()
            .find_map(|k| m.get(k).and_then(Value::as_u64))
    });
    let after = meta.and_then(|m| {
        ["postTokens", "tokensAfter", "tokens_after"]
            .into_iter()
            .find_map(|k| m.get(k).and_then(Value::as_u64))
    });
    let dur = meta
        .and_then(|m| m.get("durationMs").or_else(|| m.get("duration_ms")).and_then(Value::as_i64))
        .filter(|&d| d >= 0);
    let mut attrs = serde_json::Map::from_iter([("boundary".into(), Value::from("replace"))]);
    if let Some(t) = trigger {
        attrs.insert("trigger".into(), Value::from(t));
    }
    if let Some(b) = before {
        attrs.insert("tokens_before".into(), Value::from(b));
    }
    if let Some(a) = after {
        attrs.insert("tokens_after".into(), Value::from(a));
    }
    let raw = trimmed_json_str(row.get("content")).map(str::to_string);
    let raw_len = raw.as_ref().map(String::len);
    let mut event = session_events::EventContext {
        event_seq: crate::adapters::sequence(events_out.len()),
        timestamp,
        source_path: Some(source_path.to_string()),
        source_event_id: Some(line_index.to_string()),
        message_seq: None,
        parser_version: EVENT_PARSER_VERSION,
    }
    .event("compaction", "system");
    event.name = Some("compact_boundary".into());
    event.summary = raw.map(session_events::bounded_summary);
    event.is_meta = Some(true);
    event.started_at = match (timestamp, dur) {
        (Some(end), Some(d)) => Some(end.saturating_sub(d)),
        (ts, _) => ts,
    };
    event.ended_at = dur.and(timestamp);
    apply_truncation(&mut event, raw_len, (false, None));
    event.attrs_json = Some(Value::Object(attrs).to_string());
    events_out.push(event);
}

pub(super) fn collect_claude_meta_event(
    content: Option<&Value>,
    role: &Role,
    timestamp: Option<i64>,
    source_path: &str,
    line_index: usize,
    is_compact_summary: bool,
    events_out: &mut Vec<RawSessionEvent>,
) {
    let summary = claude_visible_content(content);
    if summary.is_empty() {
        return;
    }
    let raw_len = summary.len();
    let bounded = session_events::bounded_summary(summary);
    if is_compact_summary
        && let Some(prev) = events_out
            .last_mut()
            .filter(|e| e.kind == "compaction" && e.name.as_deref() == Some("compact_boundary"))
    {
        prev.summary = Some(bounded);
        apply_truncation(prev, Some(raw_len), (prev.truncated, prev.original_bytes));
        if let Some(ts) = timestamp
            && prev.started_at.or(prev.timestamp).is_none_or(|s| ts >= s)
        {
            prev.ended_at = Some(prev.ended_at.map_or(ts, |c| c.max(ts)));
        }
        return;
    }
    let mut event = RawSessionEvent {
        summary: Some(bounded),
        is_meta: Some(true),
        attrs_json: is_compact_summary.then(|| r#"{"boundary":"replace"}"#.to_string()),
        ..session_events::EventContext {
            event_seq: crate::adapters::sequence(events_out.len()),
            timestamp,
            source_path: Some(source_path.to_string()),
            source_event_id: Some(line_index.to_string()),
            message_seq: None,
            parser_version: EVENT_PARSER_VERSION,
        }
        .event(if is_compact_summary { "compaction" } else { "message" }, role.as_str())
    };
    apply_truncation(&mut event, Some(raw_len), (false, None));
    events_out.push(event);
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
