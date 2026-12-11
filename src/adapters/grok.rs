use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};

use serde_json::Value;
use tracing::debug;

use crate::adapters::AdapterSyncContext;
use crate::adapters::events::{self, EventContext};
use crate::adapters::file_scan::{self, FileScanEntry, FileScanOptions};
use crate::adapters::json_util::{json_i64, jsonl_indexed, rfc3339_ms, usage_json_i64};
use crate::adapters::paths::{self, resolve_home_dir};
use crate::adapters::{
    InventoryIssue, RawMessage, RawSession, ReconcilePlan, ResumeCommand, SourceAdapter,
    SyncScanOutput, SyncScanResult, SyncScanStats,
};
use crate::types::{
    FileEvidence, FileEvidenceKind, FileOperation, RawSessionEvent, RawUsageEvent, Role,
};

const USAGE_PARSER_VERSION: u32 = 5;
const METADATA_PARSER_VERSION: u32 = 4;
const EVENT_PARSER_VERSION: u32 = 3;

pub(crate) struct GrokAdapter;

impl SourceAdapter for GrokAdapter {
    fn id(&self) -> &str {
        "grok"
    }

    fn label(&self) -> &str {
        "GRK"
    }

    fn usage_parser_version(&self) -> Option<u32> {
        Some(USAGE_PARSER_VERSION)
    }

    fn resume_command(&self, source_id: &str) -> Option<ResumeCommand> {
        Some(ResumeCommand::new("grok", &["--resume", source_id]))
    }

    fn start_command(&self, prompt: String) -> Option<ResumeCommand> {
        Some(crate::adapters::prompt_start("grok", prompt))
    }

    fn scan(&self) -> anyhow::Result<Vec<RawSession>> {
        let Some(sessions_dir) = resolve_grok_sessions_dir()? else {
            return Ok(vec![]);
        };

        let (entries, _) = collect_grok_entries(&sessions_dir);
        let unified_index = load_unified_log_index(&sessions_dir)?;
        let mut sessions = Vec::new();
        for entry in entries {
            let Some(snapshot) =
                grok_session_snapshot_with_unified(&entry, Some(&unified_index), None)
            else {
                continue;
            };
            if let Some(raw) = parse_grok_session_for_entry_with_unified(
                &entry,
                snapshot.effective_mtime_ms(),
                true,
                Some(&unified_index),
                None,
            )? {
                sessions.push(raw);
            }
        }
        Ok(sessions)
    }

    fn scan_for_sync_output(
        &self,
        context: &AdapterSyncContext,
        since_ts: Option<i64>,
        include_events: bool,
        force: bool,
    ) -> anyhow::Result<Option<SyncScanOutput>> {
        let Some(sessions_dir) = resolve_grok_sessions_dir()? else {
            let result = SyncScanResult::default();
            if !context.has_existing_sessions() {
                return Ok(Some(SyncScanOutput { scan: result, reconcile: None }));
            }
            return Ok(Some(SyncScanOutput {
                scan: result,
                reconcile: Some(ReconcilePlan::UnavailableInventory(Vec::new())),
            }));
        };
        Ok(Some(scan_for_sync_impl(&sessions_dir, context, since_ts, include_events, force)?))
    }
}

struct GrokSummary {
    session_id: String,
    directory: Option<String>,
    started_at: i64,
    updated_at: Option<i64>,
    current_model_id: Option<String>,
}

struct TurnCompletedUsage {
    timestamp: i64,
    usage: Value,
}

struct PromptTokenState {
    prompt_id: String,
    peak_total_tokens: i64,
    timestamp: Option<i64>,
    first_timestamp: Option<i64>,
    turn_start_ms: Option<i64>,
    min_agent_ms: Option<i64>,
    max_agent_ms: Option<i64>,
    model: Option<String>,
    turn_completed_usages: Vec<TurnCompletedUsage>,
}

#[derive(Clone)]
struct UnifiedInferenceEvent {
    event_key: String,
    timestamp: i64,
    elapsed_since_turn_start_ms: Option<i64>,
    model: String,
    input_tokens: i64,
    output_tokens: i64,
    cache_read_tokens: i64,
    reasoning_tokens: i64,
    raw_usage_json: String,
}

#[derive(Default)]
struct UnifiedLogIndex {
    unavailable: bool,
    source_path: Option<PathBuf>,
    file_snapshot: Option<file_scan::FileMetadataSnapshot>,
    sessions: HashMap<String, Vec<UnifiedInferenceEvent>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct AgentChunkKey {
    prompt_id: Option<String>,
    turn_start_ms: Option<i64>,
}

struct PendingAgentMessage {
    key: AgentChunkKey,
    message_index: usize,
}

fn resolve_grok_sessions_dir() -> anyhow::Result<Option<PathBuf>> {
    if let Some(home) = paths::env_path_dir("GROK_HOME") {
        let sessions = home.join("sessions");
        if sessions.is_dir() {
            return Ok(Some(sessions));
        }
        debug!("GROK_HOME/sessions not found, skipping Grok");
        return Ok(None);
    }
    resolve_home_dir(".grok/sessions", "~/.grok/sessions not found, skipping Grok")
}

fn scan_for_sync_impl(
    sessions_dir: &Path,
    context: &AdapterSyncContext,
    since_ts: Option<i64>,
    include_events: bool,
    force: bool,
) -> anyhow::Result<SyncScanOutput> {
    let (entries, reconcile) = collect_grok_entries(sessions_dir);
    let unified_index = load_unified_log_index(sessions_dir)?;
    let result = if force {
        let mut sessions = Vec::new();
        let mut stats = SyncScanStats::default();
        for entry in entries {
            stats.candidates += 1;
            let Some(mtime_ms) =
                grok_session_snapshot_with_unified(&entry, Some(&unified_index), None)
                    .map(|snapshot| snapshot.effective_mtime_ms())
            else {
                stats.rejected_before_parse += 1;
                continue;
            };
            stats.parsed += 1;
            if let Some(raw) = parse_grok_session_for_entry_with_unified(
                &entry,
                mtime_ms,
                include_events,
                Some(&unified_index),
                None,
            )? {
                sessions.push(raw);
            }
        }
        SyncScanResult { sessions, stats, observations: Vec::new() }
    } else {
        file_scan::run_file_scan_with_options_and_snapshot(
            context,
            since_ts,
            FileScanOptions {
                stream_sessions: true,
                usage_parser_version: Some(USAGE_PARSER_VERSION),
                event_parser_version: include_events.then_some(EVENT_PARSER_VERSION),
                metadata_parser_version: include_events.then_some(METADATA_PARSER_VERSION),
            },
            entries,
            |entry| grok_session_snapshot_with_unified(entry, Some(&unified_index), Some(context)),
            |entry, mtime_ms| {
                parse_grok_session_for_entry_with_unified(
                    &entry,
                    mtime_ms,
                    include_events,
                    Some(&unified_index),
                    Some(context),
                )
            },
        )?
    };
    Ok(SyncScanOutput { scan: result, reconcile: Some(reconcile) })
}

#[derive(PartialEq)]
struct GrokSessionSnapshot {
    updates: Option<file_scan::FileMetadataSnapshot>,
    chat_history: Option<file_scan::FileMetadataSnapshot>,
    summary: Option<file_scan::FileMetadataSnapshot>,
    unified: Option<file_scan::FileMetadataSnapshot>,
}

#[cfg(test)]
fn grok_session_snapshot(
    entry: &FileScanEntry,
) -> Option<file_scan::FileScanSnapshot<GrokSessionSnapshot>> {
    grok_session_snapshot_with_unified(entry, None, None)
}

fn grok_session_snapshot_with_unified(
    entry: &FileScanEntry,
    unified_index: Option<&UnifiedLogIndex>,
    context: Option<&AdapterSyncContext>,
) -> Option<file_scan::FileScanSnapshot<GrokSessionSnapshot>> {
    let session_dir = entry.stat_target.parent()?;
    let unified_path = unified_index
        .filter(|index| index.sessions.contains_key(&entry.session_id))
        .and_then(|index| index.source_path.as_deref());
    let snapshot = GrokSessionSnapshot {
        updates: file_scan::file_metadata_snapshot(&session_dir.join("updates.jsonl")),
        chat_history: file_scan::file_metadata_snapshot(&session_dir.join("chat_history.jsonl")),
        summary: file_scan::file_metadata_snapshot(&session_dir.join("summary.json")),
        unified: unified_path.and_then(file_scan::file_metadata_snapshot),
    };
    let local_mtime_ms = [&snapshot.updates, &snapshot.chat_history, &snapshot.summary]
        .into_iter()
        .flatten()
        .filter_map(file_scan::FileMetadataSnapshot::mtime_ms)
        .max()?;
    let effective_mtime_ms = if let Some(unified_mtime_ms) =
        snapshot.unified.as_ref().and_then(file_scan::FileMetadataSnapshot::mtime_ms)
    {
        local_mtime_ms.max(unified_mtime_ms)
    } else if let Some(preserved_mtime_ms) = context
        .and_then(|ctx| preserved_rotated_unified_mtime(ctx, &entry.session_id, local_mtime_ms))
    {
        preserved_mtime_ms
    } else {
        local_mtime_ms
    };
    Some(file_scan::FileScanSnapshot::new(effective_mtime_ms, snapshot))
}

fn preserved_rotated_unified_mtime(
    context: &AdapterSyncContext,
    session_id: &str,
    local_mtime_ms: i64,
) -> Option<i64> {
    let usage = context.usage_state().get(session_id)?;
    let prev = usage.source_updated_at?;
    if prev <= local_mtime_ms || usage.parser_version < USAGE_PARSER_VERSION {
        return None;
    }
    (context.is_usage_only() || context.session_meta().contains_key(session_id)).then_some(prev)
}

fn unified_log_path(sessions_dir: &Path) -> Option<PathBuf> {
    sessions_dir.parent().map(|home| home.join("logs").join("unified.jsonl"))
}

#[cfg(test)]
fn entry_unified_log_path(entry: &FileScanEntry) -> Option<PathBuf> {
    let sessions_dir = entry.stat_target.parent()?.parent()?.parent()?;
    unified_log_path(sessions_dir)
}

fn load_unified_log_index(sessions_dir: &Path) -> anyhow::Result<UnifiedLogIndex> {
    let Some(path) = unified_log_path(sessions_dir) else {
        return Ok(UnifiedLogIndex::default());
    };
    load_unified_log_index_from_path(&path)
}

fn load_unified_log_index_from_path(path: &Path) -> anyhow::Result<UnifiedLogIndex> {
    let file = match fs::File::open(path) {
        Ok(file) => file,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Ok(UnifiedLogIndex::default());
        }
        Err(err) => {
            tracing::warn!("cannot read Grok unified log {}: {err}", path.display());
            return Ok(UnifiedLogIndex { unavailable: true, ..Default::default() });
        }
    };
    let mut index = UnifiedLogIndex {
        unavailable: false,
        source_path: Some(path.to_path_buf()),
        file_snapshot: file_scan::file_metadata_snapshot(path),
        sessions: HashMap::new(),
    };
    let mut current_models: HashMap<String, String> = HashMap::new();
    let mut seen_keys: HashMap<String, HashMap<String, usize>> = HashMap::new();
    for (line_index, line) in BufReader::new(file).lines().enumerate() {
        let line = match line {
            Ok(line) => line,
            Err(err) => {
                tracing::warn!(
                    "skipping Grok unified log {} line {}: {err}",
                    path.display(),
                    line_index + 1
                );
                if err.kind() != std::io::ErrorKind::InvalidData {
                    index.unavailable = true;
                    break;
                }
                continue;
            }
        };
        let line = line.trim().trim_start_matches('\u{feff}');
        if line.is_empty() {
            continue;
        }
        let doc: Value = match serde_json::from_str(line) {
            Ok(doc) => doc,
            Err(err) => {
                tracing::warn!(
                    "skipping Grok unified log {} line {}: {err}",
                    path.display(),
                    line_index + 1
                );
                continue;
            }
        };
        let Some(msg) = doc.get("msg").and_then(Value::as_str) else {
            continue;
        };
        let Some(sid) =
            doc.get("sid").and_then(Value::as_str).map(str::trim).filter(|sid| !sid.is_empty())
        else {
            continue;
        };
        match msg {
            "model changed" => {
                if let Some(model) = doc
                    .get("ctx")
                    .and_then(|ctx| ctx.get("model"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|model| !model.is_empty())
                {
                    current_models.insert(sid.to_string(), model.to_string());
                }
            }
            "backend_search: model switch" => {
                if let Some(model) = doc
                    .get("ctx")
                    .and_then(|ctx| ctx.get("new_model"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|model| !model.is_empty())
                {
                    current_models.insert(sid.to_string(), model.to_string());
                }
            }
            "shell.turn.inference_done" => {
                let Some(event) = parse_unified_inference_event(
                    &doc,
                    line_index,
                    current_models.get(sid).map(String::as_str),
                    seen_keys.entry(sid.to_string()).or_default(),
                ) else {
                    continue;
                };
                index.sessions.entry(sid.to_string()).or_default().push(event);
            }
            _ => {}
        }
    }
    if index.unavailable {
        index.sessions.clear();
    }
    Ok(index)
}

fn parse_unified_inference_event(
    doc: &Value,
    line_index: usize,
    tracked_model: Option<&str>,
    seen_keys: &mut HashMap<String, usize>,
) -> Option<UnifiedInferenceEvent> {
    let ts_ms = rfc3339_ms(doc.get("ts"))?;
    let ctx = doc.get("ctx")?;
    let raw_prompt = usage_json_i64(ctx.get("prompt_tokens")).unwrap_or(0).max(0);
    let raw_cached = usage_json_i64(ctx.get("cached_prompt_tokens")).unwrap_or(0).max(0);
    let raw_completion = usage_json_i64(ctx.get("completion_tokens")).unwrap_or(0).max(0);
    let raw_reasoning = usage_json_i64(ctx.get("reasoning_tokens")).unwrap_or(0).max(0);
    if raw_prompt == 0 && raw_cached == 0 && raw_completion == 0 && raw_reasoning == 0 {
        return None;
    }

    let cache_read_tokens = raw_cached.min(raw_prompt);
    let input_tokens = raw_prompt.saturating_sub(cache_read_tokens);
    let reasoning_tokens = raw_reasoning.min(raw_completion);
    let output_tokens = raw_completion.saturating_sub(reasoning_tokens);
    let loop_index = usage_json_i64(ctx.get("loop_index"));
    let elapsed_since_turn_start_ms =
        usage_json_i64(ctx.get("elapsed_since_turn_start_ms")).filter(|value| *value >= 0);
    let model = ctx
        .get("model")
        .or_else(|| ctx.get("model_id"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|model| !model.is_empty())
        .map(str::to_string)
        .or_else(|| tracked_model.map(str::to_string))
        .unwrap_or_default();

    let base_key = match loop_index {
        Some(loop_idx) => format!("unified:{ts_ms}:loop:{loop_idx}"),
        None => format!("unified:{ts_ms}:line:{line_index}"),
    };
    let occurrence = seen_keys.entry(base_key.clone()).or_insert(0);
    let event_key = if *occurrence == 0 { base_key } else { format!("{base_key}:{}", *occurrence) };
    *occurrence += 1;

    Some(UnifiedInferenceEvent {
        event_key,
        timestamp: ts_ms,
        elapsed_since_turn_start_ms,
        model,
        input_tokens,
        output_tokens,
        cache_read_tokens,
        reasoning_tokens,
        raw_usage_json: ctx.to_string(),
    })
}

fn collect_grok_entries(sessions_dir: &Path) -> (Vec<FileScanEntry>, ReconcilePlan) {
    let mut entries = Vec::new();
    let mut subagent_ids = Vec::new();
    let mut issues = Vec::new();

    let workspace_dirs = match fs::read_dir(sessions_dir) {
        Ok(dirs) => dirs,
        Err(err) => {
            debug!("cannot read Grok sessions dir: {err}");
            return (
                entries,
                ReconcilePlan::UnavailableInventory(vec![InventoryIssue {
                    path: sessions_dir.to_path_buf(),
                    category: err.kind(),
                }]),
            );
        }
    };

    for workspace_entry in workspace_dirs {
        let workspace_entry = match workspace_entry {
            Ok(entry) => entry,
            Err(err) => {
                issues.push(InventoryIssue {
                    path: sessions_dir.to_path_buf(),
                    category: err.kind(),
                });
                continue;
            }
        };
        let workspace_path = workspace_entry.path();
        let workspace_metadata = match fs::metadata(&workspace_path) {
            Ok(metadata) => metadata,
            Err(err) => {
                issues.push(InventoryIssue { path: workspace_path, category: err.kind() });
                continue;
            }
        };
        if !workspace_metadata.is_dir() {
            continue;
        }
        let workspace_name =
            workspace_path.file_name().and_then(|name| name.to_str()).unwrap_or("");
        if workspace_name == "session_search.sqlite" {
            continue;
        }

        let fallback_directory = decode_grok_workspace_dir(workspace_name);
        collect_grok_workspace(
            &workspace_path,
            fallback_directory,
            &mut entries,
            &mut subagent_ids,
            &mut issues,
        );
    }

    let reconcile = if issues.is_empty() {
        ReconcilePlan::ExactTombstones(subagent_ids.into_iter().collect::<HashSet<_>>())
    } else {
        ReconcilePlan::PartialInventory(issues)
    };
    (entries, reconcile)
}

fn collect_grok_workspace(
    workspace_path: &Path,
    fallback_directory: Option<String>,
    entries: &mut Vec<FileScanEntry>,
    subagent_ids: &mut Vec<String>,
    issues: &mut Vec<InventoryIssue>,
) {
    let session_dirs = match fs::read_dir(workspace_path) {
        Ok(dirs) => dirs,
        Err(err) => {
            issues
                .push(InventoryIssue { path: workspace_path.to_path_buf(), category: err.kind() });
            return;
        }
    };

    for session_entry in session_dirs {
        let session_entry = match session_entry {
            Ok(entry) => entry,
            Err(err) => {
                issues.push(InventoryIssue {
                    path: workspace_path.to_path_buf(),
                    category: err.kind(),
                });
                continue;
            }
        };
        let session_path = session_entry.path();
        let session_metadata = match fs::metadata(&session_path) {
            Ok(metadata) => metadata,
            Err(err) => {
                issues.push(InventoryIssue { path: session_path, category: err.kind() });
                continue;
            }
        };
        if !session_metadata.is_dir() {
            continue;
        }
        let session_id = match session_path.file_name().and_then(|name| name.to_str()) {
            Some(id) if is_grok_session_id(id) => id.to_string(),
            _ => continue,
        };

        let updates_path = session_path.join("updates.jsonl");
        let chat_history_path = session_path.join("chat_history.jsonl");
        let has_updates = match fs::metadata(&updates_path) {
            Ok(metadata) if metadata.is_file() => true,
            Ok(_) => false,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => false,
            Err(err) => {
                issues.push(InventoryIssue { path: updates_path.clone(), category: err.kind() });
                continue;
            }
        };
        let has_history = chat_history_path.is_file();
        if !has_updates && !has_history {
            continue;
        }
        let stat_target = if has_updates { updates_path } else { chat_history_path };

        let (summary_directory, session_kind) = load_summary_probe(&session_path);
        if matches!(session_kind.as_deref(), Some("subagent" | "subagent_resume")) {
            subagent_ids.push(session_id);
            continue;
        }

        let directory = summary_directory.or(fallback_directory.clone());
        entries.push(FileScanEntry { session_id, stat_target, directory });
    }
}

fn load_summary_probe(session_dir: &Path) -> (Option<String>, Option<String>) {
    let summary_path = session_dir.join("summary.json");
    let Ok(content) = fs::read_to_string(summary_path) else {
        return (None, None);
    };
    let Ok(doc) = serde_json::from_str::<Value>(&content) else {
        return (None, None);
    };
    let directory = doc
        .get("info")
        .and_then(|info| info.get("cwd"))
        .and_then(|cwd| cwd.as_str())
        .map(str::trim)
        .filter(|cwd| !cwd.is_empty())
        .map(str::to_string);
    let session_kind = doc.get("session_kind").and_then(|kind| kind.as_str()).map(str::to_string);
    (directory, session_kind)
}

fn is_grok_session_id(id: &str) -> bool {
    uuid::Uuid::try_parse(id).is_ok()
}

fn decode_grok_workspace_dir(encoded: &str) -> Option<String> {
    let bytes = encoded.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%'
            && let Some(hex) = bytes.get(index + 1..index + 3)
            && let Ok(hex) = std::str::from_utf8(hex)
            && let Ok(byte) = u8::from_str_radix(hex, 16)
        {
            out.push(byte);
            index += 3;
            continue;
        }
        out.push(bytes[index]);
        index += 1;
    }
    String::from_utf8(out).ok().filter(|path| !path.is_empty())
}

#[cfg(test)]
fn parse_grok_session_for_entry(
    entry: &FileScanEntry,
    mtime_ms: i64,
    include_events: bool,
) -> anyhow::Result<Option<RawSession>> {
    let loaded = entry_unified_log_path(entry)
        .filter(|path| path.is_file())
        .map(|path| load_unified_log_index_from_path(&path))
        .transpose()?;
    parse_grok_session_for_entry_with_unified(
        entry,
        mtime_ms,
        include_events,
        loaded.as_ref(),
        None,
    )
}

fn parse_grok_session_for_entry_with_unified(
    entry: &FileScanEntry,
    mtime_ms: i64,
    include_events: bool,
    unified_index: Option<&UnifiedLogIndex>,
    context: Option<&AdapterSyncContext>,
) -> anyhow::Result<Option<RawSession>> {
    match parse_grok_session_for_entry_impl(entry, mtime_ms, include_events, unified_index, context)
    {
        Ok(session) => Ok(session),
        Err(err) => {
            tracing::warn!(
                "skipping Grok session {} at {}: {err}",
                entry.session_id,
                entry.stat_target.display()
            );
            Ok(None)
        }
    }
}

fn parse_grok_session_for_entry_impl(
    entry: &FileScanEntry,
    mtime_ms: i64,
    include_events: bool,
    unified_index: Option<&UnifiedLogIndex>,
    context: Option<&AdapterSyncContext>,
) -> anyhow::Result<Option<RawSession>> {
    let session_dir = entry
        .stat_target
        .parent()
        .ok_or_else(|| anyhow::anyhow!("grok updates path has no parent"))?;

    let summary = load_grok_summary(session_dir, &entry.session_id).unwrap_or(GrokSummary {
        session_id: entry.session_id.clone(),
        directory: entry.directory.clone(),
        started_at: 0,
        updated_at: None,
        current_model_id: None,
    });

    let reloaded_unified = match unified_index.and_then(|index| index.source_path.as_deref()) {
        Some(path)
            if file_scan::file_metadata_snapshot(path).as_ref()
                != unified_index.and_then(|index| index.file_snapshot.as_ref()) =>
        {
            Some(load_unified_log_index_from_path(path)?)
        }
        _ => None,
    };
    let active_unified = reloaded_unified.as_ref().or(unified_index);

    let updates_path = session_dir.join("updates.jsonl");
    let directory = summary.directory.clone().or(entry.directory.clone());
    let (mut messages, prompts, mut session_events) = if updates_path.try_exists()? {
        parse_grok_updates_with_prompts(&updates_path, directory.as_deref(), include_events)?
    } else {
        (Vec::new(), Vec::new(), Vec::new())
    };

    let usage_source_path = updates_path.to_str().map(str::to_string);
    let fallback_model = summary.current_model_id.clone().unwrap_or_else(|| "grok".to_string());
    let unified_events = active_unified
        .and_then(|index| index.sessions.get(&entry.session_id))
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let unified_source_path = active_unified
        .and_then(|index| index.source_path.as_deref())
        .and_then(|path| path.to_str())
        .map(str::to_string);
    let local_updated_at = summary
        .updated_at
        .into_iter()
        .chain(Some(summary.started_at).filter(|ts| *ts > 0))
        .chain(messages.iter().filter_map(|message| message.timestamp))
        .chain(session_events.iter().filter_map(|event| event.timestamp))
        .chain(prompts.iter().filter_map(|prompt| prompt.timestamp))
        .max();
    let preserve_unavailable_usage = active_unified.is_some_and(|index| index.unavailable);
    let preserve_rotated_usage = unified_events.is_empty()
        && context.is_some_and(|ctx| {
            ctx.session_meta().contains_key(&entry.session_id)
                && ctx.usage_state().get(&entry.session_id).is_some_and(|usage| {
                    usage.parser_version >= USAGE_PARSER_VERSION
                        && usage.source_updated_at == Some(mtime_ms)
                })
        });
    let preserved_updated_at = context.filter(|_| preserve_rotated_usage).and_then(|ctx| {
        let stored = ctx.session_meta().get(&entry.session_id)?.updated_at?;
        let metadata = ctx.metadata_state().get(&entry.session_id)?;
        (metadata.parser_version >= METADATA_PARSER_VERSION).then_some(stored)
    });
    let usage_events = if preserve_rotated_usage {
        Vec::new()
    } else {
        merge_grok_usage_events(
            prompts,
            usage_source_path.as_deref(),
            unified_events,
            unified_source_path.as_deref(),
            &fallback_model,
        )
    };

    let updated_at = local_updated_at
        .into_iter()
        .chain(preserved_updated_at)
        .chain(unified_events.iter().map(|event| event.timestamp))
        .chain(usage_events.iter().map(|event| event.timestamp))
        .max();
    let mut source_path = usage_source_path.clone();
    if messages.is_empty() {
        let chat_history_path = session_dir.join("chat_history.jsonl");
        if chat_history_path.is_file() {
            let (history_messages, history_events) = parse_chat_history_fallback(
                &chat_history_path,
                directory.as_deref(),
                include_events,
            )?;
            messages = history_messages;
            for event in &mut session_events {
                event.message_seq = None;
            }
            for mut event in history_events {
                event.event_seq = session_events.len() as u32;
                session_events.push(event);
            }
            source_path = chat_history_path.to_str().map(str::to_string);
        }
    }

    if messages.is_empty()
        && session_events.is_empty()
        && usage_events.is_empty()
        && !preserve_rotated_usage
    {
        return Ok(None);
    }

    let first_timestamp = messages
        .first()
        .and_then(|message| message.timestamp)
        .or_else(|| session_events.first().and_then(|event| event.timestamp))
        .or_else(|| usage_events.first().map(|event| event.timestamp));
    let started_at = summary.started_at.max(first_timestamp.unwrap_or(0));
    let started_at = if started_at == 0 { mtime_ms } else { started_at };

    let mut session = RawSession::search_only(
        summary.session_id,
        directory,
        started_at,
        updated_at,
        None,
        messages,
    );
    if !preserve_rotated_usage && !preserve_unavailable_usage {
        session = session.with_usage(usage_events, USAGE_PARSER_VERSION);
    }

    session.source_updated_at = Some(mtime_ms);
    session.metadata_parser_version = Some(METADATA_PARSER_VERSION);
    session.refresh_session_on_metadata_backfill = true;
    if include_events {
        session = session.with_events(session_events, EVENT_PARSER_VERSION);
    }
    session.source_file_path = source_path;
    Ok(Some(session))
}

fn load_grok_summary(session_dir: &Path, fallback_id: &str) -> anyhow::Result<GrokSummary> {
    let summary_path = session_dir.join("summary.json");
    let content = fs::read_to_string(&summary_path)?;
    let doc: Value = serde_json::from_str(&content)?;

    let session_id = doc
        .get("info")
        .and_then(|info| info.get("id"))
        .and_then(|id| id.as_str())
        .filter(|id| !id.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| fallback_id.to_string());

    let directory = doc
        .get("info")
        .and_then(|info| info.get("cwd"))
        .and_then(|cwd| cwd.as_str())
        .map(str::trim)
        .filter(|cwd| !cwd.is_empty())
        .map(str::to_string);

    let current_model_id = doc
        .get("current_model_id")
        .and_then(|model| model.as_str())
        .map(str::trim)
        .filter(|model| !model.is_empty())
        .map(str::to_string);

    let started_at = rfc3339_ms(doc.get("created_at")).unwrap_or(0);
    let updated_at = rfc3339_ms(doc.get("updated_at"));
    Ok(GrokSummary { session_id, directory, started_at, updated_at, current_model_id })
}

fn parse_chat_history_fallback(
    path: &Path,
    cwd: Option<&str>,
    include_events: bool,
) -> anyhow::Result<(Vec<RawMessage>, Vec<RawSessionEvent>)> {
    let file = fs::File::open(path)?;
    let mut messages = Vec::new();
    let mut session_events = Vec::new();
    for item in jsonl_indexed(BufReader::new(file).lines()) {
        let (line, val) = item?;
        let msg_type = val.get("type").and_then(Value::as_str).unwrap_or("");
        match msg_type {
            "user" => {
                if val.get("synthetic_reason").is_some_and(|reason| !reason.is_null()) {
                    continue;
                }
                let text = grok_history_text(val.get("content"));
                let queries = extract_user_queries(&text);
                let body = if queries.is_empty() { text } else { queries.join("\n\n") };
                if !body.is_empty() {
                    messages.push(RawMessage { role: Role::User, content: body, timestamp: None });
                }
            }
            "assistant" => {
                let text = grok_history_text(val.get("content"));
                if !text.is_empty() {
                    messages.push(RawMessage {
                        role: Role::Assistant,
                        content: text,
                        timestamp: None,
                    });
                }
                if include_events
                    && let Some(calls) = val.get("tool_calls").and_then(Value::as_array)
                {
                    for (index, call) in calls.iter().enumerate() {
                        let input = call.get("arguments").and_then(|value| {
                            value.as_str().and_then(|text| serde_json::from_str::<Value>(text).ok())
                        });
                        let update = serde_json::json!({
                            "sessionUpdate":"tool_call", "title":call.get("name"),
                            "toolCallId":call.get("id"), "rawInput":input
                        });
                        session_events.push(parse_grok_tool_event(
                            &val,
                            &update,
                            EventContext {
                                event_seq: session_events.len() as u32,
                                timestamp: None,
                                source_path: path.to_str().map(str::to_string),
                                source_event_id: Some(format!("history:{line}:tool:{index}")),
                                message_seq: messages.len().checked_sub(1).map(|seq| seq as u32),
                                parser_version: EVENT_PARSER_VERSION,
                            },
                            cwd,
                        ));
                    }
                }
            }
            "tool_result" if include_events => {
                let mut event = events::tool_result_event(
                    EventContext {
                        event_seq: session_events.len() as u32,
                        timestamp: None,
                        source_path: path.to_str().map(str::to_string),
                        source_event_id: Some(format!("history:{line}")),
                        message_seq: messages.len().checked_sub(1).map(|seq| seq as u32),
                        parser_version: EVENT_PARSER_VERSION,
                    },
                    None,
                    val.get("content").and_then(Value::as_str).map(str::to_string),
                );
                event.tool_call_id = val
                    .get("tool_call_id")
                    .and_then(Value::as_str)
                    .filter(|id| !id.trim().is_empty())
                    .map(str::to_string);
                event.attrs_json = Some(val.to_string());
                session_events.push(event);
            }
            _ => {}
        }
    }
    Ok((messages, session_events))
}

fn grok_history_text(content: Option<&Value>) -> String {
    match content {
        Some(Value::String(text)) => text.trim().to_string(),
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(|item| {
                item.as_str()
                    .or_else(|| item.get("text").and_then(Value::as_str))
                    .map(str::trim)
                    .filter(|text| !text.is_empty())
                    .map(str::to_string)
            })
            .collect::<Vec<_>>()
            .join("\n"),
        Some(Value::Object(object)) => {
            object.get("text").and_then(Value::as_str).unwrap_or("").trim().to_string()
        }
        _ => String::new(),
    }
}

fn extract_user_queries(text: &str) -> Vec<String> {
    const OPEN: &str = "<user_query>";
    const CLOSE: &str = "</user_query>";
    let mut blocks = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find(OPEN) {
        rest = &rest[start + OPEN.len()..];
        let Some(end) = rest.find(CLOSE) else {
            break;
        };
        let body = rest[..end].trim();
        if !body.is_empty() {
            blocks.push(body.to_string());
        }
        rest = &rest[end + CLOSE.len()..];
    }
    blocks
}

fn parse_grok_updates_with_prompts(
    updates_path: &Path,
    cwd: Option<&str>,
    include_events: bool,
) -> anyhow::Result<(Vec<RawMessage>, Vec<PromptTokenState>, Vec<RawSessionEvent>)> {
    let file = fs::File::open(updates_path)?;
    parse_grok_updates_reader_with_prompts(
        BufReader::new(file),
        updates_path.to_str(),
        cwd,
        include_events,
    )
}

#[cfg(test)]
fn parse_grok_updates_reader<R: BufRead>(
    reader: R,
    source_path: Option<&str>,
    cwd: Option<&str>,
    include_events: bool,
) -> anyhow::Result<(Vec<RawMessage>, Vec<RawUsageEvent>, Vec<RawSessionEvent>)> {
    let (messages, prompts, session_events) =
        parse_grok_updates_reader_with_prompts(reader, source_path, cwd, include_events)?;
    let usage_events = merge_grok_usage_events(prompts, source_path, &[], None, "grok");
    Ok((messages, usage_events, session_events))
}

fn parse_grok_updates_reader_with_prompts<R: BufRead>(
    reader: R,
    source_path: Option<&str>,
    cwd: Option<&str>,
    include_events: bool,
) -> anyhow::Result<(Vec<RawMessage>, Vec<PromptTokenState>, Vec<RawSessionEvent>)> {
    let mut messages = Vec::new();
    let mut session_events = Vec::new();
    let mut pending_agent: Option<PendingAgentMessage> = None;
    let mut prompts: Vec<PromptTokenState> = Vec::new();
    let mut prompt_index: HashMap<String, usize> = HashMap::new();
    let mut last_model: Option<String> = None;
    for item in jsonl_indexed(reader.lines()) {
        let (line_index, doc) = item?;

        let params = match doc.get("params") {
            Some(params) => params,
            None => continue,
        };
        let update = match params.get("update") {
            Some(update) => update,
            None => continue,
        };
        let session_update =
            update.get("sessionUpdate").and_then(|value| value.as_str()).unwrap_or("");
        let timestamp_ms = json_i64(doc.get("timestamp")).and_then(|ts| ts.checked_mul(1000));
        let prompt_idx = track_prompt_tokens(
            params,
            update,
            timestamp_ms,
            &mut prompts,
            &mut prompt_index,
            &mut last_model,
        );

        match session_update {
            "user_message_chunk" => {
                pending_agent = None;
                let content = extract_update_text(update.get("content"));
                if !content.is_empty() {
                    messages.push(RawMessage {
                        role: Role::User,
                        content,
                        timestamp: timestamp_ms,
                    });
                }
            }
            "agent_message_chunk" => {
                let content = extract_update_chunk_text(update.get("content"));
                if !content.trim().is_empty() {
                    push_or_append_agent_message(
                        &mut messages,
                        &mut pending_agent,
                        agent_chunk_key(params),
                        content,
                        timestamp_ms,
                    );
                }
            }
            "tool_call" | "tool_call_update" => {
                pending_agent = None;
                if include_events {
                    let context = EventContext {
                        event_seq: session_events.len() as u32,
                        timestamp: timestamp_ms,
                        source_path: source_path.map(str::to_string),
                        source_event_id: Some(line_index.to_string()),
                        message_seq: messages.len().checked_sub(1).map(|seq| seq as u32),
                        parser_version: EVENT_PARSER_VERSION,
                    };
                    session_events.push(parse_grok_tool_event(&doc, update, context, cwd));
                }
            }
            "turn_completed" => {
                pending_agent = None;
                if let Some(index) = prompt_idx
                    && let Some(usage) = update.get("usage").filter(|value| value.is_object())
                {
                    let meta_agent_ms =
                        params.get("_meta").and_then(|meta| json_i64(meta.get("agentTimestampMs")));
                    let prompt = &mut prompts[index];
                    let tc_timestamp =
                        timestamp_ms.or(meta_agent_ms).or(prompt.timestamp).unwrap_or_default();
                    prompt
                        .turn_completed_usages
                        .push(TurnCompletedUsage { timestamp: tc_timestamp, usage: usage.clone() });
                }
            }
            "agent_thought_chunk" | "available_commands_update" => {}
            _ => {}
        }
    }

    Ok((messages, prompts, session_events))
}

fn track_prompt_tokens(
    params: &Value,
    update: &Value,
    timestamp_ms: Option<i64>,
    prompts: &mut Vec<PromptTokenState>,
    prompt_index: &mut HashMap<String, usize>,
    last_model: &mut Option<String>,
) -> Option<usize> {
    let meta = params.get("_meta");
    if let Some(model) = meta.and_then(|m| m.get("modelId")).and_then(|value| value.as_str())
        && !model.is_empty()
    {
        *last_model = Some(model.to_string());
    }
    let prompt_id = update
        .get("prompt_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .or_else(|| {
            meta.and_then(|m| m.get("promptId"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|id| !id.is_empty())
        })?;
    let total_tokens = meta.and_then(|m| usage_json_i64(m.get("totalTokens"))).filter(|n| *n >= 0);
    let index = match prompt_index.get(prompt_id) {
        Some(index) => *index,
        None => {
            prompts.push(PromptTokenState {
                prompt_id: prompt_id.to_string(),
                peak_total_tokens: 0,
                timestamp: None,
                first_timestamp: None,
                turn_start_ms: None,
                min_agent_ms: None,
                max_agent_ms: None,
                model: None,
                turn_completed_usages: Vec::new(),
            });
            prompt_index.insert(prompt_id.to_string(), prompts.len() - 1);
            prompts.len() - 1
        }
    };
    let prompt = &mut prompts[index];
    if let Some(total_tokens) = total_tokens {
        prompt.peak_total_tokens = prompt.peak_total_tokens.max(total_tokens);
    }
    if let Some(ts) = timestamp_ms {
        prompt.first_timestamp = Some(prompt.first_timestamp.map_or(ts, |prev| prev.min(ts)));
        prompt.timestamp = Some(ts);
    }
    if prompt.turn_start_ms.is_none() {
        prompt.turn_start_ms = meta.and_then(|m| json_i64(m.get("turnStartMs")));
    }
    if let Some(agent_ms) = meta.and_then(|m| json_i64(m.get("agentTimestampMs"))) {
        prompt.min_agent_ms = Some(prompt.min_agent_ms.map_or(agent_ms, |prev| prev.min(agent_ms)));
        prompt.max_agent_ms = Some(prompt.max_agent_ms.map_or(agent_ms, |prev| prev.max(agent_ms)));
    }
    if prompt.model.is_none() {
        prompt.model = last_model.clone();
    }
    Some(index)
}

fn build_prompt_windows(prompts: &[PromptTokenState]) -> Vec<Option<(i64, i64)>> {
    let mut starts: Vec<Option<i64>> = Vec::with_capacity(prompts.len());
    let mut raw_ends: Vec<Option<i64>> = Vec::with_capacity(prompts.len());
    for prompt in prompts {
        let start = prompt.turn_start_ms.or(prompt.min_agent_ms).or(prompt.first_timestamp);
        let end = prompt
            .max_agent_ms
            .map(|t| t.saturating_add(1_000))
            .or_else(|| prompt.timestamp.map(|t| t.saturating_add(1_999)))
            .or(start);
        starts.push(start);
        raw_ends.push(match (start, end) {
            (Some(s), Some(e)) => Some(e.max(s)),
            _ => None,
        });
    }
    let mut windows = Vec::with_capacity(prompts.len());
    for index in 0..prompts.len() {
        let window = match (starts[index], raw_ends[index]) {
            (Some(start), Some(mut end)) => {
                if let Some(next_start) = starts.get(index + 1).and_then(|s| *s)
                    && next_start > start
                {
                    end = end.min(next_start.saturating_sub(1));
                }
                Some((start, end.max(start)))
            }
            _ => None,
        };
        windows.push(window);
    }
    windows
}

fn match_unified_event_to_prompt(
    event: &UnifiedInferenceEvent,
    prompts: &[PromptTokenState],
    windows: &[Option<(i64, i64)>],
) -> Option<usize> {
    if let Some(elapsed) = event.elapsed_since_turn_start_ms {
        let est_turn_start = event.timestamp.saturating_sub(elapsed);
        if let Some((index, _)) = prompts
            .iter()
            .enumerate()
            .filter_map(|(index, prompt)| {
                let turn_start = prompt.turn_start_ms?;
                let diff = est_turn_start.abs_diff(turn_start);
                (diff <= 2_000).then_some((index, diff))
            })
            .min_by_key(|(_, diff)| *diff)
        {
            return Some(index);
        }
    }

    windows
        .iter()
        .enumerate()
        .filter_map(|(index, window)| {
            let (start, end) = (*window)?;
            (start <= event.timestamp && event.timestamp <= end).then_some((index, start))
        })
        .max_by_key(|(_, start)| *start)
        .map(|(index, _)| index)
}

fn turn_completed_usage_events(
    prompt: &PromptTokenState,
    updates_path: Option<&str>,
    fallback_model: &str,
    seen_keys: &mut HashMap<String, usize>,
) -> Vec<RawUsageEvent> {
    let prompt_model = prompt
        .model
        .as_deref()
        .map(str::trim)
        .filter(|model| !model.is_empty())
        .unwrap_or(fallback_model);
    let mut events = Vec::new();
    for tc in &prompt.turn_completed_usages {
        let mut model_entries: Vec<(&str, &Value)> = tc
            .usage
            .get("modelUsage")
            .and_then(Value::as_object)
            .map(|map| {
                let mut entries: Vec<(&str, &Value)> = map
                    .iter()
                    .filter_map(|(model, value)| {
                        let model = model.trim();
                        (!model.is_empty() && value.is_object()).then_some((model, value))
                    })
                    .collect();
                entries.sort_by(|left, right| left.0.cmp(right.0));
                entries
            })
            .unwrap_or_default();
        if model_entries.is_empty() {
            model_entries.push((prompt_model, &tc.usage));
        }
        for (model, u) in model_entries {
            let cache_read_tokens = usage_json_i64(u.get("cachedReadTokens")).unwrap_or(0).max(0);
            let cache_write_tokens =
                usage_json_i64(u.get("cacheCreationTokens")).unwrap_or(0).max(0);
            let reasoning_tokens = usage_json_i64(u.get("reasoningTokens")).unwrap_or(0).max(0);
            let raw_input = usage_json_i64(u.get("inputTokens")).unwrap_or(0).max(0);
            let raw_output = usage_json_i64(u.get("outputTokens")).unwrap_or(0).max(0);

            let cache_read = cache_read_tokens.min(raw_input);
            let cache_write = cache_write_tokens.min(raw_input.saturating_sub(cache_read));
            let input_tokens = raw_input.saturating_sub(cache_read).saturating_sub(cache_write);
            let reasoning = reasoning_tokens.min(raw_output);
            let output_tokens = raw_output.saturating_sub(reasoning);

            if input_tokens == 0
                && output_tokens == 0
                && cache_read == 0
                && cache_write == 0
                && reasoning == 0
            {
                continue;
            }

            let base_key = format!("turn:{}:{model}", prompt.prompt_id);
            let occurrence = seen_keys.entry(base_key.clone()).or_insert(0);
            let event_key =
                if *occurrence == 0 { base_key } else { format!("{base_key}:{}", *occurrence) };
            *occurrence += 1;

            events.push(RawUsageEvent {
                model: model.to_string(),
                provider: "xai".to_string(),
                input_tokens,
                output_tokens,
                cache_read_tokens: cache_read,
                cache_write_tokens: cache_write,
                reasoning_tokens: reasoning,
                source_path: updates_path.map(str::to_string),
                raw_usage_json: Some(u.to_string()),
                ..RawUsageEvent::observed(event_key, 0, tc.timestamp, USAGE_PARSER_VERSION)
            });
        }
    }
    events
}

fn merge_grok_usage_events(
    prompts: Vec<PromptTokenState>,
    updates_path: Option<&str>,
    unified_events: &[UnifiedInferenceEvent],
    unified_path: Option<&str>,
    fallback_model: &str,
) -> Vec<RawUsageEvent> {
    let windows = build_prompt_windows(&prompts);
    let mut matched_prompts = vec![false; prompts.len()];
    let mut matched_prompt_indices: Vec<Option<usize>> = Vec::with_capacity(unified_events.len());
    for event in unified_events {
        if let Some(prompt_idx) = match_unified_event_to_prompt(event, &prompts, &windows) {
            matched_prompts[prompt_idx] = true;
            matched_prompt_indices.push(Some(prompt_idx));
        } else {
            matched_prompt_indices.push(None);
        }
    }

    let has_turn_usage: Vec<bool> =
        prompts.iter().map(|prompt| !prompt.turn_completed_usages.is_empty()).collect();
    let prompt_models: Vec<Option<String>> =
        prompts.iter().map(|prompt| prompt.model.clone()).collect();
    let covered_prompts: Vec<bool> = matched_prompts
        .iter()
        .zip(&has_turn_usage)
        .map(|(matched, has_turn)| *matched || *has_turn)
        .collect();

    let mut seen_turn_keys: HashMap<String, usize> = HashMap::new();
    let mut combined = Vec::new();
    for (prompt, has_turn) in prompts.iter().zip(&has_turn_usage) {
        if *has_turn {
            combined.extend(turn_completed_usage_events(
                prompt,
                updates_path,
                fallback_model,
                &mut seen_turn_keys,
            ));
        }
    }

    combined.extend(prompt_usage_events(
        prompts,
        &covered_prompts,
        updates_path,
        Some(fallback_model),
    ));
    for (event, prompt_idx) in unified_events.iter().zip(matched_prompt_indices) {
        if let Some(idx) = prompt_idx
            && has_turn_usage.get(idx).copied().unwrap_or(false)
        {
            continue;
        }
        let prompt_model = prompt_idx.and_then(|idx| prompt_models.get(idx).cloned().flatten());
        let model = if !event.model.is_empty() {
            event.model.clone()
        } else {
            prompt_model
                .filter(|model| !model.is_empty())
                .unwrap_or_else(|| fallback_model.to_string())
        };
        combined.push(RawUsageEvent {
            model,
            provider: "xai".to_string(),
            input_tokens: event.input_tokens,
            output_tokens: event.output_tokens,
            cache_read_tokens: event.cache_read_tokens,
            reasoning_tokens: event.reasoning_tokens,
            source_path: unified_path.map(str::to_string),
            raw_usage_json: Some(event.raw_usage_json.clone()),
            ..RawUsageEvent::observed(
                event.event_key.clone(),
                0,
                event.timestamp,
                USAGE_PARSER_VERSION,
            )
        });
    }
    combined.sort_by_key(|event| event.timestamp);
    for (seq, event) in combined.iter_mut().enumerate() {
        event.event_seq = seq as u32;
    }
    combined
}

fn prompt_usage_events(
    prompts: Vec<PromptTokenState>,
    matched_prompts: &[bool],
    source_path: Option<&str>,
    fallback_model: Option<&str>,
) -> Vec<RawUsageEvent> {
    let mut events = Vec::new();
    let mut previous_peak = 0i64;
    for (index, prompt) in prompts.into_iter().enumerate() {
        let covered = matched_prompts.get(index).copied().unwrap_or(false);
        let cur = prompt.peak_total_tokens;
        if cur <= 0 {
            continue;
        }
        let delta = if cur > previous_peak { cur - previous_peak } else { cur };
        previous_peak = cur;
        if covered {
            continue;
        }
        let model = prompt
            .model
            .filter(|model| !model.is_empty())
            .or_else(|| fallback_model.map(str::to_string))
            .unwrap_or_default();
        events.push(RawUsageEvent {
            model,
            provider: "xai".to_string(),
            input_tokens: delta,
            source_path: source_path.map(str::to_string),
            raw_usage_json: Some(format!("{{\"totalTokens\":{cur}}}")),
            ..RawUsageEvent::derived(
                format!("prompt:{}", prompt.prompt_id),
                events.len() as u32,
                prompt.timestamp.unwrap_or_default(),
                USAGE_PARSER_VERSION,
            )
        });
    }
    events
}

fn agent_chunk_key(params: &Value) -> AgentChunkKey {
    let meta = params.get("_meta");
    AgentChunkKey {
        prompt_id: meta
            .and_then(|meta| meta.get("promptId"))
            .and_then(|prompt| prompt.as_str())
            .filter(|prompt| !prompt.is_empty())
            .map(str::to_string),
        turn_start_ms: json_i64(meta.and_then(|meta| meta.get("turnStartMs"))),
    }
}

fn push_or_append_agent_message(
    messages: &mut Vec<RawMessage>,
    pending_agent: &mut Option<PendingAgentMessage>,
    key: AgentChunkKey,
    content: String,
    timestamp: Option<i64>,
) {
    if let Some(pending) = pending_agent
        && pending.key == key
        && let Some(message) = messages.get_mut(pending.message_index)
    {
        message.content.push_str(&content);
        return;
    }

    let message_index = messages.len();
    messages.push(RawMessage { role: Role::Assistant, content, timestamp });
    *pending_agent = Some(PendingAgentMessage { key, message_index });
}

fn extract_update_text(content: Option<&Value>) -> String {
    let Some(content) = content else {
        return String::new();
    };
    if let Some(text) = content.as_str() {
        return text.trim().to_string();
    }
    if let Some(text) = content.get("text").and_then(|text| text.as_str()) {
        return text.trim().to_string();
    }
    if let Some(parts) = content.as_array() {
        let mut out = Vec::new();
        for part in parts {
            if let Some(text) = part.get("text").and_then(|text| text.as_str()) {
                let text = text.trim();
                if !text.is_empty() {
                    out.push(text);
                }
            }
        }
        return out.join("\n");
    }
    String::new()
}

fn extract_update_chunk_text(content: Option<&Value>) -> String {
    let Some(content) = content else {
        return String::new();
    };
    if let Some(text) = content.as_str() {
        return text.to_string();
    }
    if let Some(text) = content.get("text").and_then(|text| text.as_str()) {
        return text.to_string();
    }
    if let Some(parts) = content.as_array() {
        let mut out = Vec::new();
        for part in parts {
            if let Some(text) = part.get("text").and_then(|text| text.as_str())
                && !text.trim().is_empty()
            {
                out.push(text);
            }
        }
        return out.join("\n");
    }
    String::new()
}

fn parse_grok_tool_event(
    doc: &Value,
    update: &Value,
    context: EventContext,
    cwd: Option<&str>,
) -> RawSessionEvent {
    let is_call = update.get("sessionUpdate").and_then(Value::as_str) == Some("tool_call");
    let name = update.get("title").and_then(Value::as_str);
    let input = update.get("rawInput");
    let mut event = if is_call {
        events::tool_call_event(context, name.unwrap_or("tool").to_string(), input)
    } else {
        events::tool_result_event(context, name.map(str::to_string), None)
    };
    event.status = update.get("status").and_then(Value::as_str).map(str::to_string);
    event.tool_call_id = update
        .get("toolCallId")
        .and_then(Value::as_str)
        .filter(|id| !id.trim().is_empty())
        .map(str::to_string);
    event.attrs_json = Some(doc.to_string());
    event.files = grok_file_evidence(update, cwd);
    if is_call
        && name == Some("run_terminal_command")
        && let Some(command) = input.and_then(|input| input.get("command")).and_then(Value::as_str)
    {
        let (files, status) = events::shell_file_evidence(command, None);
        event.files = files;
        event.command_evidence_status = Some(status);
    }
    if is_call {
        event.kind = match name {
            Some("read_file") => "file_read",
            Some("search_replace" | "write") => "file_write",
            Some("run_terminal_command") => "command",
            _ => "tool_call",
        }
        .to_string();
        event.target = if name == Some("run_terminal_command") {
            input.and_then(|input| input.get("command")).and_then(Value::as_str).map(str::to_string)
        } else {
            event.files.first().map(|file| file.path.clone())
        };
    } else {
        event.target = event.files.first().map(|file| file.path.clone());
    }
    event
}

fn grok_file_evidence(update: &Value, cwd: Option<&str>) -> Vec<FileEvidence> {
    let mut files = Vec::new();
    let is_call = update.get("sessionUpdate").and_then(Value::as_str) == Some("tool_call");
    let kind = if is_call { FileEvidenceKind::Call } else { FileEvidenceKind::Observation };
    let mut add = |path: Option<&str>, operation| {
        if let Some(path) = path.filter(|path| !path.trim().is_empty()) {
            let file = FileEvidence {
                path: path.to_string(),
                operation,
                kind: kind.clone(),
                cwd: cwd.map(str::to_string),
                target: None,
            };
            if !files.contains(&file) {
                files.push(file);
            }
        }
    };
    if is_call {
        let input = update.get("rawInput");
        match update.get("title").and_then(Value::as_str) {
            Some("read_file") => add(
                input.and_then(|input| input.get("target_file")).and_then(Value::as_str),
                FileOperation::Read,
            ),
            Some("search_replace" | "write") => add(
                input.and_then(|input| input.get("file_path")).and_then(Value::as_str),
                FileOperation::Write,
            ),
            _ => {}
        }
    } else {
        if let Some(output) = update.get("rawOutput") {
            match output.get("type").and_then(Value::as_str) {
                Some("ReadFile") => add(
                    output.pointer("/FileContent/absolute_path").and_then(Value::as_str),
                    FileOperation::Read,
                ),
                Some("SearchReplace") => add(
                    output.pointer("/EditsApplied/absolute_path").and_then(Value::as_str),
                    FileOperation::Write,
                ),
                _ => {}
            }
        }
        if let Some(content) = update.get("content").and_then(Value::as_array) {
            for item in content {
                if item.get("type").and_then(Value::as_str) == Some("diff") {
                    add(item.get("path").and_then(Value::as_str), FileOperation::Write);
                }
            }
        }
    }
    files
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adapters::test_support::{seed_empty_event_state, seed_empty_metadata_state};
    use crate::adapters::test_support::{seed_empty_usage_state, store as setup_store};
    use crate::types::Session;
    use std::io::Cursor;

    fn temp_grok_root(label: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!(
            "recall-grok-test-{}-{}",
            label,
            uuid::Uuid::new_v4()
        ));
        fs::create_dir_all(&root).unwrap();
        root
    }

    fn write_grok_session(
        root: &Path,
        workspace_encoded: &str,
        session_id: &str,
        summary: &str,
        updates: &str,
    ) -> PathBuf {
        let session_dir = root.join(workspace_encoded).join(session_id);
        fs::create_dir_all(&session_dir).unwrap();
        fs::write(session_dir.join("summary.json"), summary).unwrap();
        let updates_path = session_dir.join("updates.jsonl");
        fs::write(&updates_path, updates).unwrap();
        updates_path
    }

    fn make_existing_session(source_id: &str, updated_at: i64, message_count: u32) -> Session {
        Session {
            source: "grok".to_string(),
            source_id: source_id.to_string(),
            title: "existing".to_string(),
            updated_at: Some(updated_at),
            message_count,
            ..crate::types::test_support::session(&format!("internal-{source_id}"))
        }
    }

    #[test]
    fn decode_grok_workspace_dir_decodes_percent_encoding() {
        assert_eq!(
            decode_grok_workspace_dir("%2FUsers%2Fx%2Fgit%2Fsamzong%2FRecall").as_deref(),
            Some("/Users/x/git/samzong/Recall")
        );
    }

    #[test]
    fn parse_grok_updates_extracts_messages() {
        let jsonl = r#"{"timestamp":10,"method":"session/update","params":{"sessionId":"019e9003-1ed9-70e3-803b-1e7f96a072eb","update":{"sessionUpdate":"user_message_chunk","content":{"type":"text","text":"hello"}},"_meta":{"totalTokens":100,"turnStartMs":1000}}}
{"timestamp":11,"method":"session/update","params":{"sessionId":"019e9003-1ed9-70e3-803b-1e7f96a072eb","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"hi"}},"_meta":{"totalTokens":250,"promptId":"prompt-1","modelId":"grok-composer-2.5-fast","turnStartMs":1000}}}
{"timestamp":12,"method":"session/update","params":{"sessionId":"019e9003-1ed9-70e3-803b-1e7f96a072eb","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":" there"}},"_meta":{"totalTokens":255,"promptId":"prompt-1","turnStartMs":1000}}}
{"timestamp":20,"method":"session/update","params":{"sessionId":"019e9003-1ed9-70e3-803b-1e7f96a072eb","update":{"sessionUpdate":"user_message_chunk","content":{"type":"text","text":"next"}},"_meta":{"totalTokens":260,"turnStartMs":2000}}}
{"timestamp":21,"method":"session/update","params":{"sessionId":"019e9003-1ed9-70e3-803b-1e7f96a072eb","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"done"}},"_meta":{"totalTokens":400,"promptId":"prompt-2","turnStartMs":2000}}}
"#;

        let (messages, usage_events, _) =
            parse_grok_updates_reader(Cursor::new(jsonl), None, None, true).unwrap();

        assert_eq!(messages.len(), 4);
        assert_eq!(messages[0].role, Role::User);
        assert_eq!(messages[0].content, "hello");
        assert_eq!(messages[1].content, "hi there");
        assert_eq!(usage_events.len(), 2);
        assert_eq!(usage_events[0].event_key, "prompt:prompt-1");
        assert_eq!(usage_events[0].input_tokens, 255);
        assert_eq!(usage_events[0].model, "grok-composer-2.5-fast");
        assert_eq!(usage_events[0].timestamp, 12_000);
        assert_eq!(usage_events[1].event_key, "prompt:prompt-2");
        assert_eq!(usage_events[1].input_tokens, 145);
    }

    #[test]
    fn parse_grok_updates_preserves_native_edit_lifecycle() {
        let jsonl = r#"{"timestamp":1788319322,"params":{"update":{"sessionUpdate":"user_message_chunk","content":{"type":"text","text":"Document share inventory"}}}}
{"timestamp":1788319323,"params":{"update":{"sessionUpdate":"tool_call","toolCallId":"edit-101","title":"search_replace","rawInput":{"file_path":"DEVELOPMENT.md","old_string":"share","new_string":"share\nlist"}}}}
{"timestamp":1788319323,"params":{"update":{"sessionUpdate":"tool_call_update","toolCallId":"edit-101","kind":"edit","title":"Edit DEVELOPMENT.md","content":[{"type":"diff","path":"DEVELOPMENT.md","oldText":"share","newText":"share\nlist"}],"rawInput":{"variant":"SearchReplace","file_path":"DEVELOPMENT.md","old_string":"share","new_string":"share\nlist","replace_all":false}}}}
{"timestamp":1788319324,"params":{"update":{"sessionUpdate":"tool_call_update","toolCallId":"edit-101","status":"completed","content":[{"type":"diff","path":"DEVELOPMENT.md","oldText":"share","newText":"share\nlist"}],"rawOutput":{"type":"SearchReplace","EditsApplied":{"absolute_path":"DEVELOPMENT.md","old_string":"share","new_string":"share\nlist","edits":{"details":[{"old_line":28,"new_line":28}]}}}}}}
{"params":{"update":{"sessionUpdate":"tool_call_update","toolCallId":"failed-edit","status":"failed","content":[{"type":"content","content":{"type":"text","text":"No match"}}]}}}
{"timestamp":1788319325,"params":{"update":{"sessionUpdate":"tool_call","toolCallId":"read-102","title":"read_file","rawInput":{"target_file":"DEVELOPMENT.md"}}}}
{"timestamp":1788319326,"params":{"update":{"sessionUpdate":"tool_call_update","toolCallId":"read-102","status":"completed","rawOutput":{"type":"ReadFile","FileContent":{"absolute_path":"DEVELOPMENT.md","content":"share\nlist","total_lines":2}}}}}
{"timestamp":1788319327,"params":{"update":{"sessionUpdate":"tool_call","toolCallId":"shell-103","title":"run_terminal_command","rawInput":{"command":"git diff -- DEVELOPMENT.md"}}}}
"#;
        let (messages, _, events) = parse_grok_updates_reader(
            Cursor::new(jsonl),
            Some("/native/updates.jsonl"),
            Some("/tmp/project"),
            true,
        )
        .unwrap();
        assert_eq!(messages.len(), 1);
        assert_eq!(events.len(), 7);
        for (index, event) in events[..3].iter().enumerate() {
            assert_eq!(event.tool_call_id.as_deref(), Some("edit-101"));
            assert_eq!(event.source_event_id, Some((index + 1).to_string()));
            assert_eq!(event.source_path.as_deref(), Some("/native/updates.jsonl"));
            assert_eq!(event.message_seq, Some(0));
            assert_eq!(event.files.len(), 1);
            assert_eq!(event.files[0].operation, FileOperation::Write);
            assert_eq!(event.files[0].path, "DEVELOPMENT.md");
            assert_eq!(event.files[0].cwd.as_deref(), Some("/tmp/project"));
            assert!(event.files[0].target.is_none());
            let original: Value =
                serde_json::from_str(jsonl.lines().nth(index + 1).unwrap()).unwrap();
            let preserved: Value =
                serde_json::from_str(event.attrs_json.as_deref().unwrap()).unwrap();
            assert_eq!(original, preserved);
        }
        assert_eq!(events[0].files[0].kind, FileEvidenceKind::Call);
        assert_eq!(events[1].files[0].kind, FileEvidenceKind::Observation);
        assert_eq!(events[2].files[0].kind, FileEvidenceKind::Observation);
        assert_eq!(events[0].timestamp, Some(1_788_319_323_000));
        assert_eq!(events[0].status, None);
        assert_eq!(events[1].status, None);
        assert_eq!(events[2].status.as_deref(), Some("completed"));
        assert_eq!(events[3].status.as_deref(), Some("failed"));
        assert_eq!(events[3].timestamp, None);
        assert!(events[3].files.is_empty());
        assert_eq!(events[4].files[0].operation, FileOperation::Read);
        assert_eq!(events[5].files[0].kind, FileEvidenceKind::Observation);
        assert_eq!(events[5].files[0].operation, FileOperation::Read);
        assert_eq!(events[6].kind, "command");
        assert_eq!(events[6].target.as_deref(), Some("git diff -- DEVELOPMENT.md"));
        assert!(events[6].files.is_empty());
        assert_eq!(
            events[6].command_evidence_status,
            Some(crate::types::CommandEvidenceStatus::Unsupported)
        );
        let (_, _, reads) = parse_grok_updates_reader(
            Cursor::new(
                jsonl.replace("git diff -- DEVELOPMENT.md", "git restore -- DEVELOPMENT.md"),
            ),
            Some("/native/updates.jsonl"),
            Some("/tmp/project"),
            true,
        )
        .unwrap();
        assert_eq!(reads[6].files[0].path, "DEVELOPMENT.md");
        assert_eq!(reads[6].files[0].kind, FileEvidenceKind::Command);
        assert_eq!(reads[6].files[0].cwd, None);
        assert_eq!(
            reads[6].command_evidence_status,
            Some(crate::types::CommandEvidenceStatus::Unsupported)
        );
        let (messages, _, events) =
            parse_grok_updates_reader(Cursor::new(jsonl), None, None, false).unwrap();
        assert_eq!(messages.len(), 1);
        assert!(events.is_empty());
    }

    #[test]
    fn parse_grok_updates_preserves_usage_after_compaction_shrink() {
        let jsonl = r#"{"timestamp":10,"method":"session/update","params":{"sessionId":"s","update":{"sessionUpdate":"agent_thought_chunk","content":{"type":"text","text":"a"}},"_meta":{"totalTokens":1000,"promptId":"prompt-a"}}}
{"timestamp":20,"method":"session/update","params":{"sessionId":"s","update":{"sessionUpdate":"agent_thought_chunk","content":{"type":"text","text":"b"}},"_meta":{"totalTokens":800,"requestTrimmedTokens":250,"promptId":"prompt-b"}}}
{"timestamp":30,"method":"session/update","params":{"sessionId":"s","update":{"sessionUpdate":"agent_thought_chunk","content":{"type":"text","text":"c"}},"_meta":{"totalTokens":900,"promptId":"prompt-c"}}}
{"timestamp":40,"method":"session/update","params":{"sessionId":"s","update":{"sessionUpdate":"agent_thought_chunk","content":{"type":"text","text":"d"}},"_meta":{"totalTokens":900,"promptId":"prompt-d"}}}
"#;

        let (_, usage_events, _) =
            parse_grok_updates_reader(Cursor::new(jsonl), None, None, true).unwrap();

        assert_eq!(usage_events.len(), 4);
        assert_eq!(usage_events[0].event_key, "prompt:prompt-a");
        assert_eq!(usage_events[0].input_tokens, 1000);
        assert_eq!(usage_events[1].event_key, "prompt:prompt-b");
        assert_eq!(usage_events[1].input_tokens, 800);
        assert_eq!(usage_events[1].token_source, crate::types::TokenSource::Derived);
        assert_eq!(usage_events[2].event_key, "prompt:prompt-c");
        assert_eq!(usage_events[2].input_tokens, 100);
        assert_eq!(usage_events[3].event_key, "prompt:prompt-d");
        assert_eq!(usage_events[3].input_tokens, 900);
    }

    #[test]
    fn parse_grok_session_falls_back_to_chat_history_without_losing_usage_provenance() {
        let root = temp_grok_root("history");
        let session_id = "019e9003-1ed9-70e3-803b-1e7f96a072eb";
        let session_dir = root.join("%2Ftmp").join(session_id);
        fs::create_dir_all(&session_dir).unwrap();
        let updates_path = session_dir.join("updates.jsonl");
        fs::write(
            &updates_path,
            r#"{"timestamp":10,"method":"session/update","params":{"sessionId":"s","update":{"sessionUpdate":"agent_thought_chunk","content":{"type":"text","text":"thinking"}},"_meta":{"totalTokens":100,"promptId":"prompt-a"}}}
"#,
        )
        .unwrap();
        let chat_history_path = session_dir.join("chat_history.jsonl");
        fs::write(
            &chat_history_path,
            r#"{"type":"user","content":[{"type":"text","text":"<user_query>hello from history</user_query>"}]}
{"type":"user","synthetic_reason":"env","content":"ignore"}
{"type":"assistant","content":"hi","tool_calls":[{"id":"call-1","name":"search_replace","arguments":"{\"file_path\":\"/repo/a.rs\",\"old_string\":\"old\",\"new_string\":\"new\"}"}]}
{"type":"tool_result","tool_call_id":"call-1","content":"edited"}
"#,
        )
        .unwrap();
        let session = parse_grok_session_for_entry(
            &FileScanEntry {
                session_id: session_id.to_string(),
                stat_target: updates_path.clone(),
                directory: None,
            },
            1,
            true,
        )
        .unwrap()
        .unwrap();
        assert_eq!(session.messages.len(), 2);
        assert_eq!(session.event_parser_version, Some(EVENT_PARSER_VERSION));
        assert_eq!(session.events.len(), 2);
        assert_eq!(session.events[0].files[0].path, "/repo/a.rs");
        assert_eq!(session.events[0].files[0].kind, FileEvidenceKind::Call);
        assert!(session.events[1].files.is_empty());
        assert!(session.events.iter().all(|event| event.tool_call_id.as_deref() == Some("call-1")
            && event.status.is_none()
            && event.message_seq == Some(1)));
        let attrs: Value =
            serde_json::from_str(session.events[0].attrs_json.as_deref().unwrap()).unwrap();
        assert_eq!(attrs["tool_calls"][0]["id"], "call-1");
        let repeated_update = r#"{"timestamp":11,"method":"session/update","params":{"update":{"sessionUpdate":"tool_call_update","title":"search_replace","toolCallId":"call-1","rawOutput":{"partial":"working"}}}}
"#;
        let mut updates = fs::read_to_string(&updates_path).unwrap();
        updates.push_str(repeated_update);
        fs::write(&updates_path, updates).unwrap();
        let combined = parse_grok_session_for_entry(
            &FileScanEntry {
                session_id: session_id.to_string(),
                stat_target: updates_path.clone(),
                directory: None,
            },
            2,
            true,
        )
        .unwrap()
        .unwrap();
        assert_eq!(combined.events.len(), 3);
        assert_eq!(combined.events[0].actor, "tool");
        assert_eq!(combined.events[2].actor, "tool");
        let partial: Value =
            serde_json::from_str(combined.events[0].attrs_json.as_deref().unwrap()).unwrap();
        let terminal: Value =
            serde_json::from_str(combined.events[2].attrs_json.as_deref().unwrap()).unwrap();
        assert_eq!(partial["params"]["update"]["rawOutput"]["partial"], "working");
        assert_eq!(terminal["type"], "tool_result");
        assert_eq!(terminal["tool_call_id"], "call-1");
        assert_eq!(combined.events[0].source_path.as_deref(), updates_path.to_str());
        assert_eq!(combined.events[0].message_seq, None);
        assert_eq!(combined.events[1].source_path.as_deref(), chat_history_path.to_str());
        assert_eq!(combined.events[1].message_seq, Some(1));
        assert_eq!(session.messages[0].content, "hello from history");
        assert_eq!(session.messages[1].content, "hi");
        assert_eq!(session.source_file_path.as_deref(), chat_history_path.to_str());
        assert_eq!(session.usage_events.len(), 1);
        assert_eq!(session.usage_events[0].source_path.as_deref(), updates_path.to_str());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn collect_grok_entries_reads_summary_cwd() {
        let root = temp_grok_root("collect");
        let session_id = "019e9003-1ed9-70e3-803b-1e7f96a072eb";
        write_grok_session(
            &root,
            "%2Ftmp%2Fproject",
            session_id,
            r#"{"info":{"id":"019e9003-1ed9-70e3-803b-1e7f96a072eb","cwd":"/tmp/from-summary"},"created_at":"2026-06-04T00:00:00Z"}"#,
            r#"{"timestamp":1,"method":"session/update","params":{"sessionId":"019e9003-1ed9-70e3-803b-1e7f96a072eb","update":{"sessionUpdate":"user_message_chunk","content":{"type":"text","text":"hey"}}}}"#,
        );

        let (entries, reconcile) = collect_grok_entries(&root);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].session_id, session_id);
        assert_eq!(entries[0].directory.as_deref(), Some("/tmp/from-summary"));
        assert!(matches!(
            reconcile,
            ReconcilePlan::ExactTombstones(ids) if ids.is_empty()
        ));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn collect_grok_entries_skips_subagent_sessions() {
        let root = temp_grok_root("subagent");
        let normal_id = "019e9003-1ed9-70e3-803b-1e7f96a072eb";
        let subagent_id = "119e9003-1ed9-70e3-803b-1e7f96a072eb";
        let resume_id = "229e9003-1ed9-70e3-803b-1e7f96a072eb";
        write_grok_session(
            &root,
            "%2Ftmp%2Fproject",
            normal_id,
            r#"{"info":{"id":"019e9003-1ed9-70e3-803b-1e7f96a072eb","cwd":"/tmp/project"},"created_at":"2026-06-04T00:00:00Z"}"#,
            r#"{"timestamp":1,"method":"session/update","params":{"sessionId":"019e9003-1ed9-70e3-803b-1e7f96a072eb","update":{"sessionUpdate":"user_message_chunk","content":{"type":"text","text":"hey"}}}}"#,
        );
        write_grok_session(
            &root,
            "%2Ftmp%2Fproject",
            subagent_id,
            r#"{"info":{"id":"119e9003-1ed9-70e3-803b-1e7f96a072eb","cwd":"/tmp/project"},"created_at":"2026-06-04T00:00:00Z","session_kind":"subagent"}"#,
            r#"{"timestamp":1,"method":"session/update","params":{"sessionId":"119e9003-1ed9-70e3-803b-1e7f96a072eb","update":{"sessionUpdate":"user_message_chunk","content":{"type":"text","text":"machinery"}}}}"#,
        );
        write_grok_session(
            &root,
            "%2Ftmp%2Fproject",
            resume_id,
            r#"{"info":{"id":"229e9003-1ed9-70e3-803b-1e7f96a072eb","cwd":"/tmp/project"},"created_at":"2026-06-04T00:00:00Z","session_kind":"subagent_resume"}"#,
            r#"{"timestamp":1,"method":"session/update","params":{"sessionId":"229e9003-1ed9-70e3-803b-1e7f96a072eb","update":{"sessionUpdate":"user_message_chunk","content":{"type":"text","text":"machinery"}}}}"#,
        );

        let (entries, reconcile) = collect_grok_entries(&root);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].session_id, normal_id);
        assert!(matches!(
            reconcile,
            ReconcilePlan::ExactTombstones(ids)
                if ids == HashSet::from([subagent_id.to_string(), resume_id.to_string()])
        ));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn unreadable_root_is_unavailable_without_reconcile_plan() {
        let root = tempfile::tempdir().unwrap();
        let not_directory = root.path().join("sessions");
        fs::write(&not_directory, "not a directory").unwrap();
        let store = setup_store();

        let result = scan_for_sync_impl(
            &not_directory,
            &AdapterSyncContext::from_store_for_test(&store, "grok").unwrap(),
            None,
            false,
            false,
        )
        .unwrap();

        assert!(matches!(result.reconcile, Some(ReconcilePlan::UnavailableInventory(_))));
    }

    #[test]
    fn unreadable_nested_directory_is_partial_without_reconcile_plan() {
        let root = tempfile::tempdir().unwrap();
        let not_directory = root.path().join("workspace");
        fs::write(&not_directory, "not a directory").unwrap();
        let mut entries = Vec::new();
        let mut subagent_ids = Vec::new();
        let mut issues = Vec::new();

        collect_grok_workspace(&not_directory, None, &mut entries, &mut subagent_ids, &mut issues);

        assert!(entries.is_empty());
        assert_eq!(issues.len(), 1);
    }

    #[test]
    fn parse_failure_preserves_existing_session() {
        let root = temp_grok_root("parse-failure");
        let session_id = "019e9003-1ed9-70e3-803b-1e7f96a072eb";
        write_grok_session(
            &root,
            "%2Ftmp%2Fproject",
            session_id,
            r#"{"info":{"id":"019e9003-1ed9-70e3-803b-1e7f96a072eb","cwd":"/tmp/project"},"created_at":"2026-06-04T00:00:00Z"}"#,
            "not json",
        );
        let store = setup_store();
        store.insert_session(&make_existing_session(session_id, 1, 1)).unwrap();

        let result = scan_for_sync_impl(
            &root,
            &AdapterSyncContext::from_store_for_test(&store, "grok").unwrap(),
            None,
            false,
            false,
        )
        .unwrap();

        assert!(result.scan.sessions.is_empty());
        assert!(store.session_meta("grok", session_id).unwrap().is_some());
        assert!(matches!(
            result.reconcile,
            Some(ReconcilePlan::ExactTombstones(ids)) if ids.is_empty()
        ));

        let session_dir = root.join("%2Ftmp%2Fproject").join(session_id);
        fs::write(session_dir.join("updates.jsonl"), [0xff, b'\n']).unwrap();
        fs::write(
            session_dir.join("chat_history.jsonl"),
            "{\"role\":\"user\",\"content\":\"fallback\"}\n",
        )
        .unwrap();
        let result = scan_for_sync_impl(
            &root,
            &AdapterSyncContext::from_store_for_test(&store, "grok").unwrap(),
            None,
            true,
            false,
        )
        .unwrap();
        assert!(result.scan.sessions.is_empty());
        assert_eq!(result.scan.stats.skipped_sessions, 0);
        assert!(store.session_meta("grok", session_id).unwrap().is_some());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn complete_scan_returns_exact_subagent_tombstone() {
        let root = temp_grok_root("subagent-delete");
        let normal_id = "019e9003-1ed9-70e3-803b-1e7f96a072eb";
        let subagent_id = "119e9003-1ed9-70e3-803b-1e7f96a072eb";
        write_grok_session(
            &root,
            "%2Ftmp%2Fproject",
            normal_id,
            r#"{"info":{"id":"019e9003-1ed9-70e3-803b-1e7f96a072eb","cwd":"/tmp/project"},"created_at":"2026-06-04T00:00:00Z"}"#,
            r#"{"timestamp":1,"method":"session/update","params":{"sessionId":"019e9003-1ed9-70e3-803b-1e7f96a072eb","update":{"sessionUpdate":"user_message_chunk","content":{"type":"text","text":"hey"}}}}"#,
        );
        write_grok_session(
            &root,
            "%2Ftmp%2Fproject",
            subagent_id,
            r#"{"info":{"id":"119e9003-1ed9-70e3-803b-1e7f96a072eb","cwd":"/tmp/project"},"created_at":"2026-06-04T00:00:00Z","session_kind":"subagent"}"#,
            r#"{"timestamp":1,"method":"session/update","params":{"sessionId":"119e9003-1ed9-70e3-803b-1e7f96a072eb","update":{"sessionUpdate":"user_message_chunk","content":{"type":"text","text":"machinery"}}}}"#,
        );
        let store = setup_store();
        store.insert_session(&make_existing_session(subagent_id, 1, 1)).unwrap();

        let result = scan_for_sync_impl(
            &root,
            &AdapterSyncContext::from_store_for_test(&store, "grok").unwrap(),
            None,
            false,
            false,
        )
        .unwrap();

        assert!(store.session_meta_map("grok").unwrap().contains_key(subagent_id));
        assert_eq!(result.scan.sessions.len(), 1);
        assert_eq!(result.scan.sessions[0].source_id, normal_id);
        assert!(matches!(
            result.reconcile,
            Some(ReconcilePlan::ExactTombstones(ids)) if ids == HashSet::from([subagent_id.to_string()])
        ));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn scan_for_sync_skips_unchanged_session() {
        let root = temp_grok_root("skip");
        let session_id = "019e9003-1ed9-70e3-803b-1e7f96a072eb";
        let updates_path = write_grok_session(
            &root,
            "%2Ftmp%2Fproject",
            session_id,
            r#"{"info":{"id":"019e9003-1ed9-70e3-803b-1e7f96a072eb","cwd":"/tmp/project"},"created_at":"2026-06-04T00:00:00Z"}"#,
            r#"{"timestamp":1,"method":"session/update","params":{"sessionId":"019e9003-1ed9-70e3-803b-1e7f96a072eb","update":{"sessionUpdate":"user_message_chunk","content":{"type":"text","text":"hey"}}}}"#,
        );
        let mtime = file_scan::stat_mtime_ms(&updates_path).unwrap();
        let store = setup_store();
        store.insert_session(&make_existing_session(session_id, mtime, 1)).unwrap();

        let result = scan_for_sync_impl(
            &root,
            &AdapterSyncContext::from_store_for_test(&store, "grok").unwrap(),
            None,
            false,
            false,
        )
        .unwrap();
        assert_eq!(
            result.scan.sessions.len(),
            1,
            "missing usage state must trigger a backfill parse"
        );

        seed_empty_usage_state(&store, "grok", session_id, USAGE_PARSER_VERSION, Some(mtime));

        let result = scan_for_sync_impl(
            &root,
            &AdapterSyncContext::from_store_for_test(&store, "grok").unwrap(),
            None,
            false,
            false,
        )
        .unwrap();
        assert_eq!(result.scan.sessions.len(), 0);
        assert_eq!(result.scan.stats.skipped_sessions, 1);

        let backfilled = scan_for_sync_impl(
            &root,
            &AdapterSyncContext::from_store_for_test(&store, "grok").unwrap(),
            None,
            true,
            false,
        )
        .unwrap();
        assert_eq!(backfilled.scan.sessions.len(), 1);
        assert_eq!(backfilled.scan.sessions[0].event_parser_version, Some(EVENT_PARSER_VERSION));
        seed_empty_event_state(&store, "grok", session_id, EVENT_PARSER_VERSION, Some(mtime));
        let refreshed = scan_for_sync_impl(
            &root,
            &AdapterSyncContext::from_store_for_test(&store, "grok").unwrap(),
            None,
            true,
            false,
        )
        .unwrap();
        assert_eq!(refreshed.scan.sessions.len(), 1);
        assert!(refreshed.scan.sessions[0].refresh_session_on_metadata_backfill);
        seed_empty_metadata_state(&store, "grok", session_id, METADATA_PARSER_VERSION);
        let unchanged = scan_for_sync_impl(
            &root,
            &AdapterSyncContext::from_store_for_test(&store, "grok").unwrap(),
            None,
            true,
            false,
        )
        .unwrap();
        assert!(unchanged.scan.sessions.is_empty());
        assert_eq!(unchanged.scan.stats.skipped_sessions, 1);

        let forced = scan_for_sync_impl(
            &root,
            &AdapterSyncContext::from_store_for_test(&store, "grok").unwrap(),
            None,
            false,
            true,
        )
        .unwrap();
        assert_eq!(forced.scan.sessions.len(), 1);
        assert!(matches!(
            forced.reconcile,
            Some(ReconcilePlan::ExactTombstones(ids)) if ids.is_empty()
        ));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn scan_for_sync_notices_chat_history_growth() {
        let root = temp_grok_root("history-growth");
        let session_id = "019e9003-1ed9-70e3-803b-1e7f96a072eb";
        let updates_path = write_grok_session(
            &root,
            "%2Ftmp%2Fproject",
            session_id,
            r#"{"info":{"id":"019e9003-1ed9-70e3-803b-1e7f96a072eb","cwd":"/tmp/project"},"created_at":"2026-06-04T00:00:00Z"}"#,
            "",
        );
        let session_dir = updates_path.parent().unwrap().to_path_buf();
        let chat_history_path = session_dir.join("chat_history.jsonl");
        fs::write(
            &chat_history_path,
            "{\"type\":\"user\",\"prompt_index\":0,\"content\":\"hey\"}\n",
        )
        .unwrap();

        let mtime = grok_session_snapshot(&FileScanEntry {
            session_id: session_id.to_string(),
            stat_target: updates_path.clone(),
            directory: None,
        })
        .unwrap()
        .effective_mtime_ms();
        let store = setup_store();
        store.insert_session(&make_existing_session(session_id, mtime, 1)).unwrap();
        seed_empty_usage_state(&store, "grok", session_id, USAGE_PARSER_VERSION, Some(mtime));

        let result = scan_for_sync_impl(
            &root,
            &AdapterSyncContext::from_store_for_test(&store, "grok").unwrap(),
            None,
            false,
            false,
        )
        .unwrap();
        assert_eq!(result.scan.sessions.len(), 0);
        assert_eq!(result.scan.stats.skipped_sessions, 1);

        fs::write(
            &chat_history_path,
            "{\"type\":\"user\",\"prompt_index\":0,\"content\":\"hey\"}\n{\"type\":\"user\",\"prompt_index\":1,\"content\":\"again\"}\n",
        )
        .unwrap();
        fs::File::options()
            .write(true)
            .open(&chat_history_path)
            .unwrap()
            .set_modified(
                std::time::UNIX_EPOCH + std::time::Duration::from_millis((mtime + 60_000) as u64),
            )
            .unwrap();

        let result = scan_for_sync_impl(
            &root,
            &AdapterSyncContext::from_store_for_test(&store, "grok").unwrap(),
            None,
            false,
            false,
        )
        .unwrap();
        assert_eq!(
            result.scan.sessions.len(),
            1,
            "appending to chat_history.jsonl must re-parse the session"
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn parse_grok_session_attaches_usage_with_model_fallback() {
        let root = temp_grok_root("usage");
        let session_id = "019e9003-1ed9-70e3-803b-1e7f96a072eb";
        let updates_path = write_grok_session(
            &root,
            "%2Ftmp%2Fproject",
            session_id,
            r#"{"info":{"id":"019e9003-1ed9-70e3-803b-1e7f96a072eb","cwd":"/tmp/project"},"created_at":"2026-06-04T00:00:00Z","current_model_id":"grok-composer-2.5-fast"}"#,
            r#"{"timestamp":10,"method":"session/update","params":{"sessionId":"019e9003-1ed9-70e3-803b-1e7f96a072eb","update":{"sessionUpdate":"user_message_chunk","content":{"type":"text","text":"hey"}},"_meta":{"turnStartMs":1000}}}
{"timestamp":11,"method":"session/update","params":{"sessionId":"019e9003-1ed9-70e3-803b-1e7f96a072eb","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"sure"}},"_meta":{"totalTokens":500,"promptId":"prompt-1","turnStartMs":1000}}}"#,
        );
        let mtime = file_scan::stat_mtime_ms(&updates_path).unwrap();
        let entry = FileScanEntry {
            session_id: session_id.to_string(),
            stat_target: updates_path.clone(),
            directory: None,
        };

        let session = parse_grok_session_for_entry(&entry, mtime, true).unwrap().unwrap();

        assert_eq!(session.event_parser_version, Some(EVENT_PARSER_VERSION));
        assert_eq!(session.usage_parser_version, Some(USAGE_PARSER_VERSION));
        assert_eq!(session.source_file_path.as_deref(), updates_path.to_str());
        assert_eq!(session.usage_events.len(), 1);
        assert_eq!(session.usage_events[0].model, "grok-composer-2.5-fast");
        assert_eq!(session.usage_events[0].source_path.as_deref(), updates_path.to_str());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn parse_grok_fixture_prefers_unified_and_preserves_rotated_and_compacted_turns() {
        use crate::types::TokenSource;

        let fixture_root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/grok");
        let sessions_dir = fixture_root.join("sessions");
        let session_id = "019e9003-1ed9-70e3-803b-1e7f96a072eb";
        let result = scan_for_sync_impl(
            &sessions_dir,
            &AdapterSyncContext::empty_for_test("grok"),
            None,
            false,
            false,
        )
        .unwrap();

        assert_eq!(result.scan.sessions.len(), 1);
        let session = &result.scan.sessions[0];
        assert_eq!(session.source_id, session_id);
        assert_eq!(session.usage_parser_version, Some(USAGE_PARSER_VERSION));
        assert_eq!(session.usage_events.len(), 4);

        let early1 = &session.usage_events[0];
        assert_eq!(early1.event_key, "prompt:prompt-early-1");
        assert_eq!(early1.token_source, TokenSource::Derived);
        assert_eq!(early1.input_tokens, 1200);
        assert_eq!(early1.output_tokens, 0);
        assert_eq!(early1.cache_read_tokens, 0);
        assert_eq!(early1.cache_write_tokens, 0);
        assert_eq!(early1.reasoning_tokens, 0);
        assert!(early1.source_path.as_deref().unwrap().ends_with("updates.jsonl"));

        let early2 = &session.usage_events[1];
        assert_eq!(early2.event_key, "prompt:prompt-early-2");
        assert_eq!(early2.token_source, TokenSource::Derived);
        assert_eq!(early2.input_tokens, 900);
        assert!(early2.source_path.as_deref().unwrap().ends_with("updates.jsonl"));

        assert!(
            !session.usage_events.iter().any(|event| event.event_key == "prompt:prompt-covered-3")
        );

        let obs1 = &session.usage_events[2];
        assert_eq!(obs1.token_source, TokenSource::Observed);
        assert_eq!(obs1.model, "grok-4.7");
        assert_eq!(obs1.provider, "xai");
        assert_eq!(obs1.input_tokens, 1294);
        assert_eq!(obs1.cache_read_tokens, 105_600);
        assert_eq!(obs1.output_tokens, 253);
        assert_eq!(obs1.reasoning_tokens, 471);
        assert_eq!(obs1.cache_write_tokens, 0);
        assert_eq!(obs1.parser_version, USAGE_PARSER_VERSION);
        assert!(obs1.source_path.as_deref().unwrap().ends_with("logs/unified.jsonl"));

        let obs2 = &session.usage_events[3];
        assert_eq!(obs2.token_source, TokenSource::Observed);
        assert_eq!(obs2.model, "grok-4.7");
        assert_eq!(obs2.input_tokens, 800);
        assert_eq!(obs2.cache_read_tokens, 106_880);
        assert_eq!(obs2.output_tokens, 102);
        assert_eq!(obs2.reasoning_tokens, 46);
        assert_eq!(obs2.cache_write_tokens, 0);
        assert!(obs2.source_path.as_deref().unwrap().ends_with("logs/unified.jsonl"));
    }

    #[test]
    fn scan_for_sync_detects_unified_append_and_preserves_rotated_session() {
        use crate::types::TokenSource;

        let root = temp_grok_root("unified-append");
        let sessions_dir = root.join("sessions");
        let logs_dir = root.join("logs");
        fs::create_dir_all(&logs_dir).unwrap();

        let active_id = "019e9003-1ed9-70e3-803b-1e7f96a072eb";
        let idle_id = "119e9003-1ed9-70e3-803b-1e7f96a072eb";
        let active_updates = write_grok_session(
            &sessions_dir,
            "%2Ftmp%2Fproject",
            active_id,
            r#"{"info":{"id":"019e9003-1ed9-70e3-803b-1e7f96a072eb","cwd":"/tmp/project"},"created_at":"2026-11-20T10:00:00Z","current_model_id":"grok-4.7"}"#,
            r#"{"timestamp":1795168920,"method":"session/update","params":{"sessionId":"019e9003-1ed9-70e3-803b-1e7f96a072eb","update":{"sessionUpdate":"user_message_chunk","content":{"type":"text","text":"hey"}},"_meta":{"turnStartMs":1795168920000}}}
{"timestamp":1795168930,"method":"session/update","params":{"sessionId":"019e9003-1ed9-70e3-803b-1e7f96a072eb","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"ok"}},"_meta":{"totalTokens":500,"promptId":"prompt-1","turnStartMs":1795168920000}}}
"#,
        );
        let idle_updates = write_grok_session(
            &sessions_dir,
            "%2Ftmp%2Fproject",
            idle_id,
            r#"{"info":{"id":"119e9003-1ed9-70e3-803b-1e7f96a072eb","cwd":"/tmp/project"},"created_at":"2026-11-19T10:00:00Z","current_model_id":"grok-4.7"}"#,
            r#"{"timestamp":1795082400,"method":"session/update","params":{"sessionId":"119e9003-1ed9-70e3-803b-1e7f96a072eb","update":{"sessionUpdate":"user_message_chunk","content":{"type":"text","text":"old"}},"_meta":{"turnStartMs":1795082400000}}}
{"timestamp":1795082405,"method":"session/update","params":{"sessionId":"119e9003-1ed9-70e3-803b-1e7f96a072eb","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"old reply"}},"_meta":{"totalTokens":300,"promptId":"prompt-old","turnStartMs":1795082400000}}}
"#,
        );

        let unified_path = logs_dir.join("unified.jsonl");
        fs::write(
            &unified_path,
            r#"{"ts":"2026-11-20T10:02:10.595Z","src":"shell","sid":"019e9003-1ed9-70e3-803b-1e7f96a072eb","msg":"shell.turn.inference_done","ctx":{"loop_index":1,"elapsed_since_turn_start_ms":10500,"prompt_tokens":1000,"cached_prompt_tokens":600,"completion_tokens":100,"reasoning_tokens":40}}
"#,
        )
        .unwrap();

        let base_mtime = file_scan::stat_mtime_ms(&active_updates)
            .unwrap()
            .max(file_scan::stat_mtime_ms(&unified_path).unwrap());
        let idle_mtime = file_scan::stat_mtime_ms(&idle_updates).unwrap();

        let store = setup_store();
        store.insert_session(&make_existing_session(active_id, base_mtime, 2)).unwrap();
        seed_empty_usage_state(&store, "grok", active_id, USAGE_PARSER_VERSION, Some(base_mtime));
        store.insert_session(&make_existing_session(idle_id, idle_mtime, 2)).unwrap();
        seed_empty_usage_state(&store, "grok", idle_id, USAGE_PARSER_VERSION, Some(idle_mtime));

        let unchanged = scan_for_sync_impl(
            &sessions_dir,
            &AdapterSyncContext::from_store_for_test(&store, "grok").unwrap().with_usage_only(true),
            None,
            false,
            false,
        )
        .unwrap();
        assert!(unchanged.scan.sessions.is_empty());
        assert_eq!(unchanged.scan.stats.skipped_sessions, 2);

        let mut unified_content = fs::read_to_string(&unified_path).unwrap();
        unified_content.push_str(
            r#"{"ts":"2026-11-20T10:02:18.502Z","src":"shell","sid":"019e9003-1ed9-70e3-803b-1e7f96a072eb","msg":"shell.turn.inference_done","ctx":{"loop_index":2,"elapsed_since_turn_start_ms":18407,"prompt_tokens":1200,"cached_prompt_tokens":900,"completion_tokens":80,"reasoning_tokens":30}}
"#,
        );
        fs::write(&unified_path, unified_content).unwrap();
        let bumped_mtime = base_mtime + 60_000;
        fs::File::options()
            .write(true)
            .open(&unified_path)
            .unwrap()
            .set_modified(
                std::time::UNIX_EPOCH + std::time::Duration::from_millis(bumped_mtime as u64),
            )
            .unwrap();

        let updated = scan_for_sync_impl(
            &sessions_dir,
            &AdapterSyncContext::from_store_for_test(&store, "grok").unwrap().with_usage_only(true),
            None,
            false,
            false,
        )
        .unwrap();
        assert_eq!(updated.scan.sessions.len(), 1);
        assert_eq!(updated.scan.stats.skipped_sessions, 1);
        let parsed = &updated.scan.sessions[0];
        assert_eq!(parsed.source_id, active_id);
        assert_eq!(parsed.updated_at, Some(1_795_168_938_502));
        assert_eq!(parsed.usage_events.len(), 2);
        assert!(parsed.usage_events.iter().all(|e| e.token_source == TokenSource::Observed));
        assert_eq!(parsed.usage_events[1].input_tokens, 300);
        assert_eq!(parsed.usage_events[1].cache_read_tokens, 900);
        assert_eq!(parsed.usage_events[1].output_tokens, 50);
        assert_eq!(parsed.usage_events[1].reasoning_tokens, 30);

        let store = crate::sync::persist_raw_session_for_conformance(
            store,
            "grok",
            updated.scan.sessions.into_iter().next().unwrap(),
        )
        .unwrap();
        fs::remove_file(&unified_path).unwrap();

        let rotated = scan_for_sync_impl(
            &sessions_dir,
            &AdapterSyncContext::from_store_for_test(&store, "grok").unwrap().with_usage_only(true),
            None,
            false,
            false,
        )
        .unwrap();
        assert!(rotated.scan.sessions.is_empty());
        assert_eq!(rotated.scan.stats.skipped_sessions, 2);
        let stored_events =
            store.list_usage_events_for_session(&format!("internal-{active_id}")).unwrap();
        assert_eq!(stored_events.len(), 2);
        assert!(stored_events.iter().all(|event| event.token_source == "observed"));

        let rotated_full = scan_for_sync_impl(
            &sessions_dir,
            &AdapterSyncContext::from_store_for_test(&store, "grok").unwrap(),
            None,
            true,
            false,
        )
        .unwrap();
        assert_eq!(rotated_full.scan.sessions.len(), 2);
        let mut store = store;
        for refreshed in rotated_full.scan.sessions {
            if refreshed.source_id == active_id {
                assert_eq!(refreshed.updated_at, Some(1_795_168_938_502));
                assert!(refreshed.usage_parser_version.is_none());
            }
            store =
                crate::sync::persist_raw_session_for_conformance(store, "grok", refreshed).unwrap();
        }
        let stored_events =
            store.list_usage_events_for_session(&format!("internal-{active_id}")).unwrap();
        assert_eq!(stored_events.len(), 2);
        assert!(stored_events.iter().all(|event| event.token_source == "observed"));

        let rotated_full_again = scan_for_sync_impl(
            &sessions_dir,
            &AdapterSyncContext::from_store_for_test(&store, "grok").unwrap(),
            None,
            true,
            false,
        )
        .unwrap();
        assert!(rotated_full_again.scan.sessions.is_empty());
        assert_eq!(rotated_full_again.scan.stats.skipped_sessions, 2);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn parse_grok_session_handles_window_match_and_duplicate_unified_keys() {
        use crate::types::TokenSource;

        let root = temp_grok_root("window-dup");
        let sessions_dir = root.join("sessions");
        let logs_dir = root.join("logs");
        fs::create_dir_all(&logs_dir).unwrap();

        let session_id = "019e9003-1ed9-70e3-803b-1e7f96a072eb";
        let updates_path = write_grok_session(
            &sessions_dir,
            "%2Ftmp%2Fproject",
            session_id,
            r#"{"info":{"id":"019e9003-1ed9-70e3-803b-1e7f96a072eb","cwd":"/tmp/project"},"created_at":"2026-11-20T10:00:00Z","current_model_id":"grok-4.7"}"#,
            r#"{"timestamp":1795168810,"method":"session/update","params":{"sessionId":"019e9003-1ed9-70e3-803b-1e7f96a072eb","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"early"}},"_meta":{"totalTokens":400,"promptId":"p1"}}}
{"timestamp":1795168930,"method":"session/update","params":{"sessionId":"019e9003-1ed9-70e3-803b-1e7f96a072eb","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"late"}},"_meta":{"totalTokens":900,"promptId":"p2"}}}
"#,
        );
        fs::write(
            logs_dir.join("unified.jsonl"),
            r#"{"ts":"2026-11-20T10:02:10.595Z","src":"shell","sid":"019e9003-1ed9-70e3-803b-1e7f96a072eb","msg":"shell.turn.inference_done","ctx":{"loop_index":1,"prompt_tokens":200,"cached_prompt_tokens":50,"completion_tokens":30,"reasoning_tokens":10}}
{"ts":"2026-11-20T10:02:10.595Z","src":"shell","sid":"019e9003-1ed9-70e3-803b-1e7f96a072eb","msg":"shell.turn.inference_done","ctx":{"loop_index":1,"prompt_tokens":300,"cached_prompt_tokens":100,"completion_tokens":40,"reasoning_tokens":15}}
"#,
        )
        .unwrap();

        let mtime = file_scan::stat_mtime_ms(&updates_path).unwrap();
        let entry = FileScanEntry {
            session_id: session_id.to_string(),
            stat_target: updates_path,
            directory: None,
        };
        let session = parse_grok_session_for_entry(&entry, mtime, false).unwrap().unwrap();
        assert_eq!(session.usage_events.len(), 3);
        assert_eq!(session.usage_events[0].event_key, "prompt:p1");
        assert_eq!(session.usage_events[0].token_source, TokenSource::Derived);
        assert_eq!(session.usage_events[0].input_tokens, 400);
        assert_eq!(session.usage_events[1].token_source, TokenSource::Observed);
        assert_eq!(session.usage_events[2].token_source, TokenSource::Observed);
        assert_ne!(session.usage_events[1].event_key, session.usage_events[2].event_key);
        let keys: HashSet<&str> =
            session.usage_events.iter().map(|event| event.event_key.as_str()).collect();
        assert_eq!(keys.len(), 3);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn parse_grok_turn_completed_extracts_model_usage_and_top_level_fallback() {
        use crate::types::TokenSource;

        let root = temp_grok_root("turn-completed-5bucket");
        let sessions_dir = root.join("sessions");
        let session_id = "019e9003-1ed9-70e3-803b-1e7f96a072eb";
        let updates_path = write_grok_session(
            &sessions_dir,
            "%2Ftmp%2Fproject",
            session_id,
            r#"{"info":{"id":"019e9003-1ed9-70e3-803b-1e7f96a072eb","cwd":"/tmp/project"},"created_at":"2026-11-20T10:00:00Z","current_model_id":"grok-4.7-fallback"}"#,
            r#"{"timestamp":100,"method":"_x.ai/session/update","params":{"sessionId":"019e9003-1ed9-70e3-803b-1e7f96a072eb","update":{"sessionUpdate":"turn_completed","prompt_id":"p-multi","stop_reason":"end_turn","usage":{"inputTokens":1000,"outputTokens":200,"cachedReadTokens":600,"cacheCreationTokens":100,"reasoningTokens":80,"modelUsage":{"grok-z":{"inputTokens":500,"outputTokens":100,"cachedReadTokens":300,"cacheCreationTokens":50,"reasoningTokens":40},"grok-a":{"inputTokens":500,"outputTokens":100,"cachedReadTokens":300,"cacheCreationTokens":50,"reasoningTokens":40}}}},"_meta":{"agentTimestampMs":100500}}}
{"method":"_x.ai/session/update","params":{"sessionId":"019e9003-1ed9-70e3-803b-1e7f96a072eb","update":{"sessionUpdate":"turn_completed","stop_reason":"end_turn","usage":{"inputTokens":200,"outputTokens":50,"cachedReadTokens":150,"cacheCreationTokens":100,"reasoningTokens":70,"modelUsage":{}}},"_meta":{"promptId":"p-top","agentTimestampMs":200500}}}
{"timestamp":300,"method":"_x.ai/session/update","params":{"sessionId":"019e9003-1ed9-70e3-803b-1e7f96a072eb","update":{"sessionUpdate":"turn_completed","prompt_id":"p-multi","stop_reason":"end_turn","usage":{"modelUsage":{"grok-a":{"inputTokens":10,"outputTokens":2,"cachedReadTokens":0,"cacheCreationTokens":0,"reasoningTokens":0}}}}}}
{"timestamp":400,"method":"_x.ai/session/update","params":{"sessionId":"019e9003-1ed9-70e3-803b-1e7f96a072eb","update":{"sessionUpdate":"turn_completed","prompt_id":"p-zero","stop_reason":"end_turn","usage":{"inputTokens":0,"outputTokens":0,"cachedReadTokens":0,"cacheCreationTokens":0,"reasoningTokens":0}}}}
"#,
        );

        let mtime = file_scan::stat_mtime_ms(&updates_path).unwrap();
        let entry = FileScanEntry {
            session_id: session_id.to_string(),
            stat_target: updates_path.clone(),
            directory: None,
        };
        let session = parse_grok_session_for_entry(&entry, mtime, false).unwrap().unwrap();
        assert_eq!(session.usage_parser_version, Some(USAGE_PARSER_VERSION));
        assert_eq!(session.usage_events.len(), 4);

        let first = &session.usage_events[0];
        assert_eq!(first.event_key, "turn:p-multi:grok-a");
        assert_eq!(first.model, "grok-a");
        assert_eq!(first.provider, "xai");
        assert_eq!(first.timestamp, 100_000);
        assert_eq!(first.token_source, TokenSource::Observed);
        assert_eq!(first.parser_version, USAGE_PARSER_VERSION);
        assert_eq!(first.input_tokens, 150);
        assert_eq!(first.cache_read_tokens, 300);
        assert_eq!(first.cache_write_tokens, 50);
        assert_eq!(first.output_tokens, 60);
        assert_eq!(first.reasoning_tokens, 40);
        assert_eq!(first.source_path.as_deref(), updates_path.to_str());
        assert!(first.raw_usage_json.as_deref().unwrap().contains("\"cacheCreationTokens\":50"));

        let second = &session.usage_events[1];
        assert_eq!(second.event_key, "turn:p-multi:grok-z");
        assert_eq!(second.model, "grok-z");

        let top = &session.usage_events[2];
        assert_eq!(top.event_key, "turn:p-top:grok-4.7-fallback");
        assert_eq!(top.model, "grok-4.7-fallback");
        assert_eq!(top.timestamp, 200_500);
        assert_eq!(top.cache_read_tokens, 150);
        assert_eq!(top.cache_write_tokens, 50);
        assert_eq!(top.input_tokens, 0);
        assert_eq!(top.reasoning_tokens, 50);
        assert_eq!(top.output_tokens, 0);

        let dup = &session.usage_events[3];
        assert_eq!(dup.event_key, "turn:p-multi:grok-a:1");
        assert_eq!(dup.timestamp, 300_000);
        assert_eq!(dup.input_tokens, 10);
        assert_eq!(dup.output_tokens, 2);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn parse_grok_reconciles_turn_completed_interrupted_unified_and_legacy_fallback() {
        use crate::types::TokenSource;

        let root = temp_grok_root("reconcile-v4");
        let sessions_dir = root.join("sessions");
        let logs_dir = root.join("logs");
        fs::create_dir_all(&logs_dir).unwrap();

        let session_id = "019e9003-1ed9-70e3-803b-1e7f96a072eb";
        let updates_path = write_grok_session(
            &sessions_dir,
            "%2Ftmp%2Fproject",
            session_id,
            r#"{"info":{"id":"019e9003-1ed9-70e3-803b-1e7f96a072eb","cwd":"/tmp/project"},"created_at":"2026-11-20T10:00:00Z","current_model_id":"grok-4.7"}"#,
            r#"{"timestamp":1795168808,"method":"session/update","params":{"sessionId":"019e9003-1ed9-70e3-803b-1e7f96a072eb","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"legacy"}},"_meta":{"totalTokens":1000,"promptId":"p-legacy","turnStartMs":1795168808000}}}
{"timestamp":1795168868,"method":"session/update","params":{"sessionId":"019e9003-1ed9-70e3-803b-1e7f96a072eb","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"completed"}},"_meta":{"totalTokens":2500,"promptId":"p-completed","turnStartMs":1795168868000}}}
{"timestamp":1795168875,"method":"_x.ai/session/update","params":{"sessionId":"019e9003-1ed9-70e3-803b-1e7f96a072eb","update":{"sessionUpdate":"turn_completed","prompt_id":"p-completed","stop_reason":"end_turn","usage":{"inputTokens":2400,"outputTokens":100,"cachedReadTokens":1000,"cacheCreationTokens":200,"reasoningTokens":40,"modelUsage":{"grok-4.7-build":{"inputTokens":2400,"outputTokens":100,"cachedReadTokens":1000,"cacheCreationTokens":200,"reasoningTokens":40}}}},"_meta":{"agentTimestampMs":1795168875500}}}
{"timestamp":1795168920,"method":"session/update","params":{"sessionId":"019e9003-1ed9-70e3-803b-1e7f96a072eb","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"partial"}},"_meta":{"totalTokens":3200,"promptId":"p-interrupted","turnStartMs":1795168920000,"agentTimestampMs":1795168925000}}}
{"timestamp":1795168930,"method":"_x.ai/session/update","params":{"sessionId":"019e9003-1ed9-70e3-803b-1e7f96a072eb","update":{"sessionUpdate":"turn_completed","prompt_id":"p-interrupted","stop_reason":"interrupted"},"_meta":{"agentTimestampMs":1795168930500}}}
{"timestamp":1795168980,"method":"session/update","params":{"sessionId":"019e9003-1ed9-70e3-803b-1e7f96a072eb","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"after"}},"_meta":{"totalTokens":4000,"promptId":"p-legacy-after","turnStartMs":1795168980000}}}
"#,
        );
        let unified_path = logs_dir.join("unified.jsonl");
        fs::write(
            &unified_path,
            r#"{"ts":"2026-11-20T10:01:12.000Z","src":"shell","sid":"019e9003-1ed9-70e3-803b-1e7f96a072eb","msg":"shell.turn.inference_done","ctx":{"loop_index":1,"elapsed_since_turn_start_ms":4000,"prompt_tokens":2300,"cached_prompt_tokens":900,"completion_tokens":90,"reasoning_tokens":30}}
{"ts":"2026-11-20T10:02:05.000Z","src":"shell","sid":"019e9003-1ed9-70e3-803b-1e7f96a072eb","msg":"shell.turn.inference_done","ctx":{"loop_index":1,"elapsed_since_turn_start_ms":5000,"prompt_tokens":1500,"cached_prompt_tokens":800,"completion_tokens":75,"reasoning_tokens":25}}
{"ts":"2026-11-20T10:05:00.000Z","src":"shell","sid":"019e9003-1ed9-70e3-803b-1e7f96a072eb","msg":"shell.turn.inference_done","ctx":{"loop_index":9,"prompt_tokens":500,"cached_prompt_tokens":100,"completion_tokens":50,"reasoning_tokens":10}}
"#,
        )
        .unwrap();

        let mtime = file_scan::stat_mtime_ms(&updates_path).unwrap();
        let entry = FileScanEntry {
            session_id: session_id.to_string(),
            stat_target: updates_path.clone(),
            directory: None,
        };
        let session = parse_grok_session_for_entry(&entry, mtime, false).unwrap().unwrap();
        assert_eq!(session.usage_events.len(), 5);

        let e0 = &session.usage_events[0];
        assert_eq!(e0.event_key, "prompt:p-legacy");
        assert_eq!(e0.token_source, TokenSource::Derived);
        assert_eq!(e0.input_tokens, 1000);

        let e1 = &session.usage_events[1];
        assert_eq!(e1.event_key, "turn:p-completed:grok-4.7-build");
        assert_eq!(e1.token_source, TokenSource::Observed);
        assert_eq!(e1.input_tokens, 1200);
        assert_eq!(e1.cache_read_tokens, 1000);
        assert_eq!(e1.cache_write_tokens, 200);
        assert_eq!(e1.output_tokens, 60);
        assert_eq!(e1.reasoning_tokens, 40);
        assert!(e1.source_path.as_deref().unwrap().ends_with("updates.jsonl"));

        assert!(
            !session
                .usage_events
                .iter()
                .any(|e| e.event_key.contains(":10:01:12") || e.input_tokens == 1400)
        );
        assert!(!session.usage_events.iter().any(|e| e.event_key == "prompt:p-completed"));
        assert!(!session.usage_events.iter().any(|e| e.event_key == "prompt:p-interrupted"));

        let e2 = &session.usage_events[2];
        assert_eq!(e2.token_source, TokenSource::Observed);
        assert_eq!(e2.input_tokens, 700);
        assert_eq!(e2.cache_read_tokens, 800);
        assert_eq!(e2.output_tokens, 50);
        assert_eq!(e2.reasoning_tokens, 25);
        assert!(e2.source_path.as_deref().unwrap().ends_with("logs/unified.jsonl"));

        let e3 = &session.usage_events[3];
        assert_eq!(e3.event_key, "prompt:p-legacy-after");
        assert_eq!(e3.token_source, TokenSource::Derived);
        assert_eq!(e3.input_tokens, 800);

        let e4 = &session.usage_events[4];
        assert_eq!(e4.token_source, TokenSource::Observed);
        assert_eq!(e4.input_tokens, 400);
        assert!(e4.source_path.as_deref().unwrap().ends_with("logs/unified.jsonl"));

        let _ = fs::remove_dir_all(&root);
    }
}
