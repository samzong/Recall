use std::collections::HashSet;
use std::fs;
use std::io::BufRead;
use std::path::{Path, PathBuf};

use serde_json::Value;
use tracing::warn;
use walkdir::WalkDir;

use crate::adapters::AdapterSyncContext;
use crate::adapters::events::{
    shell_file_evidence, tool_call_event, tool_result_event, value_summary,
};
use crate::adapters::file_scan::{self, FileScanEntry, FileScanOptions};
use crate::adapters::json_util::{ValueExt, jsonl_indexed};
use crate::adapters::spec::{self, ScanVersions};
use crate::adapters::usage::usage_count;
use crate::adapters::{
    InventoryIssue, RawSession, ResumeCommand, ScanSettings, SourceAdapter, SyncScanOutput,
    TurnCollector,
};
use crate::types::{FileEvidence, FileOperation, RawUsageEvent, Role};

const USAGE_PARSER_VERSION: u32 = 2;
event_version!(1);
const VERSIONS: ScanVersions = ScanVersions {
    usage: Some(USAGE_PARSER_VERSION),
    event: Some(EVENT_PARSER_VERSION),
    ..ScanVersions::EMPTY
};

adapter_spec!(DroidAdapter {
    id: "droid",
    label: "DR",
    usage_version: USAGE_PARSER_VERSION,
    resume: |id| Some(ResumeCommand::new("droid", &["--resume", id])),
    start: |prompt| Some(crate::adapters::prompt_start("droid", prompt)),
    scan(context, ScanSettings { since_ts, include_events, force }) {
        let Some(sessions_dir) = resolve_sessions_dir() else {
            return Ok(file_scan::reconcile::unavailable_scan_output(context));
        };
        scan_droid_for_sync_output(&sessions_dir, context, since_ts, include_events, force)
    }
});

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
            |entry, mtime| parse_droid_session_file(&entry, mtime, include_events),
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
    resolve_sessions_dir_from(
        std::env::var("DROID_SESSIONS_DIR").ok().as_deref(),
        crate::dirs::home_dir(),
    )
}

fn resolve_sessions_dir_from(env_dir: Option<&str>, home: Option<PathBuf>) -> Option<PathBuf> {
    if let Some(raw) = env_dir.map(str::trim).filter(|value| !value.is_empty()) {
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
        return home.map_or_else(|| PathBuf::from(raw), Path::to_path_buf);
    }
    if let Some(rest) = raw.strip_prefix("~/").or_else(|| raw.strip_prefix("~\\")) {
        return home.map_or_else(|| PathBuf::from(raw), |home| home.join(rest));
    }
    PathBuf::from(raw)
}

#[cfg(test)]
fn scan_droid_sessions(sessions_dir: &Path) -> anyhow::Result<Vec<RawSession>> {
    let context = AdapterSyncContext::empty_for_test("droid");
    Ok(scan_droid_for_sync_output(sessions_dir, &context, None, true, true)?.scan.sessions)
}

#[cfg(test)]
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
                    category: error
                        .io_error()
                        .map_or(std::io::ErrorKind::Other, std::io::Error::kind),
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
        if name.starts_with('.')
            || !path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("jsonl"))
        {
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

fn droid_session_snapshot(
    entry: &FileScanEntry,
) -> Option<file_scan::FileScanSnapshot<spec::MultiFileFingerprint>> {
    spec::primary_and_sidecars_snapshot(&entry.stat_target, [settings_path(&entry.stat_target)])
}

fn parse_droid_session_file(
    entry: &FileScanEntry,
    mtime_ms: i64,
    include_events: bool,
) -> anyhow::Result<Option<RawSession>> {
    Ok(entry.parsed(parse_droid_session_file_impl(entry, mtime_ms, include_events))?.flatten())
}

fn parse_droid_session_file_impl(
    entry: &FileScanEntry,
    mtime_ms: i64,
    include_events: bool,
) -> anyhow::Result<Option<RawSession>> {
    let reader = std::io::BufReader::new(fs::File::open(&entry.stat_target)?);
    let settings = read_settings(&settings_path(&entry.stat_target));
    let usage_available = matches!(settings, Ok(Some(_)));
    let settings = settings.unwrap_or_else(|error| {
        warn!("failed to read {}: {error}", settings_path(&entry.stat_target).display());
        None
    });
    let mut session = parse_droid_jsonl(
        reader.lines(),
        entry.session_id.clone(),
        mtime_ms,
        entry.stat_target.to_str().map(str::to_string),
        settings.as_ref(),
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
    settings_meta_from_value(&value, path.to_str().map(str::to_string))
        .map(Some)
        .ok_or_else(|| anyhow::anyhow!("invalid Droid session settings"))
}

fn settings_meta_from_value(value: &Value, source_path: Option<String>) -> Option<SettingsMeta> {
    if !value.is_object() {
        return None;
    }
    let model = value.trimmed_string_at("model");
    let duration_minutes = value
        .ts_at("assistantActiveTimeMs")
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
    settings: Option<&SettingsMeta>,
    include_events: bool,
) -> anyhow::Result<Option<RawSession>> {
    let mut turns = TurnCollector::new(source_path, include_events, VERSIONS);
    let mut directory = None;
    let mut custom_title = None;
    let mut started_meta = None;
    let record_ts = |r: &Value| r.rfc3339_at("timestamp").or_else(|| r.ts_at("timestamp"));

    for item in jsonl_indexed(lines) {
        let (line_index, record) = item?;
        match record.str_at("type").unwrap_or("") {
            "session_start" => {
                directory = directory.or_else(|| record.trimmed_string_at("cwd"));
                custom_title = custom_title.or_else(|| {
                    record
                        .trimmed_string_at("sessionTitle")
                        .or_else(|| record.trimmed_string_at("title"))
                });
                started_meta = started_meta.or_else(|| record_ts(&record));
            }
            "message" => {
                let ts = record_ts(&record);
                if include_events {
                    let record_id = record.str_at("id").unwrap_or("");
                    for (part_index, part) in record.slice_at("/message/content").iter().enumerate()
                    {
                        let context = turns.event_context(
                            ts,
                            Some(format!("{record_id}:line:{line_index}:part:{part_index}")),
                        );
                        let mut event = match part.str_at("type") {
                            Some("tool_use") => {
                                let Some(name) = part.nonblank_at("name") else {
                                    continue;
                                };
                                let args = part.get("input");
                                let mut event = tool_call_event(context, name.to_string(), args);
                                event.kind = "tool_call".to_string();
                                event.target = None;
                                event.tool_call_id = part.nonempty_string_at("id");
                                let operation = match name {
                                    "Read" => Some(FileOperation::Read),
                                    "Edit" | "Create" => Some(FileOperation::Write),
                                    _ => None,
                                };
                                if let (Some(operation), Some(path)) =
                                    (operation, args.and_then(|args| args.nonblank_at("file_path")))
                                {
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
                                        .and_then(|args| args.str_at("command"))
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
                                    part.get("content").map(value_summary),
                                );
                                event.tool_call_id = part.nonempty_string_at("tool_use_id");
                                event.status = part.bool_at("is_error").map(|error| {
                                    if error { "error" } else { "success" }.to_string()
                                });
                                event
                            }
                            _ => continue,
                        };
                        event.attrs_json = Some(record.to_string());
                        turns.push_event(event);
                    }
                }
                let role = match record.str_at("/message/role") {
                    Some("user") => Role::User,
                    Some("assistant") => Role::Assistant,
                    _ => continue,
                };
                turns.push_message(role, extract_text(record.val("/message/content")), ts);
            }
            _ => {}
        }
    }

    if let Some(meta) = settings
        && let Some(usage) = extract_settings_usage(
            meta,
            &session_id,
            mtime_ms,
            turns.messages.last().and_then(|message| message.timestamp),
        )
    {
        turns.push_usage(usage);
    }

    let Some(mut session) =
        turns.into_session(session_id, directory, started_meta, mtime_ms, Some(mtime_ms), None)
    else {
        return Ok(None);
    };
    session.custom_title = custom_title;
    session.duration_minutes = settings.and_then(|meta| meta.duration_minutes);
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
    parts
        .iter()
        .filter(|part| part.str_at("type") == Some("text"))
        .filter_map(|part| part.str_at("text"))
        .filter(|text| !text.trim_start().starts_with("<system"))
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_string()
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
            &serde_json::from_str(content).ok()?,
            Some("/tmp/session.settings.json".to_string()),
        )
    });
    parse_droid_jsonl(
        lines,
        session_id.to_string(),
        1_700_000_000_000,
        None,
        settings.as_ref(),
        true,
    )
    .unwrap()
}

#[cfg(test)]
mod tests;
