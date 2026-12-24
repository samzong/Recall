mod cli_store;
#[cfg(test)]
mod cli_store_tests;
mod legacy;
#[cfg(test)]
mod tests;
mod usage;
#[cfg(test)]
mod usage_tests;

pub(crate) use usage::{TaskDialect, USAGE_PARSER_VERSION};

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;
use tracing::debug;

use crate::adapters::AdapterSyncContext;
use crate::adapters::events::{self, EventContext};
use crate::adapters::file_scan::{self, FileScanEntry};
use crate::adapters::json_util;
use crate::adapters::paths;
use crate::adapters::{
    RawMessage, RawSession, ResumeCommand, ScanSettings, SourceAdapter, SyncScanOutput,
    SyncScanResult, first_timestamp,
};
use crate::types::{FileEvidence, FileEvidenceKind, FileOperation, RawSessionEvent, Role};

event_version!(2, pub(super));
pub(super) const METADATA_PARSER_VERSION: u32 = 1;

const CLINE_EXTENSION_ID: &str = "saoudrizwan.claude-dev";

pub(crate) struct ClineAdapter;

impl SourceAdapter for ClineAdapter {
    fn id(&self) -> &str {
        "cline"
    }

    fn label(&self) -> &str {
        "CL"
    }

    fn usage_parser_version(&self) -> Option<u32> {
        Some(USAGE_PARSER_VERSION)
    }

    fn resume_command(&self, source_id: &str) -> Option<ResumeCommand> {
        cli_store::resume_command(source_id)
    }

    fn scan(
        &self,
        context: &AdapterSyncContext,
        ScanSettings { since_ts, include_events, force }: ScanSettings,
    ) -> anyhow::Result<SyncScanOutput> {
        if force {
            return Ok(SyncScanOutput::from_sessions(append_cli_store_sessions(scan_task_dirs(
                &resolve_tasks_dirs(),
                TaskDialect::Cline,
            )?)?));
        }
        let mut result = scan_task_dirs_for_sync(
            &resolve_tasks_dirs(),
            context,
            since_ts,
            include_events,
            TaskDialect::Cline,
        )?;
        let covered = legacy::ids_covered_by_plugin(context, &result.sessions);
        legacy::merge_scan_results(
            &mut result,
            cli_store::scan_for_sync(context, since_ts, &covered, include_events)?,
        );
        Ok(result.into())
    }
}

pub(crate) fn scan_task_dirs(
    tasks_dirs: &[PathBuf],
    dialect: TaskDialect,
) -> anyhow::Result<Vec<RawSession>> {
    let mut sessions = Vec::new();
    for entry in legacy::collect_all_entries(tasks_dirs) {
        let Some(snapshot) = legacy::task_snapshot(&entry) else {
            continue;
        };
        let observed = entry.clone();
        let raw = parse_cline_task(entry, snapshot.effective_mtime_ms(), dialect)?;
        if legacy::task_snapshot(&observed).as_ref() != Some(&snapshot) {
            continue;
        }
        if let Some(raw) = raw {
            sessions.push(raw);
        }
    }
    Ok(sessions)
}

pub(crate) fn scan_task_dirs_for_sync(
    tasks_dirs: &[PathBuf],
    context: &AdapterSyncContext,
    since_ts: Option<i64>,
    include_events: bool,
    dialect: TaskDialect,
) -> anyhow::Result<SyncScanResult> {
    let entries = legacy::collect_all_entries(tasks_dirs);
    let effective_since = if include_events || context.is_usage_only() { None } else { since_ts };
    file_scan::run_file_scan_with_options_and_snapshot(
        context,
        effective_since,
        file_scan::FileScanOptions {
            usage_parser_version: Some(USAGE_PARSER_VERSION),
            event_parser_version: include_events.then_some(EVENT_PARSER_VERSION),
            metadata_parser_version: include_events.then_some(METADATA_PARSER_VERSION),
            ..Default::default()
        },
        entries,
        legacy::task_snapshot,
        |entry, mtime_ms| parse_cline_task(entry, mtime_ms, dialect),
    )
}

fn resolve_tasks_dirs() -> Vec<PathBuf> {
    let dirs = paths::vscode_extension_task_dirs(CLINE_EXTENSION_ID);
    if dirs.is_empty() {
        debug!("Cline tasks directory not found, skipping Cline");
    }
    dirs
}

fn warn_invalid_records(path: &Path, error: &serde_json::Error) {
    tracing::warn!(
        "invalid Cline records in {} at line {}, column {}",
        path.display(),
        error.line(),
        error.column()
    );
}

fn parse_cline_task(
    entry: FileScanEntry,
    mtime_ms: i64,
    dialect: TaskDialect,
) -> anyhow::Result<Option<RawSession>> {
    let Some(task_dir) = entry.stat_target.parent() else {
        return Ok(None);
    };
    let ui_path = task_dir.join("ui_messages.json");
    let api_path = task_dir.join("api_conversation_history.json");
    let ui_values: Option<Vec<Value>> = if ui_path.is_file() {
        let Some(data) = crate::adapters::session_file(&ui_path, fs::read(&ui_path))? else {
            return Ok(None);
        };
        match serde_json::from_slice::<Vec<Value>>(&data) {
            Ok(values) => Some(values),
            Err(e) => {
                warn_invalid_records(&ui_path, &e);
                return Ok(None);
            }
        }
    } else {
        None
    };

    let (messages, mut events, ui_message_seqs) = match ui_values.as_deref() {
        Some(values) => parse_ui_records(values, &ui_path),
        None => (Vec::new(), Vec::new(), HashMap::new()),
    };

    let mut api_text = None;
    if api_path.is_file() {
        let Some(text) = crate::adapters::session_file(&api_path, fs::read_to_string(&api_path))?
        else {
            return Ok(None);
        };
        let records = match serde_json::from_str::<Vec<Value>>(&text) {
            Ok(records) => records,
            Err(error) => {
                warn_invalid_records(&api_path, &error);
                return Ok(None);
            }
        };
        let cwd = legacy::read_history_workspace(&task_dir.join("history_item.json"))
            .or_else(|| legacy::read_history_workspace(&task_dir.join("history.json")));
        for (index, record) in records.iter().enumerate() {
            let start = events.len();
            cli_store::append_tool_events(record, index, &api_path, None, &mut events);
            if events.len() == start
                && matches!(record.get("role").and_then(Value::as_str), Some("assistant" | "user"))
            {
                legacy::append_legacy_api_events(record, index, &api_path, &mut events);
            }
            for event in &mut events[start..] {
                for file in &mut event.files {
                    if file.kind != FileEvidenceKind::Command {
                        file.cwd.clone_from(&cwd);
                    }
                }
            }
        }
        api_text = Some(text);
    }

    let raw_started = legacy::task_started_at(&entry, &messages);
    let usage_events = usage::extract_task_usage(usage::TaskUsageInput {
        ui_records: ui_values.as_deref(),
        api_text: api_text.as_deref(),
        task_dir,
        dialect,
        started_at: raw_started,
        mtime_ms,
        ui_path: &ui_path,
        message_seqs: &ui_message_seqs,
    });

    if messages.is_empty() && events.is_empty() && usage_events.is_empty() {
        return Ok(None);
    }

    let started_at = first_timestamp(
        (raw_started > 0).then_some(raw_started),
        &messages,
        &usage_events,
        &events,
    )
    .unwrap_or(0);
    let directory = legacy::extract_directory(&entry.stat_target);
    let source_file_path = entry.stat_target.to_str().map(str::to_string);

    let mut raw = RawSession::search_only(
        entry.session_id,
        directory,
        started_at,
        Some(mtime_ms),
        None,
        messages,
    );
    raw = raw
        .with_events(events, EVENT_PARSER_VERSION)
        .with_usage(usage_events, USAGE_PARSER_VERSION);
    raw.metadata_parser_version = Some(METADATA_PARSER_VERSION);
    raw.refresh_session_on_metadata_backfill = true;
    raw.source_file_path = source_file_path;
    Ok(Some(raw))
}

#[cfg(test)]
fn load_ui_messages(path: &Path) -> anyhow::Result<Vec<RawMessage>> {
    load_ui_records(path).map(|(messages, _)| messages)
}

#[cfg(test)]
fn load_ui_records(path: &Path) -> anyhow::Result<(Vec<RawMessage>, Vec<RawSessionEvent>)> {
    let content = fs::read_to_string(path)?;
    let values: Vec<Value> = serde_json::from_str(&content)?;
    let (messages, events, _) = parse_ui_records(&values, path);
    Ok((messages, events))
}

fn parse_ui_records(
    messages: &[Value],
    path: &Path,
) -> (Vec<RawMessage>, Vec<RawSessionEvent>, HashMap<usize, u32>) {
    let mut result = Vec::new();
    let mut user_input_seen = false;
    let mut events = Vec::new();
    let mut message_seqs = HashMap::new();
    let cwd = path.parent().and_then(|parent| {
        legacy::read_history_workspace(&parent.join("history_item.json"))
            .or_else(|| legacy::read_history_workspace(&parent.join("history.json")))
    });

    for (index, msg) in messages.iter().enumerate() {
        if let Some(seq) = result.len().checked_sub(1).map(crate::adapters::sequence) {
            message_seqs.insert(index, seq);
        }
        let event_start = events.len();
        let record_type = msg.get("type").and_then(Value::as_str).unwrap_or("");
        let category = msg.get(record_type).and_then(Value::as_str).unwrap_or("");
        let discussion = match record_type {
            "say" => matches!(
                category,
                "task"
                    | "text"
                    | "user_feedback"
                    | "reasoning"
                    | "completion_result"
                    | "plan_completion_result"
                    | "task_progress"
            ),
            "ask" => matches!(
                category,
                "" | "followup" | "plan_mode_respond" | "act_mode_respond" | "completion_result"
            ),
            "question" => true,
            _ => false,
        };
        if matches!(msg.get("type").and_then(Value::as_str), Some("ask" | "say"))
            && (msg.get("ask").and_then(Value::as_str) == Some("tool")
                || msg.get("say").and_then(Value::as_str) == Some("tool"))
            && let Some(tool) = msg
                .get("text")
                .and_then(Value::as_str)
                .and_then(|text| serde_json::from_str::<Value>(text).ok())
            && let Some(name) = tool.get("tool").and_then(Value::as_str)
        {
            let mut event = events::tool_call_event(
                EventContext {
                    event_seq: crate::adapters::sequence(events.len()),
                    timestamp: json_util::json_i64(msg.get("ts")),
                    source_path: path.to_str().map(str::to_string),
                    source_event_id: Some(format!(
                        "ui_messages:{index}:{}",
                        msg.get("ts").unwrap_or(&Value::Null)
                    )),
                    message_seq: result.len().checked_sub(1).map(crate::adapters::sequence),
                    parser_version: EVENT_PARSER_VERSION,
                },
                name.to_string(),
                Some(&tool),
            );
            event.kind = "approval".to_string();
            event.target = None;
            let operation = match name {
                "readFile" => Some(FileOperation::Read),
                "editedExistingFile" | "newFileCreated" | "appliedDiff" => {
                    Some(FileOperation::Write)
                }
                "fileDeleted" => Some(FileOperation::Delete),
                _ => None,
            };
            if let Some(operation) = operation
                && msg.get("partial").and_then(Value::as_bool) != Some(true)
            {
                let files = tool
                    .get("batchFiles")
                    .and_then(Value::as_array)
                    .map(Vec::as_slice)
                    .filter(|_| name == "readFile")
                    .unwrap_or_else(|| std::slice::from_ref(&tool));
                for file in files {
                    if let Some(path) = file
                        .get("path")
                        .and_then(Value::as_str)
                        .filter(|path| !path.trim().is_empty())
                    {
                        event.files.push(FileEvidence::call(
                            path.to_string(),
                            operation.clone(),
                            cwd.clone(),
                        ));
                    }
                }
                event.target = event.files.first().map(|file| file.path.clone());
            }
            event.attrs_json = Some(msg.to_string());
            events.push(event);
        }
        if !discussion {
            if events.len() == event_start {
                let mut event = events::tool_call_event(
                    EventContext {
                        event_seq: crate::adapters::sequence(events.len()),
                        timestamp: json_util::json_i64(msg.get("ts")),
                        source_path: path.to_str().map(str::to_string),
                        source_event_id: Some(format!(
                            "ui_messages:{index}:{}",
                            msg.get("ts").unwrap_or(&Value::Null)
                        )),
                        message_seq: result.len().checked_sub(1).map(crate::adapters::sequence),
                        parser_version: EVENT_PARSER_VERSION,
                    },
                    category.to_string(),
                    msg.get("text"),
                );
                event.kind =
                    if record_type == "ask" { "approval" } else { "observation" }.to_string();
                event.target = None;
                if category == "command"
                    && let Some(command) = msg.get("text").and_then(Value::as_str)
                {
                    let (files, status) = events::shell_file_evidence(command, None);
                    event.files = files;
                    event.command_evidence_status = Some(status);
                }
                event.attrs_json = Some(msg.to_string());
                events.push(event);
            }
            continue;
        }
        let msg_type = msg.get("type").and_then(|v| v.as_str()).unwrap_or("");
        match msg_type {
            "say" => {
                let say_type = msg.get("say").and_then(|v| v.as_str()).unwrap_or("");
                match say_type {
                    "task" => {
                        if let Some(text) = extract_text(msg) {
                            let timestamp = msg.get("ts").and_then(Value::as_i64);
                            result.push(RawMessage {
                                role: Role::User,
                                content: text,
                                timestamp,
                                ..Default::default()
                            });
                            user_input_seen = true;
                        }
                    }
                    "text" => {
                        if let Some(text) = extract_text(msg) {
                            if text.trim().is_empty() {
                                continue;
                            }
                            let role = if user_input_seen {
                                Role::Assistant
                            } else {
                                user_input_seen = true;
                                Role::User
                            };
                            let timestamp = msg.get("ts").and_then(Value::as_i64);
                            result.push(RawMessage {
                                role,
                                content: text,
                                timestamp,
                                ..Default::default()
                            });
                        }
                    }
                    "user_feedback" => {
                        if let Some(text) = extract_text(msg) {
                            let timestamp = msg.get("ts").and_then(Value::as_i64);
                            result.push(RawMessage {
                                role: Role::User,
                                content: text,
                                timestamp,
                                ..Default::default()
                            });
                        }
                    }
                    "reasoning"
                    | "completion_result"
                    | "plan_completion_result"
                    | "task_progress" => {
                        if let Some(text) = extract_text(msg) {
                            if text.trim().is_empty() {
                                continue;
                            }
                            let timestamp = msg.get("ts").and_then(Value::as_i64);
                            result.push(RawMessage {
                                role: Role::Assistant,
                                content: text,
                                timestamp,
                                ..Default::default()
                            });
                        }
                    }
                    _ => {}
                }
            }
            "ask" => {
                if let Some(text) = extract_text(msg) {
                    let timestamp = msg.get("ts").and_then(Value::as_i64);
                    result.push(RawMessage {
                        role: Role::Assistant,
                        content: text,
                        timestamp,
                        ..Default::default()
                    });
                }
            }
            "question" => {
                if let Some(text) =
                    msg.get("question").and_then(|v| v.as_str()).map(ToString::to_string)
                {
                    let timestamp = msg.get("ts").and_then(Value::as_i64);
                    result.push(RawMessage {
                        role: Role::Assistant,
                        content: text,
                        timestamp,
                        ..Default::default()
                    });
                }
            }
            _ => {}
        }
    }

    (result, events, message_seqs)
}

fn extract_text(msg: &Value) -> Option<String> {
    msg.get("text").and_then(|v| v.as_str()).map(ToString::to_string)
}

fn append_cli_store_sessions(mut sessions: Vec<RawSession>) -> anyhow::Result<Vec<RawSession>> {
    let covered = sessions.iter().map(|session| session.source_id.clone()).collect();
    sessions.extend(cli_store::scan_uncovered(&covered)?);
    Ok(sessions)
}
