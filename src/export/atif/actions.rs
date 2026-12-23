use std::collections::HashSet;

use anyhow::Result;

use super::shaping::ShapedTracker;
use crate::atif::{
    Action, CanonicalAction, CanonicalActionPayload, ModifiedFieldsMap, OutputContentPart,
    RecallActionExt, canonical_action_from_event, format_rfc3339_utc, insert_recall_extension,
};
use crate::types::SessionEventRecord;

pub(super) fn build_actions(
    events: &[SessionEventRecord],
    tracker: &ShapedTracker,
    step_mods: &mut ModifiedFieldsMap,
    used_action_ids: &mut HashSet<String>,
) -> Result<(Vec<Action>, Vec<u32>, Option<u32>)> {
    let mut actions = Vec::with_capacity(events.len());
    let mut event_seqs = Vec::with_capacity(events.len());
    let mut parser_version = None;
    for (idx, raw_event) in events.iter().enumerate() {
        event_seqs.push(raw_event.event_seq);
        if parser_version.is_none() && raw_event.parser_version > 0 {
            parser_version = Some(raw_event.parser_version);
        }
        let mut action_mods = ModifiedFieldsMap::new();
        let shaped = tracker.shape_event(raw_event, &mut action_mods, step_mods, idx);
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
        let errored = shaped.status.as_deref().and_then(map_errored_status);
        let arguments = shaped
            .attrs_json
            .as_deref()
            .and_then(|raw| serde_json::from_str::<serde_json::Value>(raw).ok())
            .and_then(|value| value.as_object().cloned());
        let output = shaped
            .summary
            .as_deref()
            .filter(|s| !s.is_empty())
            .map_or_default(|text| vec![OutputContentPart::text(text)]);
        let canonical = canonical_action_from_event(&shaped).and_then(sanitize_canonical);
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
            error: None,
            name,
            uri: None,
            arguments,
            approval: None,
            output,
            canonical,
            model: None,
            metrics: None,
            start_time: shaped.timestamp.and_then(|ms| format_rfc3339_utc(ms).ok()),
            end_time: None,
            modified_fields: (!action_mods.is_empty()).then_some(action_mods),
            extensions: action_ext,
        });
    }
    Ok((actions, event_seqs, parser_version))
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
