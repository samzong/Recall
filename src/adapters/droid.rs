use std::collections::HashSet;
use std::fs;
use std::io::BufRead;
use std::path::{Path, PathBuf};

use serde_json::Value;
use tracing::warn;
use walkdir::WalkDir;

use crate::adapters::AdapterSyncContext;
use crate::adapters::events::{
    EventContext, shell_file_evidence, tool_call_event, tool_result_event,
};
use crate::adapters::file_scan::{self, FileMetadataSnapshot, FileScanEntry, FileScanOptions};
use crate::adapters::json_util::{json_i64, jsonl_indexed, rfc3339_ms};
use crate::adapters::usage::usage_count;
use crate::adapters::{
    InventoryIssue, RawMessage, RawSession, ResumeCommand, SourceAdapter, SyncScanOutput,
    SyncScanResult, first_timestamp,
};
use crate::types::{FileEvidence, FileOperation, RawUsageEvent, Role};

const USAGE_PARSER_VERSION: u32 = 2;
const EVENT_PARSER_VERSION: u32 = 1;

pub(crate) struct DroidAdapter;

impl SourceAdapter for DroidAdapter {
    fn id(&self) -> &str {
        "droid"
    }

    fn label(&self) -> &str {
        "DR"
    }

    fn usage_parser_version(&self) -> Option<u32> {
        Some(USAGE_PARSER_VERSION)
    }

    fn resume_command(&self, source_id: &str) -> Option<ResumeCommand> {
        Some(ResumeCommand::new("droid", &["--resume", source_id]))
    }

    fn start_command(&self, prompt: String) -> Option<ResumeCommand> {
        Some(crate::adapters::prompt_start("droid", prompt))
    }

    fn scan(&self) -> anyhow::Result<Vec<RawSession>> {
        let Some(sessions_dir) = resolve_sessions_dir() else {
            return Ok(vec![]);
        };
        scan_droid_sessions(&sessions_dir)
    }

    fn scan_for_sync(
        &self,
        context: &AdapterSyncContext,
        since_ts: Option<i64>,
        include_events: bool,
    ) -> anyhow::Result<Option<SyncScanResult>> {
        let Some(sessions_dir) = resolve_sessions_dir() else {
            return Ok(Some(SyncScanResult {
                sessions: vec![],
                stats: Default::default(),
                observations: Vec::new(),
            }));
        };
        Ok(Some(file_scan::run_file_scan_with_options_and_snapshot(
            context,
            since_ts,
            FileScanOptions {
                stream_sessions: true,
                usage_parser_version: Some(USAGE_PARSER_VERSION),
                event_parser_version: include_events.then_some(EVENT_PARSER_VERSION),
                metadata_parser_version: None,
            },
            collect_session_entries(&sessions_dir),
            droid_session_snapshot,
            |entry, mtime| parse_droid_session_file(entry, mtime, include_events),
        )?))
    }

    fn scan_for_sync_output(
        &self,
        context: &AdapterSyncContext,
        since_ts: Option<i64>,
        include_events: bool,
        force: bool,
    ) -> anyhow::Result<Option<SyncScanOutput>> {
        let Some(sessions_dir) = resolve_sessions_dir() else {
            return Ok(Some(file_scan::reconcile::unavailable_scan_output(context)));
        };
        Ok(Some(scan_droid_for_sync_output(
            &sessions_dir,
            context,
            since_ts,
            include_events,
            force,
        )?))
    }
}

pub(crate) fn scan_droid_for_sync_output(
    sessions_dir: &Path,
    context: &AdapterSyncContext,
    since_ts: Option<i64>,
    include_events: bool,
    force: bool,
) -> anyhow::Result<SyncScanOutput> {
    let (entries, issues) = collect_session_entries_with_issues(sessions_dir);
    let mut live: HashSet<String> = entries.iter().map(|entry| entry.session_id.clone()).collect();
    let live_files: HashSet<PathBuf> =
        entries.iter().map(|entry| entry.stat_target.clone()).collect();
    let scan = context.scoped_force(force, || {
        file_scan::run_file_scan_with_options_and_snapshot(
            context,
            since_ts,
            FileScanOptions {
                stream_sessions: true,
                usage_parser_version: Some(USAGE_PARSER_VERSION),
                event_parser_version: include_events.then_some(EVENT_PARSER_VERSION),
                metadata_parser_version: None,
            },
            entries,
            droid_session_snapshot,
            |entry, mtime| parse_droid_session_file(entry, mtime, include_events),
        )
    })?;
    file_scan::reconcile::retain_live_indexed_paths(&mut live, context, &live_files);
    file_scan::reconcile::retain_outside_scanned_roots(
        &mut live,
        context,
        &[sessions_dir.to_path_buf()],
    );
    Ok(SyncScanOutput {
        scan,
        reconcile: Some(file_scan::reconcile::build_reconcile_plan(live, issues)),
    })
}

fn resolve_sessions_dir() -> Option<PathBuf> {
    resolve_sessions_dir_from(std::env::var("DROID_SESSIONS_DIR").ok(), dirs::home_dir())
}

fn resolve_sessions_dir_from(env_dir: Option<String>, home: Option<PathBuf>) -> Option<PathBuf> {
    if let Some(raw) = env_dir.as_deref().map(str::trim).filter(|value| !value.is_empty()) {
        let dir = expand_user_path(raw, home.as_deref());
        if !dir.is_dir() {
            tracing::debug!("DROID_SESSIONS_DIR not found, skipping Droid");
            return None;
        }
        return Some(dir);
    }
    let home = home?;
    let dir = home.join(".factory/sessions");
    if !dir.is_dir() {
        tracing::debug!("~/.factory/sessions not found, skipping Droid");
        return None;
    }
    Some(dir)
}

fn expand_user_path(raw: &str, home: Option<&Path>) -> PathBuf {
    if raw == "~" {
        return home.map(Path::to_path_buf).unwrap_or_else(|| PathBuf::from(raw));
    }
    if let Some(rest) = raw.strip_prefix("~/").or_else(|| raw.strip_prefix("~\\")) {
        return home.map(|home| home.join(rest)).unwrap_or_else(|| PathBuf::from(raw));
    }
    PathBuf::from(raw)
}

fn scan_droid_sessions(sessions_dir: &Path) -> anyhow::Result<Vec<RawSession>> {
    let mut sessions = Vec::new();
    for entry in collect_session_entries(sessions_dir) {
        let Some(snapshot) = droid_session_snapshot(&entry) else {
            continue;
        };
        if let Some(raw) =
            parse_droid_session_file(entry.clone(), snapshot.effective_mtime_ms(), true)?
            && droid_session_snapshot(&entry).as_ref() == Some(&snapshot)
        {
            sessions.push(raw);
        }
    }
    Ok(sessions)
}

fn collect_session_entries(sessions_dir: &Path) -> Vec<FileScanEntry> {
    collect_session_entries_with_issues(sessions_dir).0
}

fn collect_session_entries_with_issues(
    sessions_dir: &Path,
) -> (Vec<FileScanEntry>, Vec<InventoryIssue>) {
    let mut entries = Vec::new();
    let mut issues = Vec::new();
    match fs::metadata(sessions_dir) {
        Ok(meta) if meta.is_dir() => {}
        Ok(_) => {
            issues.push(InventoryIssue {
                path: sessions_dir.to_path_buf(),
                category: std::io::ErrorKind::Other,
            });
            return (entries, issues);
        }
        Err(error) => {
            issues
                .push(InventoryIssue { path: sessions_dir.to_path_buf(), category: error.kind() });
            return (entries, issues);
        }
    }

    for dir_entry in WalkDir::new(sessions_dir).max_depth(3) {
        let dir_entry = match dir_entry {
            Ok(entry) => entry,
            Err(error) => {
                issues.push(InventoryIssue {
                    path: error.path().unwrap_or(sessions_dir).to_path_buf(),
                    category: error.io_error().map_or(std::io::ErrorKind::Other, |io| io.kind()),
                });
                continue;
            }
        };
        let path = dir_entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        if name.starts_with('.') || !name.ends_with(".jsonl") {
            continue;
        }
        let Some(session_id) =
            path.file_stem().and_then(|stem| stem.to_str()).filter(|id| !id.is_empty())
        else {
            continue;
        };
        entries.push(FileScanEntry {
            session_id: session_id.to_string(),
            stat_target: path.to_path_buf(),
            directory: None,
        });
    }
    (entries, issues)
}

fn settings_path(jsonl: &Path) -> PathBuf {
    let stem = jsonl.file_stem().and_then(|stem| stem.to_str()).unwrap_or_default();
    jsonl.with_file_name(format!("{stem}.settings.json"))
}

#[derive(Debug, PartialEq, Eq)]
struct DroidSessionSnapshot {
    jsonl: FileMetadataSnapshot,
    settings: Option<FileMetadataSnapshot>,
}

fn droid_session_snapshot(
    entry: &FileScanEntry,
) -> Option<file_scan::FileScanSnapshot<DroidSessionSnapshot>> {
    let jsonl = file_scan::file_metadata_snapshot(&entry.stat_target)?;
    let settings = file_scan::file_metadata_snapshot(&settings_path(&entry.stat_target));
    let settings_mtime = settings.as_ref().and_then(FileMetadataSnapshot::mtime_ms);
    let effective_mtime_ms = match (jsonl.mtime_ms()?, settings_mtime) {
        (jsonl_mtime, Some(settings_mtime)) => jsonl_mtime.max(settings_mtime),
        (jsonl_mtime, None) => jsonl_mtime,
    };
    Some(file_scan::FileScanSnapshot::new(
        effective_mtime_ms,
        DroidSessionSnapshot { jsonl, settings },
    ))
}

fn parse_droid_session_file(
    entry: FileScanEntry,
    mtime_ms: i64,
    include_events: bool,
) -> anyhow::Result<Option<RawSession>> {
    match parse_droid_session_file_impl(&entry, mtime_ms, include_events) {
        Ok(raw) => Ok(raw),
        Err(error) => {
            warn!("failed to parse {}: {error}", entry.stat_target.display());
            Ok(None)
        }
    }
}

fn parse_droid_session_file_impl(
    entry: &FileScanEntry,
    mtime_ms: i64,
    include_events: bool,
) -> anyhow::Result<Option<RawSession>> {
    let file = fs::File::open(&entry.stat_target)?;
    let reader = std::io::BufReader::new(file);
    let lines =
        reader.lines().enumerate().map(|(index, line)| {
            line.map(|value| {
                if index == 0 { value.trim_start_matches('\u{feff}').to_string() } else { value }
            })
        });
    let settings = read_settings(&settings_path(&entry.stat_target));
    let usage_available = matches!(settings, Ok(Some(_)));
    let settings = settings.unwrap_or_else(|error| {
        warn!("failed to read {}: {error}", settings_path(&entry.stat_target).display());
        None
    });
    let mut session = parse_droid_jsonl(
        lines,
        entry.session_id.clone(),
        mtime_ms,
        entry.stat_target.to_str().map(str::to_string),
        settings,
        include_events,
    )?;
    if !usage_available && let Some(session) = session.as_mut() {
        session.usage_parser_version = None;
    }
    Ok(session)
}

struct SettingsMeta {
    model: Option<String>,
    duration_minutes: Option<u32>,
    usage: Option<Value>,
    source_path: Option<String>,
}

fn read_settings(path: &Path) -> anyhow::Result<Option<SettingsMeta>> {
    let content = match fs::read_to_string(path) {
        Ok(content) => content,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let value: Value = serde_json::from_str(&content)?;
    settings_meta_from_value(value, path.to_str().map(str::to_string))
        .map(Some)
        .ok_or_else(|| anyhow::anyhow!("invalid Droid session settings"))
}

fn settings_meta_from_value(value: Value, source_path: Option<String>) -> Option<SettingsMeta> {
    if !value.is_object() {
        return None;
    }
    let model = value
        .get("model")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|model| !model.is_empty())
        .map(str::to_string);
    let duration_minutes = json_i64(value.get("assistantActiveTimeMs"))
        .filter(|ms| *ms > 0)
        .and_then(|ms| u32::try_from(ms / 60_000).ok());
    let usage = value.get("tokenUsage").cloned().filter(Value::is_object);
    Some(SettingsMeta { model, duration_minutes, usage, source_path })
}

fn parse_droid_jsonl(
    lines: impl Iterator<Item = std::io::Result<String>>,
    session_id: String,
    mtime_ms: i64,
    source_path: Option<String>,
    settings: Option<SettingsMeta>,
    include_events: bool,
) -> anyhow::Result<Option<RawSession>> {
    let mut messages = Vec::new();
    let mut events = Vec::new();
    let mut directory = None;
    let mut custom_title = None;
    let mut started_meta = None;

    for item in jsonl_indexed(lines) {
        let (line_index, record) = item?;
        match record.get("type").and_then(Value::as_str).unwrap_or("") {
            "session_start" => {
                if directory.is_none() {
                    directory = record
                        .get("cwd")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|cwd| !cwd.is_empty())
                        .map(str::to_string);
                }
                if custom_title.is_none() {
                    custom_title = record
                        .get("sessionTitle")
                        .or_else(|| record.get("title"))
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|title| !title.is_empty())
                        .map(str::to_string);
                }
                if started_meta.is_none() {
                    started_meta = rfc3339_ms(record.get("timestamp"))
                        .or_else(|| json_i64(record.get("timestamp")));
                }
            }
            "message" => {
                if include_events {
                    for (part_index, part) in record
                        .pointer("/message/content")
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten()
                        .enumerate()
                    {
                        let context = EventContext {
                            event_seq: events.len() as u32,
                            timestamp: rfc3339_ms(record.get("timestamp"))
                                .or_else(|| json_i64(record.get("timestamp"))),
                            source_path: source_path.clone(),
                            source_event_id: Some(format!(
                                "{}:line:{line_index}:part:{part_index}",
                                record.get("id").and_then(Value::as_str).unwrap_or("")
                            )),
                            message_seq: messages
                                .len()
                                .checked_sub(1)
                                .and_then(|index| u32::try_from(index).ok()),
                            parser_version: EVENT_PARSER_VERSION,
                        };
                        let mut event = match part.get("type").and_then(Value::as_str) {
                            Some("tool_use") => {
                                let Some(name) = part
                                    .get("name")
                                    .and_then(Value::as_str)
                                    .filter(|name| !name.trim().is_empty())
                                else {
                                    continue;
                                };
                                let args = part.get("input");
                                let mut event = tool_call_event(context, name.to_string(), args);
                                event.kind = "tool_call".to_string();
                                event.target = None;
                                event.tool_call_id = part
                                    .get("id")
                                    .and_then(Value::as_str)
                                    .filter(|id| !id.is_empty())
                                    .map(str::to_string);
                                let operation = match name {
                                    "Read" => Some(FileOperation::Read),
                                    "Edit" | "Create" => Some(FileOperation::Write),
                                    _ => None,
                                };
                                if let (Some(operation), Some(path)) = (
                                    operation,
                                    args.and_then(|args| args.get("file_path"))
                                        .and_then(Value::as_str)
                                        .filter(|path| !path.trim().is_empty()),
                                ) {
                                    event.kind = if operation == FileOperation::Read {
                                        "file_read"
                                    } else {
                                        "file_write"
                                    }
                                    .to_string();
                                    event.target = Some(path.to_string());
                                    event.files.push(FileEvidence::call(
                                        path.to_string(),
                                        operation,
                                        directory.clone(),
                                    ));
                                }
                                if name == "Execute" {
                                    event.kind = "command".to_string();
                                    event.target = args
                                        .and_then(|args| args.get("command"))
                                        .and_then(Value::as_str)
                                        .map(str::to_string);
                                    if let Some(command) = event.target.as_deref() {
                                        let (files, status) =
                                            shell_file_evidence(command, directory.as_deref());
                                        event.files = files;
                                        event.command_evidence_status = Some(status);
                                    }
                                }
                                event
                            }
                            Some("tool_result") => {
                                let mut event = tool_result_event(
                                    context,
                                    None,
                                    part.get("content").map(|content| {
                                        content
                                            .as_str()
                                            .map(str::to_string)
                                            .unwrap_or_else(|| content.to_string())
                                    }),
                                );
                                event.tool_call_id = part
                                    .get("tool_use_id")
                                    .and_then(Value::as_str)
                                    .filter(|id| !id.is_empty())
                                    .map(str::to_string);
                                event.status =
                                    part.get("is_error").and_then(Value::as_bool).map(|error| {
                                        if error { "error" } else { "success" }.to_string()
                                    });
                                event
                            }
                            _ => continue,
                        };
                        event.attrs_json = Some(record.to_string());
                        events.push(event);
                    }
                }
                let role = match record.pointer("/message/role").and_then(Value::as_str) {
                    Some("user") => Role::User,
                    Some("assistant") => Role::Assistant,
                    _ => continue,
                };
                let content = extract_text(record.pointer("/message/content"));
                if content.is_empty() {
                    continue;
                }
                messages.push(RawMessage {
                    role,
                    content,
                    timestamp: rfc3339_ms(record.get("timestamp"))
                        .or_else(|| json_i64(record.get("timestamp"))),
                });
            }
            _ => {}
        }
    }

    let usage_events = settings
        .as_ref()
        .and_then(|meta| {
            extract_settings_usage(
                meta,
                &session_id,
                mtime_ms,
                messages.last().and_then(|message| message.timestamp),
            )
        })
        .into_iter()
        .collect::<Vec<_>>();

    if messages.is_empty() && usage_events.is_empty() && events.is_empty() {
        return Ok(None);
    }

    let started_at =
        first_timestamp(started_meta, &messages, &usage_events, &events).unwrap_or(mtime_ms);
    let mut session =
        RawSession::search_only(session_id, directory, started_at, Some(mtime_ms), None, messages);
    session.source_file_path = source_path;
    session.custom_title = custom_title;
    session.duration_minutes = settings.as_ref().and_then(|meta| meta.duration_minutes);
    session = session.with_usage(usage_events, USAGE_PARSER_VERSION);
    if include_events {
        session = session.with_events(events, EVENT_PARSER_VERSION);
    }
    Ok(Some(session))
}

fn extract_text(content: Option<&Value>) -> String {
    let Some(content) = content else {
        return String::new();
    };
    if let Some(text) = content.as_str() {
        return text.trim().to_string();
    }
    let Some(parts) = content.as_array() else {
        return String::new();
    };
    let text = parts
        .iter()
        .filter(|part| part.get("type").and_then(Value::as_str) == Some("text"))
        .filter_map(|part| part.get("text").and_then(Value::as_str))
        .filter(|text| !text.trim_start().starts_with("<system"))
        .collect::<Vec<_>>()
        .join("\n");
    text.trim().to_string()
}

fn extract_settings_usage(
    settings: &SettingsMeta,
    session_id: &str,
    mtime_ms: i64,
    last_message_ts: Option<i64>,
) -> Option<RawUsageEvent> {
    let usage = settings.usage.as_ref()?;
    let input_tokens = usage_count(usage, &["inputTokens"]);
    let output_tokens = usage_count(usage, &["outputTokens"]);
    let cache_write_tokens = usage_count(usage, &["cacheCreationTokens"]);
    let cache_read_tokens = usage_count(usage, &["cacheReadTokens"]);
    let reasoning_tokens = usage_count(usage, &["thinkingTokens"]);
    if input_tokens == 0
        && output_tokens == 0
        && cache_write_tokens == 0
        && cache_read_tokens == 0
        && reasoning_tokens == 0
    {
        return None;
    }

    Some(RawUsageEvent {
        model: settings.model.clone().unwrap_or_else(|| "unknown".to_string()),
        provider: "droid".to_string(),
        input_tokens,
        output_tokens,
        cache_read_tokens,
        cache_write_tokens,
        reasoning_tokens,
        source_path: settings.source_path.clone(),
        raw_usage_json: Some(usage.to_string()),
        ..RawUsageEvent::observed(
            format!("settings:{session_id}"),
            0,
            last_message_ts.unwrap_or(mtime_ms),
            USAGE_PARSER_VERSION,
        )
    })
}

#[cfg(test)]
fn parse_droid_session(
    jsonl: &str,
    settings: Option<&str>,
    session_id: &str,
) -> Option<RawSession> {
    let lines = jsonl.lines().map(|line| Ok(line.to_string()));
    let settings = settings.and_then(|content| {
        settings_meta_from_value(
            serde_json::from_str(content).ok()?,
            Some("/tmp/session.settings.json".to_string()),
        )
    });
    parse_droid_jsonl(lines, session_id.to_string(), 1_700_000_000_000, None, settings, true)
        .unwrap()
}

#[cfg(test)]
mod tests;
