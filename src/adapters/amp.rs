mod parse;
mod usage;

use parse::{env_cwd, extract_text, parse_role};

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;
use tracing::{debug, warn};

use crate::adapters::AdapterSyncContext;
use crate::adapters::events::{
    EventContext, patch_file_evidence, shell_file_evidence, tool_call_event, tool_result_event,
};
use crate::adapters::file_scan::{self, FileScanEntry, FileScanOptions, FileScanSnapshot};
use crate::adapters::json_util::{json_i64, rfc3339_ms};
use crate::adapters::paths::{file_uri_to_path, vscode_extension_storage_dirs_from};
use crate::adapters::{
    RawMessage, RawSession, ResumeCommand, ScanSettings, SourceAdapter, SyncScanOutput,
    SyncScanResult, first_timestamp,
};
use crate::types::{
    CommandEvidenceStatus, FileEvidence, FileEvidenceKind, FileOperation, RawSessionEvent, Role,
};

const SOURCE: &str = "amp";
const EXTENSION_ID: &str = "sourcegraph.amp";
const EVENT_PARSER_VERSION: u32 = 1;
const METADATA_PARSER_VERSION: u32 = 1;
const SKIP_NAMES: &[&str] = &["config.json", "settings.json", "secrets.json"];

pub(crate) struct AmpAdapter;

impl SourceAdapter for AmpAdapter {
    fn id(&self) -> &str {
        SOURCE
    }

    fn label(&self) -> &str {
        "AM"
    }

    fn usage_parser_version(&self) -> Option<u32> {
        Some(usage::USAGE_PARSER_VERSION)
    }

    fn resume_command(&self, source_id: &str) -> Option<ResumeCommand> {
        Some(ResumeCommand::new("amp", &["threads", "continue", source_id]))
    }

    fn scan(
        &self,
        context: &AdapterSyncContext,
        ScanSettings { since_ts, include_events, force }: ScanSettings,
    ) -> anyhow::Result<SyncScanOutput> {
        if force {
            return Ok(SyncScanOutput::from_sessions(
                scan_threads(&thread_roots(), None, None)?.sessions,
            ));
        }
        Ok(scan_threads_with_events(
            &thread_roots(),
            if include_events || context.is_usage_only() { None } else { since_ts },
            Some(context),
            include_events,
        )?
        .into())
    }
}

fn thread_roots() -> Vec<PathBuf> {
    thread_roots_from(
        std::env::var("AMP_THREADS_DIR").ok(),
        std::env::var("XDG_DATA_HOME").ok(),
        dirs::home_dir(),
        dirs::config_dir(),
    )
}

fn thread_roots_from(
    amp_threads_dir: Option<String>,
    xdg_data_home: Option<String>,
    home: Option<PathBuf>,
    config_dir: Option<PathBuf>,
) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Some(dir) = amp_threads_dir.as_deref().map(str::trim).filter(|value| !value.is_empty()) {
        let path = PathBuf::from(dir);
        if path.is_dir() {
            roots.push(path);
        }
    }
    let xdg = xdg_data_home
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| home.map(|home| home.join(".local/share")));
    if let Some(xdg) = xdg {
        let path = xdg.join("amp/threads");
        if path.is_dir() {
            roots.push(path);
        }
    }
    for storage in vscode_extension_storage_dirs_from(config_dir, EXTENSION_ID) {
        for name in ["threads3", "threads"] {
            let path = storage.join(name);
            if path.is_dir() {
                roots.push(path);
            }
        }
    }
    roots.sort();
    roots.dedup();
    roots
}

fn scan_threads(
    roots: &[PathBuf],
    since_ts: Option<i64>,
    context: Option<&AdapterSyncContext>,
) -> anyhow::Result<SyncScanResult> {
    scan_threads_with_events(roots, since_ts, context, false)
}

fn scan_threads_with_events(
    roots: &[PathBuf],
    since_ts: Option<i64>,
    context: Option<&AdapterSyncContext>,
    include_events: bool,
) -> anyhow::Result<SyncScanResult> {
    let empty_context = AdapterSyncContext::new(
        SOURCE.to_string(),
        Default::default(),
        Default::default(),
        Default::default(),
        Default::default(),
        Default::default(),
        Default::default(),
    );
    let context = context.unwrap_or(&empty_context);
    let known_ids: HashMap<_, _> = context
        .session_paths()
        .filter_map(|session| {
            Some((Path::new(session.source_file_path.as_deref()?), session.source_id.as_str()))
        })
        .collect();
    let entries = collect_thread_files(roots).into_iter().filter_map(|path| {
        let session_id = known_ids
            .get(path.as_path())
            .map(|id| (*id).to_string())
            .or_else(|| {
                path.file_stem()
                    .and_then(|stem| stem.to_str())
                    .filter(|stem| stem.starts_with("T-"))
                    .map(str::to_string)
            })
            .or_else(|| parse_thread_file(&path, None).ok().flatten().map(|raw| raw.source_id))?;
        Some(FileScanEntry { session_id, stat_target: path, directory: None })
    });
    let mut seen_ids = HashSet::new();
    let mut scan = SyncScanResult::default();
    for entry in entries {
        if seen_ids.contains(&entry.session_id) {
            continue;
        }
        let session_id = entry.session_id.clone();
        let track_events = include_events || !context.is_usage_only();
        let candidate = file_scan::run_file_scan_with_options_and_snapshot(
            context,
            None,
            FileScanOptions {
                usage_parser_version: Some(usage::USAGE_PARSER_VERSION),
                event_parser_version: track_events.then_some(EVENT_PARSER_VERSION),
                metadata_parser_version: track_events.then_some(METADATA_PARSER_VERSION),
                ..Default::default()
            },
            [entry],
            |entry| {
                let snapshot = file_scan::file_metadata_snapshot(&entry.stat_target)?;
                let changed_path = context.session_meta().contains_key(&entry.session_id)
                    && known_ids.get(entry.stat_target.as_path()).copied()
                        != Some(entry.session_id.as_str());
                Some(
                    FileScanSnapshot::new(snapshot.mtime_ms()?, snapshot)
                        .requiring_parse(changed_path),
                )
            },
            |entry, mtime_ms| match parse_thread_file(&entry.stat_target, Some(mtime_ms)) {
                Ok(raw) => Ok(raw),
                Err(error) => {
                    warn!("failed to parse Amp thread {}: {error}", entry.stat_target.display());
                    Ok(None)
                }
            },
        )?;
        if candidate.stats.skipped_sessions > 0
            || candidate.sessions.iter().any(|raw| {
                since_ts.is_none_or(|cutoff| raw.updated_at.is_none_or(|updated| updated >= cutoff))
            })
        {
            seen_ids.insert(session_id);
        }
        scan.absorb(candidate);
    }
    let mut by_id: HashMap<String, RawSession> = HashMap::new();
    for raw in scan.sessions {
        if since_ts.is_some_and(|cutoff| raw.updated_at.is_some_and(|updated| updated < cutoff)) {
            scan.stats.filtered_sessions += 1;
            continue;
        }
        by_id.entry(raw.source_id.clone()).or_insert(raw);
    }
    scan.sessions = by_id.into_values().collect();
    Ok(scan)
}

fn collect_thread_files(roots: &[PathBuf]) -> Vec<PathBuf> {
    let mut files = Vec::new();
    for root in roots {
        let read = match fs::read_dir(root) {
            Ok(read) => read,
            Err(err) => {
                debug!("cannot read Amp threads dir {}: {err}", root.display());
                continue;
            }
        };
        for entry in read.flatten() {
            let path = entry.path();
            if path.is_file() && is_amp_thread_file(&path) {
                files.push(path);
            }
        }
    }
    files
}

fn is_amp_thread_file(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    if !name.ends_with(".json") || SKIP_NAMES.contains(&name) {
        return false;
    }
    let parent = path.parent().and_then(|parent| parent.file_name()).and_then(|name| name.to_str());
    if matches!(parent, Some("threads" | "threads3")) {
        return true;
    }
    name == "thread.json"
        || name.starts_with("conversation")
        || name.starts_with("chat")
        || name.starts_with("T-")
}

fn parse_thread_file(
    path: &Path,
    fallback_mtime: Option<i64>,
) -> anyhow::Result<Option<RawSession>> {
    let raw = fs::read_to_string(path)?;
    let value: Value = match serde_json::from_str(&raw) {
        Ok(value) => value,
        Err(err) => {
            warn!("failed to parse Amp JSON {}: {err}", path.display());
            return Ok(None);
        }
    };
    Ok(parse_thread_value(&value, path, fallback_mtime))
}

fn parse_thread_value(
    value: &Value,
    path: &Path,
    fallback_mtime: Option<i64>,
) -> Option<RawSession> {
    let doc = value.get("thread").filter(|thread| thread.is_object()).unwrap_or(value);
    let source_id = doc
        .get("id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .or_else(|| {
            path.file_stem()
                .and_then(|stem| stem.to_str())
                .filter(|stem| *stem != "thread")
                .map(|stem| stem.to_string())
        })?;
    let messages_value = doc.get("messages").or_else(|| value.get("messages"));
    let directory = env_cwd(doc.get("env")).or_else(|| env_cwd(value.get("env")));
    let (messages, events, msg_seqs, msg_id_seqs) = parse_messages(messages_value, path);
    let created = json_i64(doc.get("created")).or_else(|| rfc3339_ms(doc.get("created")));
    let (usage_events, max_usage_ts) = usage::extract_usage_events(usage::UsageExtractInput {
        doc,
        root: value,
        messages_value,
        msg_seqs: &msg_seqs,
        msg_id_seqs: &msg_id_seqs,
        created,
        fallback_mtime,
        path,
    });
    if messages.is_empty() && events.is_empty() && usage_events.is_empty() {
        return None;
    }
    let started_at = first_timestamp(created, &messages, &usage_events, &events).unwrap_or(0);
    let updated_at = messages
        .iter()
        .filter_map(|message| message.timestamp)
        .chain(events.iter().filter_map(|event| event.timestamp))
        .chain(max_usage_ts)
        .max();
    let mut session =
        RawSession::search_only(source_id, directory, started_at, updated_at, None, messages)
            .with_events(events, EVENT_PARSER_VERSION)
            .with_usage(usage_events, usage::USAGE_PARSER_VERSION);
    session.metadata_parser_version = Some(METADATA_PARSER_VERSION);
    session.source_file_path = path.to_str().map(str::to_string);
    session.custom_title = doc
        .get("title")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|title| !title.is_empty())
        .map(str::to_string);
    Some(session)
}

type ParsedMessages =
    (Vec<RawMessage>, Vec<RawSessionEvent>, HashMap<usize, u32>, HashMap<String, u32>);

fn parse_messages(value: Option<&Value>, path: &Path) -> ParsedMessages {
    let mut messages = Vec::new();
    let mut events = Vec::new();
    let mut calls = HashMap::<String, String>::new();
    let mut msg_seqs = HashMap::new();
    let mut msg_id_seqs = HashMap::new();
    for (message_index, item) in value.and_then(Value::as_array).into_iter().flatten().enumerate() {
        let Some(role) = parse_role(item.get("role").and_then(Value::as_str).unwrap_or("")) else {
            continue;
        };
        let timestamp = json_i64(item.get("created"))
            .or_else(|| rfc3339_ms(item.get("created")))
            .or_else(|| json_i64(item.get("timestamp")))
            .or_else(|| rfc3339_ms(item.get("timestamp")))
            .or_else(|| json_i64(item.pointer("/meta/sentAt")));
        for (content_index, block) in
            item.get("content").and_then(Value::as_array).into_iter().flatten().enumerate()
        {
            let context = EventContext {
                event_seq: events.len() as u32,
                timestamp,
                source_path: path.to_str().map(str::to_string),
                source_event_id: item.get("messageId").and_then(Value::as_str).map(str::to_string),
                message_seq: messages.len().checked_sub(1).map(|seq| seq as u32),
                parser_version: EVENT_PARSER_VERSION,
            };
            let mut event = match (&role, block.get("type").and_then(Value::as_str)) {
                (Role::Assistant, Some("tool_use")) => {
                    let name = block.get("name").and_then(Value::as_str).unwrap_or("");
                    let input = block.get("input");
                    let mut event = tool_call_event(context, name.to_string(), input);
                    event.kind = "tool_call".to_string();
                    event.target = None;
                    event.tool_call_id =
                        block.get("id").and_then(Value::as_str).map(str::to_string);
                    if let Some(id) = &event.tool_call_id {
                        calls.insert(id.clone(), name.to_string());
                    }
                    if matches!(name, "Bash" | "shell_command" | "async_shell_command") {
                        event.kind = "command".to_string();
                        let (command_key, cwd_key) =
                            if name == "Bash" { ("cmd", "cwd") } else { ("command", "workdir") };
                        let command =
                            input.and_then(|input| input.get(command_key)).and_then(Value::as_str);
                        let raw_cwd = input.and_then(|input| input.get(cwd_key));
                        let cwd = raw_cwd
                            .and_then(Value::as_str)
                            .filter(|cwd| Path::new(cwd).is_absolute());
                        let (files, mut status) = command
                            .map(|command| shell_file_evidence(command, cwd))
                            .unwrap_or((Vec::new(), CommandEvidenceStatus::Unsupported));
                        if raw_cwd.is_some()
                            && cwd.is_none()
                            && status != CommandEvidenceStatus::LimitExceeded
                        {
                            status = CommandEvidenceStatus::Unsupported;
                        }
                        event.files = files;
                        event.command_evidence_status = Some(status);
                    } else if name == "apply_patch" {
                        event.files = input
                            .and_then(|input| input.get("patchText"))
                            .and_then(Value::as_str)
                            .map(patch_file_evidence)
                            .unwrap_or_default();
                    } else if matches!(name, "Read" | "edit_file" | "create_file")
                        && let Some(path) = input
                            .and_then(|input| input.get("path"))
                            .and_then(Value::as_str)
                            .filter(|path| !path.trim().is_empty())
                    {
                        event.files.push(FileEvidence::call(
                            path.to_string(),
                            if name == "Read" { FileOperation::Read } else { FileOperation::Write },
                            None,
                        ));
                    }
                    event
                }
                (Role::User, Some("tool_result")) => {
                    let id = block.get("toolUseID").and_then(Value::as_str);
                    let name = id.and_then(|id| calls.get(id)).cloned();
                    let run = block.get("run");
                    let mut event =
                        tool_result_event(context, name.clone(), run.map(Value::to_string));
                    event.tool_call_id = id.map(str::to_string);
                    event.status = run
                        .and_then(|run| run.get("status"))
                        .and_then(Value::as_str)
                        .map(str::to_string);
                    if name.as_deref() == Some("apply_patch") {
                        for file in run
                            .and_then(|run| {
                                run.pointer("/result/files")
                                    .or_else(|| run.pointer("/error/partialResult/files"))
                            })
                            .and_then(Value::as_array)
                            .into_iter()
                            .flatten()
                        {
                            if let Some(path) =
                                file.get("uri").and_then(Value::as_str).and_then(file_uri_to_path)
                            {
                                event.files.push(FileEvidence {
                                    path,
                                    operation: FileOperation::Write,
                                    kind: FileEvidenceKind::Observation,
                                    cwd: None,
                                    target: None,
                                });
                            }
                        }
                    }
                    event
                }
                _ => continue,
            };
            event.attrs_json = Some(
                serde_json::json!({
                    "messageId": item.get("messageId"),
                    "message_index": message_index,
                    "content_index": content_index,
                    "part": block
                })
                .to_string(),
            );
            events.push(event);
        }
        let content = extract_text(item.get("content"));
        if !content.is_empty() {
            let seq = messages.len() as u32;
            messages.push(RawMessage { role, content, timestamp });
            msg_seqs.insert(message_index, seq);
            if let Some(id_str) = match item.get("messageId") {
                Some(Value::String(s)) => Some(s.trim().to_string()),
                Some(Value::Number(n)) => n.as_i64().map(|v| v.to_string()),
                _ => None,
            } && !id_str.is_empty()
            {
                msg_id_seqs.insert(id_str, seq);
            }
        }
    }
    (messages, events, msg_seqs, msg_id_seqs)
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod usage_tests;
