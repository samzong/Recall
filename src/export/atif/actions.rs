use std::collections::{HashMap, HashSet};

use anyhow::Result;
use serde_json::Value;

use super::shaping::{ShapedTracker, record_truncation};
use crate::atif::{
    Action, CanonicalAction, CanonicalActionPayload, ErrorInfo, JsonObject, ModifiedFieldsMap,
    OutputContentPart, RecallActionExt, canonical_action_from_event, format_rfc3339_utc,
    insert_recall_extension,
};
use crate::types::SessionEventRecord;

pub(super) fn build_actions(
    events: &[SessionEventRecord],
    folded_results: &HashMap<String, Vec<SessionEventRecord>>,
    tracker: &ShapedTracker,
    used_action_ids: &mut HashSet<String>,
) -> Result<(Vec<Action>, Vec<u32>, Option<u32>)> {
    let mut actions = Vec::with_capacity(events.len());
    let mut event_seqs = Vec::with_capacity(events.len());
    let mut parser_version = None;
    for raw_event in events {
        event_seqs.push(raw_event.event_seq);
        if parser_version.is_none() && raw_event.parser_version > 0 {
            parser_version = Some(raw_event.parser_version);
        }
        let is_tool_result = raw_event.kind == "tool_result";
        let mut action_mods = ModifiedFieldsMap::new();
        let shaped = tracker.shape_event(raw_event, &mut action_mods, is_tool_result);
        if shaped.truncated || shaped.original_bytes.is_some() {
            let key = if is_tool_result { "output" } else { "arguments" };
            record_truncation(&mut action_mods, key, shaped.original_bytes);
        }
        let action_id = allocate_action_id(&shaped, used_action_ids);
        let name = shaped
            .name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| {
                let kind = shaped.kind.trim();
                (!kind.is_empty()).then_some(kind)
            })
            .unwrap_or("unknown")
            .to_owned();
        let action_type =
            Some(if shaped.kind == "system" { "system".to_owned() } else { "tool".to_owned() });
        let mut errored = shaped.status.as_deref().and_then(map_errored_status);
        let mut error_message = shaped
            .error_message
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let arguments = extract_action_arguments(shaped.attrs_json.as_deref());
        let mut output = if is_tool_result {
            shaped
                .summary
                .as_deref()
                .filter(|s| !s.is_empty())
                .map_or_default(|text| vec![OutputContentPart::text(text)])
        } else {
            Vec::new()
        };
        let start_ms = shaped.started_at.or(shaped.timestamp);
        let mut end_ms: Option<i64> =
            shaped.ended_at.filter(|&end| start_ms.is_none_or(|start| end >= start));
        let mut canonical = canonical_from_event_with_args(&shaped, arguments.as_ref())
            .and_then(sanitize_canonical);

        if !is_tool_result
            && let Some(call_id) = normalized_call_id(&shaped)
            && let Some(results) = folded_results.get(call_id)
        {
            for raw_result in results {
                event_seqs.push(raw_result.event_seq);
                let shaped_result = tracker.shape_folded_result(raw_result, &mut action_mods);
                if shaped_result.truncated || shaped_result.original_bytes.is_some() {
                    record_truncation(&mut action_mods, "output", shaped_result.original_bytes);
                }
                if let Some(text) = shaped_result.summary.as_deref().filter(|s| !s.is_empty()) {
                    output.push(OutputContentPart::text(text));
                }
                if let Some(result_errored) = result_errored_flag(&shaped_result) {
                    errored = Some(result_errored);
                }
                if error_message.is_none() {
                    error_message = shaped_result
                        .error_message
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned);
                }
                if let Some(ts) = shaped_result.ended_at.or(shaped_result.timestamp)
                    && start_ms.is_none_or(|start| ts >= start)
                {
                    end_ms = Some(end_ms.map_or(ts, |prev| prev.max(ts)));
                }
                apply_result_exit_code(
                    &mut canonical,
                    shaped_result.exit_code,
                    shaped_result.attrs_json.as_deref(),
                );
            }
        }
        let error = error_message.map(|message| {
            errored = Some(true);
            ErrorInfo { code: None, message: Some(message), extensions: None }
        });

        let mut action_ext = None;
        insert_recall_extension(
            &mut action_ext,
            &RecallActionExt {
                event_seq: Some(shaped.event_seq),
                kind: (!shaped.kind.is_empty()).then(|| shaped.kind.clone()),
                status: shaped.status.clone(),
                target: shaped.target.clone(),
                command_evidence_status: shaped.command_evidence_status,
                files: shaped.files.clone(),
                source_event_id: shaped.source_event_id.clone(),
                tool_call_id: shaped.tool_call_id.clone(),
            },
        )?;
        actions.push(Action {
            action_id,
            event_ids: Vec::new(),
            action_type,
            parent_action_id: None,
            executor: None,
            environment_name: None,
            task_id: None,
            task_detached: None,
            errored,
            error,
            name,
            uri: None,
            arguments,
            approval: None,
            output,
            canonical,
            model: None,
            metrics: None,
            start_time: start_ms.and_then(|ms| format_rfc3339_utc(ms).ok()),
            end_time: end_ms.and_then(|ms| format_rfc3339_utc(ms).ok()),
            modified_fields: (!action_mods.is_empty()).then_some(action_mods),
            extensions: action_ext,
        });
    }
    Ok((actions, event_seqs, parser_version))
}

pub(super) fn normalized_call_id(event: &SessionEventRecord) -> Option<&str> {
    event.tool_call_id.as_deref().map(str::trim).filter(|id| !id.is_empty())
}

fn extract_action_arguments(attrs_json: Option<&str>) -> Option<JsonObject> {
    let raw = attrs_json?;
    let parsed: Value = serde_json::from_str(raw).ok()?;
    let obj = parsed.as_object()?;
    if obj.get("type").and_then(Value::as_str) == Some("tool_use")
        && let Some(input) = obj.get("input").and_then(Value::as_object)
    {
        return Some(input.clone());
    }
    Some(obj.clone())
}

fn canonical_from_event_with_args(
    shaped: &SessionEventRecord,
    arguments: Option<&JsonObject>,
) -> Option<CanonicalAction> {
    if let Some(args) = arguments
        && let Ok(encoded) = serde_json::to_string(args)
        && shaped.attrs_json.as_deref() != Some(encoded.as_str())
    {
        let mut unwrapped = shaped.clone();
        unwrapped.attrs_json = Some(encoded);
        return canonical_action_from_event(&unwrapped);
    }
    canonical_action_from_event(shaped)
}

fn result_errored_flag(result: &SessionEventRecord) -> Option<bool> {
    if let Some(flag) = result.status.as_deref().and_then(map_errored_status) {
        return Some(flag);
    }
    let raw = result.attrs_json.as_deref()?;
    let parsed: Value = serde_json::from_str(raw).ok()?;
    parsed.get("is_error").and_then(Value::as_bool)
}

fn apply_result_exit_code(
    canonical: &mut Option<CanonicalAction>,
    structured_exit_code: Option<i64>,
    attrs_json: Option<&str>,
) {
    let code = structured_exit_code.filter(|&v| i32::try_from(v).is_ok()).or_else(|| {
        let parsed = serde_json::from_str::<Value>(attrs_json?).ok()?;
        parsed
            .get("exit_code")
            .or_else(|| parsed.get("exitCode"))
            .and_then(Value::as_i64)
            .filter(|&v| i32::try_from(v).is_ok())
    });
    let Some(code) = code else {
        return;
    };
    if let Some(action) = canonical.as_mut() {
        match &mut action.payload {
            CanonicalActionPayload::ShellCommand { shell_command }
                if shell_command.exit_code.is_none() =>
            {
                shell_command.exit_code = Some(code);
            }
            CanonicalActionPayload::ScriptExec { script_exec }
                if script_exec.exit_code.is_none() =>
            {
                script_exec.exit_code = Some(code);
            }
            _ => {}
        }
    }
}

fn allocate_action_id(event: &SessionEventRecord, used: &mut HashSet<String>) -> String {
    for candidate in [event.tool_call_id.as_deref(), event.source_event_id.as_deref()] {
        if let Some(id) = candidate.map(str::trim).filter(|id| !id.is_empty())
            && used.insert(id.to_owned())
        {
            return id.to_owned();
        }
    }
    let base = format!("ev-{}", event.event_seq);
    if used.insert(base.clone()) {
        return base;
    }
    let mut suffix = 2u32;
    loop {
        let candidate = format!("{base}-{suffix}");
        if used.insert(candidate.clone()) {
            return candidate;
        }
        suffix += 1;
    }
}

fn map_errored_status(status: &str) -> Option<bool> {
    match status.trim().to_ascii_lowercase().as_str() {
        "error" | "failed" | "denied" | "timeout" => Some(true),
        "ok" | "success" | "completed" => Some(false),
        _ => None,
    }
}

fn sanitize_canonical(mut action: CanonicalAction) -> Option<CanonicalAction> {
    if let Some(mcp) = &action.mcp
        && (mcp.server_name.is_empty() || mcp.tool_name.is_empty())
    {
        action.mcp = None;
    }
    let valid_payload = match &mut action.payload {
        CanonicalActionPayload::Multi { multi } => {
            let mut sanitized: Vec<CanonicalAction> =
                multi.actions.drain(..).filter_map(sanitize_canonical).collect();
            match sanitized.len() {
                0 => return None,
                1 => {
                    let mut single = sanitized.pop()?;
                    if single.mcp.is_none() {
                        single.mcp = action.mcp;
                    }
                    return Some(single);
                }
                _ => {
                    multi.actions = sanitized;
                    true
                }
            }
        }
        CanonicalActionPayload::ShellCommand { shell_command } => {
            shell_command.exit_code = shell_command.exit_code.filter(|&v| i32::try_from(v).is_ok());
            true
        }
        CanonicalActionPayload::ScriptExec { script_exec } => {
            script_exec.exit_code = script_exec.exit_code.filter(|&v| i32::try_from(v).is_ok());
            true
        }
        CanonicalActionPayload::FileRead { file_read } => !file_read.path.is_empty(),
        CanonicalActionPayload::FileWrite { file_write } => !file_write.path.is_empty(),
        CanonicalActionPayload::FileDelete { file_delete } => !file_delete.path.is_empty(),
        CanonicalActionPayload::FileList { file_list } => !file_list.directory.is_empty(),
        CanonicalActionPayload::FileMove { file_move } => {
            !file_move.source.is_empty() && !file_move.destination.is_empty()
        }
        CanonicalActionPayload::WebFetch { web_fetch } => !web_fetch.url.is_empty(),
        CanonicalActionPayload::SkillActivate { skill_activate } => {
            !skill_activate.skill_name.is_empty()
        }
        CanonicalActionPayload::TaskStatus { task_status } => !task_status.task_id.is_empty(),
        CanonicalActionPayload::TaskStop { task_stop } => !task_stop.task_id.is_empty(),
        CanonicalActionPayload::ShellSendInput { shell_send_input } => {
            !shell_send_input.task_id.is_empty()
        }
        CanonicalActionPayload::McpTool {} => action.mcp.is_some(),
        _ => true,
    };
    if !valid_payload || action.validate().is_err() {
        return None;
    }
    Some(action)
}
