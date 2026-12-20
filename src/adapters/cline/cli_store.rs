use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;
use tracing::debug;

use crate::adapters::AdapterSyncContext;
use crate::adapters::events::{self, EventContext};
use crate::adapters::file_scan::{self, FileScanEntry};
use crate::adapters::json_util;
use crate::adapters::paths;
use crate::adapters::{RawMessage, RawSession, ResumeCommand, SyncScanResult, first_timestamp};
use crate::types::{FileEvidence, FileEvidenceKind, FileOperation, RawSessionEvent, Role};

use super::{EVENT_PARSER_VERSION, METADATA_PARSER_VERSION, USAGE_PARSER_VERSION};

pub(super) fn resume_command(source_id: &str) -> Option<ResumeCommand> {
    let sessions_dir = resolve_sessions_dir().ok().flatten()?;
    find_messages_path(&sessions_dir, source_id)?;
    Some(ResumeCommand::new("cline", &["--id", source_id]))
}

pub(super) fn scan_uncovered(covered: &HashSet<String>) -> anyhow::Result<Vec<RawSession>> {
    let Some(sessions_dir) = resolve_sessions_dir()? else {
        return Ok(vec![]);
    };
    scan_session_dirs(&sessions_dir, covered)
}

pub(super) fn scan_for_sync(
    context: &AdapterSyncContext,
    since_ts: Option<i64>,
    covered: &HashSet<String>,
    include_events: bool,
) -> anyhow::Result<SyncScanResult> {
    let Some(sessions_dir) = resolve_sessions_dir()? else {
        return Ok(SyncScanResult {
            sessions: vec![],
            stats: Default::default(),
            observations: Vec::new(),
        });
    };
    let entries = collect_session_entries(&sessions_dir, covered);
    let effective_since = if include_events || context.is_usage_only() { None } else { since_ts };
    file_scan::run_file_scan_with_options_and_snapshot(
        context,
        effective_since,
        file_scan::FileScanOptions {
            stream_sessions: true,
            usage_parser_version: Some(USAGE_PARSER_VERSION),
            event_parser_version: include_events.then_some(EVENT_PARSER_VERSION),
            metadata_parser_version: include_events.then_some(METADATA_PARSER_VERSION),
        },
        entries,
        session_snapshot,
        parse_session_entry,
    )
}

pub(super) fn scan_session_dirs(
    sessions_dir: &Path,
    covered: &HashSet<String>,
) -> anyhow::Result<Vec<RawSession>> {
    let mut sessions = Vec::new();
    for entry in collect_session_entries(sessions_dir, covered) {
        let Some(snapshot) = session_snapshot(&entry) else {
            continue;
        };
        let mtime_ms = snapshot.effective_mtime_ms();
        let observed = entry.clone();
        let parsed = parse_session_entry(entry, mtime_ms);
        if session_snapshot(&observed).as_ref() != Some(&snapshot) {
            continue;
        }
        match parsed {
            Ok(Some(raw)) => sessions.push(raw),
            Ok(None) => {}
            Err(err) => {
                debug!("failed to parse Cline CLI session: {err}");
            }
        }
    }
    Ok(sessions)
}

fn resolve_sessions_dir() -> anyhow::Result<Option<PathBuf>> {
    let Some(data_dir) = resolve_data_dir()? else {
        return Ok(None);
    };
    let sessions_dir = data_dir.join("sessions");
    if !sessions_dir.is_dir() {
        debug!("Cline CLI sessions directory not found, skipping Cline CLI store");
        return Ok(None);
    }
    Ok(Some(sessions_dir))
}

fn resolve_data_dir() -> anyhow::Result<Option<PathBuf>> {
    if let Some(path) = env_dir("CLINE_DATA_DIR") {
        return Ok(path.is_dir().then_some(path));
    }
    if let Some(path) = env_dir("CLINE_DIR") {
        let data_dir = path.join("data");
        return Ok(data_dir.is_dir().then_some(data_dir));
    }
    paths::resolve_home_dir(
        ".cline/data",
        "Cline CLI data directory not found, skipping Cline CLI store",
    )
}

fn env_dir(name: &str) -> Option<PathBuf> {
    let value = std::env::var(name).ok()?;
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return None;
    }
    Some(PathBuf::from(trimmed))
}

pub(super) fn collect_session_entries(
    sessions_dir: &Path,
    covered: &HashSet<String>,
) -> Vec<FileScanEntry> {
    let mut entries = Vec::new();
    let read = match fs::read_dir(sessions_dir) {
        Ok(read) => read,
        Err(err) => {
            debug!("cannot read {}: {err}", sessions_dir.display());
            return entries;
        }
    };
    for session in read.flatten() {
        let session_path = session.path();
        if !session_path.is_dir() {
            continue;
        }
        let Some(session_id) = session_path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        if covered.contains(session_id) {
            continue;
        }
        let Some(messages_path) = find_messages_path(sessions_dir, session_id) else {
            continue;
        };
        entries.push(FileScanEntry {
            session_id: session_id.to_string(),
            stat_target: messages_path,
            directory: None,
        });
    }
    entries
}

fn find_messages_path(sessions_dir: &Path, session_id: &str) -> Option<PathBuf> {
    let path = sessions_dir.join(session_id).join(format!("{session_id}.messages.json"));
    path.is_file().then_some(path)
}

pub(super) fn session_snapshot(
    entry: &FileScanEntry,
) -> Option<file_scan::FileScanSnapshot<Vec<Option<file_scan::FileMetadataSnapshot>>>> {
    let primary = file_scan::file_metadata_snapshot(&entry.stat_target)?;
    let sidecar = entry.stat_target.parent().and_then(|dir| {
        file_scan::file_metadata_snapshot(&dir.join(format!("{}.json", entry.session_id)))
    });
    let effective_mtime = primary
        .mtime_ms()?
        .max(sidecar.as_ref().and_then(file_scan::FileMetadataSnapshot::mtime_ms).unwrap_or(0));
    Some(file_scan::FileScanSnapshot::new(effective_mtime, vec![Some(primary), sidecar]))
}

pub(super) fn parse_session_entry(
    entry: FileScanEntry,
    mtime_ms: i64,
) -> anyhow::Result<Option<RawSession>> {
    parse_session(&entry.stat_target, &entry.session_id, mtime_ms)
}

pub(super) fn parse_session(
    messages_path: &Path,
    session_id: &str,
    mtime_ms: i64,
) -> anyhow::Result<Option<RawSession>> {
    let (root, messages, mut events, message_seqs) = match load_records(messages_path) {
        Ok(parsed) => parsed,
        Err(err) => {
            debug!("failed to parse Cline CLI messages {}: {err}", messages_path.display());
            return Ok(None);
        }
    };
    let manifest = messages_path
        .parent()
        .map(|dir| dir.join(format!("{session_id}.json")))
        .and_then(|path| read_json(&path));
    let usage_events = super::usage::extract_cli_usage(
        &root,
        manifest.as_ref(),
        messages_path,
        &message_seqs,
        mtime_ms,
    );
    if messages.is_empty() && events.is_empty() && usage_events.is_empty() {
        return Ok(None);
    }

    let manifest_started =
        manifest.as_ref().and_then(|value| json_util::rfc3339_ms(value.get("started_at")));
    let started_at =
        first_timestamp(manifest_started, &messages, &usage_events, &events).unwrap_or(0);
    let directory = manifest.as_ref().and_then(directory_from_manifest);
    let custom_title = manifest.as_ref().and_then(title_from_manifest);

    let event_cwd = manifest
        .as_ref()
        .and_then(|value| value.get("cwd"))
        .and_then(Value::as_str)
        .filter(|cwd| !cwd.trim().is_empty())
        .map(str::to_string);
    for event in &mut events {
        for file in &mut event.files {
            if file.kind != FileEvidenceKind::Command {
                file.cwd = event_cwd.clone();
            }
        }
    }
    let mut raw = RawSession::search_only(
        session_id.to_string(),
        directory,
        started_at,
        Some(mtime_ms),
        Some("cli".to_string()),
        messages,
    );
    raw = raw
        .with_events(events, EVENT_PARSER_VERSION)
        .with_usage(usage_events, USAGE_PARSER_VERSION);
    raw.metadata_parser_version = Some(METADATA_PARSER_VERSION);
    raw.refresh_session_on_metadata_backfill = true;
    raw.source_file_path = messages_path.to_str().map(str::to_string);
    raw.custom_title = custom_title;
    Ok(Some(raw))
}

type LoadedCliRecords = (Value, Vec<RawMessage>, Vec<RawSessionEvent>, HashMap<usize, u32>);

fn load_records(path: &Path) -> anyhow::Result<LoadedCliRecords> {
    let root = read_json(path).ok_or_else(|| anyhow::anyhow!("unreadable messages file"))?;
    let Some(messages) = root.get("messages").and_then(Value::as_array) else {
        return Ok((root, vec![], vec![], HashMap::new()));
    };

    let mut result = Vec::new();
    let mut events = Vec::new();
    let mut message_seqs = HashMap::new();
    for (index, message) in messages.iter().enumerate() {
        append_tool_events(
            message,
            index,
            path,
            result.len().checked_sub(1).map(|seq| seq as u32),
            &mut events,
        );
        let role = match message.get("role").and_then(Value::as_str) {
            Some("user") => Role::User,
            Some("assistant") => Role::Assistant,
            _ => continue,
        };
        let Some(content) = extract_message_text(message) else {
            continue;
        };
        let timestamp = json_util::json_i64(message.get("ts"));
        let seq = result.len() as u32;
        result.push(RawMessage { role, content, timestamp });
        message_seqs.insert(index, seq);
    }
    Ok((root, result, events, message_seqs))
}

pub(super) fn append_tool_events(
    message: &Value,
    index: usize,
    path: &Path,
    message_seq: Option<u32>,
    events: &mut Vec<RawSessionEvent>,
) {
    let role = message.get("role").and_then(Value::as_str);
    if let Some(parts) = message.get("content").and_then(Value::as_array) {
        for (part_index, part) in parts.iter().enumerate() {
            let context = EventContext {
                event_seq: events.len() as u32,
                timestamp: json_util::json_i64(message.get("ts")),
                source_path: path.to_str().map(str::to_string),
                source_event_id: Some(format!(
                    "{}:{index}:{part_index}",
                    message.get("id").and_then(Value::as_str).unwrap_or("message")
                )),
                message_seq,
                parser_version: EVENT_PARSER_VERSION,
            };
            let mut event = match (role, part.get("type").and_then(Value::as_str)) {
                (Some("assistant"), Some("tool_use")) => {
                    let name = part.get("name").and_then(Value::as_str).unwrap_or("tool");
                    let input = part.get("input");
                    let mut event = events::tool_call_event(context, name.to_string(), input);
                    event.kind = "tool_call".to_string();
                    event.target = None;
                    event.tool_call_id = part.get("id").and_then(Value::as_str).map(str::to_string);
                    if matches!(name, "read_files" | "read_file") {
                        if let Some(input) = input {
                            let requests = input.get("files").unwrap_or(input);
                            let requests = requests
                                .as_array()
                                .map(Vec::as_slice)
                                .unwrap_or_else(|| std::slice::from_ref(requests));
                            for request in requests {
                                let path = request.get("path").and_then(Value::as_str);
                                if let Some(path) = path.filter(|path| !path.trim().is_empty()) {
                                    event.files.push(FileEvidence::call(
                                        path.to_string(),
                                        FileOperation::Read,
                                        None,
                                    ));
                                }
                            }
                        }
                    } else if name == "apply_diff"
                        && input.and_then(|value| value.get("path")).is_none()
                    {
                        if let Some(files) =
                            input.and_then(|value| value.get("files")).and_then(Value::as_array)
                        {
                            for file in files {
                                if let Some(path) = file
                                    .get("path")
                                    .and_then(Value::as_str)
                                    .filter(|path| !path.trim().is_empty())
                                {
                                    event.files.push(FileEvidence::call(
                                        path.to_string(),
                                        FileOperation::Write,
                                        None,
                                    ));
                                }
                            }
                        }
                    } else if matches!(
                        name,
                        "editor"
                            | "write_to_file"
                            | "replace_in_file"
                            | "apply_diff"
                            | "insert_content"
                    ) {
                        if let Some(path) = input
                            .and_then(|value| value.get("path"))
                            .and_then(Value::as_str)
                            .filter(|path| !path.trim().is_empty())
                        {
                            event.files.push(FileEvidence::call(
                                path.to_string(),
                                FileOperation::Write,
                                None,
                            ));
                        }
                    } else if name == "apply_patch"
                        && let Some(patch) =
                            input.and_then(|value| value.get("input")).and_then(Value::as_str)
                    {
                        event.files = events::patch_file_evidence(patch);
                    }
                    event.target = event.files.first().map(|file| file.path.clone());
                    if name == "execute_command"
                        && let Some(command) =
                            input.and_then(|input| input.get("command")).and_then(Value::as_str)
                    {
                        let cwd = input
                            .and_then(|input| input.get("cwd"))
                            .and_then(Value::as_str)
                            .filter(|path| crate::utils::recorded_absolute(path));
                        let (files, status) = events::shell_file_evidence(command, cwd);
                        event.kind = "command".to_string();
                        event.target = Some(command.to_string());
                        event.files = files;
                        event.command_evidence_status = Some(status);
                    }
                    event
                }
                (Some("user"), Some("tool_result")) => {
                    let mut event = events::tool_result_event(
                        context,
                        None,
                        part.get("content").map(|value| {
                            value.as_str().map(str::to_string).unwrap_or_else(|| value.to_string())
                        }),
                    );
                    event.tool_call_id =
                        part.get("tool_use_id").and_then(Value::as_str).map(str::to_string);
                    event.status = part
                        .get("is_error")
                        .and_then(Value::as_bool)
                        .map(|failed| if failed { "error" } else { "success" }.to_string());
                    event
                }
                _ => continue,
            };
            event.attrs_json = Some(message.to_string());
            event.is_meta = message.get("isSummary").and_then(Value::as_bool);
            events.push(event);
        }
    }
}

fn extract_message_text(message: &Value) -> Option<String> {
    match message.get("content") {
        Some(Value::String(text)) => {
            let text = unwrap_user_input(text);
            (!text.trim().is_empty()).then_some(text)
        }
        Some(Value::Array(parts)) => {
            let mut texts = Vec::new();
            for part in parts {
                if part.get("type").and_then(Value::as_str) != Some("text") {
                    continue;
                }
                let Some(text) = part.get("text").and_then(Value::as_str) else {
                    continue;
                };
                let text = unwrap_user_input(text);
                if !text.trim().is_empty() {
                    texts.push(text);
                }
            }
            if texts.is_empty() { None } else { Some(texts.join("\n")) }
        }
        _ => None,
    }
}

fn unwrap_user_input(text: &str) -> String {
    let trimmed = text.trim();
    let Some(rest) = trimmed.strip_prefix("<user_input") else {
        return trimmed.to_string();
    };
    let Some(start) = rest.find('>') else {
        return trimmed.to_string();
    };
    let Some(inner) = rest[start + 1..].strip_suffix("</user_input>") else {
        return trimmed.to_string();
    };
    inner.to_string()
}

fn directory_from_manifest(manifest: &Value) -> Option<String> {
    ["workspace_root", "cwd"].into_iter().find_map(|field| {
        manifest
            .get(field)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
    })
}

fn title_from_manifest(manifest: &Value) -> Option<String> {
    manifest
        .get("metadata")
        .and_then(|metadata| metadata.get("title"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|title| !title.is_empty())
        .map(str::to_string)
}

fn read_json(path: &Path) -> Option<Value> {
    let content = fs::read_to_string(path).ok()?;
    serde_json::from_str(&content).ok()
}
