use std::collections::HashSet;
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};
use tracing::debug;
use walkdir::WalkDir;

use crate::adapters::events::{EventContext, tool_call_event, tool_result_event, value_summary};
use crate::adapters::file_scan::{self, FileScanEntry, FileScanOptions};
use crate::adapters::json_util::{ValueExt, json_i64, rfc3339_ms};
use crate::adapters::opencode::atif_meta as am;
use crate::adapters::paths;
use crate::adapters::spec::ScanVersions;
use crate::adapters::usage::usage_count;
use crate::adapters::{
    AdapterSyncContext, InventoryIssue, RawMessage, RawSession, ResumeCommand, ScanSettings,
    SourceAdapter, SyncScanOutput, SyncScanResult, TurnCollector, sequence,
};
use crate::types::{
    EvidenceVisibility, FileEvidence, FileOperation, ParentLink, ParentRelation, RawSessionEvent,
    RawUsageEvent, Role, ThreadRole,
};

const USAGE_PARSER_VERSION: u32 = 5;
const METADATA_PARSER_VERSION: u32 = 2;
event_version!(2);
const VERSIONS: ScanVersions = ScanVersions {
    usage: Some(USAGE_PARSER_VERSION),
    event: Some(EVENT_PARSER_VERSION),
    metadata: Some(METADATA_PARSER_VERSION),
    metadata_requires_events: true,
    ..ScanVersions::EMPTY
};

adapter_spec!(GeminiAdapter {
    id: "gemini-cli",
    label: "GEM",
    usage_version: USAGE_PARSER_VERSION,
    resume: |id| Some(ResumeCommand::new("gemini", &["--resume", id])),
    start: |prompt| Some(crate::adapters::prompt_start("gemini", prompt)),
    scan(context, ScanSettings { since_ts, include_events, force }) {
        let Some(root) = resolve_gemini_root()? else {
            return Ok(file_scan::reconcile::unavailable_scan_output(context));
        };
        scan_gemini_for_sync_output(&root, context, since_ts, include_events, force)
    }
});

struct GeminiDocument {
    value: Value,
    message_lines: Vec<usize>,
    inactive: Vec<(Value, usize)>,
}

#[cfg(test)]
fn scan_gemini_for_sync(
    root: &Path,
    context: &AdapterSyncContext,
    since_ts: Option<i64>,
    include_events: bool,
) -> anyhow::Result<SyncScanResult> {
    Ok(scan_gemini_for_sync_output(root, context, since_ts, include_events, false)?.scan)
}

pub(crate) fn scan_gemini_for_sync_output(
    root: &Path,
    context: &AdapterSyncContext,
    since_ts: Option<i64>,
    include_events: bool,
    force: bool,
) -> anyhow::Result<SyncScanOutput> {
    let (files, mut live_files, mut issues) = collect_gemini_session_files_with_issues(root);
    let mut combined = SyncScanResult::default();
    let mut live = HashSet::new();
    context.scoped_force(force, || -> anyhow::Result<()> {
        for path in files {
            live_files.insert(path.clone());
            let fallback = path.file_stem().and_then(|stem| stem.to_str()).unwrap_or("unknown");
            live.insert(fallback.to_string());
            let snapshot = match fs::metadata(&path) {
                Ok(_) => match file_scan::file_metadata_snapshot(&path) {
                    Some(snapshot) => snapshot,
                    None => continue,
                },
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => {
                    issues.push(InventoryIssue { path: path.clone(), category: error.kind() });
                    continue;
                }
            };
            let doc = match read_gemini_document(&path) {
                Ok(doc) => doc,
                Err(error) => {
                    if let Some(io_err) = error.downcast_ref::<std::io::Error>()
                        && io_err.kind() != std::io::ErrorKind::NotFound
                    {
                        issues.push(InventoryIssue { path: path.clone(), category: io_err.kind() });
                    }
                    tracing::warn!("failed to parse gemini session {}: {error}", path.display());
                    continue;
                }
            };
            let session_id = doc.value.str_at("sessionId").unwrap_or(fallback).to_string();
            live.insert(session_id.clone());
            combined.absorb(file_scan::run_file_scan_with_options_and_snapshot(
                context,
                since_ts,
                FileScanOptions {
                    stream_sessions: true,
                    usage_parser_version: Some(USAGE_PARSER_VERSION),
                    event_parser_version: include_events.then_some(EVENT_PARSER_VERSION),
                    metadata_parser_version: include_events.then_some(METADATA_PARSER_VERSION),
                },
                [FileScanEntry { session_id, stat_target: path.clone(), directory: None }],
                |entry| {
                    let current = file_scan::file_metadata_snapshot(&entry.stat_target)?;
                    if current != snapshot {
                        return None;
                    }
                    Some(file_scan::FileScanSnapshot::new(current.mtime_ms()?, current))
                },
                |entry, mtime_ms| {
                    let mut session = parse_gemini_session_value(
                        &doc,
                        &entry.session_id,
                        Some(entry.stat_target.display().to_string()),
                        include_events,
                    );
                    if let Some(session) = &mut session {
                        session.updated_at = Some(mtime_ms);
                    }
                    Ok(session)
                },
            )?);
        }
        Ok(())
    })?;
    file_scan::reconcile::retain_live_indexed_paths(&mut live, context, &live_files);
    file_scan::reconcile::retain_outside_scanned_roots(&mut live, context, &[root.to_path_buf()]);
    Ok(SyncScanOutput {
        scan: combined,
        reconcile: Some(file_scan::reconcile::build_reconcile_plan(live, issues)),
    })
}

fn resolve_gemini_root() -> anyhow::Result<Option<PathBuf>> {
    resolve_gemini_root_from(
        paths::env_path_dir("GEMINI_HOME"),
        paths::env_path_dir("GEMINI_CLI_HOME"),
        crate::dirs::home_dir,
    )
}

fn resolve_gemini_root_from(
    gemini_home: Option<PathBuf>,
    cli_home: Option<PathBuf>,
    home_dir: impl FnOnce() -> Option<PathBuf>,
) -> anyhow::Result<Option<PathBuf>> {
    if let Some(dir) = gemini_home {
        if dir.is_dir() {
            return Ok(Some(dir));
        }
        debug!("GEMINI_HOME not found, skipping Gemini CLI");
        return Ok(None);
    }
    if let Some(home) = cli_home {
        let dir = home.join(".gemini/tmp");
        if dir.is_dir() {
            return Ok(Some(dir));
        }
        debug!("GEMINI_CLI_HOME/.gemini/tmp not found, skipping Gemini CLI");
        return Ok(None);
    }
    let home = home_dir().ok_or_else(|| anyhow::anyhow!("no home dir"))?;
    let gemini_tmp = home.join(".gemini/tmp");
    if !gemini_tmp.is_dir() {
        debug!("~/.gemini/tmp not found, skipping Gemini CLI");
        return Ok(None);
    }
    Ok(Some(gemini_tmp))
}

#[cfg(test)]
fn collect_gemini_session_files(root: &Path) -> Vec<PathBuf> {
    collect_gemini_session_files_with_issues(root).0
}

fn collect_gemini_session_files_with_issues(
    root: &Path,
) -> (Vec<PathBuf>, HashSet<PathBuf>, Vec<InventoryIssue>) {
    let mut by_stem: std::collections::HashMap<(PathBuf, String), PathBuf> =
        std::collections::HashMap::new();
    let mut all_files = HashSet::new();
    let mut issues = Vec::new();
    for entry in WalkDir::new(root) {
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => {
                issues.push(InventoryIssue {
                    path: error.path().unwrap_or(root).to_path_buf(),
                    category: error
                        .io_error()
                        .map_or(std::io::ErrorKind::Other, std::io::Error::kind),
                });
                continue;
            }
        };
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let is_c = |p: &Path| p.file_name().is_some_and(|n| n == "chats");
        if !path.parent().is_some_and(|p| is_c(p) || p.parent().is_some_and(is_c)) {
            continue;
        }
        let ext = path.extension().and_then(|ext| ext.to_str()).map(str::to_ascii_lowercase);
        if ext.as_deref() != Some("json") && ext.as_deref() != Some("jsonl") {
            continue;
        }
        all_files.insert(path.to_path_buf());
        let Some(stem) = path.file_stem().and_then(|stem| stem.to_str()) else {
            continue;
        };
        let key = (path.parent().unwrap_or(root).to_path_buf(), stem.to_string());
        match by_stem.get(&key) {
            Some(existing)
                if existing.extension().and_then(|ext| ext.to_str()) == Some("jsonl")
                    && ext.as_deref() == Some("json") =>
            {
                continue;
            }
            _ => {}
        }
        by_stem.insert(key, path.to_path_buf());
    }
    (by_stem.into_values().collect(), all_files, issues)
}

#[cfg(test)]
fn parse_gemini_session_file(
    path: &Path,
    include_events: bool,
) -> anyhow::Result<Option<RawSession>> {
    let snapshot = file_scan::file_metadata_snapshot(path);
    let doc = read_gemini_document(path)?;
    let fallback_id = path.file_stem().and_then(|s| s.to_str()).unwrap_or("unknown");
    let mut raw = parse_gemini_session_value(
        &doc,
        fallback_id,
        Some(path.display().to_string()),
        include_events,
    );
    if snapshot.is_none() || file_scan::file_metadata_snapshot(path) != snapshot {
        return Ok(None);
    }
    if let Some(raw) = &mut raw {
        raw.updated_at = snapshot.and_then(|snapshot| snapshot.mtime_ms());
    }
    Ok(raw)
}

fn read_gemini_document(path: &Path) -> anyhow::Result<GeminiDocument> {
    let reader = BufReader::new(fs::File::open(path)?);
    if path
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("jsonl"))
    {
        replay_gemini_jsonl(reader)
    } else {
        Ok(GeminiDocument {
            value: serde_json::from_reader(reader)?,
            message_lines: Vec::new(),
            inactive: Vec::new(),
        })
    }
}

fn replay_gemini_jsonl(reader: impl BufRead) -> anyhow::Result<GeminiDocument> {
    let mut session = Map::new();
    let mut messages: Vec<(Value, usize)> = Vec::new();
    let mut inactive = Vec::new();
    for (line_index, line) in reader.lines().enumerate() {
        let line = line?;
        let trimmed = line.trim().trim_start_matches('\u{feff}');
        if trimmed.is_empty() {
            continue;
        }
        let Ok(Value::Object(mut object)) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        if let Some(rewind) = object.get("$rewindTo").and_then(Value::as_str) {
            let index = messages
                .iter()
                .position(|(message, _)| message.get("id").and_then(Value::as_str) == Some(rewind))
                .unwrap_or(0);
            inactive.extend(messages.drain(index..));
            continue;
        }
        let fields = match object.remove("$set") {
            Some(Value::Object(fields)) => fields,
            Some(_) => continue,
            None if object.get("kind").and_then(Value::as_str) == Some("main")
                || object.get("sessionId").and_then(Value::as_str).is_some() =>
            {
                object
            }
            None => {
                if object.get("type").and_then(Value::as_str).is_some() {
                    if let Some(id) = object.get("id") {
                        inactive.retain(|(message, _)| message.get("id") != Some(id));
                    }
                    upsert_gemini_message(&mut messages, Value::Object(object), line_index);
                }
                continue;
            }
        };
        for (key, value) in fields {
            if key == "messages" {
                if let Value::Array(snapshot) = value {
                    let replaced = std::mem::take(&mut messages);
                    for message in snapshot {
                        upsert_gemini_message(&mut messages, message, line_index);
                    }
                    inactive.retain(|(old, _)| {
                        old.get("id").is_none_or(|id| {
                            !messages.iter().any(|(message, _)| message.get("id") == Some(id))
                        })
                    });
                    inactive.extend(replaced.into_iter().filter(|(old, _)| {
                        old.get("id").is_none_or(|id| {
                            !messages.iter().any(|(message, _)| message.get("id") == Some(id))
                        })
                    }));
                }
            } else {
                session.insert(key, value);
            }
        }
    }
    let (values, message_lines): (Vec<_>, Vec<_>) = messages.into_iter().unzip();
    session.insert("messages".to_string(), Value::Array(values));
    Ok(GeminiDocument { value: Value::Object(session), message_lines, inactive })
}

fn upsert_gemini_message(messages: &mut Vec<(Value, usize)>, message: Value, line_index: usize) {
    if let Some(id) = message.get("id")
        && let Some(existing) =
            messages.iter_mut().find(|(existing, _)| existing.get("id") == Some(id))
    {
        *existing = (message, line_index);
    } else {
        messages.push((message, line_index));
    }
}

#[cfg(test)]
pub(crate) fn parse_gemini_session(
    json: &str,
    fallback_id: &str,
) -> anyhow::Result<Option<RawSession>> {
    let doc: Value = serde_json::from_str(json)?;
    Ok(parse_gemini_session_value(
        &GeminiDocument { value: doc, message_lines: Vec::new(), inactive: Vec::new() },
        fallback_id,
        None,
        true,
    ))
}

fn parse_gemini_session_value(
    document: &GeminiDocument,
    fallback_id: &str,
    source_path: Option<String>,
    include_events: bool,
) -> Option<RawSession> {
    let doc = &document.value;
    let session_id = doc.str_at("sessionId").unwrap_or(fallback_id).to_string();
    let started_at = doc.rfc3339_at("startTime").unwrap_or(0);
    let updated_at = doc.rfc3339_at("lastUpdated");
    let messages_arr = doc.val("messages").and_then(Value::as_array)?;
    let mut turns = TurnCollector::new(source_path, include_events, VERSIONS);

    for (index, msg) in messages_arr.iter().enumerate() {
        let msg_type = msg.str_at("type").unwrap_or("");
        if is_gemini_compaction(msg, msg_type) {
            if include_events {
                let t = gemini_text(msg.get("content"));
                let eid = document.message_lines.get(index).map_or_else(
                    || format!("messages:{index}:compaction"),
                    |l| format!("line:{l}:compaction"),
                );
                let mut ctx = turns.event_context(msg.rfc3339_at("timestamp"), Some(eid));
                ctx.message_seq = None;
                turns.push_event(am::build_compaction(
                    msg,
                    ctx,
                    (!t.is_empty()).then_some(t),
                    gemini_ts,
                ));
            }
            continue;
        }
        let role = match msg_type {
            "user" => Role::User,
            "gemini" | "model" => Role::Assistant,
            _ => continue,
        };

        let timestamp = msg.rfc3339_at("timestamp");
        let content = gemini_text(msg.get("content"));
        let cmp =
            msg.get("isCompaction").or_else(|| msg.get("isSummary")) == Some(&Value::Bool(true));
        let message_seq = (!content.is_empty()).then(|| {
            let seq = sequence(turns.messages.len());
            let mut raw = RawMessage::new(role.clone(), content, timestamp);
            let m = am::first_str(&[Some(msg), Some(doc)], &["/model", "/subagentMetadata/model"]);
            am::apply_msg_meta(&mut raw, &[Some(msg)], am::json_id(msg.get("id")), m, cmp);
            turns.messages.push(raw);
            seq
        });

        if include_events && matches!(role, Role::Assistant) {
            let eid = document
                .message_lines
                .get(index)
                .map_or_else(|| format!("messages:{index}"), |line| format!("line:{line}"));
            let mut ctx = turns.event_context(timestamp, Some(eid));
            if message_seq.is_some() {
                ctx.message_seq = message_seq;
            }
            extract_gemini_events(msg, &ctx, None, &mut turns.events);
        }

        if matches!(msg_type, "gemini" | "model")
            && let Some(event) = extract_gemini_usage_event(
                msg,
                sequence(index),
                message_seq,
                gemini_usage_ts(msg, timestamp, message_seq.is_some()).unwrap_or(started_at),
                turns.source_path.as_deref(),
            )
        {
            turns.push_usage(event);
        }
    }

    if include_events {
        for (msg, line) in &document.inactive {
            let mut ctx =
                turns.event_context(msg.rfc3339_at("timestamp"), Some(format!("line:{line}")));
            ctx.message_seq = None;
            extract_gemini_events(msg, &ctx, Some(EvidenceVisibility::Inactive), &mut turns.events);
        }
    }

    let mut session =
        turns.into_session(session_id.clone(), None, Some(started_at), 0, updated_at, None)?;
    let sub = doc.get("subagentMetadata");
    let pid = am::non_empty(sub.and_then(|s| s.get("parentSessionId")));
    let parent = pid.filter(|id| id != &session_id);
    if parent.is_some() || sub.is_some_and(Value::is_object) || doc["kind"] == "subagent" {
        session.thread_role = Some(ThreadRole::Subagent);
    }
    if let Some(p) = parent {
        let a = am::non_empty(sub.and_then(|s| s.get("parentCallId")));
        let l = ParentLink::new(ParentRelation::Spawn, "gemini-cli", p).with_parent_action_id(a);
        session.parent_links.push(l);
    }
    session.metadata_parser_version = Some(METADATA_PARSER_VERSION);
    session.refresh_session_on_metadata_backfill = true;
    Some(session)
}

fn extract_gemini_events(
    message: &Value,
    context: &EventContext,
    visibility: Option<EvidenceVisibility>,
    events: &mut Vec<RawSessionEvent>,
) {
    if !matches!(message.str_at("type"), Some("gemini" | "model")) {
        return;
    }
    for (index, call) in message.slice_at("toolCalls").iter().enumerate() {
        let Some(name) = call.str_at("name") else {
            continue;
        };
        let call_id = call.nonempty_at("id");
        let context_for = |event_seq, kind| EventContext {
            event_seq,
            timestamp: call.rfc3339_at("timestamp").or(context.timestamp),
            source_path: context.source_path.clone(),
            source_event_id: context.source_event_id.as_ref().map(|origin| {
                format!("{origin}:toolCalls:{index}:{}:{kind}", call_id.unwrap_or("tool"))
            }),
            message_seq: context.message_seq,
            parser_version: EVENT_PARSER_VERSION,
        };
        let args = call.get("args");
        let mut event =
            tool_call_event(context_for(sequence(events.len()), "call"), name.to_string(), args);
        event.kind = "tool_call".to_string();
        event.target = None;
        let operation = match name {
            "read_file" => Some(FileOperation::Read),
            "replace" | "write_file" => Some(FileOperation::Write),
            _ => None,
        };
        if let Some(operation) = operation
            && let Some(path) = args.and_then(|args| {
                args.nonblank_at("file_path").or_else(|| {
                    (name == "read_file").then(|| args.nonblank_at("absolute_path")).flatten()
                })
            })
        {
            event.kind = if operation == FileOperation::Read { "file_read" } else { "file_write" }
                .to_string();
            event.target = Some(path.to_string());
            event.files.push(FileEvidence::call(path.to_string(), operation, None));
        } else if name == "run_shell_command" {
            event.kind = "command".to_string();
            event.target = args.and_then(|args| args.str_at("command")).map(str::to_string);
            if let Some(command) = event.target.as_deref() {
                let cwd = args
                    .and_then(|args| args.str_at("dir_path"))
                    .filter(|path| crate::utils::recorded_absolute(path));
                let (files, status) = crate::adapters::events::shell_file_evidence(command, cwd);
                event.files = files;
                event.command_evidence_status = Some(status);
            }
        }
        event.tool_call_id = call_id.map(str::to_string);
        event.status = call
            .str_at("status")
            .filter(|status| {
                matches!(
                    *status,
                    "validating"
                        | "scheduled"
                        | "executing"
                        | "awaiting_approval"
                        | "success"
                        | "error"
                        | "cancelled"
                )
            })
            .map(str::to_string);
        event.visibility = visibility;
        event.attrs_json = Some(message.to_string());
        let (sp, ep) =
            (["/startTime", "/startedAt", "/timestamp"], ["/endTime", "/endedAt", "/completedAt"]);
        let s = am::first_ts(&[Some(call)], &sp, gemini_ts).or(context.timestamp);
        let d = call.ts_at("durationMs").map(|n| n.max(0));
        let e = am::first_ts(&[Some(call)], &ep, gemini_ts)
            .or_else(|| s.zip(d).map(|(a, n)| a.saturating_add(n)));
        event.started_at = s;
        let status = event.status.clone();
        events.push(event);
        if call.get("result").is_some_and(|result| !result.is_null())
            || matches!(status.as_deref(), Some("success" | "error" | "cancelled"))
        {
            let resp = call.val("/result/0/functionResponse/response");
            let raw = am::first_str(&[resp], &["/output", "/error"])
                .or_else(|| call.get("result").map(value_summary));
            let vals = [resp, Some(call), call.get("result")];
            let mut result = tool_result_event(
                context_for(sequence(events.len()), "result"),
                Some(name.to_string()),
                raw.clone(),
            );
            result.tool_call_id = call_id.map(str::to_string);
            let failed = matches!(status.as_deref(), Some("error" | "cancelled"));
            result.status = status;
            result.visibility = visibility;
            result.attrs_json = Some(message.to_string());
            (result.started_at, result.ended_at) = (s, e);
            result.exit_code = am::extract_exit_code(&vals, raw.as_deref());
            am::apply_error(&mut result, &vals, failed, raw.as_deref());
            am::apply_truncation(&mut result, &vals, raw.as_ref().map(String::len));
            events.push(result);
        }
    }
}

fn is_gemini_compaction(m: &Value, k: &str) -> bool {
    let sub = matches!(m.str_at("subtype"), Some("compression" | "compaction"));
    let obj = m.get("compression").or_else(|| m.get("compaction")).is_some_and(Value::is_object);
    matches!(k, "compaction" | "compression" | "summary") || (k == "info" && (sub || obj))
}

fn gemini_ts(value: &Value) -> Option<i64> {
    rfc3339_ms(Some(value)).or_else(|| json_i64(Some(value)))
}

fn gemini_usage_ts(msg: &Value, msg_ts: Option<i64>, attached: bool) -> Option<i64> {
    let calls = if attached { msg.slice_at("toolCalls") } else { &[] };
    calls.iter().filter_map(|c| c.rfc3339_at("timestamp")).chain(msg_ts).max()
}

fn gemini_text(content: Option<&Value>) -> String {
    match content {
        Some(Value::String(text)) => text.trim().to_string(),
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(|item| item.as_str().or_else(|| item.str_at("text")))
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

fn extract_gemini_usage_event(
    msg: &Value,
    event_seq: u32,
    message_seq: Option<u32>,
    timestamp: i64,
    source_path: Option<&str>,
) -> Option<RawUsageEvent> {
    let tokens = msg.get("tokens")?;
    let output_tokens = usage_count(tokens, &["output"]);
    let cache_read_tokens = usage_count(tokens, &["cached"]);
    let reasoning_tokens = usage_count(tokens, &["thoughts"]);
    let input_tokens = usage_count(tokens, &["input"]).saturating_sub(cache_read_tokens);
    if input_tokens == 0 && output_tokens == 0 && cache_read_tokens == 0 && reasoning_tokens == 0 {
        return None;
    }

    let model = msg.nonblank_at("model").unwrap_or("unknown").to_string();
    let event_key = msg
        .get("id")
        .map_or_else(|| format!("line:{event_seq}"), |value| format!("message:{value}"));

    Some(RawUsageEvent {
        message_seq,
        model: model.clone(),
        provider: "google".to_string(),
        input_tokens,
        output_tokens,
        cache_read_tokens,
        reasoning_tokens,
        source_path: source_path.map(str::to_string),
        raw_usage_json: Some(tokens.to_string()),
        ..RawUsageEvent::observed(event_key, event_seq, timestamp, USAGE_PARSER_VERSION)
    })
}

#[cfg(test)]
mod tests;
