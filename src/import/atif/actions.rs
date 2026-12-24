use std::collections::HashSet;

use anyhow::{Result, anyhow};

use super::steps::{allocate_seq, non_empty, parse_opt_ts};
use crate::atif::{
    Action, CanonicalActionPayload, CompactionInfo, OutputContentPart, RecallActionExt,
    RecallStepExt, Step, StepSource, extract_recall_extension, recall_event_hint_from_canonical,
};
use crate::types::RawSessionEvent;

pub(super) struct ActionMapInput<'a> {
    pub(super) trajectory_id: &'a str,
    pub(super) step: &'a Step,
    pub(super) step_ext: Option<&'a RecallStepExt>,
    pub(super) action: &'a Action,
    pub(super) message_seq: Option<u32>,
    pub(super) step_ts: Option<i64>,
    pub(super) source_path: Option<&'a str>,
}

pub(super) fn map_action_event(
    input: &ActionMapInput<'_>,
    used_event_seqs: &mut HashSet<u32>,
    next_event_seq: &mut u32,
) -> Result<RawSessionEvent> {
    let action_ext: Option<RecallActionExt> =
        extract_recall_extension(input.action.extensions.as_ref()).map_err(|err| {
            anyhow!(
                "trajectory '{}', step {}, action '{}': invalid Recall action extension: {err}",
                input.trajectory_id,
                input.step.step_id,
                input.action.action_id
            )
        })?;
    let hint = input.action.canonical.as_ref().map(recall_event_hint_from_canonical);
    let event_seq = allocate_seq(
        action_ext.as_ref().and_then(|ext| ext.event_seq),
        used_event_seqs,
        next_event_seq,
    );
    let started_at = parse_opt_ts(input.action.start_time.as_deref())?;
    let ended_at = parse_opt_ts(input.action.end_time.as_deref())?;
    let timestamp = started_at.or(ended_at).or(input.step_ts);
    let kind = action_ext
        .as_ref()
        .and_then(|ext| non_empty(ext.kind.as_deref()))
        .or_else(|| hint.as_ref().map(|h| h.kind.to_owned()))
        .unwrap_or_else(|| "tool_call".to_owned());
    let actor = match input.step.source {
        StepSource::User => "user",
        StepSource::Agent => "assistant",
        StepSource::System => "system",
    }
    .to_owned();
    let status = action_ext
        .as_ref()
        .and_then(|ext| non_empty(ext.status.as_deref()))
        .or_else(|| derive_action_status(input.action));
    let target = action_ext
        .as_ref()
        .and_then(|ext| non_empty(ext.target.as_deref()))
        .or_else(|| hint.as_ref().and_then(|h| h.target.clone()))
        .or_else(|| non_empty(input.action.uri.as_deref()));
    let files = match action_ext.as_ref() {
        Some(ext) if !ext.files.is_empty() => ext.files.clone(),
        _ => hint.map_or_default(|h| h.files),
    };
    let summary = action_output_summary(input.action);
    let source_event_id = action_ext
        .as_ref()
        .and_then(|ext| non_empty(ext.source_event_id.as_deref()))
        .or_else(|| input.action.event_ids.first().cloned());
    let tool_call_id = action_ext
        .as_ref()
        .and_then(|ext| non_empty(ext.tool_call_id.as_deref()))
        .or_else(|| non_empty(Some(input.action.action_id.as_str())));
    let attrs_json = input.action.arguments.as_ref().map(serde_json::to_string).transpose()?;
    let exit_code = action_exit_code(input.action);
    let error_message =
        input.action.error.as_ref().and_then(|err| non_empty(err.message.as_deref()));
    let (truncated, original_bytes) = extract_action_truncation(input.action);

    Ok(RawSessionEvent {
        command_evidence_status: action_ext.as_ref().and_then(|ext| ext.command_evidence_status),
        files,
        event_seq,
        timestamp,
        kind,
        actor,
        name: non_empty(Some(input.action.name.as_str())),
        status,
        target,
        message_seq: input.message_seq,
        summary,
        source_path: input.source_path.map(str::to_owned),
        source_event_id,
        tool_call_id,
        is_meta: input.step_ext.and_then(|ext| ext.is_meta),
        visibility: input.step_ext.and_then(|ext| ext.visibility),
        attrs_json,
        parser_version: input.step_ext.and_then(|ext| ext.parser_version).unwrap_or(0),
        exit_code,
        started_at,
        ended_at,
        error_message,
        truncated,
        original_bytes,
    })
}

fn action_exit_code(action: &Action) -> Option<i64> {
    let canonical = action.canonical.as_ref()?;
    match &canonical.payload {
        CanonicalActionPayload::ShellCommand { shell_command } => {
            shell_command.exit_code.filter(|&v| i32::try_from(v).is_ok())
        }
        CanonicalActionPayload::ScriptExec { script_exec } => {
            script_exec.exit_code.filter(|&v| i32::try_from(v).is_ok())
        }
        _ => None,
    }
}

fn extract_action_truncation(action: &Action) -> (bool, Option<u64>) {
    let mut truncated = false;
    let mut original_bytes: Option<u64> = None;
    if let Some(mods) = action.modified_fields.as_ref() {
        for key in ["output", "arguments"] {
            if let Some(info) = mods.get(key).and_then(|m| m.truncation.as_ref()) {
                truncated = true;
                if let Some(bytes) = info.original_bytes {
                    original_bytes = Some(original_bytes.map_or(bytes, |prev| prev.max(bytes)));
                }
            }
        }
        if !truncated {
            for mod_entry in mods.values() {
                if let Some(info) = mod_entry.truncation.as_ref() {
                    truncated = true;
                    if let Some(bytes) = info.original_bytes {
                        original_bytes = Some(original_bytes.map_or(bytes, |prev| prev.max(bytes)));
                    }
                }
            }
        }
    }
    for part in &action.output {
        if let OutputContentPart::Text { modified_fields: Some(mods), .. } = part
            && let Some(info) = mods.get("text").and_then(|m| m.truncation.as_ref())
        {
            truncated = true;
            if let Some(bytes) = info.original_bytes {
                original_bytes = Some(original_bytes.map_or(bytes, |prev| prev.max(bytes)));
            }
        }
    }
    (truncated, original_bytes)
}

pub(super) fn should_emit_compaction_event(
    emitted_message_seq: Option<u32>,
    step_ext: Option<&RecallStepExt>,
    compaction: &CompactionInfo,
) -> bool {
    emitted_message_seq.is_none()
        || step_ext.and_then(|ext| ext.raw_event_kind.as_deref()) == Some("compaction")
        || compaction.trigger.is_some()
        || compaction.boundary.is_some()
        || compaction.event_id_start.is_some()
        || compaction.event_id_end.is_some()
        || compaction.step_id_start.is_some()
        || compaction.step_id_end.is_some()
        || compaction.tokens_before.is_some()
        || compaction.tokens_after.is_some()
        || compaction.compaction_trajectory_id.is_some()
}

#[expect(clippy::too_many_arguments, reason = "Keep compaction event mapping inputs explicit")]
pub(super) fn map_compaction_event(
    step: &Step,
    step_ext: Option<&RecallStepExt>,
    compaction: &CompactionInfo,
    message_seq: Option<u32>,
    step_ts: Option<i64>,
    source_path: Option<&str>,
    used_event_seqs: &mut HashSet<u32>,
    next_event_seq: &mut u32,
) -> Result<RawSessionEvent> {
    let preferred_seq = step_ext
        .and_then(|ext| ext.event_seqs.iter().copied().find(|seq| !used_event_seqs.contains(seq)));
    let event_seq = allocate_seq(preferred_seq, used_event_seqs, next_event_seq);
    let actor = match step.source {
        StepSource::User => "user",
        StepSource::Agent => "assistant",
        StepSource::System => "system",
    }
    .to_owned();
    let started_at = parse_opt_ts(step.start_time.as_deref())?;
    let ended_at = parse_opt_ts(step.end_time.as_deref())?;
    let mut attrs = serde_json::Map::new();
    if let Some(value) = non_empty(compaction.trigger.as_deref()) {
        attrs.insert("trigger".to_owned(), serde_json::Value::String(value));
    }
    if let Some(value) = non_empty(compaction.boundary.as_deref()) {
        attrs.insert("boundary".to_owned(), serde_json::Value::String(value));
    }
    if let Some(value) = non_empty(compaction.event_id_start.as_deref()) {
        attrs.insert("event_id_start".to_owned(), serde_json::Value::String(value));
    }
    if let Some(value) = non_empty(compaction.event_id_end.as_deref()) {
        attrs.insert("event_id_end".to_owned(), serde_json::Value::String(value));
    }
    if let Some(value) = compaction.step_id_start {
        attrs.insert("step_id_start".to_owned(), serde_json::Value::from(value));
    }
    if let Some(value) = compaction.step_id_end {
        attrs.insert("step_id_end".to_owned(), serde_json::Value::from(value));
    }
    if let Some(value) = compaction.tokens_before {
        attrs.insert("tokens_before".to_owned(), serde_json::Value::from(value));
    }
    if let Some(value) = compaction.tokens_after {
        attrs.insert("tokens_after".to_owned(), serde_json::Value::from(value));
    }
    if let Some(value) = non_empty(compaction.compaction_trajectory_id.as_deref()) {
        attrs.insert("compaction_trajectory_id".to_owned(), serde_json::Value::String(value));
    }
    let attrs_json = (!attrs.is_empty()).then(|| serde_json::to_string(&attrs)).transpose()?;
    let (truncated, original_bytes) = step
        .modified_fields
        .as_ref()
        .and_then(|mods| mods.get("compaction"))
        .and_then(|entry| entry.truncation.as_ref())
        .map_or((false, None), |info| (true, info.original_bytes));

    Ok(RawSessionEvent {
        event_seq,
        timestamp: step_ts,
        kind: "compaction".to_owned(),
        actor,
        message_seq,
        summary: non_empty(compaction.summary.as_deref()),
        source_path: source_path.map(str::to_owned),
        is_meta: step_ext.and_then(|ext| ext.is_meta),
        visibility: step_ext.and_then(|ext| ext.visibility),
        attrs_json,
        parser_version: step_ext.and_then(|ext| ext.parser_version).unwrap_or(0),
        started_at,
        ended_at,
        truncated,
        original_bytes,
        ..Default::default()
    })
}

fn derive_action_status(action: &Action) -> Option<String> {
    if action.errored == Some(true) || action.error.is_some() {
        return Some("error".to_owned());
    }
    if let Some(canonical) = action.canonical.as_ref()
        && let CanonicalActionPayload::ShellCommand { shell_command } = &canonical.payload
        && let Some(code) = shell_command.exit_code
    {
        return Some(if code == 0 { "ok" } else { "error" }.to_owned());
    }
    if action.end_time.is_some() || !action.output.is_empty() || action.errored == Some(false) {
        return Some("ok".to_owned());
    }
    None
}

fn action_output_summary(action: &Action) -> Option<String> {
    for part in &action.output {
        if let OutputContentPart::Text { text, .. } = part
            && let Some(trimmed) = non_empty(Some(text.as_str()))
        {
            return Some(trimmed);
        }
    }
    action.error.as_ref().and_then(|err| non_empty(err.message.as_deref()))
}
