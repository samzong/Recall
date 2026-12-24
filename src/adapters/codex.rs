use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};

use serde_json::Value;
use tracing::debug;
use walkdir::WalkDir;

use crate::adapters::AdapterSyncContext;
use crate::adapters::events;
use crate::adapters::file_scan::{self, FileMetadataSnapshot, FileScanEntry, FileScanSnapshot};
use crate::adapters::invocation_probe::{
    InvocationProbeBudget, ProviderInvocationProbe, is_discovery_tool, nonce_matches_input,
    probe_recent_files,
};
use crate::adapters::json_util::{jsonl_indexed, rfc3339_ms};
use crate::adapters::paths::{self, resolve_home_dir};
use crate::adapters::{
    RawMessage, RawSession, ResumeCommand, ScanSettings, SourceAdapter, SyncScanOutput,
    SyncScanResult, first_timestamp, last_timestamp,
};
use crate::types::{
    ExcludedCodexUsage, FileEvidence, FileEvidenceKind, FileOperation, ParentLink, ParentRelation,
    RawSessionEvent, RawUsageEvent, Role, ThreadRole,
};

mod checkpoint;
pub(crate) use checkpoint::{CachedRollout, RolloutCache, RolloutUpdate};

pub(crate) struct CodexAdapter;

pub(crate) const USAGE_PARSER_VERSION: u32 = 8;
const TRAE_USAGE_PARSER_VERSION: u32 = 6;
event_version!(10);
const METADATA_PARSER_VERSION: u32 = 4;

pub(crate) const fn usage_parser_version_for_dialect(dialect: RolloutDialect) -> u32 {
    match dialect {
        RolloutDialect::Codex => USAGE_PARSER_VERSION,
        RolloutDialect::Trae => TRAE_USAGE_PARSER_VERSION,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum RolloutDialect {
    Codex,
    Trae,
}

impl RolloutDialect {
    fn source(self) -> &'static str {
        match self {
            RolloutDialect::Codex => "codex",
            RolloutDialect::Trae => "trae-cli",
        }
    }
}

impl SourceAdapter for CodexAdapter {
    fn id(&self) -> &str {
        "codex"
    }
    fn label(&self) -> &str {
        "CDX"
    }

    fn resume_command(&self, source_id: &str) -> Option<ResumeCommand> {
        Some(ResumeCommand::new("codex", &["resume", source_id]))
    }

    fn start_command(&self, prompt: String) -> Option<ResumeCommand> {
        Some(crate::adapters::prompt_start("codex", prompt))
    }

    fn app_command(&self, source_id: &str) -> Option<ResumeCommand> {
        Some(crate::adapters::open_url_command(codex_thread_url(source_id)))
    }

    fn usage_parser_version(&self) -> Option<u32> {
        Some(USAGE_PARSER_VERSION)
    }

    fn scan(
        &self,
        context: &AdapterSyncContext,
        ScanSettings { since_ts, include_events, force }: ScanSettings,
    ) -> anyhow::Result<SyncScanOutput> {
        let Some(root) = resolve_codex_dir()? else {
            return Ok(SyncScanOutput::default());
        };
        if let Some(plan) = context.scan_plan() {
            let scan = scan_rollouts_for_sync(
                &root,
                RolloutDialect::Codex,
                context,
                since_ts,
                include_events,
            )?;
            let mut reconcile = plan.reconcile();
            if let super::ReconcilePlan::CompleteLiveSet(live) = &mut reconcile {
                live.extend(context.imported_source_ids().iter().cloned());
            }
            return Ok(SyncScanOutput { scan, reconcile: Some(reconcile) });
        }
        if force {
            return Ok(SyncScanOutput::from_sessions(scan_rollouts(&root, RolloutDialect::Codex)));
        }
        Ok(scan_for_sync_impl(&root, context, since_ts, include_events)?.into())
    }
}

fn codex_thread_url(source_id: &str) -> String {
    format!("codex://threads/{source_id}")
}

pub(crate) fn resolve_codex_dir() -> anyhow::Result<Option<PathBuf>> {
    if let Some(dir) = paths::env_path_dir("CODEX_HOME") {
        if dir.is_dir() {
            return Ok(Some(dir));
        }
        debug!("CODEX_HOME not found, skipping Codex");
        return Ok(None);
    }
    resolve_home_dir(".codex", "~/.codex not found, skipping Codex")
}

pub(crate) fn probe_invocation_nonce(
    nonce: &str,
    budget: InvocationProbeBudget,
) -> anyhow::Result<ProviderInvocationProbe> {
    let Some(codex_dir) = resolve_codex_dir()? else {
        return Ok(ProviderInvocationProbe {
            source_ids: Vec::new(),
            files_read: 0,
            bytes_read: 0,
            complete: true,
        });
    };
    Ok(probe_invocation_nonce_in(&codex_dir, nonce, budget))
}

fn probe_invocation_nonce_in(
    codex_dir: &Path,
    nonce: &str,
    budget: InvocationProbeBudget,
) -> ProviderInvocationProbe {
    let sessions_dir = codex_dir.join("sessions");
    let archived_dir = codex_dir.join("archived_sessions");
    probe_recent_files(
        nonce,
        collect_rollout_candidates(&[&sessions_dir, &archived_dir])
            .into_iter()
            .filter(|entry| entry.stat_target.extension().is_none_or(|ext| ext != "zst"))
            .collect(),
        budget,
        codex_invocation_input,
    )
}

fn codex_invocation_input(value: &Value, nonce: &str) -> anyhow::Result<bool> {
    let Some(payload) = value.get("payload") else {
        return Ok(false);
    };
    if value.get("type").and_then(Value::as_str) == Some("event_msg")
        && payload.get("type").and_then(Value::as_str) == Some("item_completed")
    {
        let Some(item) = payload.get("item") else {
            return Ok(false);
        };
        return Ok(item.get("type").and_then(Value::as_str) == Some("McpToolCall")
            && item.get("tool").and_then(Value::as_str).is_some_and(is_discovery_tool)
            && item.get("arguments").is_some_and(|input| nonce_matches_input(input, nonce)));
    }
    if value.get("type").and_then(Value::as_str) != Some("response_item") {
        return Ok(false);
    }
    if !matches!(
        payload.get("type").and_then(Value::as_str),
        Some("function_call" | "custom_tool_call")
    ) {
        return Ok(false);
    }
    let Some(name) = payload.get("name").and_then(Value::as_str) else {
        return Ok(false);
    };
    if payload.get("type").and_then(Value::as_str) == Some("custom_tool_call") && name == "exec" {
        return Ok(payload
            .get("input")
            .and_then(Value::as_str)
            .is_some_and(|input| codex_tool_wrapper_matches(input, nonce)));
    }
    if !is_discovery_tool(name) {
        return Ok(false);
    }
    let Some(input) = payload.get("arguments").or_else(|| payload.get("input")) else {
        return Ok(false);
    };
    match input {
        Value::String(input) => {
            let input: Value = serde_json::from_str(input)?;
            Ok(nonce_matches_input(&input, nonce))
        }
        input => Ok(nonce_matches_input(input, nonce)),
    }
}

fn codex_tool_wrapper_matches(input: &str, nonce: &str) -> bool {
    let Some(tool_start) = input.find("tools.") else {
        return false;
    };
    let tool = &input[tool_start + "tools.".len()..];
    let name_end = tool
        .find(|character: char| !(character.is_ascii_alphanumeric() || character == '_'))
        .unwrap_or(tool.len());
    let name = &tool[..name_end];
    if !is_discovery_tool(name) {
        return false;
    }
    let Some(call) = tool[name_end..].trim_start().strip_prefix('(') else {
        return false;
    };
    let Some(arguments) = call_arguments(call) else {
        return false;
    };
    string_property_matches(arguments, "invocation_nonce", nonce)
}

fn call_arguments(input: &str) -> Option<&str> {
    let mut depth = 1_usize;
    let mut quote = None;
    let mut escaped = false;
    for (index, character) in input.char_indices() {
        if let Some(active_quote) = quote {
            if escaped {
                escaped = false;
            } else if character == '\\' {
                escaped = true;
            } else if character == active_quote {
                quote = None;
            }
            continue;
        }
        match character {
            '\'' | '"' | '`' => quote = Some(character),
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return Some(&input[..index]);
                }
            }
            _ => {}
        }
    }
    None
}

fn string_property_matches(input: &str, property: &str, expected: &str) -> bool {
    input.match_indices(property).any(|(start, _)| {
        let property_end = start + property.len();
        let before = input[..start].chars().next_back();
        let after = input[property_end..].chars().next();
        if before.is_some_and(|character| character.is_ascii_alphanumeric() || character == '_')
            || after.is_some_and(|character| character.is_ascii_alphanumeric() || character == '_')
        {
            return false;
        }
        let Some(value) = input[property_end..].trim_start().strip_prefix(':') else {
            return false;
        };
        json_string(value.trim_start()).as_deref() == Some(expected)
    })
}

fn json_string(input: &str) -> Option<String> {
    if !input.starts_with('"') {
        return None;
    }
    let mut escaped = false;
    for (index, character) in input.char_indices().skip(1) {
        if escaped {
            escaped = false;
        } else if character == '\\' {
            escaped = true;
        } else if character == '"' {
            return serde_json::from_str(&input[..=index]).ok();
        }
    }
    None
}

#[derive(Clone)]
struct RolloutComponent {
    session_id: String,
    segment_id: Option<String>,
    priority: u8,
    metadata: Option<FileMetadataSnapshot>,
    path: PathBuf,
}

fn read_thread_names(
    path: &Path,
    target: Option<&str>,
) -> rusqlite::Result<HashMap<String, String>> {
    let conn = super::open_readonly_sqlite(path)?;
    let predicate = if target.is_some() { "id = ?1" } else { "?1 IS NULL" };
    let mut statement = conn
        .prepare(&format!("SELECT id, name FROM threads WHERE name IS NOT NULL AND {predicate}"))?;
    statement.query_map([target], |row| Ok((row.get(0)?, row.get(1)?)))?.collect()
}

pub(crate) fn rollout_titles(
    root: &Path,
    dialect: RolloutDialect,
    target: Option<&str>,
) -> HashMap<String, String> {
    if dialect != RolloutDialect::Codex {
        return HashMap::new();
    }
    let db = root.join("state_5.sqlite");
    let mut titles = HashMap::new();
    if db.is_file() {
        match read_thread_names(&db, target) {
            Ok(names) => titles = names,
            Err(error) => {
                crate::adapters::scan_cache::incomplete_read();
                debug!("failed to read Codex thread names from {}: {error}", db.display());
            }
        }
    }
    let index = root.join("session_index.jsonl");
    if let Ok(file) = fs::File::open(&index).inspect_err(super::scan_cache::check_io) {
        let lines = BufReader::new(file).lines().filter(|line| {
            target
                .is_none_or(|id| line.as_ref().map_or(true, |s| s.contains(id) || s.contains('\\')))
        });
        for row in jsonl_indexed(lines) {
            let (_, row) = match row {
                Ok(row) => row,
                Err(error) => {
                    crate::adapters::scan_cache::incomplete_read();
                    debug!("failed to read Codex titles from {}: {error}", index.display());
                    break;
                }
            };
            if let Some(id) = row.get("id").and_then(Value::as_str)
                && target.is_none_or(|target| id == target)
                && let Some(title) = row.get("thread_name").and_then(Value::as_str)
                && !title.trim().is_empty()
            {
                titles.insert(id.to_string(), title.to_string());
            }
        }
    }
    titles.retain(|_, title| {
        *title = crate::ephemeral::strip_ephemeral_no_ingest(title).trim().to_string();
        !title.is_empty()
    });
    titles
}

pub(crate) fn scan_rollouts(root: &Path, dialect: RolloutDialect) -> Vec<RawSession> {
    let titles = rollout_titles(root, dialect, None);
    let mut sessions = Vec::new();
    let (entries, groups) =
        collect_rollout_groups(&[&root.join("sessions"), &root.join("archived_sessions")], dialect);
    let spawn_cache = std::cell::RefCell::new(HashMap::new());
    for entry in entries {
        let Some(components) = groups.get(&entry.session_id) else {
            continue;
        };
        let Some(mtime_ms) = rollout_group_mtime_ms(components) else {
            continue;
        };
        if let Some(raw) = parse_codex_session_for_components(
            &entry,
            components,
            mtime_ms,
            true,
            dialect,
            None,
            &titles,
            (root, &groups, &spawn_cache),
        ) {
            sessions.push(raw);
        }
    }
    sessions
}

fn scan_for_sync_impl(
    codex_dir: &Path,
    context: &AdapterSyncContext,
    since_ts: Option<i64>,
    include_events: bool,
) -> anyhow::Result<SyncScanResult> {
    scan_rollouts_for_sync(codex_dir, RolloutDialect::Codex, context, since_ts, include_events)
}

pub(crate) fn scan_rollouts_for_sync(
    root: &Path,
    dialect: RolloutDialect,
    context: &AdapterSyncContext,
    since_ts: Option<i64>,
    include_events: bool,
) -> anyhow::Result<SyncScanResult> {
    let (entries, groups) = if dialect == RolloutDialect::Codex {
        let plan = context.scan_plan();
        #[cfg(unix)]
        let plan = plan.or_else(|| context.target_files.as_ref()?.rollouts.as_ref());
        match plan {
            Some(plan) => group_rollout_components(
                plan.roots
                    .iter()
                    .flat_map(|root| &root.files)
                    .filter_map(|file| {
                        let (stem, priority) = rollout_filename_parts(&file.path)?;
                        let (session_id, segment_id) = extract_rollout_ids(stem, dialect)?;
                        Some(RolloutComponent {
                            session_id,
                            segment_id,
                            priority,
                            metadata: file.snapshot(),
                            path: file.path.clone(),
                        })
                    })
                    .collect(),
            ),
            None => collect_matching_rollouts(
                &[&root.join("sessions"), &root.join("archived_sessions")],
                dialect,
                context.target_source_id(),
            ),
        }
    } else {
        collect_rollout_groups(&[&root.join("sessions"), &root.join("archived_sessions")], dialect)
    };
    #[cfg(unix)]
    if let Some(files) = &context.target_files {
        for component in groups.values().flatten() {
            files.observe(&component.path);
        }
    }
    let loaded;
    let titles =
        if let Some(titles) = context.scan_plan().and_then(|plan| plan.codex_titles.as_ref()) {
            titles
        } else {
            loaded = match entries.as_slice() {
                [] => HashMap::new(),
                [entry] => rollout_titles(root, dialect, Some(&entry.session_id)),
                _ => rollout_titles(root, dialect, context.target_source_id()),
            };
            &loaded
        };
    let renamed = |id: &str| {
        !context.is_usage_only()
            && titles.get(id).is_some_and(|title| {
                context
                    .session_meta()
                    .get(id)
                    .is_some_and(|old| old.custom_title.as_ref() != Some(title))
            })
    };
    let snapshot = |entry: &FileScanEntry, cached| {
        let components = groups.get(&entry.session_id)?;
        let changed = context
            .scan_plan()
            .is_some_and(|plan| plan.force || plan.changed_sources.contains(&entry.session_id));
        Some(
            rollout_group_snapshot(components, cached)?
                .requiring_parse(changed || renamed(&entry.session_id)),
        )
    };
    let spawn_cache = std::cell::RefCell::new(HashMap::new());
    file_scan::run_file_scan_with_cached_snapshot(
        context,
        since_ts,
        file_scan::FileScanOptions {
            stream_sessions: true,
            usage_parser_version: Some(usage_parser_version_for_dialect(dialect)),
            event_parser_version: include_events.then_some(EVENT_PARSER_VERSION),
            metadata_parser_version: include_events.then_some(METADATA_PARSER_VERSION),
        },
        entries,
        |entry| snapshot(entry, true),
        |entry| snapshot(entry, false),
        |entry, mtime_ms| {
            let Some(components) = groups.get(&entry.session_id) else {
                return Ok(None);
            };
            let Some(mut session) = parse_codex_session_for_components(
                &entry,
                components,
                mtime_ms,
                include_events,
                dialect,
                Some(context),
                titles,
                (root, &groups, &spawn_cache),
            ) else {
                return Ok(None);
            };
            session.refresh_session_metadata = renamed(&entry.session_id)
                || context
                    .scan_plan()
                    .is_some_and(|p| p.changed_sources.contains(&entry.session_id))
                || context.rollout_cache.as_ref().is_some_and(|c| {
                    c.pending.borrow().as_ref().is_some_and(|p| p.previous.is_some())
                });
            if !include_events && session.messages.is_empty() && session.usage_events.is_empty() {
                return Ok(None);
            }
            Ok(Some(session))
        },
    )
}

fn rollout_group_mtime_ms(components: &[RolloutComponent]) -> Option<i64> {
    components.iter().filter_map(|component| component.metadata.as_ref()?.mtime_ms()).max()
}

type RolloutSegmentFingerprint = (PathBuf, Option<FileMetadataSnapshot>);

fn rollout_group_snapshot(
    components: &[RolloutComponent],
    cached: bool,
) -> Option<FileScanSnapshot<Vec<RolloutSegmentFingerprint>>> {
    let mut max_mtime_ms: Option<i64> = None;
    let mut fingerprint = Vec::with_capacity(components.len());
    for component in components {
        let meta = if cached {
            component.metadata.clone()
        } else {
            file_scan::file_metadata_snapshot(&component.path)
        };
        if let Some(mtime) = meta.as_ref().and_then(FileMetadataSnapshot::mtime_ms) {
            max_mtime_ms = Some(max_mtime_ms.map_or(mtime, |prev| prev.max(mtime)));
        }
        fingerprint.push((component.path.clone(), meta));
    }
    Some(FileScanSnapshot::new(max_mtime_ms?, fingerprint))
}

#[cfg(test)]
fn collect_codex_entries(base_dirs: &[&Path]) -> Vec<FileScanEntry> {
    collect_rollout_groups(base_dirs, RolloutDialect::Codex).0
}

fn collect_rollout_groups(
    base_dirs: &[&Path],
    dialect: RolloutDialect,
) -> (Vec<FileScanEntry>, HashMap<String, Vec<RolloutComponent>>) {
    collect_matching_rollouts(base_dirs, dialect, None)
}

fn collect_matching_rollouts(
    base_dirs: &[&Path],
    dialect: RolloutDialect,
    target: Option<&str>,
) -> (Vec<FileScanEntry>, HashMap<String, Vec<RolloutComponent>>) {
    let mut components: Vec<RolloutComponent> = Vec::new();
    for dir in base_dirs {
        if !dir.exists() {
            continue;
        }
        for walk_entry in WalkDir::new(dir).into_iter().filter_map(std::result::Result::ok) {
            let path = walk_entry.path();
            let Some((stem, priority)) = rollout_filename_parts(path) else {
                continue;
            };
            let Some((session_id, segment_id)) = extract_rollout_ids(stem, dialect) else {
                continue;
            };
            if target.is_some_and(|id| id != session_id) {
                continue;
            }
            let Ok(metadata) = fs::metadata(path) else {
                continue;
            };
            if !metadata.is_file() {
                continue;
            }
            let metadata = FileMetadataSnapshot::from_metadata(&metadata);
            components.push(RolloutComponent {
                session_id,
                segment_id,
                priority,
                metadata,
                path: path.to_path_buf(),
            });
        }
    }
    group_rollout_components(components)
}

fn group_rollout_components(
    mut components: Vec<RolloutComponent>,
) -> (Vec<FileScanEntry>, HashMap<String, Vec<RolloutComponent>>) {
    components.sort_unstable_by(|left, right| {
        left.session_id
            .cmp(&right.session_id)
            .then_with(|| left.segment_id.cmp(&right.segment_id))
            .then_with(|| left.priority.cmp(&right.priority))
            .then_with(|| {
                right
                    .metadata
                    .as_ref()
                    .map(FileMetadataSnapshot::modified)
                    .cmp(&left.metadata.as_ref().map(FileMetadataSnapshot::modified))
            })
            .then_with(|| left.path.cmp(&right.path))
    });
    components.dedup_by(|left, right| {
        left.session_id == right.session_id && left.segment_id == right.segment_id
    });

    let mut groups: HashMap<String, Vec<RolloutComponent>> = HashMap::new();
    for component in components {
        groups.entry(component.session_id.clone()).or_default().push(component);
    }

    let mut entries = Vec::with_capacity(groups.len());
    for (session_id, list) in &mut groups {
        list.sort_unstable_by(|left, right| {
            let left_seg_ts = left.segment_id.as_deref().and_then(uuid7_timestamp_ms);
            let right_seg_ts = right.segment_id.as_deref().and_then(uuid7_timestamp_ms);
            left.segment_id
                .is_some()
                .cmp(&right.segment_id.is_some())
                .then_with(|| left_seg_ts.cmp(&right_seg_ts))
                .then_with(|| left.segment_id.cmp(&right.segment_id))
                .then_with(|| left.path.cmp(&right.path))
        });
        entries.push(FileScanEntry {
            session_id: session_id.clone(),
            stat_target: list[0].path.clone(),
            directory: None,
        });
    }
    entries.sort_unstable_by(|left, right| left.session_id.cmp(&right.session_id));
    (entries, groups)
}

fn collect_rollout_candidates(base_dirs: &[&Path]) -> Vec<FileScanEntry> {
    collect_rollout_groups(base_dirs, RolloutDialect::Codex).0
}

type SpawnLookup<'a> = (
    &'a Path,
    &'a HashMap<String, Vec<RolloutComponent>>,
    &'a std::cell::RefCell<HashMap<String, HashMap<String, String>>>,
);

#[expect(clippy::too_many_arguments, reason = "Internal helper shares scan-scoped caches")]
fn parse_codex_session_for_components(
    entry: &FileScanEntry,
    components: &[RolloutComponent],
    mtime_ms: i64,
    include_events: bool,
    dialect: RolloutDialect,
    context: Option<&AdapterSyncContext>,
    titles: &HashMap<String, String>,
    (root, groups, spawn_cache): SpawnLookup<'_>,
) -> Option<RawSession> {
    let source_file_path = entry.stat_target.to_str().map(str::to_string);
    let cache = context.and_then(|ctx| ctx.rollout_cache.as_deref());
    let (mut raw, agent_path) = match parse_components(components, include_events, dialect, cache) {
        Ok(Some(parsed)) => parsed,
        Ok(None) => return None,
        Err(e) => {
            tracing::warn!(
                "failed to parse {} session {}: {e}",
                dialect.source(),
                entry.stat_target.display()
            );
            super::scan_cache::incomplete_read();
            if let Some(plan) = context.and_then(AdapterSyncContext::scan_plan) {
                plan.record_dirty_source(&entry.session_id);
            }
            return None;
        }
    };
    raw.source_id.clone_from(&entry.session_id);
    if let Some(title) = titles.get(&entry.session_id) {
        raw.custom_title = Some(title.clone());
    }
    raw.updated_at = Some(mtime_ms);
    raw.source_file_path = source_file_path;
    if dialect == RolloutDialect::Codex {
        let mut guard = spawn_cache.borrow_mut();
        for link in raw.parent_links.iter_mut().filter(|l| l.relation == ParentRelation::Spawn) {
            let actions = guard.entry(link.source_id.clone()).or_insert_with(|| {
                let comps = groups.get(&link.source_id).cloned().unwrap_or_else(|| {
                    collect_matching_rollouts(
                        &[&root.join("sessions"), &root.join("archived_sessions")],
                        dialect,
                        Some(&link.source_id),
                    )
                    .1
                    .remove(&link.source_id)
                    .unwrap_or_default()
                });
                parent_spawn_actions(&comps)
            });
            link.parent_action_id = agent_path
                .as_deref()
                .and_then(|p| actions.get(p))
                .or_else(|| actions.get(&raw.source_id))
                .cloned();
        }
    }
    Some(raw)
}

fn parent_spawn_actions(components: &[RolloutComponent]) -> HashMap<String, String> {
    let (mut pending, mut actions) = (HashSet::new(), HashMap::new());
    for comp in components {
        let Ok(file) = fs::File::open(&comp.path) else { continue };
        let reader: Box<dyn BufRead> = if comp.path.extension().is_some_and(|e| e == "zst") {
            let Ok(dec) = zstd::stream::read::Decoder::new(file) else { continue };
            Box::new(BufReader::new(dec))
        } else {
            Box::new(BufReader::new(file))
        };
        for (_, v) in jsonl_indexed(reader.lines()).flatten() {
            let Some(p) = v
                .get("payload")
                .filter(|_| v.get("type").and_then(Value::as_str) == Some("response_item"))
            else {
                continue;
            };
            let Some(cid) = codex_tool_call_id(p) else { continue };
            let pt = p.get("type").and_then(Value::as_str);
            if pt == Some("function_call")
                && p.get("name").and_then(Value::as_str) == Some("spawn_agent")
            {
                pending.insert(cid);
            } else if pt == Some("function_call_output")
                && pending.remove(&cid)
                && let Some(Value::Object(map)) = p
                    .get("output")
                    .and_then(Value::as_str)
                    .and_then(|s| serde_json::from_str::<Value>(s).ok())
            {
                for k in ["task_name", "agent_id", "thread_id"] {
                    if let Some(t) = trimmed_json_str(map.get(k)) {
                        actions.entry(t.to_string()).or_insert_with(|| cid.clone());
                    }
                }
            }
        }
    }
    actions
}

pub(crate) fn scan_parser_signature() -> String {
    format!(
        "codex-components-1:{USAGE_PARSER_VERSION}:{EVENT_PARSER_VERSION}:{METADATA_PARSER_VERSION}"
    )
}

pub(crate) fn scan_source_ids(path: &Path) -> Vec<String> {
    rollout_filename_parts(path)
        .and_then(|(stem, _)| extract_rollout_ids(stem, RolloutDialect::Codex))
        .map_or_default(|(id, _)| vec![id])
}

fn rollout_filename_parts(path: &Path) -> Option<(&str, u8)> {
    let name = path.file_name()?.to_str()?;
    [(".jsonl", 0), (".json", 1), (".jsonl.zst", 2)]
        .into_iter()
        .find_map(|(suffix, priority)| name.strip_suffix(suffix).map(|stem| (stem, priority)))
}

fn extract_rollout_ids(stem: &str, dialect: RolloutDialect) -> Option<(String, Option<String>)> {
    if let Some(id) = extract_session_id_from_filename(stem) {
        return Some((id, None));
    }
    if dialect != RolloutDialect::Codex || stem.len() < 74 {
        return None;
    }
    let seg_start = stem.len() - 36;
    let sep_idx = seg_start.checked_sub(1)?;
    if stem.as_bytes().get(sep_idx) != Some(&b'_') {
        return None;
    }
    let seg = &stem[seg_start..];
    uuid::Uuid::try_parse(seg).ok()?;
    let base_stem = &stem[..sep_idx];
    let thread_id = extract_session_id_from_filename(base_stem)?;
    Some((thread_id, Some(seg.to_string())))
}

fn uuid7_timestamp_ms(id: &str) -> Option<i64> {
    let parsed = uuid::Uuid::try_parse(id).ok()?;
    if parsed.get_version_num() != 7 {
        return None;
    }
    Some((parsed.as_u128() >> 80) as i64)
}

fn extract_session_id_from_filename(stem: &str) -> Option<String> {
    if stem.len() < 37 || !stem.is_char_boundary(stem.len() - 36) {
        return None;
    }
    let (prefix, tail) = stem.split_at(stem.len() - 36);
    if !prefix.ends_with('-') {
        return None;
    }
    uuid::Uuid::try_parse(tail).ok().map(|_| tail.to_string())
}

fn trimmed_json_str(value: Option<&Value>) -> Option<&str> {
    value.and_then(Value::as_str).map(str::trim).filter(|text| !text.is_empty())
}

fn codex_subagent_agent_path(payload: &Value) -> Option<&str> {
    trimmed_json_str(payload.get("agent_path"))
        .or_else(|| trimmed_json_str(payload.pointer("/source/subagent/thread_spawn/agent_path")))
}

fn codex_subagent_title(payload: &Value) -> Option<String> {
    let path_tail = codex_subagent_agent_path(payload)
        .map(|raw| raw.strip_prefix("/root/").or_else(|| raw.strip_prefix('/')).unwrap_or(raw))
        .map(str::trim)
        .filter(|path| !path.is_empty());
    let nickname = trimmed_json_str(payload.get("agent_nickname")).or_else(|| {
        trimmed_json_str(payload.pointer("/source/subagent/thread_spawn/agent_nickname"))
    });
    match (path_tail, nickname) {
        (Some(path), Some(nick)) => Some(format!("{path} ({nick})")),
        (Some(path), None) => Some(path.to_string()),
        (None, Some(nick)) => Some(nick.to_string()),
        (None, None) => None,
    }
}

fn codex_thread_role(payload: &Value) -> Option<ThreadRole> {
    match payload.get("thread_source").and_then(|v| v.as_str()) {
        Some("user") => return Some(ThreadRole::Primary),
        Some("subagent") => return Some(ThreadRole::Subagent),
        _ => {}
    }
    let source = payload.get("source")?;
    if source.get("subagent").is_some() || source.as_str() == Some("subagent") {
        return Some(ThreadRole::Subagent);
    }
    source.as_str().filter(|s| !s.trim().is_empty()).map(|_| ThreadRole::Primary)
}

/// `spawn` ← `parent_thread_id` / `source.subagent.thread_spawn`; `fork` ← `forked_from_id`.
fn codex_parent_links(payload: &Value, source: &str) -> Vec<ParentLink> {
    let mut links = Vec::new();
    let mut push = |relation: ParentRelation, id: &str| {
        let id = id.trim();
        if id.is_empty() {
            return;
        }
        let link = ParentLink {
            relation,
            source: source.to_string(),
            source_id: id.to_string(),
            parent_action_id: None,
        };
        if !links.contains(&link) {
            links.push(link);
        }
    };
    let spawn_parent = payload.get("parent_thread_id").and_then(|v| v.as_str()).or_else(|| {
        payload
            .get("source")
            .and_then(|s| s.get("subagent"))
            .and_then(|s| s.get("thread_spawn"))
            .and_then(|s| s.get("parent_thread_id"))
            .and_then(|v| v.as_str())
    });
    if let Some(parent) = spawn_parent {
        push(ParentRelation::Spawn, parent);
    }
    if let Some(parent) = payload.get("forked_from_id").and_then(|v| v.as_str()) {
        push(ParentRelation::Fork, parent);
    }
    links
}

#[cfg(test)]
fn parse_codex_session(path: &Path) -> anyhow::Result<Option<RawSession>> {
    parse_rollout(path, true, RolloutDialect::Codex)
}

#[derive(serde::Serialize, serde::Deserialize)]
struct PendingCompactionUsage {
    line_index: usize,
    timestamp: i64,
    model: Option<String>,
    effort: Option<String>,
    usage_json: Value,
    totals: CodexUsageTotals,
    source_path: String,
    event_key: String,
}

fn namespaced_line_id(segment_id: Option<&str>, line_index: usize) -> String {
    match segment_id {
        Some(seg) => format!("{seg}:{line_index}"),
        None => line_index.to_string(),
    }
}

fn namespaced_usage_key(prefix: &str, segment_id: Option<&str>, line_index: usize) -> String {
    match segment_id {
        Some(seg) => format!("{prefix}:{seg}:{line_index}"),
        None => format!("{prefix}:{line_index}"),
    }
}

#[cfg(any(test, feature = "bench"))]
pub(crate) fn parse_rollout(
    path: &Path,
    include_events: bool,
    dialect: RolloutDialect,
) -> anyhow::Result<Option<RawSession>> {
    let stem = rollout_filename_parts(path)
        .map(|(stem, _)| stem)
        .or_else(|| path.file_stem().and_then(|s| s.to_str()))
        .unwrap_or("");
    let (session_id, segment_id) =
        extract_rollout_ids(stem, dialect).unwrap_or_else(|| (stem.to_string(), None));
    let component = RolloutComponent {
        session_id,
        segment_id,
        priority: 0,
        metadata: None,
        path: path.to_path_buf(),
    };
    parse_rollout_components(&[component], include_events, dialect)
}

#[derive(Default, serde::Serialize, serde::Deserialize)]
struct RolloutUsage {
    events: Vec<RawUsageEvent>,
    model: Option<String>,
    effort: Option<String>,
    pending_model: Vec<usize>,
    pending_effort: Vec<usize>,
}

impl RolloutUsage {
    fn update(&mut self, payload: &Value) {
        if let Some(model) = extract_codex_model(payload) {
            for i in self.pending_model.drain(..) {
                self.events[i].model.clone_from(&model);
            }
            self.model = Some(model);
        }
        if let Some(effort) = extract_codex_effort(payload) {
            for i in self.pending_effort.drain(..) {
                self.events[i].effort = Some(effort.clone());
            }
            self.effort = Some(effort);
        }
    }

    fn push(&mut self, event: RawUsageEvent) {
        if event.model == "unknown" {
            self.pending_model.push(self.events.len());
        } else {
            self.model = Some(event.model.clone());
        }
        if event.effort.is_some() {
            self.effort.clone_from(&event.effort);
        } else {
            self.pending_effort.push(self.events.len());
        }
        self.events.push(event);
    }
}

#[cfg(any(test, feature = "bench"))]
fn parse_rollout_components(
    components: &[RolloutComponent],
    include_events: bool,
    dialect: RolloutDialect,
) -> anyhow::Result<Option<RawSession>> {
    Ok(parse_components(components, include_events, dialect, None)?.map(|(session, _)| session))
}

fn parse_components(
    components: &[RolloutComponent],
    include_events: bool,
    dialect: RolloutDialect,
    cache: Option<&RolloutCache>,
) -> anyhow::Result<Option<(RawSession, Option<String>)>> {
    let Some(primary_component) = components.first() else {
        return Ok(None);
    };
    let filename_stem = rollout_filename_parts(&primary_component.path)
        .map(|(stem, _)| stem)
        .or_else(|| primary_component.path.file_stem().and_then(|stem| stem.to_str()));
    let filename_id =
        filename_stem.and_then(|stem| extract_rollout_ids(stem, dialect).map(|(id, _)| id));

    if let Some(cache) = cache {
        cache.pending.take();
    }
    let cache = cache.filter(|_| {
        include_events
            && dialect == RolloutDialect::Codex
            && components.len() == 1
            && primary_component.segment_id.is_none()
            && primary_component.path.extension().is_some_and(|ext| ext == "jsonl")
    });
    let mut prefix = checkpoint::Prefix::default();
    let (mut opened, initial) = if let Some(cache) = cache {
        let (file, state) =
            prefix.open(&primary_component.path, &primary_component.session_id, cache)?;
        (Some(file), state)
    } else {
        (None, checkpoint::State::default())
    };
    let mut lines = prefix.lines;
    let mut reusable = true;
    let mut events = Vec::new();
    let checkpoint::State {
        mut meta_id,
        mut meta_cwd,
        mut event_cwd,
        mut meta_timestamp,
        mut seen_matching_meta,
        mut seen_primary_session_meta,
        mut topology,
        mut messages,
        mut usage,
        mut excluded_codex_usage,
        mut provider,
        mut last_visible_message_seq,
        mut user_dedup,
        mut previous_totals,
        mut pending_compaction,
        mut compacted_since_record,
        mut agent_path,
        mut pending_assistant_seq,
    } = initial;
    let mut seen_tool_items = HashSet::new();
    let mut trae_ledger = (dialect == RolloutDialect::Trae).then(TraeMessageLedger::default);

    for (index, component) in components.iter().enumerate() {
        let path = &component.path;
        let segment_id = component.segment_id.as_deref();
        let is_base_component = segment_id.is_none();
        let file = match opened.take() {
            Some(file) => file,
            None => fs::File::open(path)?,
        };
        let first_line = prefix.lines;
        let reader: Box<dyn BufRead + '_> = if prefix.enabled {
            Box::new(BufReader::with_capacity(65536, checkpoint::Reader(file, &mut prefix)))
        } else if path.extension().is_some_and(|ext| ext == "zst") {
            Box::new(BufReader::new(zstd::stream::read::Decoder::new(file)?))
        } else {
            Box::new(BufReader::new(file))
        };
        let fallback_timestamp = file_scan::stat_mtime_ms(path).unwrap_or(0);
        let source_path = path.to_string_lossy().to_string();

        if index > 0 {
            previous_totals = None;
            pending_compaction = None;
            compacted_since_record = false;
        }
        let mut forked_child_waiting_for_turn_context = false;
        let mut forked_child_inherited_baseline: Option<CodexUsageTotals> = None;
        let mut forked_child_inherited_reported_total: Option<i64> = None;
        let mut skipping_copied_parent_usage = false;
        let mut copied_parent_gate_child_ms: Option<i64> = None;
        for item in jsonl_indexed(reader.lines().inspect(|_| lines += 1)) {
            let (line_index, v) = item?;
            let line_index = line_index + first_line;
            let msg_type = v.get("type").and_then(|t| t.as_str()).unwrap_or("");
            let payload = v.get("payload");
            let payload_type =
                payload.and_then(|p| p.get("type")).and_then(|t| t.as_str()).unwrap_or("");
            let is_token_count = msg_type == "event_msg" && payload_type == "token_count";
            if cache.is_some()
                && (is_token_count || msg_type == "token_usage_record")
                && parse_timestamp(&v).is_none()
            {
                reusable = false;
            }
            if let Some(ledger) = trae_ledger.as_mut()
                && let Some(turn) = payload.and_then(|p| p.get("turn_id")).and_then(Value::as_str)
            {
                ledger.turn = Some(turn.to_string());
            }
            if !is_token_count && msg_type != "session_meta" {
                if !usage.pending_model.is_empty()
                    && payload.and_then(extract_codex_model).is_none()
                {
                    usage.pending_model.clear();
                }
                if !usage.pending_effort.is_empty()
                    && payload.and_then(extract_codex_effort).is_none()
                {
                    usage.pending_effort.clear();
                }
            }

            if forked_child_waiting_for_turn_context {
                if msg_type == "turn_context" {
                    forked_child_waiting_for_turn_context = false;
                } else {
                    if is_token_count && let Some(info) = payload.and_then(|p| p.get("info")) {
                        remember_forked_child_inherited_baseline(
                            &mut previous_totals,
                            &mut forked_child_inherited_baseline,
                            &mut forked_child_inherited_reported_total,
                            info,
                        );
                    }
                    continue;
                }
            }

            let context = |seq, timestamp, message_seq, item: Option<usize>| events::EventContext {
                event_seq: u32::try_from(seq).unwrap_or(u32::MAX),
                timestamp,
                source_path: Some(source_path.clone()),
                source_event_id: Some(match item {
                    Some(index) => format!("{line_index}:{index}"),
                    None => namespaced_line_id(segment_id, line_index),
                }),
                message_seq,
                parser_version: EVENT_PARSER_VERSION,
            };
            match msg_type {
                "session_meta" => {
                    if let Some(payload) = payload {
                        let payload_id =
                            payload.get("id").and_then(|s| s.as_str()).map(String::from);
                        let matches_filename = filename_id
                            .as_deref()
                            .is_some_and(|fid| payload_id.as_deref() == Some(fid));
                        if !seen_matching_meta {
                            topology = (
                                codex_thread_role(payload),
                                codex_parent_links(payload, dialect.source()),
                                codex_subagent_title(payload),
                            );
                            agent_path = codex_subagent_agent_path(payload).map(str::to_string);
                        }
                        if !seen_matching_meta && (meta_id.is_none() || matches_filename) {
                            meta_id.clone_from(&payload_id);
                            meta_cwd =
                                payload.get("cwd").and_then(|s| s.as_str()).map(String::from);
                            event_cwd.clone_from(&meta_cwd);
                            meta_timestamp = rfc3339_ms(payload.get("timestamp"));
                            if matches_filename {
                                seen_matching_meta = true;
                            }
                        }
                        provider = payload
                            .get("model_provider")
                            .and_then(|s| s.as_str())
                            .filter(|s| !s.trim().is_empty())
                            .map(String::from)
                            .or(provider);
                        usage.update(payload);
                        if is_base_component && !seen_primary_session_meta {
                            let has_fork_parent =
                                payload.get("forked_from_id").and_then(|s| s.as_str()).is_some();
                            reusable &= !has_fork_parent;
                            let child_ms = payload_id
                                .as_deref()
                                .or(filename_id.as_deref())
                                .and_then(uuid7_timestamp_ms);
                            if dialect == RolloutDialect::Codex
                                && has_fork_parent
                                && let Some(ms) = child_ms
                            {
                                skipping_copied_parent_usage = true;
                                copied_parent_gate_child_ms = Some(ms);
                            } else if has_fork_parent {
                                forked_child_waiting_for_turn_context = true;
                                forked_child_inherited_baseline = None;
                                forked_child_inherited_reported_total = None;
                            }
                        }
                        if is_base_component {
                            seen_primary_session_meta = true;
                        }
                    }
                }
                "turn_context" => {
                    if skipping_copied_parent_usage
                        && let Some(child_ms) = copied_parent_gate_child_ms
                        && let Some(turn_id) =
                            payload.and_then(|value| value.get("turn_id")).and_then(Value::as_str)
                        && let Some(turn_ms) = uuid7_timestamp_ms(turn_id)
                        && turn_ms >= child_ms
                    {
                        skipping_copied_parent_usage = false;
                    }
                    if let Some(cwd) =
                        payload.and_then(|value| value.get("cwd")).and_then(Value::as_str)
                    {
                        event_cwd = Some(cwd.into());
                    }
                    if let Some(payload) = payload {
                        usage.update(payload);
                    }
                }
                "token_usage_record" if dialect == RolloutDialect::Codex => {
                    compacted_since_record = false;
                    if let Some(p) = payload {
                        usage.update(p);
                        if let Some(seq) = pending_assistant_seq.take()
                            && let Some(msg) = messages.get_mut(seq)
                        {
                            if let Some(id) = trimmed_json_str(p.get("response_id")) {
                                msg.response_id = Some(id.to_string());
                            }
                            if msg.model.is_none() {
                                msg.model.clone_from(&usage.model);
                            }
                        }
                    }
                    pending_compaction = payload.and_then(|p| {
                        let usage_json = p.get("usage")?.clone();
                        let totals = CodexUsageTotals::from_usage(&usage_json)?;
                        Some(PendingCompactionUsage {
                            line_index,
                            timestamp: parse_timestamp(&v).unwrap_or(fallback_timestamp),
                            model: extract_codex_model(p).or_else(|| usage.model.clone()),
                            effort: extract_codex_effort(p).or_else(|| usage.effort.clone()),
                            usage_json,
                            totals,
                            source_path: source_path.clone(),
                            event_key: namespaced_usage_key(
                                "token_usage_record",
                                segment_id,
                                line_index,
                            ),
                        })
                    });
                }
                "compacted" if dialect == RolloutDialect::Codex => {
                    if pending_compaction.is_some() {
                        compacted_since_record = true;
                    }
                    if include_events {
                        let fb = pending_compaction
                            .as_ref()
                            .and_then(|p| u64::try_from(p.totals.input).ok());
                        collect_codex_compaction(
                            payload,
                            context(events.len(), parse_timestamp(&v), None, None),
                            fb,
                            "compacted",
                            &mut events,
                        );
                    }
                }
                "event_msg" => {
                    let Some(payload) = payload else {
                        continue;
                    };
                    if dialect == RolloutDialect::Codex
                        && matches!(payload_type, "compacted" | "context_compacted")
                    {
                        if pending_compaction.is_some() {
                            compacted_since_record = true;
                        }
                        if include_events {
                            let fb = pending_compaction
                                .as_ref()
                                .and_then(|p| u64::try_from(p.totals.input).ok());
                            collect_codex_compaction(
                                Some(payload),
                                context(events.len(), parse_timestamp(&v), None, None),
                                fb,
                                payload_type,
                                &mut events,
                            );
                        }
                        continue;
                    }
                    match payload_type {
                        "item_completed" | "user_message" | "agent_message" => {
                            let timestamp = parse_timestamp(&v);
                            if let Some((role, text, stream)) =
                                rollout_message(payload, payload_type, dialect)
                                && !text.is_empty()
                                && admits(&mut trae_ledger, &role, &text)
                            {
                                last_visible_message_seq = match role {
                                    Role::User => push_codex_user(
                                        &mut messages,
                                        &mut user_dedup,
                                        stream,
                                        text,
                                        timestamp,
                                    ),
                                    Role::Assistant => push_codex_message(
                                        &mut messages,
                                        Role::Assistant,
                                        text,
                                        timestamp,
                                        codex_msg_meta(payload, usage.model.as_deref()),
                                    ),
                                };
                                pending_assistant_seq = (role == Role::Assistant)
                                    .then_some(last_visible_message_seq)
                                    .flatten()
                                    .map(|s| s as usize);
                            }
                            if include_events && payload_type == "item_completed" {
                                if payload.pointer("/item/type").and_then(Value::as_str)
                                    == Some("ContextCompaction")
                                {
                                    let fb = pending_compaction
                                        .as_ref()
                                        .and_then(|p| u64::try_from(p.totals.input).ok());
                                    collect_codex_compaction(
                                        Some(payload),
                                        context(events.len(), timestamp, None, None),
                                        fb,
                                        "ContextCompaction",
                                        &mut events,
                                    );
                                } else {
                                    collect_codex_file_change(
                                        payload,
                                        context(
                                            events.len(),
                                            timestamp,
                                            last_visible_message_seq,
                                            None,
                                        ),
                                        event_cwd.as_deref(),
                                        &mut events,
                                    );
                                }
                            }
                        }
                        "token_count" => {
                            let buffered_compaction = pending_compaction.take();
                            let saw_compacted = compacted_since_record;
                            compacted_since_record = false;

                            if let Some(info) = payload.get("info") {
                                let total_usage = info
                                    .get("total_token_usage")
                                    .and_then(CodexUsageTotals::from_usage);
                                if forked_child_matches_inherited_baseline(
                                    forked_child_inherited_baseline.take(),
                                    forked_child_inherited_reported_total.take(),
                                    info,
                                    total_usage,
                                ) {
                                    if let Some(total) = total_usage {
                                        previous_totals = Some(total);
                                    }
                                    continue;
                                }
                            }
                            if dialect == RolloutDialect::Codex
                                && !skipping_copied_parent_usage
                                && saw_compacted
                                && let Some(compaction) = buffered_compaction
                                && let Some(info) = payload.get("info")
                                && is_unchanged_zero_delta_token_count(info, previous_totals)
                            {
                                if let Some(event) = compaction_usage_event(
                                    compaction,
                                    provider.as_deref().unwrap_or("openai"),
                                    &usage,
                                ) {
                                    usage.push(event);
                                }
                                continue;
                            }

                            let usage_key =
                                namespaced_usage_key("token_count", segment_id, line_index);
                            if let Some(event) = extract_codex_usage_event(
                                payload,
                                RawUsageEvent::derived(
                                    usage_key,
                                    u32::try_from(line_index)?,
                                    parse_timestamp(&v).unwrap_or(fallback_timestamp),
                                    usage_parser_version_for_dialect(dialect),
                                ),
                                &mut previous_totals,
                                provider.as_deref().unwrap_or("openai"),
                                &usage,
                                &source_path,
                                dialect,
                            ) {
                                if skipping_copied_parent_usage {
                                    if dialect == RolloutDialect::Codex
                                        && let Some(raw_json) = event.raw_usage_json.as_deref()
                                        && let Some(pair) = codex_excluded_pair_from_raw_json(
                                            raw_json,
                                            event.timestamp,
                                        )
                                    {
                                        excluded_codex_usage.push(pair);
                                    }
                                } else {
                                    usage.push(event);
                                }
                            }
                        }
                        _ => {}
                    }
                }
                "response_item" => {
                    let Some(payload) = payload else {
                        continue;
                    };
                    let timestamp = parse_timestamp(&v);

                    let role = payload.get("role").and_then(|r| r.as_str());
                    if dialect == RolloutDialect::Trae
                        && payload_type != "message"
                        && trae_tool_item_key(payload)
                            .is_some_and(|key| !seen_tool_items.insert(key))
                    {
                        continue;
                    }
                    if dialect == RolloutDialect::Codex
                        && payload_type == "message"
                        && role == Some("user")
                    {
                        let text = extract_content_array(payload.get("content"));
                        if !text.is_empty() && !is_codex_injected_context(&text) {
                            pending_assistant_seq = None;
                            last_visible_message_seq = push_codex_user(
                                &mut messages,
                                &mut user_dedup,
                                CodexUserStream::ResponseItem,
                                text,
                                timestamp,
                            );
                        }
                    } else if payload_type == "message" && role == Some("assistant") {
                        let text = extract_content_array(payload.get("content"));
                        let message_seq = if text.is_empty()
                            || !admits(&mut trae_ledger, &Role::Assistant, &text)
                        {
                            None
                        } else {
                            let seq = push_codex_message(
                                &mut messages,
                                Role::Assistant,
                                text,
                                timestamp,
                                codex_msg_meta(payload, usage.model.as_deref()),
                            );
                            pending_assistant_seq = seq.map(|s| s as usize);
                            seq
                        };
                        if include_events {
                            collect_codex_content_events(
                                payload.get("content"),
                                context(events.len(), timestamp, last_visible_message_seq, None),
                                message_seq,
                                event_cwd.as_deref(),
                                &mut events,
                            );
                        }
                        if codex_content_has_visible_text(payload.get("content")) {
                            last_visible_message_seq = message_seq;
                        }
                    } else if include_events
                        && payload_type == "message"
                        && matches!(role, Some("developer" | "system"))
                    {
                        collect_codex_meta_event(
                            payload,
                            timestamp,
                            &source_path,
                            segment_id,
                            line_index,
                            &mut events,
                        );
                    } else if include_events {
                        let payload = match dialect {
                            RolloutDialect::Trae => trae_tool_item(payload),
                            RolloutDialect::Codex => std::borrow::Cow::Borrowed(payload),
                        };
                        collect_codex_response_item_event(
                            &payload,
                            context(events.len(), timestamp, last_visible_message_seq, None),
                            event_cwd.as_deref(),
                            &mut events,
                        );
                    }
                }
                "history_mutation" if dialect == RolloutDialect::Trae => {
                    let Some(payload) = payload
                        .filter(|p| p.get("operation").and_then(Value::as_str) == Some("append"))
                    else {
                        continue;
                    };
                    let timestamp = parse_timestamp(&v);
                    for completion in payload
                        .get("display_completions")
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten()
                    {
                        let Some(item) = completion.get("item").filter(|item| {
                            item.get("type").and_then(Value::as_str) == Some("UserMessage")
                        }) else {
                            continue;
                        };
                        let text = trae_item_text(item);
                        if !text.is_empty() && admits(&mut trae_ledger, &Role::User, &text) {
                            last_visible_message_seq = push_codex_user(
                                &mut messages,
                                &mut user_dedup,
                                CodexUserStream::DisplayCompletion,
                                text,
                                timestamp,
                            );
                        }
                    }
                    for (item_index, item) in payload
                        .get("items")
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten()
                        .enumerate()
                    {
                        match (
                            item.get("type").and_then(Value::as_str),
                            item.get("role").and_then(Value::as_str),
                        ) {
                            (Some("message"), Some("assistant")) => {
                                let text = extract_content_array(item.get("content"));
                                if !text.is_empty()
                                    && admits(&mut trae_ledger, &Role::Assistant, &text)
                                {
                                    last_visible_message_seq = push_codex_message(
                                        &mut messages,
                                        Role::Assistant,
                                        text,
                                        timestamp,
                                        codex_msg_meta(item, usage.model.as_deref()),
                                    );
                                }
                            }
                            (Some("message"), _) => {}
                            _ if include_events
                                && trae_tool_item_key(item)
                                    .is_none_or(|key| seen_tool_items.insert(key)) =>
                            {
                                collect_codex_response_item_event(
                                    &trae_tool_item(item),
                                    context(
                                        events.len(),
                                        timestamp,
                                        last_visible_message_seq,
                                        Some(item_index),
                                    ),
                                    event_cwd.as_deref(),
                                    &mut events,
                                );
                            }
                            _ => {}
                        }
                    }
                }
                _ => {}
            }
        }
    }

    if prefix.events > 0 {
        let offset = u32::try_from(prefix.events)?;
        for event in &mut events {
            event.event_seq = event
                .event_seq
                .checked_add(offset)
                .ok_or_else(|| anyhow::anyhow!("Codex event sequence overflow"))?;
        }
    }
    let state = checkpoint::State {
        meta_id,
        meta_cwd,
        event_cwd,
        meta_timestamp,
        seen_matching_meta,
        seen_primary_session_meta,
        topology,
        messages,
        usage,
        excluded_codex_usage,
        provider,
        last_visible_message_seq,
        user_dedup,
        previous_totals,
        pending_compaction,
        compacted_since_record,
        agent_path,
        pending_assistant_seq,
    };
    let open_compaction =
        events.last().is_some_and(|e| e.kind == "compaction" && e.ended_at.is_none());
    let state = if let Some(cache) = cache.filter(|_| reusable && !open_compaction) {
        let count = prefix.events + events.len();
        prefix.finish(&primary_component.path, cache, lines, count, state)
    } else {
        state
    };
    let checkpoint::State {
        messages,
        usage,
        excluded_codex_usage,
        meta_id,
        meta_cwd,
        meta_timestamp,
        topology,
        agent_path,
        ..
    } = state;
    let usage_events = usage.events;
    if messages.is_empty() && usage_events.is_empty() && events.is_empty() {
        return Ok(None);
    }

    let source_id = meta_id.unwrap_or_else(|| filename_stem.unwrap_or("unknown").to_string());

    let started_at =
        first_timestamp(meta_timestamp, &messages, &usage_events, &events).unwrap_or(0);

    let (thread_role, parent_links, subagent_title) = topology;
    let custom_title = subagent_title.filter(|_| thread_role == Some(ThreadRole::Subagent));
    let has_msg_meta = messages.iter().any(|m| m.response_id.is_some() || m.model.is_some());
    let refresh_session_on_metadata_backfill = custom_title.is_some() || has_msg_meta;

    let raw = RawSession {
        source_id,
        directory: meta_cwd,
        started_at,
        updated_at: last_timestamp(None, &messages, &usage_events, &events),
        source_updated_at: None,
        entrypoint: None,
        messages,
        usage_events,
        excluded_codex_usage,
        usage_parser_version: Some(usage_parser_version_for_dialect(dialect)),
        events,
        event_parser_version: include_events.then_some(EVENT_PARSER_VERSION),
        source_file_path: None,
        custom_title,
        summary: None,
        duration_minutes: None,
        thread_role,
        parent_links,
        metadata_parser_version: Some(METADATA_PARSER_VERSION),
        refresh_session_metadata: false,
        refresh_session_on_metadata_backfill,
    };
    Ok(Some((raw, agent_path)))
}

fn rollout_message(
    payload: &Value,
    kind: &str,
    dialect: RolloutDialect,
) -> Option<(Role, String, CodexUserStream)> {
    match kind {
        "item_completed" if dialect == RolloutDialect::Trae => {
            let item = payload.get("item")?;
            let role = match item["type"].as_str()? {
                "UserMessage" => Role::User,
                "AgentMessage" => Role::Assistant,
                _ => return None,
            };
            Some((role, trae_item_text(item), CodexUserStream::ItemCompleted))
        }
        "user_message" | "agent_message" => {
            let role = if kind == "user_message" { Role::User } else { Role::Assistant };
            Some((role, payload["message"].as_str()?.to_string(), CodexUserStream::EventMsg))
        }
        _ => None,
    }
}

fn collect_codex_file_change(
    payload: &Value,
    context: events::EventContext,
    cwd: Option<&str>,
    events_out: &mut Vec<RawSessionEvent>,
) {
    let Some(item) = payload
        .get("item")
        .filter(|item| item.get("type").and_then(Value::as_str) == Some("FileChange"))
    else {
        return;
    };
    let ts = context.timestamp;
    let mut event = events::tool_result_event(
        context,
        Some("FileChange".into()),
        item.get("stdout").and_then(Value::as_str).map(str::to_string),
    );
    event.kind = "file_change".into();
    event.status = item.get("status").and_then(Value::as_str).map(str::to_string);
    event.started_at = payload.get("started_at_ms").and_then(Value::as_i64);
    event.ended_at = payload.get("completed_at_ms").and_then(Value::as_i64).or(ts);
    if event.status.as_deref().is_some_and(codex_is_error_status) {
        event.error_message = trimmed_json_str(item.get("stderr"))
            .or_else(|| trimmed_json_str(item.get("error")))
            .or_else(|| event.summary.as_deref().map(str::trim).filter(|s| !s.is_empty()))
            .map(codex_bounded_error);
    }
    event.attrs_json = Some(payload.to_string());
    if let Some(changes) = item.get("changes").and_then(Value::as_object) {
        for (path, change) in changes {
            if path.trim().is_empty() {
                continue;
            }
            let operation = match change.get("type").and_then(Value::as_str) {
                Some("add" | "update") => FileOperation::Write,
                Some("delete") => FileOperation::Delete,
                _ => continue,
            };
            let destination = change
                .get("move_path")
                .and_then(Value::as_str)
                .filter(|path| !path.trim().is_empty());
            event.files.push(FileEvidence {
                path: path.clone(),
                operation: if destination.is_some() { FileOperation::MoveFrom } else { operation },
                kind: FileEvidenceKind::Observation,
                cwd: cwd.map(str::to_string),
                target: None,
            });
            if let Some(path) = destination {
                event.files.push(FileEvidence {
                    path: path.into(),
                    operation: FileOperation::MoveTo,
                    kind: FileEvidenceKind::Observation,
                    cwd: cwd.map(str::to_string),
                    target: None,
                });
            }
        }
    }
    event.target = event.files.first().map(|file| file.path.clone());
    events_out.push(event);
}

fn collect_codex_response_item_event(
    payload: &Value,
    context: events::EventContext,
    cwd: Option<&str>,
    events_out: &mut Vec<RawSessionEvent>,
) {
    let Some(payload_type) = payload.get("type").and_then(Value::as_str) else {
        return;
    };
    let ts = context.timestamp;
    let mut command_evidence_status = None;
    let mut event = if payload_type.ends_with("_output") {
        let raw_summary = codex_output_summary(payload);
        let raw_len = raw_summary.as_ref().map(String::len);
        let native_trunc = codex_output_has_truncation_marker(raw_summary.as_deref());
        let exit_code = codex_output_exit_code(payload);
        let status = codex_output_status(payload)
            .or_else(|| exit_code.map(|c| if c == 0 { "success" } else { "error" }.into()));
        let ended_at = codex_ts(payload, "completed_at_ms", "ended_at").or(ts);
        let started_at = codex_ts(payload, "started_at_ms", "started_at").or_else(|| {
            ended_at.zip(codex_output_duration_ms(payload)).map(|(e, d)| e.saturating_sub(d))
        });
        let err = (exit_code.is_some_and(|c| c != 0)
            || status.as_deref().is_some_and(codex_is_error_status))
        .then(|| codex_output_error(payload, raw_summary.as_deref()))
        .flatten();
        let name = payload.get("name").and_then(Value::as_str).map(String::from);
        let mut ev = events::tool_result_event(context, name, raw_summary);
        (ev.status, ev.exit_code, ev.started_at, ev.ended_at, ev.error_message) =
            (status, exit_code, started_at, ended_at, err);
        codex_apply_truncation(&mut ev, raw_len, native_trunc);
        ev
    } else if payload_type.ends_with("_call") {
        let name = codex_call_name(payload_type, payload);
        let input = codex_call_args(payload);
        let decoded =
            input.and_then(Value::as_str).and_then(|text| serde_json::from_str::<Value>(text).ok());
        let args = decoded.as_ref().or(input);
        let effective_cwd = args
            .and_then(|args| args.get("workdir").or_else(|| args.get("cwd")))
            .and_then(Value::as_str)
            .or(cwd);
        let files = if matches!(
            name.as_str(),
            "exec" | "functions.exec" | "exec_command" | "functions.exec_command"
        ) {
            let (files, status) = events::command_file_evidence(&name, args, cwd);
            command_evidence_status = Some(status);
            files
        } else if matches!(name.as_str(), "apply_patch" | "functions.apply_patch") {
            args.and_then(Value::as_str).map_or_default(events::patch_file_evidence)
        } else {
            let operation = match name.as_str() {
                "read_file" => Some(FileOperation::Read),
                "write_file" | "edit_file" => Some(FileOperation::Write),
                _ => None,
            };
            operation
                .zip(
                    args.and_then(|args| args.get("path").or_else(|| args.get("file_path")))
                        .and_then(Value::as_str),
                )
                .filter(|(_, path)| !path.trim().is_empty())
                .map_or_default(|(operation, path)| {
                    vec![FileEvidence::call(path.into(), operation, None)]
                })
        };
        let mut event = if matches!(name.as_str(), "apply_patch" | "functions.apply_patch")
            && !files.is_empty()
        {
            events::file_write_event(context, name, files[0].path.clone())
        } else if let Some(text) = args.and_then(Value::as_str) {
            events::tool_call_event_from_text(context, name, Some(text))
        } else {
            events::tool_call_event(context, name, args)
        };
        event.files = files;
        for file in &mut event.files {
            if file.kind != FileEvidenceKind::Command {
                file.cwd = effective_cwd.map(str::to_string);
            }
        }
        event.status = payload.get("status").and_then(Value::as_str).map(String::from);
        event.started_at = codex_ts(payload, "started_at_ms", "started_at").or(ts);
        event.ended_at = codex_ts(payload, "completed_at_ms", "ended_at");
        event
    } else {
        return;
    };
    event.command_evidence_status = command_evidence_status;
    event.tool_call_id = codex_tool_call_id(payload);
    event.attrs_json = Some(payload.to_string());
    events_out.push(event);
}

fn trae_item_text(item: &Value) -> String {
    item.get("content")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|block| {
            matches!(
                block.get("type").and_then(Value::as_str),
                Some("text" | "Text" | "output_text")
            )
        })
        .filter_map(|block| block.get("text").and_then(Value::as_str))
        .collect()
}

#[derive(Default)]
struct TraeMessageLedger {
    turn: Option<String>,
    seen: HashSet<(bool, String, String)>,
}

fn admits(ledger: &mut Option<TraeMessageLedger>, role: &Role, text: &str) -> bool {
    let Some(ledger) = ledger else {
        return true;
    };
    let Some(turn) = ledger.turn.clone() else {
        return true;
    };
    ledger.seen.insert((*role == Role::User, turn, text.to_string()))
}

fn trae_tool_item_key(item: &Value) -> Option<(String, String)> {
    let kind = item.get("type").and_then(Value::as_str)?;
    let id = codex_tool_call_id(item).or_else(|| {
        item.get("id").and_then(Value::as_str).filter(|id| !id.is_empty()).map(String::from)
    })?;
    Some((kind.to_string(), id))
}

fn trae_tool_item(item: &Value) -> std::borrow::Cow<'_, Value> {
    let mut normalized = item.clone();
    let name = item.get("name").and_then(Value::as_str);
    if matches!(name, Some("exec" | "shell"))
        && let Some(Value::Object(mut args)) = item
            .get("arguments")
            .and_then(Value::as_str)
            .and_then(|args| serde_json::from_str::<Value>(args).ok())
        && let Some(command) = args
            .remove("command")
            .as_ref()
            .and_then(Value::as_array)
            .and_then(|argv| trae_shell_script(argv))
    {
        args.insert("cmd".into(), Value::from(command));
        normalized["name"] = Value::from("exec_command");
        normalized["arguments"] = Value::from(Value::Object(args).to_string());
        return std::borrow::Cow::Owned(normalized);
    }
    if let Some(blocks) = item.get("output").and_then(Value::as_array) {
        let text: String = blocks
            .iter()
            .filter(|block| {
                matches!(
                    block.get("type").and_then(Value::as_str),
                    Some("input_text" | "output_text" | "text")
                )
            })
            .filter_map(|block| block.get("text").and_then(Value::as_str))
            .collect();
        normalized["output"] = Value::from(text);
        return std::borrow::Cow::Owned(normalized);
    }
    std::borrow::Cow::Borrowed(item)
}

fn trae_shell_script(argv: &[Value]) -> Option<String> {
    let parts: Vec<&str> = argv.iter().map(Value::as_str).collect::<Option<_>>()?;
    match parts.as_slice() {
        [.., flag, script] if matches!(*flag, "-c" | "-lc") => Some((*script).to_string()),
        [] => None,
        parts => Some(
            parts
                .iter()
                .map(|part| {
                    if part.is_empty() || part.chars().any(char::is_whitespace) {
                        format!("'{}'", part.replace('\'', "'\\''"))
                    } else {
                        (*part).to_string()
                    }
                })
                .collect::<Vec<_>>()
                .join(" "),
        ),
    }
}

fn codex_tool_call_id(payload: &Value) -> Option<String> {
    payload
        .get("call_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .map(String::from)
}

fn codex_call_name(payload_type: &str, payload: &Value) -> String {
    payload.get("name").and_then(|name| name.as_str()).map_or_else(
        || match payload_type {
            "function_call" | "custom_tool_call" => "tool".to_string(),
            _ => payload_type.strip_suffix("_call").unwrap_or(payload_type).to_string(),
        },
        String::from,
    )
}

fn codex_call_args(payload: &Value) -> Option<&Value> {
    payload
        .get("arguments")
        .or_else(|| payload.get("input"))
        .or_else(|| payload.get("action"))
        .or_else(|| payload.get("revised_prompt"))
}

fn codex_output_summary(payload: &Value) -> Option<String> {
    ["output", "result", "content", "tools"]
        .iter()
        .find_map(|key| payload.get(*key))
        .map(events::value_summary)
}

fn codex_output_status(payload: &Value) -> Option<String> {
    if let Some(status) =
        payload.get("status").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty())
    {
        return Some(status.to_string());
    }
    if let Some(is_error) = payload.get("is_error").and_then(Value::as_bool) {
        return Some(if is_error { "error" } else { "success" }.to_string());
    }
    for key in ["output", "result", "content"] {
        if let Some(value) = payload.get(key)
            && let Some(status) = codex_output_value_status(value)
        {
            return Some(status.to_string());
        }
    }
    None
}

fn codex_output_value_status(value: &Value) -> Option<&'static str> {
    match value {
        Value::String(text) => codex_output_text_status(text),
        Value::Object(map) => codex_output_object_status(map),
        Value::Array(items) => {
            let texts: Vec<&str> =
                items.iter().filter_map(|item| item.get("text").and_then(Value::as_str)).collect();
            let first = *texts.first()?;
            if first == "Script failed"
                || first.starts_with("Script failed\n")
                || first.starts_with("Script failed\r\n")
            {
                return Some("error");
            }
            if first == "Script completed"
                || first.starts_with("Script completed\n")
                || first.starts_with("Script completed\r\n")
            {
                for text in texts.iter().skip(1) {
                    if let Some(status) = codex_output_text_status(text)
                        && status == "error"
                    {
                        return Some("error");
                    }
                }
                return Some("success");
            }
            for text in texts {
                if let Some(status) = codex_output_text_status(text) {
                    return Some(status);
                }
            }
            None
        }
        _ => None,
    }
}

fn codex_ts(p: &Value, ms: &str, rfc: &str) -> Option<i64> {
    p.get(ms).and_then(Value::as_i64).or_else(|| rfc3339_ms(p.get(rfc)))
}

fn codex_json_obj(text: &str) -> Option<serde_json::Map<String, Value>> {
    let s = text.trim_start();
    s.starts_with('{').then(|| serde_json::from_str::<Value>(s).ok()?.as_object().cloned())?
}

fn codex_line_token<'a>(text: &'a str, prefixes: &[&str], ok: fn(char) -> bool) -> Option<&'a str> {
    text.trim_start().lines().take(6).find_map(|line| {
        let rest = prefixes.iter().find_map(|p| line.trim().strip_prefix(p))?;
        rest.trim_start().split(|c: char| !ok(c)).next().filter(|t| !t.is_empty())
    })
}

fn codex_output_object_exit_code(m: &serde_json::Map<String, Value>) -> Option<i64> {
    m.get("exit_code")
        .or_else(|| m.get("exitCode"))
        .or_else(|| m.get("metadata")?.get("exit_code"))
        .or_else(|| m.get("value")?.get("exit_code"))
        .and_then(Value::as_i64)
}

fn codex_output_text_exit_code(text: &str) -> Option<i64> {
    if let Some(code) = codex_json_obj(text).and_then(|m| codex_output_object_exit_code(&m)) {
        return Some(code);
    }
    let ps = [
        "Exit code:",
        "Exit code ",
        "Process exited with code ",
        "Command exited with code ",
        "Command exited with status ",
    ];
    codex_line_token(text, &ps, |c| c.is_ascii_digit() || c == '-')?.parse().ok()
}

fn codex_output_exit_code(payload: &Value) -> Option<i64> {
    std::iter::once(payload)
        .chain(["output", "result", "content"].into_iter().filter_map(|k| payload.get(k)))
        .find_map(|v| match v {
            Value::String(s) => codex_output_text_exit_code(s),
            Value::Object(m) => codex_output_object_exit_code(m),
            Value::Array(items) => {
                let texts = items.iter().filter_map(|i| i.get("text").and_then(Value::as_str));
                let failed =
                    texts.clone().next().is_some_and(|f| f.lines().next() == Some("Script failed"));
                let mut zero = false;
                for c in texts.filter_map(codex_output_text_exit_code) {
                    if c != 0 {
                        return Some(c);
                    }
                    zero = true;
                }
                (zero && !failed).then_some(0)
            }
            _ => None,
        })
}

fn codex_output_object_status(m: &serde_json::Map<String, Value>) -> Option<&'static str> {
    if let Some(err) = m.get("is_error").and_then(Value::as_bool) {
        return Some(if err { "error" } else { "success" });
    }
    if m.get("status").and_then(Value::as_str) == Some("rejected") {
        return Some("error");
    }
    codex_output_object_exit_code(m).map(|c| if c == 0 { "success" } else { "error" })
}

fn codex_output_text_status(text: &str) -> Option<&'static str> {
    codex_json_obj(text).and_then(|m| codex_output_object_status(&m)).or_else(|| {
        codex_output_text_exit_code(text).map(|c| if c == 0 { "success" } else { "error" })
    })
}

fn codex_is_error_status(s: &str) -> bool {
    matches!(s.trim().to_ascii_lowercase().as_str(), "error" | "failed" | "denied" | "timeout")
}

fn codex_bounded_error(text: &str) -> String {
    let t = text.trim();
    if t.len() <= 1024 {
        return t.to_string();
    }
    format!("{}…", t[..t.floor_char_boundary(1024)].trim_end())
}

fn codex_output_error(payload: &Value, raw_summary: Option<&str>) -> Option<String> {
    fn json_err(m: &serde_json::Map<String, Value>) -> Option<&str> {
        ["error", "reason", "stderr", "message"]
            .into_iter()
            .find_map(|k| trimmed_json_str(m.get(k)))
            .or_else(|| trimmed_json_str(m.get("value")?.get("output")))
            .or_else(|| trimmed_json_str(m.get("output")))
    }
    let top = [payload.get("error"), payload.pointer("/error/message"), payload.get("stderr")];
    if let Some(s) = top.into_iter().find_map(trimmed_json_str) {
        return Some(codex_bounded_error(s));
    }
    if let Some(items) = payload.get("output").and_then(Value::as_array) {
        let texts = items.iter().filter_map(|i| i.get("text").and_then(Value::as_str));
        if let Some(s) = texts.clone().find_map(|t| {
            t.trim_start().strip_prefix("Script error:").map(str::trim).filter(|s| !s.is_empty())
        }) {
            return Some(codex_bounded_error(s));
        }
        if let Some(s) = texts
            .filter_map(codex_json_obj)
            .filter(|m| codex_output_object_status(m) == Some("error"))
            .find_map(|m| json_err(&m).map(codex_bounded_error))
        {
            return Some(s);
        }
    }
    let summary = raw_summary.map(str::trim).filter(|s| !s.is_empty())?;
    let msg = summary
        .starts_with("Script failed")
        .then(|| summary.split_once("\nScript error:"))
        .flatten()
        .map(|(_, r)| r.trim())
        .filter(|s| !s.is_empty())
        .unwrap_or(summary);
    Some(codex_bounded_error(codex_json_obj(msg).as_ref().and_then(json_err).unwrap_or(msg)))
}

fn codex_output_duration_ms(payload: &Value) -> Option<i64> {
    fn to_ms(s: f64) -> Option<i64> {
        #[expect(clippy::cast_possible_truncation, reason = "bounded non-negative ms fits in i64")]
        (s.is_finite() && (0.0..=86_400_000.0).contains(&s)).then(|| (s * 1000.0).round() as i64)
    }
    fn from_obj(m: &serde_json::Map<String, Value>) -> Option<i64> {
        m.get("wall_time_seconds")
            .or_else(|| m.get("duration_seconds"))
            .or_else(|| m.get("metadata")?.get("duration_seconds"))
            .or_else(|| m.get("value")?.get("wall_time_seconds"))
            .and_then(Value::as_f64)
            .and_then(to_ms)
    }
    fn from_text(t: &str) -> Option<i64> {
        let ok = |c: char| c.is_ascii_digit() || c == '.';
        codex_json_obj(t).as_ref().and_then(from_obj).or_else(|| {
            codex_line_token(t, &["Wall time:", "Wall time "], ok)?.parse().ok().and_then(to_ms)
        })
    }
    std::iter::once(payload)
        .chain(["output", "result", "content"].into_iter().filter_map(|k| payload.get(k)))
        .find_map(|v| match v {
            Value::Object(m) => from_obj(m),
            Value::String(s) => from_text(s),
            Value::Array(items) => items
                .iter()
                .filter_map(|i| i.get("text").and_then(Value::as_str))
                .find_map(from_text),
            _ => None,
        })
}

fn codex_output_has_truncation_marker(raw_summary: Option<&str>) -> bool {
    let Some(text) = raw_summary else { return false };
    if text
        .trim_start()
        .lines()
        .take(6)
        .any(|line| line.trim().starts_with("Warning: truncated output"))
    {
        return true;
    }
    text.match_indices(" tokens truncated…").any(|(idx, _)| {
        let prefix = &text[..idx];
        let digits = prefix.trim_end_matches(|c: char| c.is_ascii_digit());
        digits.len() < prefix.len() && digits.ends_with('…')
    })
}

fn codex_apply_truncation(event: &mut RawSessionEvent, raw_len: Option<usize>, native_trunc: bool) {
    let summary_bytes = raw_len.filter(|&len| len > 4096).and_then(|l| u64::try_from(l).ok());
    if summary_bytes.is_some() || native_trunc {
        event.truncated = true;
        event.original_bytes = event.original_bytes.into_iter().chain(summary_bytes).max();
    }
}

fn collect_codex_compaction(
    payload: Option<&Value>,
    context: events::EventContext,
    fallback_before: Option<u64>,
    name: &str,
    events_out: &mut Vec<RawSessionEvent>,
) {
    let field = |k: &str| payload.and_then(|p| p.get(k).or_else(|| p.get("item")?.get(k)));
    let raw_summary = trimmed_json_str(field("summary"))
        .or_else(|| trimmed_json_str(field("message")))
        .map(str::to_string);
    let raw_len = raw_summary.as_ref().map(String::len);
    let started_at = field("started_at_ms").and_then(Value::as_i64);
    let ended_at = field("completed_at_ms").and_then(Value::as_i64);
    if let Some(prev) = events_out.last_mut().filter(|e| e.kind == "compaction") {
        if prev.summary.is_none()
            && let Some(s) = raw_summary
        {
            codex_apply_truncation(prev, raw_len, prev.truncated);
            prev.summary = Some(events::bounded_summary(s));
        }
        if prev.started_at.is_none() {
            prev.started_at = started_at;
        }
        if let Some(end) = ended_at.or(context.timestamp)
            && prev.started_at.or(prev.timestamp).is_none_or(|s| end >= s)
        {
            prev.ended_at = Some(prev.ended_at.map_or(end, |c| c.max(end)));
        }
        return;
    }
    let trigger = trimmed_json_str(field("trigger")).map(|t| if t == "auto" { "limit" } else { t });
    let boundary = trimmed_json_str(field("boundary")).unwrap_or("replace");
    let before = field("tokens_before")
        .or_else(|| field("pre_tokens"))
        .or_else(|| payload?.pointer("/latest_token_usage_record/usage/input_tokens"))
        .and_then(Value::as_u64)
        .or(fallback_before);
    let after = field("tokens_after").or_else(|| field("post_tokens")).and_then(Value::as_u64);
    let mut attrs = serde_json::Map::from_iter([("boundary".into(), Value::from(boundary))]);
    if let Some(t) = trigger {
        attrs.insert("trigger".into(), Value::from(t));
    }
    if let Some(b) = before {
        attrs.insert("tokens_before".into(), Value::from(b));
    }
    if let Some(a) = after {
        attrs.insert("tokens_after".into(), Value::from(a));
    }
    let mut ev = context.event("compaction", "system");
    ev.name = Some(name.into());
    ev.summary = raw_summary.map(events::bounded_summary);
    ev.started_at = started_at.or(ev.timestamp);
    ev.ended_at = ended_at;
    ev.is_meta = Some(true);
    ev.attrs_json = Some(Value::Object(attrs).to_string());
    codex_apply_truncation(&mut ev, raw_len, false);
    events_out.push(ev);
}

fn collect_codex_content_events(
    content: Option<&Value>,
    mut context: events::EventContext,
    current_message_seq: Option<u32>,
    cwd: Option<&str>,
    events_out: &mut Vec<RawSessionEvent>,
) {
    let Some(Value::Array(items)) = content else {
        return;
    };
    for (item_index, item) in items.iter().enumerate() {
        match item.get("type").and_then(Value::as_str) {
            Some("text" | "output_text") => {
                if item.get("text").and_then(Value::as_str).is_some_and(|text| !text.is_empty()) {
                    context.message_seq = current_message_seq;
                }
            }
            Some(kind) if kind.ends_with("_call") || kind.ends_with("_output") => {
                collect_codex_response_item_event(
                    item,
                    events::EventContext {
                        event_seq: u32::try_from(events_out.len()).unwrap_or(u32::MAX),
                        timestamp: context.timestamp,
                        source_path: context.source_path.clone(),
                        source_event_id: context
                            .source_event_id
                            .as_ref()
                            .map(|id| format!("{id}:{item_index}")),
                        message_seq: context.message_seq,
                        parser_version: context.parser_version,
                    },
                    cwd,
                    events_out,
                );
            }
            _ => {}
        }
    }
}

fn codex_content_has_visible_text(content: Option<&Value>) -> bool {
    let Some(Value::Array(items)) = content else {
        return false;
    };
    items.iter().any(|item| {
        matches!(
            item.get("type").and_then(Value::as_str),
            Some("text" | "output_text" | "input_text")
        ) && item.get("text").and_then(Value::as_str).is_some_and(|text| !text.is_empty())
    })
}

fn collect_codex_meta_event(
    payload: &Value,
    timestamp: Option<i64>,
    source_path: &str,
    segment_id: Option<&str>,
    line_index: usize,
    events_out: &mut Vec<RawSessionEvent>,
) {
    let Some(actor) = payload.get("role").and_then(Value::as_str) else {
        return;
    };
    let summary = codex_visible_content(payload.get("content"));
    if summary.is_empty() {
        return;
    }
    events_out.push(RawSessionEvent {
        summary: Some(events::bounded_summary(summary)),
        is_meta: Some(true),
        ..events::EventContext {
            event_seq: u32::try_from(events_out.len()).unwrap_or(u32::MAX),
            timestamp,
            source_path: Some(source_path.to_string()),
            source_event_id: Some(namespaced_line_id(segment_id, line_index)),
            message_seq: None,
            parser_version: EVENT_PARSER_VERSION,
        }
        .event("message", actor)
    });
}

fn codex_visible_content(content: Option<&Value>) -> String {
    let Some(Value::Array(items)) = content else {
        return String::new();
    };
    items
        .iter()
        .filter(|item| {
            matches!(
                item.get("type").and_then(Value::as_str),
                Some("text" | "output_text" | "input_text")
            )
        })
        .filter_map(|item| item.get("text").and_then(Value::as_str))
        .filter(|text| !text.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

fn extract_content_array(content: Option<&Value>) -> String {
    match content {
        Some(Value::Array(arr)) => {
            let mut parts = Vec::new();
            for item in arr {
                match item.get("type").and_then(|t| t.as_str()) {
                    Some("text" | "output_text" | "input_text") => {
                        if let Some(text) = item.get("text").and_then(|t| t.as_str()) {
                            parts.push(text.to_string());
                        }
                    }
                    Some("function_call") => {
                        let name = item.get("name").and_then(|n| n.as_str()).unwrap_or("tool");
                        if let Some(args) = item.get("arguments").and_then(|a| a.as_str()) {
                            parts.push(format!("[{name}] {args}"));
                        }
                    }
                    Some("function_call_output") => {
                        if let Some(output) = item.get("output").and_then(|o| o.as_str()) {
                            parts.push(output.to_string());
                        }
                    }
                    _ => {}
                }
            }
            parts.join("\n")
        }
        _ => String::new(),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct CodexUsageTotals {
    input: i64,
    cached: i64,
    cache_write: i64,
    output: i64,
    reasoning: i64,
}

fn non_negative_usage_field(obj: &serde_json::Map<String, Value>, key: &str) -> Option<i64> {
    match obj.get(key) {
        None | Some(Value::Null) => Some(0),
        Some(value) => value.as_i64().filter(|v| *v >= 0),
    }
}

fn extract_strict_five_buckets_from_obj(value: &Value) -> Option<[i64; 5]> {
    let obj = value.as_object()?;
    let input = non_negative_usage_field(obj, "input_tokens")?;
    let cached_primary = non_negative_usage_field(obj, "cached_input_tokens")?;
    let cached_alt = non_negative_usage_field(obj, "cache_read_input_tokens")?;
    let cache_write = non_negative_usage_field(obj, "cache_write_input_tokens")?;
    let output = non_negative_usage_field(obj, "output_tokens")?;
    let reasoning = non_negative_usage_field(obj, "reasoning_output_tokens")?;
    Some([input, cached_primary.max(cached_alt), cache_write, output, reasoning])
}

pub(crate) fn codex_excluded_pair_from_raw_json(
    raw_json: &str,
    timestamp: i64,
) -> Option<ExcludedCodexUsage> {
    let info: Value = serde_json::from_str(raw_json).ok()?;
    let total = extract_strict_five_buckets_from_obj(info.get("total_token_usage")?)?;
    let last = extract_strict_five_buckets_from_obj(info.get("last_token_usage")?)?;
    Some(ExcludedCodexUsage { timestamp, total, last })
}

pub(crate) fn codex_last_usage_is_zero_object(raw_json: Option<&str>) -> bool {
    let Some(raw_json) = raw_json else {
        return false;
    };
    let Ok(info) = serde_json::from_str::<Value>(raw_json) else {
        return false;
    };
    let Some(last) = info.get("last_token_usage") else {
        return false;
    };
    extract_strict_five_buckets_from_obj(last) == Some([0, 0, 0, 0, 0])
}

impl CodexUsageTotals {
    fn from_usage(value: &Value) -> Option<Self> {
        let [input, cached, cache_write, output, reasoning] =
            extract_strict_five_buckets_from_obj(value).unwrap_or_else(|| {
                let input = value
                    .get("input_tokens")
                    .and_then(serde_json::Value::as_i64)
                    .unwrap_or(0)
                    .max(0);
                let output = value
                    .get("output_tokens")
                    .and_then(serde_json::Value::as_i64)
                    .unwrap_or(0)
                    .max(0);
                let cached = value
                    .get("cached_input_tokens")
                    .and_then(serde_json::Value::as_i64)
                    .unwrap_or(0)
                    .max(
                        value
                            .get("cache_read_input_tokens")
                            .and_then(serde_json::Value::as_i64)
                            .unwrap_or(0),
                    )
                    .max(0);
                let cache_write = value
                    .get("cache_write_input_tokens")
                    .and_then(serde_json::Value::as_i64)
                    .unwrap_or(0)
                    .max(0);
                let reasoning = value
                    .get("reasoning_output_tokens")
                    .and_then(serde_json::Value::as_i64)
                    .unwrap_or(0)
                    .max(0);
                [input, cached, cache_write, output, reasoning]
            });

        if input == 0 && cached == 0 && cache_write == 0 && output == 0 && reasoning == 0 {
            return None;
        }

        Some(Self { input, cached, cache_write, output, reasoning })
    }

    fn delta_from(self, previous: Self) -> Option<Self> {
        if self.input < previous.input
            || self.cached < previous.cached
            || self.cache_write < previous.cache_write
            || self.output < previous.output
            || self.reasoning < previous.reasoning
        {
            return None;
        }

        Some(Self {
            input: self.input - previous.input,
            cached: self.cached - previous.cached,
            cache_write: self.cache_write - previous.cache_write,
            output: self.output - previous.output,
            reasoning: self.reasoning - previous.reasoning,
        })
    }

    fn saturating_add(self, other: Self) -> Self {
        Self {
            input: self.input.saturating_add(other.input),
            cached: self.cached.saturating_add(other.cached),
            cache_write: self.cache_write.saturating_add(other.cache_write),
            output: self.output.saturating_add(other.output),
            reasoning: self.reasoning.saturating_add(other.reasoning),
        }
    }

    fn total(self) -> i64 {
        self.input
            .saturating_add(self.output)
            .saturating_add(self.cached)
            .saturating_add(self.cache_write)
            .saturating_add(self.reasoning)
    }

    fn disjoint_buckets(self) -> Option<(i64, i64, i64, i64, i64)> {
        let cache_read_tokens = self.cached.min(self.input).max(0);
        let cache_write_tokens =
            self.cache_write.min(self.input.saturating_sub(cache_read_tokens)).max(0);
        let input_tokens =
            self.input.saturating_sub(cache_read_tokens).saturating_sub(cache_write_tokens).max(0);
        let reasoning_tokens = self.reasoning.min(self.output).max(0);
        let output_tokens = self.output.saturating_sub(reasoning_tokens).max(0);
        if input_tokens == 0
            && output_tokens == 0
            && cache_read_tokens == 0
            && cache_write_tokens == 0
            && reasoning_tokens == 0
        {
            return None;
        }
        Some((input_tokens, output_tokens, cache_read_tokens, cache_write_tokens, reasoning_tokens))
    }

    fn looks_like_stale_regression(self, previous: Self, last: Self) -> bool {
        let previous_total = previous.total();
        let current_total = self.total();
        let last_total = last.total();

        if previous_total <= 0 || current_total <= 0 || last_total <= 0 {
            return false;
        }

        current_total.saturating_mul(100) >= previous_total.saturating_mul(98)
            || current_total.saturating_add(last_total.saturating_mul(2)) >= previous_total
    }
}

fn reported_total_tokens(usage: &Value) -> Option<i64> {
    usage.get("total_tokens").and_then(serde_json::Value::as_i64).filter(|total| *total >= 0)
}

fn remember_forked_child_inherited_baseline(
    previous_totals: &mut Option<CodexUsageTotals>,
    inherited_baseline: &mut Option<CodexUsageTotals>,
    inherited_reported_total: &mut Option<i64>,
    info: &Value,
) {
    let Some(total_usage) = info.get("total_token_usage") else {
        return;
    };
    let Some(total) = CodexUsageTotals::from_usage(total_usage) else {
        return;
    };

    *previous_totals = Some(total);
    *inherited_baseline = Some(total);
    *inherited_reported_total = reported_total_tokens(total_usage);
}

fn forked_child_matches_inherited_baseline(
    inherited_baseline: Option<CodexUsageTotals>,
    inherited_reported_total: Option<i64>,
    info: &Value,
    total_usage: Option<CodexUsageTotals>,
) -> bool {
    if let (Some(total_usage), Some(baseline)) =
        (info.get("total_token_usage"), inherited_reported_total)
        && reported_total_tokens(total_usage) == Some(baseline)
    {
        return true;
    }

    if let (Some(total), Some(baseline)) = (total_usage, inherited_baseline) {
        return total == baseline;
    }

    false
}

fn is_unchanged_zero_delta_token_count(
    info: &Value,
    previous_totals: Option<CodexUsageTotals>,
) -> bool {
    let Some(previous) = previous_totals else {
        return false;
    };
    let Some(total_usage) = info.get("total_token_usage").and_then(CodexUsageTotals::from_usage)
    else {
        return false;
    };
    if total_usage != previous {
        return false;
    }
    let Some(last) = info.get("last_token_usage") else {
        return false;
    };
    extract_strict_five_buckets_from_obj(last) == Some([0, 0, 0, 0, 0])
}

fn compaction_usage_event(
    compaction: PendingCompactionUsage,
    provider: &str,
    usage: &RolloutUsage,
) -> Option<RawUsageEvent> {
    let (input_tokens, output_tokens, cache_read_tokens, cache_write_tokens, reasoning_tokens) =
        compaction.totals.disjoint_buckets()?;
    let model =
        compaction.model.or_else(|| usage.model.clone()).unwrap_or_else(|| "unknown".to_string());
    let effort = compaction.effort.or_else(|| usage.effort.clone());
    Some(RawUsageEvent {
        model,
        provider: provider.to_string(),
        effort,
        input_tokens,
        output_tokens,
        cache_read_tokens,
        cache_write_tokens,
        reasoning_tokens,
        source_path: Some(compaction.source_path),
        raw_usage_json: Some(compaction.usage_json.to_string()),
        ..RawUsageEvent::observed(
            compaction.event_key,
            u32::try_from(compaction.line_index).ok()?,
            compaction.timestamp,
            usage_parser_version_for_dialect(RolloutDialect::Codex),
        )
    })
}

fn extract_codex_usage_event(
    payload: &Value,
    event: RawUsageEvent,
    previous_totals: &mut Option<CodexUsageTotals>,
    provider: &str,
    usage: &RolloutUsage,
    source_path: &str,
    dialect: RolloutDialect,
) -> Option<RawUsageEvent> {
    let info = payload.get("info")?;
    let total_usage = info.get("total_token_usage").and_then(CodexUsageTotals::from_usage);
    let last_usage_value = info.get("last_token_usage");
    let last_usage = last_usage_value.and_then(CodexUsageTotals::from_usage);
    if dialect == RolloutDialect::Codex
        && let Some(last_val) = last_usage_value
        && last_val.is_object()
        && last_usage.is_none()
    {
        if let Some(total) = total_usage {
            *previous_totals = Some(total);
        }
        return None;
    }

    let (tokens, next_totals) = match (total_usage, last_usage, *previous_totals) {
        (Some(total), Some(last), Some(previous)) => {
            if total == previous {
                return None;
            }
            if total.delta_from(previous).is_none()
                && total.looks_like_stale_regression(previous, last)
            {
                return None;
            }
            (last, Some(total))
        }
        (Some(total), Some(last), None) => (last, Some(total)),
        (Some(total), None, Some(previous)) => {
            if total == previous {
                return None;
            }
            let delta = total.delta_from(previous)?;
            (delta, Some(total))
        }
        (Some(total), None, None) => (total, Some(total)),
        (None, Some(last), Some(previous)) => (last, Some(previous.saturating_add(last))),
        (None, Some(last), None) => (last, None),
        (None, None, _) => return None,
    };

    let (input_tokens, output_tokens, cache_read_tokens, cache_write_tokens, reasoning_tokens) =
        tokens.disjoint_buckets()?;

    *previous_totals = next_totals;

    let model = extract_codex_model(payload)
        .or_else(|| extract_codex_model(info))
        .or_else(|| usage.model.clone())
        .unwrap_or_else(|| "unknown".to_string());
    let effort = extract_codex_effort(payload)
        .or_else(|| extract_codex_effort(info))
        .or_else(|| usage.effort.clone());

    Some(RawUsageEvent {
        model,
        provider: provider.to_string(),
        effort,
        input_tokens,
        output_tokens,
        cache_read_tokens,
        cache_write_tokens,
        reasoning_tokens,
        source_path: Some(source_path.to_string()),
        raw_usage_json: Some(info.to_string()),
        ..event
    })
}

fn extract_codex_model(value: &Value) -> Option<String> {
    value
        .get("model")
        .or_else(|| value.get("model_name"))
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .map(str::to_string)
        .or_else(|| {
            value
                .get("model_info")
                .and_then(|info| info.get("slug"))
                .and_then(|v| v.as_str())
                .filter(|s| !s.trim().is_empty())
                .map(str::to_string)
        })
}

fn extract_codex_effort(value: &Value) -> Option<String> {
    for key in [
        "effort",
        "reasoning_effort",
        "model_reasoning_effort",
        "thinking",
        "thinking_depth",
        "thinkingDepth",
    ] {
        if let Some(raw) = value.get(key) {
            if let Some(text) = raw.as_str() {
                if let Some(effort) = crate::adapters::usage::normalize_effort(text) {
                    return Some(effort);
                }
            } else if key == "thinking"
                && let Some(text) =
                    raw.get("effort").or_else(|| raw.get("level")).and_then(Value::as_str)
                && let Some(effort) = crate::adapters::usage::normalize_effort(text)
            {
                return Some(effort);
            }
        }
    }
    None
}

fn parse_timestamp(v: &Value) -> Option<i64> {
    rfc3339_ms(v.get("timestamp"))
}

const CODEX_INJECTED_CONTEXT_PREFIXES: &[&str] =
    &["# AGENTS.md instructions", "<environment_context>", "<user_instructions>", "<INSTRUCTIONS>"];

fn is_codex_injected_context(text: &str) -> bool {
    text.lines().any(|line| {
        let trimmed = line.trim_start();
        CODEX_INJECTED_CONTEXT_PREFIXES.iter().any(|prefix| trimmed.starts_with(prefix))
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CodexUserStream {
    EventMsg,
    ResponseItem,
    ItemCompleted,
    DisplayCompletion,
}

#[derive(Default, serde::Serialize, serde::Deserialize)]
struct CodexUserDedup {
    last_seq: Option<u32>,
    streams_seen: u8,
}

fn codex_msg_meta(payload: &Value, active_model: Option<&str>) -> (Option<String>, Option<String>) {
    let id = trimmed_json_str(payload.get("response_id"))
        .or_else(|| {
            trimmed_json_str(payload.get("id"))
                .filter(|id| id.starts_with("resp_") || id.starts_with("msg_"))
        })
        .map(str::to_string);
    (id, extract_codex_model(payload).or_else(|| active_model.map(str::to_string)))
}

fn push_codex_user(
    messages: &mut Vec<RawMessage>,
    dedup: &mut CodexUserDedup,
    stream: CodexUserStream,
    content: String,
    timestamp: Option<i64>,
) -> Option<u32> {
    let stream_bit = match stream {
        CodexUserStream::EventMsg => 1,
        CodexUserStream::ResponseItem => 2,
        CodexUserStream::ItemCompleted => 4,
        CodexUserStream::DisplayCompletion => 8,
    };
    if let Some(seq) = dedup.last_seq
        && seq as usize + 1 == messages.len()
        && messages
            .get(seq as usize)
            .is_some_and(|message| message.role == Role::User && message.content == content)
        && dedup.streams_seen & stream_bit == 0
    {
        dedup.streams_seen |= stream_bit;
        return Some(seq);
    }
    let seq = push_codex_message(messages, Role::User, content, timestamp, (None, None));
    dedup.last_seq = seq;
    dedup.streams_seen = stream_bit;
    seq
}

fn push_codex_message(
    messages: &mut Vec<RawMessage>,
    role: Role,
    content: String,
    timestamp: Option<i64>,
    (response_id, model): (Option<String>, Option<String>),
) -> Option<u32> {
    if role == Role::Assistant
        && let Some(last) =
            messages.last_mut().filter(|m| m.role == Role::Assistant && m.content == content)
    {
        if let Some(id) = response_id
            && (last.response_id.is_none()
                || (id.starts_with("resp_")
                    && !last.response_id.as_deref().is_some_and(|c| c.starts_with("resp_"))))
        {
            last.response_id = Some(id);
        }
        if last.model.is_none() {
            last.model = model;
        }
        return messages.len().checked_sub(1).and_then(|n| u32::try_from(n).ok());
    }
    let seq = u32::try_from(messages.len()).ok()?;
    let mut msg = RawMessage::new(role, content, timestamp);
    msg.response_id = response_id;
    msg.model = model;
    messages.push(msg);
    Some(seq)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adapters::test_support::{
        existing_session, seed_empty_event_state, seed_empty_metadata_state,
        seed_empty_usage_state, store as setup_store,
    };
    use std::io::Write;

    fn temp_codex_root(label: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!(
            "recall-cdx-test-{}-{}",
            label,
            uuid::Uuid::new_v4()
        ));
        fs::create_dir_all(&root).unwrap();
        root
    }

    fn write_codex_rollout(sessions_dir: &Path, session_uuid: &str, text: &str) -> PathBuf {
        fs::create_dir_all(sessions_dir).unwrap();
        let filename = format!("rollout-2026-04-13T10-00-00-{session_uuid}.jsonl");
        let path = sessions_dir.join(filename);
        let meta = serde_json::json!({
            "type": "session_meta",
            "payload": {
                "id": session_uuid,
                "timestamp": "2026-04-13T10:00:00Z",
                "cwd": "/tmp/foo"
            }
        });
        let msg = serde_json::json!({
            "type": "event_msg",
            "timestamp": "2026-04-13T10:00:30Z",
            "payload": {
                "type": "user_message",
                "message": text
            }
        });
        let mut f = fs::File::create(&path).unwrap();
        writeln!(f, "{meta}").unwrap();
        writeln!(f, "{msg}").unwrap();
        path
    }

    fn write_codex_event_only_rollout(sessions_dir: &Path, session_uuid: &str) -> PathBuf {
        fs::create_dir_all(sessions_dir).unwrap();
        let filename = format!("rollout-2026-04-13T10-00-00-{session_uuid}.jsonl");
        let path = sessions_dir.join(filename);
        let meta = serde_json::json!({
            "type": "session_meta",
            "timestamp": "2026-04-13T10:00:00Z",
            "payload": {
                "id": session_uuid,
                "timestamp": "2026-04-13T10:00:00Z",
                "cwd": "/tmp/foo"
            }
        });
        let web_search = serde_json::json!({
            "type": "response_item",
            "timestamp": "2026-04-13T10:00:01Z",
            "payload": {
                "type": "web_search_call",
                "status": "completed",
                "call_id": "web_123",
                "action": {
                    "type": "search",
                    "query": "rust sqlite json_extract"
                }
            }
        });
        let mut f = fs::File::create(&path).unwrap();
        writeln!(f, "{meta}").unwrap();
        writeln!(f, "{web_search}").unwrap();
        path
    }

    #[test]
    fn parse_codex_session_extracts_structured_tool_events() {
        let root = temp_codex_root("events");
        let sessions_dir = root.join("sessions");
        fs::create_dir_all(&sessions_dir).unwrap();
        let uuid = "019a4c01-e8f4-7270-bdab-7f19273b2391";
        let path = sessions_dir.join(format!("rollout-2026-04-13T10-00-00-{uuid}.jsonl"));
        let meta = serde_json::json!({
            "type": "session_meta",
            "timestamp": "2026-04-13T10:00:00Z",
            "payload": {
                "id": uuid,
                "timestamp": "2026-04-13T10:00:00Z",
                "cwd": "/tmp/foo"
            }
        });
        let tool_call = serde_json::json!({
            "type": "response_item",
            "timestamp": "2026-04-13T10:00:01Z",
            "payload": {
                "type": "function_call",
                "name": "exec_command",
                "arguments": "{\"cmd\":\"sed -n '1,220p' CLAUDE.md\",\"workdir\":\"/tmp/foo\",\"yield_time_ms\":1000}",
                "call_id": "call_123"
            }
        });
        let tool_result = serde_json::json!({
            "type": "response_item",
            "timestamp": "2026-04-13T10:00:02Z",
            "payload": {
                "type": "function_call_output",
                "call_id": "call_123",
                "output": "file body"
            }
        });
        let custom_call = serde_json::json!({
            "type": "response_item",
            "timestamp": "2026-04-13T10:00:03Z",
            "payload": {
                "type": "custom_tool_call",
                "status": "completed",
                "call_id": "call_patch",
                "name": "apply_patch",
                "input": "*** Begin Patch\n*** Update File: src/lib.rs\n@@\n-a\n+b\n*** Add File: docs/new.md\n*** End Patch"
            }
        });
        let custom_result = serde_json::json!({
            "type": "response_item",
            "timestamp": "2026-04-13T10:00:04Z",
            "payload": {
                "type": "custom_tool_call_output",
                "call_id": "call_patch",
                "output": "{\"output\":\"Success\"}"
            }
        });
        let mut f = fs::File::create(&path).unwrap();
        writeln!(f, "{meta}").unwrap();
        writeln!(f, "{tool_call}").unwrap();
        writeln!(f, "{tool_result}").unwrap();
        writeln!(f, "{custom_call}").unwrap();
        writeln!(f, "{custom_result}").unwrap();
        let turn = serde_json::json!({"type":"turn_context","payload":{"cwd":"/target/repo"}});
        let mut moved_call = custom_call.clone();
        moved_call["payload"]["call_id"] = "call_target".into();
        let legacy = serde_json::json!({"type":"response_item","payload":{"type":"message","role":"assistant","content":[
            {"type":"function_call","name":"read_file","call_id":"legacy","arguments":{"path":"src/lib.rs","workdir":"/explicit/repo"}},
            {"type":"function_call_output","call_id":"legacy","status":"failed","output":"permission denied"}
        ]}});
        let wrapped = serde_json::json!({"type":"response_item","payload":{"type":"custom_tool_call","name":"functions.exec","call_id":"wrapper","input":format!("await tools.apply_patch({:?})", custom_call["payload"]["input"].as_str().unwrap())}});
        for value in [turn, moved_call, legacy, wrapped] {
            writeln!(f, "{value}").unwrap();
        }

        let observation = serde_json::json!({"type":"event_msg","payload":{"type":"item_completed","thread_id":uuid,"item":{"type":"FileChange","id":"native-change","status":"completed","changes":{
            "/target/repo/old.rs":{"type":"update","move_path":"/target/repo/new.rs","unified_diff":"@@\n-old\n+new"},
            "/target/repo/removed.rs":{"type":"delete","content":"old content"}
        }}}});
        writeln!(f, "{observation}").unwrap();
        let raw = parse_codex_session(&path).unwrap().unwrap();

        assert_eq!(raw.events.len(), 9);
        assert_eq!(raw.events[0].kind, "command");
        assert_eq!(raw.events[0].name.as_deref(), Some("exec_command"));
        assert_eq!(raw.events[0].target.as_deref(), Some("sed -n '1,220p' CLAUDE.md"));
        assert_eq!(raw.events[0].source_event_id.as_deref(), Some("1"));
        assert_eq!(raw.events[0].tool_call_id.as_deref(), Some("call_123"));
        assert_eq!(raw.events[1].kind, "tool_result");
        assert_eq!(raw.events[1].source_event_id.as_deref(), Some("2"));
        assert_eq!(raw.events[1].tool_call_id.as_deref(), Some("call_123"));
        assert_eq!(raw.events[2].kind, "file_write");
        assert_eq!(raw.events[2].name.as_deref(), Some("apply_patch"));
        assert_eq!(raw.events[2].status.as_deref(), Some("completed"));
        assert_eq!(raw.events[2].target.as_deref(), Some("src/lib.rs"));
        assert_eq!(raw.events[2].source_event_id.as_deref(), Some("3"));
        assert_eq!(raw.events[2].tool_call_id.as_deref(), Some("call_patch"));
        assert_eq!(
            raw.events[2].files.iter().map(|file| file.path.as_str()).collect::<Vec<_>>(),
            ["src/lib.rs", "docs/new.md"]
        );
        assert!(raw.events[2].files.iter().all(|file| file.cwd.as_deref() == Some("/tmp/foo")));
        assert_eq!(raw.events[3].kind, "tool_result");
        assert_eq!(raw.events[3].source_event_id.as_deref(), Some("4"));
        assert_eq!(raw.events[3].tool_call_id.as_deref(), Some("call_patch"));
        let attrs: Value =
            serde_json::from_str(raw.events[2].attrs_json.as_deref().unwrap()).unwrap();
        assert_eq!(attrs, custom_call["payload"]);
        let attrs: Value =
            serde_json::from_str(raw.events[3].attrs_json.as_deref().unwrap()).unwrap();
        assert_eq!(attrs, custom_result["payload"]);

        assert_eq!(raw.directory.as_deref(), Some("/tmp/foo"));
        assert_eq!(raw.events[4].files[0].cwd.as_deref(), Some("/target/repo"));
        assert_eq!(raw.events[5].files[0].cwd.as_deref(), Some("/explicit/repo"));
        assert_eq!(raw.events[5].source_event_id.as_deref(), Some("7:0"));
        assert_eq!(raw.events[6].tool_call_id.as_deref(), Some("legacy"));
        assert_eq!(raw.events[6].status.as_deref(), Some("failed"));
        assert_eq!(raw.events[7].files.len(), 2);
        assert!(
            raw.events[7]
                .files
                .iter()
                .all(|file| file.kind == FileEvidenceKind::Command && file.cwd.is_none())
        );
        assert_eq!(
            raw.events[7].command_evidence_status,
            Some(crate::types::CommandEvidenceStatus::Unsupported)
        );
        assert_eq!(raw.events[7].tool_call_id.as_deref(), Some("wrapper"));
        assert_eq!(raw.events[8].kind, "file_change");
        assert!(raw.events[8].tool_call_id.is_none());
        assert_eq!(
            raw.events[8].files.iter().map(|file| file.operation.clone()).collect::<Vec<_>>(),
            [FileOperation::MoveFrom, FileOperation::MoveTo, FileOperation::Delete]
        );
        assert!(raw.events[8].files.iter().all(|file| file.kind == FileEvidenceKind::Observation));
        assert_eq!(
            serde_json::from_str::<Value>(raw.events[8].attrs_json.as_deref().unwrap()).unwrap(),
            observation["payload"]
        );
        drop(fs::remove_dir_all(&root));
    }

    #[test]
    fn parse_codex_session_extracts_array_shell_command_target() {
        let root = temp_codex_root("array-command-events");
        let sessions_dir = root.join("sessions");
        fs::create_dir_all(&sessions_dir).unwrap();
        let uuid = "019a4c01-e8f4-7270-bdab-7f19273b2392";
        let path = sessions_dir.join(format!("rollout-2026-04-13T10-00-00-{uuid}.jsonl"));
        let meta = serde_json::json!({
            "type": "session_meta",
            "timestamp": "2026-04-13T10:00:00Z",
            "payload": {
                "id": uuid,
                "timestamp": "2026-04-13T10:00:00Z",
                "cwd": "/tmp/foo"
            }
        });
        let tool_call = serde_json::json!({
            "type": "response_item",
            "timestamp": "2026-04-13T10:00:01Z",
            "payload": {
                "type": "function_call",
                "name": "shell",
                "arguments": "{\"command\":[\"bash\",\"-lc\",\"cd /tmp/foo && git status -sb\"]}",
                "call_id": "call_shell"
            }
        });
        let mut f = fs::File::create(&path).unwrap();
        writeln!(f, "{meta}").unwrap();
        writeln!(f, "{tool_call}").unwrap();

        let raw = parse_codex_session(&path).unwrap().unwrap();

        assert_eq!(raw.events[0].kind, "command");
        assert_eq!(raw.events[0].target.as_deref(), Some("cd /tmp/foo && git status -sb"));

        drop(fs::remove_dir_all(&root));
    }

    #[test]
    fn parse_codex_session_drops_injected_context_response_items() {
        let root = temp_codex_root("injected-context");
        let sessions_dir = root.join("sessions");
        fs::create_dir_all(&sessions_dir).unwrap();
        let uuid = "019a4c01-e8f4-7270-bdab-7f19273b2401";
        let path = sessions_dir.join(format!("rollout-2026-04-13T10-00-00-{uuid}.jsonl"));
        let injected = [
            "# AGENTS.md instructions for /tmp/foo\n\nalways run make check",
            "<environment_context>\n  <cwd>/tmp/foo</cwd>\n</environment_context>",
            "<user_instructions>\nbe terse\n</user_instructions>",
            "wrapper\n<environment_context>\n  <cwd>/tmp/foo</cwd>\n</environment_context>",
        ];
        let mut lines = vec![serde_json::json!({
            "type": "session_meta",
            "timestamp": "2026-04-13T10:00:00Z",
            "payload": {"id": uuid, "cwd": "/tmp/foo"}
        })];
        for text in injected {
            lines.push(serde_json::json!({
                "type": "response_item",
                "timestamp": "2026-04-13T10:00:01Z",
                "payload": {
                    "type": "message",
                    "role": "user",
                    "content": [{"type": "input_text", "text": text}]
                }
            }));
        }
        lines.push(serde_json::json!({
            "type": "response_item",
            "timestamp": "2026-04-13T10:00:02Z",
            "payload": {
                "type": "message",
                "role": "user",
                "content": [{"type": "input_text", "text": "fix the parser"}]
            }
        }));
        let body =
            lines.iter().map(std::string::ToString::to_string).collect::<Vec<_>>().join("\n")
                + "\n";
        fs::write(&path, body).unwrap();

        let raw = parse_codex_session(&path).unwrap().unwrap();
        let users: Vec<&str> = raw
            .messages
            .iter()
            .filter(|message| message.role == Role::User)
            .map(|message| message.content.as_str())
            .collect();
        assert_eq!(users, vec!["fix the parser"]);

        drop(fs::remove_dir_all(&root));
    }

    #[test]
    fn parse_codex_session_keeps_repeated_user_turns() {
        let root = temp_codex_root("repeat-user");
        let sessions_dir = root.join("sessions");
        fs::create_dir_all(&sessions_dir).unwrap();
        let uuid = "019a4c01-e8f4-7270-bdab-7f19273b2400";
        let path = sessions_dir.join(format!("rollout-2026-04-13T10-00-00-{uuid}.jsonl"));
        let mut lines = vec![serde_json::json!({
            "type": "session_meta",
            "timestamp": "2026-04-13T10:00:00Z",
            "payload": {"id": uuid, "cwd": "/tmp/foo"}
        })];
        for turn in 0..3 {
            lines.push(serde_json::json!({
                "type": "response_item",
                "timestamp": format!("2026-04-13T10:0{turn}:01Z"),
                "payload": {
                    "type": "message",
                    "role": "user",
                    "content": [{"type": "input_text", "text": "continue"}]
                }
            }));
            lines.push(serde_json::json!({
                "type": "event_msg",
                "timestamp": format!("2026-04-13T10:0{turn}:01Z"),
                "payload": {"type": "user_message", "message": "continue"}
            }));
            lines.push(serde_json::json!({
                "type": "response_item",
                "timestamp": format!("2026-04-13T10:0{turn}:02Z"),
                "payload": {
                    "type": "message",
                    "role": "assistant",
                    "content": [{"type": "output_text", "text": format!("step {turn}")}]
                }
            }));
        }
        let mut file = fs::File::create(&path).unwrap();
        for line in lines {
            writeln!(file, "{line}").unwrap();
        }
        let raw = parse_codex_session(&path).unwrap().unwrap();
        let users: Vec<&str> = raw
            .messages
            .iter()
            .filter(|message| message.role == Role::User)
            .map(|message| message.content.as_str())
            .collect();
        assert_eq!(users, vec!["continue", "continue", "continue"]);
        assert_eq!(raw.messages.len(), 6);
        drop(fs::remove_dir_all(&root));
    }

    #[test]
    fn parse_codex_session_preserves_event_relationships_and_source_order_anchors() {
        let root = temp_codex_root("event-relationships");
        let sessions_dir = root.join("sessions");
        fs::create_dir_all(&sessions_dir).unwrap();
        let uuid = "019a4c01-e8f4-7270-bdab-7f19273b2395";
        let path = sessions_dir.join(format!("rollout-2026-04-13T10-00-00-{uuid}.jsonl"));
        let lines = [
            serde_json::json!({
                "type": "session_meta",
                "timestamp": "2026-04-13T10:00:00Z",
                "payload": {"id": uuid, "cwd": "/tmp/foo"}
            }),
            serde_json::json!({
                "type": "response_item",
                "timestamp": "2026-04-13T10:00:01Z",
                "payload": {
                    "type": "function_call",
                    "name": "shell",
                    "arguments": "{\"command\":\"pwd\"}",
                    "call_id": "call_start"
                }
            }),
            serde_json::json!({
                "type": "event_msg",
                "timestamp": "2026-04-13T10:00:02Z",
                "payload": {"type": "user_message", "message": "Inspect the repository"}
            }),
            serde_json::json!({
                "type": "response_item",
                "timestamp": "2026-04-13T10:00:03Z",
                "payload": {
                    "type": "function_call_output",
                    "call_id": "call_start",
                    "output": "/tmp/foo"
                }
            }),
            serde_json::json!({
                "type": "response_item",
                "timestamp": "2026-04-13T10:00:04Z",
                "payload": {
                    "type": "message",
                    "role": "assistant",
                    "content": [
                        {
                            "type": "function_call",
                            "name": "read_file",
                            "arguments": "{\"path\":\"Cargo.toml\"}",
                            "call_id": "call_before"
                        },
                        {"type": "output_text", "text": "I found the manifest."},
                        {
                            "type": "function_call",
                            "name": "read_file",
                            "arguments": "{\"path\":\"src/lib.rs\"}",
                            "call_id": "call_after"
                        },
                        {
                            "type": "function_call_output",
                            "call_id": "call_after",
                            "output": "library body"
                        }
                    ]
                }
            }),
            serde_json::json!({
                "type": "response_item",
                "timestamp": "2026-04-13T10:00:05Z",
                "payload": {
                    "type": "function_call",
                    "name": "shell",
                    "arguments": "{\"command\":\"git status\"}"
                }
            }),
            serde_json::json!({
                "type": "response_item",
                "timestamp": "2026-04-13T10:00:06Z",
                "payload": {
                    "type": "function_call",
                    "name": "shell",
                    "arguments": "{\"command\":\"git diff\"}",
                    "call_id": "   "
                }
            }),
            serde_json::json!({
                "type": "response_item",
                "timestamp": "2026-04-13T10:00:07Z",
                "payload": {
                    "type": "message",
                    "role": "developer",
                    "content": [{"type": "input_text", "text": "€".repeat(5000)}]
                }
            }),
        ];
        let mut file = fs::File::create(&path).unwrap();
        for line in lines {
            writeln!(file, "{line}").unwrap();
        }

        let raw = parse_codex_session(&path).unwrap().unwrap();

        assert_eq!(raw.messages.len(), 2);
        assert_eq!(raw.usage_events.len(), 0);
        assert_eq!(raw.events.len(), 8);
        assert_eq!(raw.events[0].message_seq, None);
        assert_eq!(raw.events[0].source_event_id.as_deref(), Some("1"));
        assert_eq!(raw.events[0].tool_call_id.as_deref(), Some("call_start"));
        assert_eq!(raw.events[1].message_seq, Some(0));
        assert_eq!(raw.events[1].source_event_id.as_deref(), Some("3"));
        assert_eq!(raw.events[1].tool_call_id.as_deref(), Some("call_start"));
        assert_eq!(raw.events[2].message_seq, Some(0));
        assert_eq!(raw.events[2].source_event_id.as_deref(), Some("4:0"));
        assert_eq!(raw.events[2].tool_call_id.as_deref(), Some("call_before"));
        assert_eq!(raw.events[3].message_seq, Some(1));
        assert_eq!(raw.events[3].tool_call_id.as_deref(), Some("call_after"));
        assert_eq!(raw.events[4].message_seq, Some(1));
        assert_eq!(raw.events[4].tool_call_id.as_deref(), Some("call_after"));
        assert_eq!(raw.events[5].source_event_id.as_deref(), Some("5"));
        assert_eq!(raw.events[5].tool_call_id, None);
        assert_eq!(raw.events[6].source_event_id.as_deref(), Some("6"));
        assert_eq!(raw.events[6].tool_call_id, None);
        assert_eq!(raw.events[7].kind, "message");
        assert_eq!(raw.events[7].actor, "developer");
        assert_eq!(raw.events[7].message_seq, None);
        assert_eq!(raw.events[7].is_meta, Some(true));
        assert_eq!(raw.events[7].visibility, None);
        let summary = raw.events[7].summary.as_deref().unwrap();
        assert!(summary.ends_with('…'));
        assert!(summary.len() <= 4099);

        drop(fs::remove_dir_all(&root));
    }

    #[test]
    fn parse_codex_session_extracts_non_function_response_item_events() {
        let root = temp_codex_root("nonfunction-events");
        let sessions_dir = root.join("sessions");
        fs::create_dir_all(&sessions_dir).unwrap();
        let uuid = "019a4c01-e8f4-7270-bdab-7f19273b2392";
        let path = sessions_dir.join(format!("rollout-2026-04-13T10-00-00-{uuid}.jsonl"));
        let meta = serde_json::json!({
            "type": "session_meta",
            "timestamp": "2026-04-13T10:00:00Z",
            "payload": {
                "id": uuid,
                "timestamp": "2026-04-13T10:00:00Z",
                "cwd": "/tmp/foo"
            }
        });
        let web_search = serde_json::json!({
            "type": "response_item",
            "timestamp": "2026-04-13T10:00:01Z",
            "payload": {
                "type": "web_search_call",
                "status": "completed",
                "call_id": "web_123",
                "action": {
                    "type": "search",
                    "query": "rust sqlite json_extract"
                }
            }
        });
        let tool_search = serde_json::json!({
            "type": "response_item",
            "timestamp": "2026-04-13T10:00:02Z",
            "payload": {
                "type": "tool_search_call",
                "status": "completed",
                "call_id": "tool_search_123",
                "arguments": {
                    "query": "serena initial_instructions",
                    "limit": 5
                }
            }
        });
        let tool_search_output = serde_json::json!({
            "type": "response_item",
            "timestamp": "2026-04-13T10:00:03Z",
            "payload": {
                "type": "tool_search_output",
                "call_id": "tool_search_123",
                "tools": [
                    {"name": "mcp__serena__initial_instructions"}
                ]
            }
        });
        let mut f = fs::File::create(&path).unwrap();
        writeln!(f, "{meta}").unwrap();
        writeln!(f, "{web_search}").unwrap();
        writeln!(f, "{tool_search}").unwrap();
        writeln!(f, "{tool_search_output}").unwrap();

        let raw = parse_codex_session(&path).unwrap().unwrap();

        assert_eq!(raw.events.len(), 3);
        assert_eq!(raw.events[0].kind, "search");
        assert_eq!(raw.events[0].name.as_deref(), Some("web_search"));
        assert_eq!(raw.events[0].target.as_deref(), Some("rust sqlite json_extract"));
        assert_eq!(raw.events[0].status.as_deref(), Some("completed"));
        assert_eq!(raw.events[0].source_event_id.as_deref(), Some("1"));
        assert_eq!(raw.events[0].tool_call_id.as_deref(), Some("web_123"));
        assert_eq!(raw.events[1].kind, "search");
        assert_eq!(raw.events[1].name.as_deref(), Some("tool_search"));
        assert_eq!(raw.events[1].target.as_deref(), Some("serena initial_instructions"));
        assert_eq!(raw.events[1].source_event_id.as_deref(), Some("2"));
        assert_eq!(raw.events[1].tool_call_id.as_deref(), Some("tool_search_123"));
        assert_eq!(raw.events[2].kind, "tool_result");
        assert_eq!(raw.events[2].source_event_id.as_deref(), Some("3"));
        assert_eq!(raw.events[2].tool_call_id.as_deref(), Some("tool_search_123"));
        assert!(raw.events[2].summary.as_deref().unwrap_or("").contains("mcp__serena"));

        drop(fs::remove_dir_all(&root));
    }

    fn write_codex_usage_rollout(sessions_dir: &Path, session_uuid: &str) -> PathBuf {
        fs::create_dir_all(sessions_dir).unwrap();
        let filename = format!("rollout-2026-04-13T10-00-00-{session_uuid}.jsonl");
        let path = sessions_dir.join(filename);
        let meta = serde_json::json!({
            "type": "session_meta",
            "payload": {
                "id": session_uuid,
                "timestamp": "2026-04-13T10:00:00Z",
                "cwd": "/tmp/foo",
                "model_provider": "openai"
            }
        });
        let usage1 = serde_json::json!({
            "type": "event_msg",
            "timestamp": "2026-04-13T10:00:01Z",
            "payload": {
                "type": "token_count",
                "info": {
                    "total_token_usage": {
                        "input_tokens": 10,
                        "cached_input_tokens": 2,
                        "output_tokens": 3,
                        "reasoning_output_tokens": 1
                    },
                    "last_token_usage": {
                        "input_tokens": 10,
                        "cached_input_tokens": 2,
                        "output_tokens": 3,
                        "reasoning_output_tokens": 1
                    }
                }
            }
        });
        let turn_context = serde_json::json!({
            "type": "turn_context",
            "payload": {"model": "gpt-5-codex"}
        });
        let usage2 = serde_json::json!({
            "type": "event_msg",
            "timestamp": "2026-04-13T10:00:02Z",
            "payload": {
                "type": "token_count",
                "info": {
                    "total_token_usage": {
                        "input_tokens": 15,
                        "cached_input_tokens": 3,
                        "output_tokens": 5,
                        "reasoning_output_tokens": 1
                    },
                    "last_token_usage": {
                        "input_tokens": 5,
                        "cached_input_tokens": 1,
                        "output_tokens": 2,
                        "reasoning_output_tokens": 0
                    }
                }
            }
        });
        let msg = serde_json::json!({
            "type": "event_msg",
            "timestamp": "2026-04-13T10:00:30Z",
            "payload": {
                "type": "user_message",
                "message": "hello"
            }
        });
        let mut f = fs::File::create(&path).unwrap();
        writeln!(f, "{meta}").unwrap();
        writeln!(f, "{usage1}").unwrap();
        writeln!(f, "{turn_context}").unwrap();
        writeln!(f, "{usage2}").unwrap();
        writeln!(f, "{msg}").unwrap();
        path
    }

    #[test]
    fn zstd_archives_do_not_enter_plaintext_invocation_probe() {
        let root = tempfile::tempdir().unwrap();
        let archives = root.path().join("archived_sessions");
        fs::create_dir_all(&archives).unwrap();
        let path = archives.join("rollout-019a4c01-e8f4-7270-bdab-7f19273b2381.jsonl.zst");
        let fixture = include_bytes!("../../tests/fixtures/codex-archive.jsonl");
        fs::write(path, zstd::stream::encode_all(&fixture[..], 0).unwrap()).unwrap();
        let result =
            probe_invocation_nonce_in(root.path(), "nonce", InvocationProbeBudget::default());
        assert!(result.complete);
        assert!(result.source_ids.is_empty());
        assert_eq!(result.files_read, 0);
    }

    #[test]
    fn zstd_rollouts_match_plain_usage_and_messages() {
        let root = tempfile::tempdir().unwrap();
        let plain = root.path().join("rollout-019a4c01-e8f4-7270-bdab-7f19273b2381.jsonl");
        let archive = plain.with_extension("jsonl.zst");
        let fixture = include_bytes!("../../tests/fixtures/codex-archive.jsonl");
        fs::write(&plain, fixture).unwrap();
        let split = fixture.len() / 2;
        let compressed: Vec<_> = [&fixture[..split], &fixture[split..]]
            .into_iter()
            .flat_map(|bytes| zstd::stream::encode_all(bytes, 0).unwrap())
            .collect();
        fs::write(&archive, compressed).unwrap();

        for dialect in [RolloutDialect::Codex, RolloutDialect::Trae] {
            for include_events in [false, true] {
                let plain = parse_rollout(&plain, include_events, dialect).unwrap().unwrap();
                let archive = parse_rollout(&archive, include_events, dialect).unwrap().unwrap();
                let usage = |raw: &RawSession| {
                    raw.usage_events
                        .iter()
                        .map(|event| {
                            (
                                event.event_key.clone(),
                                event.event_seq,
                                event.timestamp,
                                event.model.clone(),
                                event.provider.clone(),
                                event.input_tokens,
                                event.output_tokens,
                                event.cache_read_tokens,
                                event.cache_write_tokens,
                                event.reasoning_tokens,
                            )
                        })
                        .collect::<Vec<_>>()
                };
                assert_eq!(usage(&archive), usage(&plain));
                assert_eq!(archive.usage_events.len(), 2);
                let totals = archive.usage_events.iter().fold([0; 5], |mut totals, event| {
                    for (total, value) in totals.iter_mut().zip([
                        event.input_tokens,
                        event.output_tokens,
                        event.cache_read_tokens,
                        event.cache_write_tokens,
                        event.reasoning_tokens,
                    ]) {
                        *total += value;
                    }
                    totals
                });
                assert_eq!(totals, [12, 4, 3, 0, 1]);
                let messages = |raw: &RawSession| {
                    raw.messages
                        .iter()
                        .map(|message| {
                            (
                                message.role.as_str().to_string(),
                                message.content.clone(),
                                message.timestamp,
                            )
                        })
                        .collect::<Vec<_>>()
                };
                assert_eq!(messages(&archive), messages(&plain));
                assert_eq!(archive.messages.len(), 2);
                assert_eq!(archive.source_id, plain.source_id);
                assert_eq!(plain.thread_role, Some(ThreadRole::Subagent));
                assert_eq!(archive.thread_role, plain.thread_role);
                assert_eq!(archive.parent_links, plain.parent_links);
                assert_eq!(archive.custom_title, plain.custom_title);
                assert_eq!(archive.custom_title.as_deref(), Some("archive-worker"));
            }
        }
    }

    #[test]
    fn zstd_discovery_deduplicates_sessions_and_archives() {
        let root = tempfile::tempdir().unwrap();
        let sessions = root.path().join("sessions");
        let archives = root.path().join("archived_sessions");
        fs::create_dir_all(&sessions).unwrap();
        fs::create_dir_all(&archives).unwrap();
        let id = "019a4c01-e8f4-7270-bdab-7f19273b2381";
        let other = "019a4c01-e8f4-7270-bdab-7f19273b2382";
        let fixture = include_bytes!("../../tests/fixtures/codex-archive.jsonl");
        let plain = sessions.join(format!("rollout-{id}.jsonl"));
        let archive = archives.join(format!("rollout-{id}.jsonl.zst"));
        fs::write(&plain, fixture).unwrap();
        fs::write(&archive, zstd::stream::encode_all(&fixture[..], 0).unwrap()).unwrap();
        fs::write(archives.join(format!("rollout-{id}.json")), fixture).unwrap();
        let second = sessions.join(format!("rollout-{other}.jsonl.zst"));
        fs::copy(&archive, &second).unwrap();
        let newer = archives.join(format!("rollout-newer-{other}.jsonl.zst"));
        fs::copy(&archive, &newer).unwrap();
        crate::adapters::test_support::set_modified(&second, std::time::UNIX_EPOCH);

        let entries = collect_codex_entries(&[&sessions, &archives]);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].session_id, id);
        assert_eq!(entries[0].stat_target, plain);
        assert_eq!(entries[1].session_id, other);
        assert_eq!(entries[1].stat_target, newer);
        for dialect in [RolloutDialect::Codex, RolloutDialect::Trae] {
            let scanned = scan_rollouts(root.path(), dialect);
            assert_eq!(scanned.len(), 2);
            assert_eq!(scanned[0].source_id, id);
            assert_eq!(scanned[1].source_id, other);
            let store = setup_store();
            let result = scan_rollouts_for_sync(
                root.path(),
                dialect,
                &AdapterSyncContext::from_store_for_test(&store, dialect.source()).unwrap(),
                None,
                false,
            )
            .unwrap();
            assert_eq!(result.stats.candidates, 2);
            assert_eq!(result.sessions.len(), 2);
        }
    }

    #[test]
    fn zstd_corrupt_archives_drop_partial_sessions_without_aborting_scan() {
        let root = tempfile::tempdir().unwrap();
        let sessions = root.path().join("sessions");
        let archives = root.path().join("archived_sessions");
        fs::create_dir_all(&archives).unwrap();
        let fixture = include_bytes!("../../tests/fixtures/codex-archive.jsonl");
        let mut partial = zstd::stream::encode_all(&fixture[..], 0).unwrap();
        let mut truncated = partial.clone();
        truncated.truncate(truncated.len() / 2);
        partial.extend(&truncated);
        for (id, data) in [
            ("019a4c01-e8f4-7270-bdab-7f19273b2382", b"invalid zstd".to_vec()),
            ("019a4c01-e8f4-7270-bdab-7f19273b2383", truncated),
            ("019a4c01-e8f4-7270-bdab-7f19273b2384", partial),
        ] {
            let path = archives.join(format!("rollout-{id}.jsonl.zst"));
            fs::write(&path, data).unwrap();
            assert!(parse_rollout(&path, true, RolloutDialect::Codex).is_err());
        }
        write_codex_rollout(&sessions, "019a4c01-e8f4-7270-bdab-7f19273b2381", "valid");
        for dialect in [RolloutDialect::Codex, RolloutDialect::Trae] {
            let scanned = scan_rollouts(root.path(), dialect);
            assert_eq!(scanned.len(), 1);
            assert_eq!(scanned[0].messages[0].content, "valid");
        }
    }

    #[test]
    fn extract_session_id_from_filename_rejects_non_uuid_tail() {
        assert_eq!(extract_session_id_from_filename("short"), None);
        assert_eq!(extract_session_id_from_filename("rollout-no-uuid-at-end"), None);
        let non_hex_tail = "rollout-xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx";
        assert_eq!(extract_session_id_from_filename(non_hex_tail), None);
        let no_separator = "rolloutX019a4c01-e8f4-7270-bdab-7f19273b237e";
        assert_eq!(extract_session_id_from_filename(no_separator), None);
        let bad_dash_layout = "rollout-019a4c01Xe8f4-7270-bdab-7f19273b237e";
        assert_eq!(extract_session_id_from_filename(bad_dash_layout), None);
    }

    #[test]
    fn parse_codex_session_extracts_derived_usage_events() {
        let root = temp_codex_root("usage");
        let sessions_dir = root.join("sessions");
        let uuid = "019a4c01-e8f4-7270-bdab-7f19273b237e";
        let path = write_codex_usage_rollout(&sessions_dir, uuid);

        let raw = parse_codex_session(&path).unwrap().unwrap();

        assert_eq!(raw.usage_events.len(), 2);
        assert_eq!(raw.usage_events[0].model, "gpt-5-codex");
        assert_eq!(raw.usage_events[0].provider, "openai");
        assert_eq!(raw.usage_events[0].input_tokens, 8);
        assert_eq!(raw.usage_events[0].cache_read_tokens, 2);
        assert_eq!(raw.usage_events[0].output_tokens, 2);
        assert_eq!(raw.usage_events[0].reasoning_tokens, 1);
        assert_eq!(raw.usage_events[0].token_source, crate::types::TokenSource::Derived);

        assert_eq!(raw.usage_events[1].input_tokens, 4);
        assert_eq!(raw.usage_events[1].cache_read_tokens, 1);
        assert_eq!(raw.usage_events[1].output_tokens, 2);
        assert_eq!(raw.usage_events[1].reasoning_tokens, 0);

        drop(fs::remove_dir_all(&root));
    }

    #[test]
    fn parse_codex_session_skips_forked_child_inherited_usage_prefix() {
        let root = temp_codex_root("forked-child");
        let sessions_dir = root.join("sessions");
        fs::create_dir_all(&sessions_dir).unwrap();
        let uuid = "019a4c01-e8f4-7270-bdab-7f19273b2381";
        let path = sessions_dir.join(format!("rollout-2026-05-05T21-51-57-{uuid}.jsonl"));
        let mut f = fs::File::create(&path).unwrap();
        for line in [
            r#"{"timestamp":"2026-05-05T21:51:57.991Z","type":"session_meta","payload":{"id":"child-session","forked_from_id":"parent-session","source":{"subagent":{"thread_spawn":{"parent_thread_id":"parent-session","depth":1}}},"model_provider":"openai","agent_nickname":"worker","cwd":"/repo-child"}}"#,
            r#"{"timestamp":"2026-05-05T21:51:57.992Z","type":"session_meta","payload":{"id":"parent-session","source":"interactive","model_provider":"azure","agent_nickname":"parent","cwd":"/repo-parent"}}"#,
            r#"{"timestamp":"2026-05-05T21:51:57.994Z","type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":116000,"cached_input_tokens":114000,"output_tokens":1000,"total_tokens":117000},"last_token_usage":{"input_tokens":73000,"cached_input_tokens":72000,"output_tokens":500,"total_tokens":73500}}}}"#,
            r#"{"timestamp":"2026-05-05T21:51:58.947Z","type":"turn_context","payload":{"model":"gpt-5.5","cwd":"/repo-child"}}"#,
            r#"{"timestamp":"2026-05-05T21:51:58.948Z","type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":116000,"cached_input_tokens":114000,"output_tokens":1000,"total_tokens":117000},"last_token_usage":{"input_tokens":73000,"cached_input_tokens":72000,"output_tokens":500,"total_tokens":73500}}}}"#,
            r#"{"timestamp":"2026-05-05T21:51:59.253Z","type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":117500,"cached_input_tokens":115000,"output_tokens":1200,"reasoning_output_tokens":50,"total_tokens":118700},"last_token_usage":{"input_tokens":1500,"cached_input_tokens":1000,"output_tokens":200,"reasoning_output_tokens":50,"total_tokens":1700}}}}"#,
        ] {
            writeln!(f, "{line}").unwrap();
        }

        let raw = parse_codex_session(&path).unwrap().unwrap();

        assert_eq!(raw.directory.as_deref(), Some("/repo-child"));
        assert_eq!(raw.usage_events.len(), 1);
        assert_eq!(raw.usage_events[0].model, "gpt-5.5");
        assert_eq!(raw.usage_events[0].provider, "openai");
        assert_eq!(raw.usage_events[0].input_tokens, 500);
        assert_eq!(raw.usage_events[0].cache_read_tokens, 1000);
        assert_eq!(raw.usage_events[0].output_tokens, 150);
        assert_eq!(raw.usage_events[0].reasoning_tokens, 50);

        assert_eq!(raw.thread_role, Some(ThreadRole::Subagent));
        assert_eq!(
            raw.parent_links,
            vec![
                ParentLink {
                    relation: ParentRelation::Spawn,
                    source: "codex".to_string(),
                    source_id: "parent-session".to_string(),
                    parent_action_id: None
                },
                ParentLink {
                    relation: ParentRelation::Fork,
                    source: "codex".to_string(),
                    source_id: "parent-session".to_string(),
                    parent_action_id: None
                },
            ]
        );
        assert_eq!(raw.metadata_parser_version, Some(METADATA_PARSER_VERSION));

        drop(fs::remove_dir_all(&root));
    }

    fn write_codex_topology_rollout(sessions_dir: &Path, uuid: &str, payload: &Value) -> PathBuf {
        fs::create_dir_all(sessions_dir).unwrap();
        let path = sessions_dir.join(format!("rollout-2026-04-13T10-00-00-{uuid}.jsonl"));
        let meta = serde_json::json!({ "type": "session_meta", "payload": payload });
        // A turn_context clears the forked-child inheritance guard so the message
        // that follows is retained, matching real forked rollouts.
        let turn_context = serde_json::json!({
            "type": "turn_context",
            "timestamp": "2026-04-13T10:00:29Z",
            "payload": { "model": "gpt-5.5", "cwd": "/repo" }
        });
        let msg = serde_json::json!({
            "type": "event_msg",
            "timestamp": "2026-04-13T10:00:30Z",
            "payload": { "type": "user_message", "message": "hi" }
        });
        let mut f = fs::File::create(&path).unwrap();
        writeln!(f, "{meta}").unwrap();
        writeln!(f, "{turn_context}").unwrap();
        writeln!(f, "{msg}").unwrap();
        path
    }

    #[test]
    fn parse_codex_session_keeps_user_fork_primary_with_fork_link() {
        let root = temp_codex_root("fork-primary");
        let uuid = "019a4c01-e8f4-7270-bdab-7f19273b2402";
        let path = write_codex_topology_rollout(
            &root.join("sessions"),
            uuid,
            &serde_json::json!({
                "id": uuid,
                "thread_source": "user",
                "forked_from_id": "parent-abc",
                "cwd": "/repo"
            }),
        );

        let raw = parse_codex_session(&path).unwrap().unwrap();

        assert_eq!(raw.thread_role, Some(ThreadRole::Primary));
        assert_eq!(
            raw.parent_links,
            vec![ParentLink {
                relation: ParentRelation::Fork,
                source: "codex".to_string(),
                source_id: "parent-abc".to_string(),
                parent_action_id: None
            }]
        );

        drop(fs::remove_dir_all(&root));
    }

    #[test]
    fn parse_codex_session_keeps_legacy_subagent_without_parent() {
        let root = temp_codex_root("legacy-subagent");
        let uuid = "019a4c01-e8f4-7270-bdab-7f19273b2403";
        let path = write_codex_topology_rollout(
            &root.join("sessions"),
            uuid,
            &serde_json::json!({ "id": uuid, "thread_source": "subagent", "cwd": "/repo" }),
        );

        let raw = parse_codex_session(&path).unwrap().unwrap();

        assert_eq!(raw.thread_role, Some(ThreadRole::Subagent));
        assert!(raw.parent_links.is_empty());

        drop(fs::remove_dir_all(&root));
    }

    #[test]
    fn parse_codex_session_extracts_subagent_title_from_path_and_nickname() {
        let root = temp_codex_root("subagent-title");
        let sessions_dir = root.join("sessions");

        let both_uuid = "019a4c01-e8f4-7270-bdab-7f19273b2404";
        let both_path = write_codex_topology_rollout(
            &sessions_dir,
            both_uuid,
            &serde_json::json!({
                "id": both_uuid,
                "agent_path": "/root/snp1263_final_review",
                "agent_nickname": "Chandrasekhar",
                "source": {
                    "subagent": {
                        "thread_spawn": {
                            "parent_thread_id": "parent-1"
                        }
                    }
                },
                "cwd": "/repo"
            }),
        );
        let both = parse_codex_session(&both_path).unwrap().unwrap();
        assert_eq!(both.thread_role, Some(ThreadRole::Subagent));
        assert_eq!(both.custom_title.as_deref(), Some("snp1263_final_review (Chandrasekhar)"));
        assert!(both.refresh_session_on_metadata_backfill);
        assert_eq!(both.metadata_parser_version, Some(METADATA_PARSER_VERSION));

        let nested_uuid = "019a4c01-e8f4-7270-bdab-7f19273b2405";
        let nested_path = write_codex_topology_rollout(
            &sessions_dir,
            nested_uuid,
            &serde_json::json!({
                "id": nested_uuid,
                "source": {
                    "subagent": {
                        "thread_spawn": {
                            "parent_thread_id": "parent-1",
                            "agent_path": "/workers/explorer",
                            "agent_nickname": "Feynman"
                        }
                    }
                },
                "cwd": "/repo"
            }),
        );
        let nested = parse_codex_session(&nested_path).unwrap().unwrap();
        assert_eq!(nested.custom_title.as_deref(), Some("workers/explorer (Feynman)"));
        assert!(nested.refresh_session_on_metadata_backfill);

        let path_only_uuid = "019a4c01-e8f4-7270-bdab-7f19273b2406";
        let path_only = parse_codex_session(&write_codex_topology_rollout(
            &sessions_dir,
            path_only_uuid,
            &serde_json::json!({
                "id": path_only_uuid,
                "thread_source": "subagent",
                "agent_path": "/root/verifier",
                "cwd": "/repo"
            }),
        ))
        .unwrap()
        .unwrap();
        assert_eq!(path_only.custom_title.as_deref(), Some("verifier"));
        assert!(path_only.refresh_session_on_metadata_backfill);

        let nick_only_uuid = "019a4c01-e8f4-7270-bdab-7f19273b2407";
        let nick_only = parse_codex_session(&write_codex_topology_rollout(
            &sessions_dir,
            nick_only_uuid,
            &serde_json::json!({
                "id": nick_only_uuid,
                "thread_source": "subagent",
                "agent_nickname": "Curie",
                "cwd": "/repo"
            }),
        ))
        .unwrap()
        .unwrap();
        assert_eq!(nick_only.custom_title.as_deref(), Some("Curie"));
        assert!(nick_only.refresh_session_on_metadata_backfill);

        let primary_uuid = "019a4c01-e8f4-7270-bdab-7f19273b2408";
        let primary = parse_codex_session(&write_codex_topology_rollout(
            &sessions_dir,
            primary_uuid,
            &serde_json::json!({
                "id": primary_uuid,
                "thread_source": "user",
                "agent_path": "/root/ignored",
                "agent_nickname": "Ignored",
                "cwd": "/repo"
            }),
        ))
        .unwrap()
        .unwrap();
        assert_eq!(primary.thread_role, Some(ThreadRole::Primary));
        assert_eq!(primary.custom_title, None);
        assert!(!primary.refresh_session_on_metadata_backfill);

        let null_top_uuid = "019a4c01-e8f4-7270-bdab-7f19273b2409";
        let null_top_path = write_codex_topology_rollout(
            &sessions_dir,
            null_top_uuid,
            &serde_json::json!({
                "id": null_top_uuid,
                "agent_path": null,
                "agent_nickname": "  ",
                "source": {
                    "subagent": {
                        "thread_spawn": {
                            "parent_thread_id": "parent-1",
                            "agent_path": "/root/fallback_worker",
                            "agent_nickname": "Noether"
                        }
                    }
                },
                "cwd": "/repo"
            }),
        );
        let null_top = parse_codex_session(&null_top_path).unwrap().unwrap();
        assert_eq!(null_top.custom_title.as_deref(), Some("fallback_worker (Noether)"));
        assert!(null_top.refresh_session_on_metadata_backfill);

        let backfill_root = temp_codex_root("subagent-backfill");
        let backfill_path = write_codex_topology_rollout(
            &backfill_root.join("sessions"),
            null_top_uuid,
            &serde_json::json!({
                "id": null_top_uuid,
                "agent_path": null,
                "agent_nickname": "  ",
                "source": {
                    "subagent": {
                        "thread_spawn": {
                            "parent_thread_id": "parent-1",
                            "agent_path": "/root/fallback_worker",
                            "agent_nickname": "Noether"
                        }
                    }
                },
                "cwd": "/repo"
            }),
        );
        let store = crate::adapters::test_support::store();
        let mtime = file_scan::stat_mtime_ms(&backfill_path).unwrap();
        store
            .insert_session(&crate::types::Session {
                source: "codex".to_string(),
                source_id: null_top_uuid.to_string(),
                title: "old fallback title".to_string(),
                updated_at: Some(mtime),
                message_count: 1,
                ..crate::types::test_support::session("codex-subagent-backfill")
            })
            .unwrap();
        crate::adapters::test_support::seed_empty_usage_state(
            &store,
            "codex",
            null_top_uuid,
            USAGE_PARSER_VERSION,
            Some(mtime),
        );
        crate::adapters::test_support::seed_empty_event_state(
            &store,
            "codex",
            null_top_uuid,
            EVENT_PARSER_VERSION,
            Some(mtime),
        );
        crate::adapters::test_support::seed_empty_metadata_state(
            &store,
            "codex",
            null_top_uuid,
            METADATA_PARSER_VERSION - 1,
        );
        let backfill = scan_rollouts_for_sync(
            &backfill_root,
            RolloutDialect::Codex,
            &AdapterSyncContext::from_store_for_test(&store, "codex").unwrap(),
            None,
            true,
        )
        .unwrap();
        assert_eq!(backfill.sessions.len(), 1);
        assert_eq!(backfill.sessions[0].source_id, null_top_uuid);
        assert_eq!(backfill.sessions[0].custom_title.as_deref(), Some("fallback_worker (Noether)"));
        assert!(backfill.sessions[0].refresh_session_on_metadata_backfill);

        drop(fs::remove_dir_all(&backfill_root));
        drop(fs::remove_dir_all(&root));
    }

    #[test]
    fn parse_codex_session_keeps_model_less_usage_unknown_after_plain_event() {
        let root = temp_codex_root("unknown-model");
        let sessions_dir = root.join("sessions");
        fs::create_dir_all(&sessions_dir).unwrap();
        let uuid = "019a4c01-e8f4-7270-bdab-7f19273b2382";
        let path = sessions_dir.join(format!("rollout-2026-04-13T10-00-00-{uuid}.jsonl"));
        let mut f = fs::File::create(&path).unwrap();
        for line in [
            r#"{"timestamp":"2026-04-13T10:00:01Z","type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":10,"cached_input_tokens":2,"output_tokens":3,"reasoning_output_tokens":1},"last_token_usage":{"input_tokens":10,"cached_input_tokens":2,"output_tokens":3,"reasoning_output_tokens":1}}}}"#,
            r#"{"timestamp":"2026-04-13T10:00:02Z","type":"event_msg","payload":{"type":"user_message","message":"plain event fixes prior model as unknown"}}"#,
            r#"{"timestamp":"2026-04-13T10:00:03Z","type":"turn_context","payload":{"model":"gpt-5-codex"}}"#,
            r#"{"timestamp":"2026-04-13T10:00:04Z","type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":15,"cached_input_tokens":3,"output_tokens":5,"reasoning_output_tokens":1},"last_token_usage":{"input_tokens":5,"cached_input_tokens":1,"output_tokens":2,"reasoning_output_tokens":0}}}}"#,
        ] {
            writeln!(f, "{line}").unwrap();
        }

        let raw = parse_codex_session(&path).unwrap().unwrap();

        assert_eq!(raw.usage_events.len(), 2);
        assert_eq!(raw.usage_events[0].model, "unknown");
        assert_eq!(raw.usage_events[1].model, "gpt-5-codex");

        drop(fs::remove_dir_all(&root));
    }

    #[test]
    fn scan_for_sync_reparses_unchanged_session_with_stale_event_parser() {
        let root = temp_codex_root("event-parser-backfill");
        let sessions_dir = root.join("sessions");
        let uuid = "019a4c01-e8f4-7270-bdab-7f19273b237d";
        let path = write_codex_rollout(&sessions_dir, uuid, "hello");
        let mtime = file_scan::stat_mtime_ms(&path).unwrap();

        let store = setup_store();
        store.insert_session(&existing_session("codex", uuid, mtime, 1)).unwrap();
        seed_empty_usage_state(&store, "codex", uuid, USAGE_PARSER_VERSION, Some(mtime));
        seed_empty_event_state(&store, "codex", uuid, EVENT_PARSER_VERSION - 1, Some(mtime));
        seed_empty_metadata_state(&store, "codex", uuid, METADATA_PARSER_VERSION);

        let result = scan_for_sync_impl(
            &root,
            &AdapterSyncContext::from_store_for_test(&store, "codex").unwrap(),
            None,
            true,
        )
        .unwrap();

        assert_eq!(result.sessions.len(), 1);
        assert_eq!(result.stats.skipped_sessions, 0);
        assert_eq!(result.sessions[0].event_parser_version, Some(EVENT_PARSER_VERSION));
        assert_eq!(result.sessions[0].messages.len(), 1);
        assert_eq!(result.sessions[0].messages[0].content, "hello");
        assert!(result.sessions[0].usage_events.is_empty());

        drop(fs::remove_dir_all(&root));
    }

    #[test]
    fn usage_only_scan_skips_event_only_session() {
        let root = temp_codex_root("usage-only-event-only");
        let sessions_dir = root.join("sessions");
        let uuid = "019a4c01-e8f4-7270-bdab-7f19273b2381";
        write_codex_event_only_rollout(&sessions_dir, uuid);
        let store = setup_store();

        let usage_result = scan_for_sync_impl(
            &root,
            &AdapterSyncContext::from_store_for_test(&store, "codex").unwrap(),
            None,
            false,
        )
        .unwrap();
        assert!(usage_result.sessions.is_empty());

        let full_result = scan_for_sync_impl(
            &root,
            &AdapterSyncContext::from_store_for_test(&store, "codex").unwrap(),
            None,
            true,
        )
        .unwrap();
        assert_eq!(full_result.sessions.len(), 1);
        assert!(full_result.sessions[0].messages.is_empty());
        assert!(full_result.sessions[0].usage_events.is_empty());
        assert!(full_result.sessions[0].events.iter().any(|event| event.kind == "search"));

        drop(fs::remove_dir_all(&root));
    }

    #[test]
    fn scan_for_sync_keeps_going_when_one_file_is_unreadable() {
        use std::io::Write as _;

        let root = temp_codex_root("unreadable");
        let sessions_dir = root.join("sessions");
        fs::create_dir_all(&sessions_dir).unwrap();

        let good_uuid = "019a4c01-e8f4-7270-bdab-7f19273b237e";
        write_codex_rollout(&sessions_dir, good_uuid, "still here");

        let bad_uuid = "019a4c02-e8f4-7270-bdab-7f19273b237e";
        let bad_path = sessions_dir.join(format!("rollout-2026-04-13T10-00-00-{bad_uuid}.jsonl"));
        let mut f = fs::File::create(&bad_path).unwrap();
        f.write_all(&[0xFF, 0xFE, 0xFD, 0xFC]).unwrap();

        let store = setup_store();

        let result = scan_for_sync_impl(
            &root,
            &AdapterSyncContext::from_store_for_test(&store, "codex").unwrap(),
            None,
            true,
        )
        .unwrap();
        assert_eq!(result.sessions.len(), 1);
        assert_eq!(result.sessions[0].source_id, good_uuid);

        drop(fs::remove_dir_all(&root));
    }

    #[test]
    fn invocation_probe_accepts_only_discovery_tool_input_and_deduplicates_a_session() {
        let root = temp_codex_root("invocation-probe");
        let sessions_dir = root.join("sessions");
        let uuid = "019c9c4f-a462-7cc1-99a5-4ab521648c91";
        let path = write_codex_rollout(&sessions_dir, uuid, "normal nonce-codex reference");
        let call = serde_json::json!({
            "type": "response_item",
            "payload": {
                "type": "function_call",
                "name": "mcp__recall__search_sessions",
                "arguments": serde_json::json!({
                    "query": "history",
                    "invocation_nonce": "nonce-codex"
                }).to_string()
            }
        });
        let mut file = fs::OpenOptions::new().append(true).open(path).unwrap();
        writeln!(file, "{call}").unwrap();
        writeln!(file, "{call}").unwrap();
        writeln!(
            file,
            "{}",
            serde_json::json!({
                "type": "event_msg",
                "payload": {
                    "type": "item_completed",
                    "item": {
                        "type": "McpToolCall",
                        "server": "recall",
                        "tool": "search_sessions",
                        "arguments": {
                            "query": "history",
                            "invocation_nonce": "nonce-codex"
                        }
                    }
                }
            })
        )
        .unwrap();

        let result =
            probe_invocation_nonce_in(&root, "nonce-codex", InvocationProbeBudget::default());
        assert!(result.complete);
        assert_eq!(result.source_ids, vec![uuid.to_string()]);

        let normal = probe_invocation_nonce_in(
            &root,
            "normal nonce-codex reference",
            InvocationProbeBudget::default(),
        );
        assert!(normal.complete);
        assert!(normal.source_ids.is_empty());

        drop(fs::remove_dir_all(&root));
    }

    #[test]
    fn invocation_probe_rejects_cross_session_nonce_reuse() {
        let root = temp_codex_root("invocation-probe-multiple");
        let sessions_dir = root.join("sessions");
        for uuid in ["019c9c4f-a462-7cc1-99a5-4ab521648c91", "019c9c4f-a462-7cc1-99a5-4ab521648c92"]
        {
            let path = write_codex_rollout(&sessions_dir, uuid, "ordinary");
            let call = serde_json::json!({
                "type": "response_item",
                "payload": {
                    "type": "custom_tool_call",
                    "name": "mcp__recall__list_recent_sessions",
                    "input": {"invocation_nonce": "nonce-shared"}
                }
            });
            let mut file = fs::OpenOptions::new().append(true).open(path).unwrap();
            writeln!(file, "{call}").unwrap();
        }

        let result =
            probe_invocation_nonce_in(&root, "nonce-shared", InvocationProbeBudget::default());
        assert!(result.complete);
        assert_eq!(result.source_ids.len(), 2);

        drop(fs::remove_dir_all(&root));
    }

    #[test]
    fn invocation_probe_accepts_codex_tool_wrapper_before_completion_event() {
        let root = temp_codex_root("invocation-probe-wrapper");
        let sessions_dir = root.join("sessions");
        let uuid = "019c9c4f-a462-7cc1-99a5-4ab521648c91";
        let path = write_codex_rollout(&sessions_dir, uuid, "ordinary");
        let call = serde_json::json!({
            "type": "response_item",
            "payload": {
                "type": "custom_tool_call",
                "name": "exec",
                "input": "const r = await tools.mcp__recall__search_sessions({\n  query: \"history\",\n  invocation_nonce: \"nonce-wrapper\"\n});\ntext(r);"
            }
        });
        let mut file = fs::OpenOptions::new().append(true).open(path).unwrap();
        writeln!(file, "{call}").unwrap();

        let result =
            probe_invocation_nonce_in(&root, "nonce-wrapper", InvocationProbeBudget::default());
        assert!(result.complete);
        assert_eq!(result.source_ids, vec![uuid.to_string()]);
        assert!(!codex_tool_wrapper_matches(
            "const r = await tools.exec_command({cmd: `tools.mcp__recall__search_sessions({invocation_nonce: \\\"nonce-wrapper\\\"})`});",
            "nonce-wrapper"
        ));
        assert!(!codex_tool_wrapper_matches(
            "const r = await tools.mcp__recall__search_sessions({query: \"history\"}); text(\"nonce-wrapper\");",
            "nonce-wrapper"
        ));

        drop(fs::remove_dir_all(&root));
    }

    #[test]
    fn zero_bucket_last_usage_skips_emission_and_anchors_previous_totals() {
        let root = tempfile::tempdir().unwrap();
        let path = root
            .path()
            .join("rollout-2026-04-13T10-00-00-019a4c01-e8f4-7270-bdab-7f19273b2310.jsonl");
        let lines = [
            serde_json::json!({
                "type": "session_meta",
                "payload": {
                    "id": "019a4c01-e8f4-7270-bdab-7f19273b2310",
                    "timestamp": "2026-04-13T10:00:00Z",
                    "cwd": "/tmp/zero-last"
                }
            }),
            serde_json::json!({
                "type": "turn_context",
                "payload": {"model": "gpt-5.4"}
            }),
            serde_json::json!({
                "type": "event_msg",
                "timestamp": "2026-04-13T10:00:01Z",
                "payload": {
                    "type": "token_count",
                    "info": {
                        "total_token_usage": {
                            "input_tokens": 1000,
                            "cached_input_tokens": 500,
                            "output_tokens": 50,
                            "reasoning_output_tokens": 5
                        },
                        "last_token_usage": {
                            "input_tokens": 0,
                            "cached_input_tokens": 0,
                            "output_tokens": 0,
                            "reasoning_output_tokens": 0
                        }
                    }
                }
            }),
            serde_json::json!({
                "type": "event_msg",
                "timestamp": "2026-04-13T10:00:02Z",
                "payload": {
                    "type": "token_count",
                    "info": {
                        "total_token_usage": {
                            "input_tokens": 1020,
                            "cached_input_tokens": 510,
                            "output_tokens": 60,
                            "reasoning_output_tokens": 7
                        }
                    }
                }
            }),
        ];
        let mut f = fs::File::create(&path).unwrap();
        for line in &lines {
            writeln!(f, "{line}").unwrap();
        }

        let raw = parse_rollout(&path, false, RolloutDialect::Codex).unwrap().unwrap();
        assert_eq!(raw.usage_events.len(), 1);
        assert_eq!(raw.usage_events[0].input_tokens, 10);
        assert_eq!(raw.usage_events[0].cache_read_tokens, 10);
        assert_eq!(raw.usage_events[0].output_tokens, 8);
        assert_eq!(raw.usage_events[0].reasoning_tokens, 2);
        assert_eq!(CodexAdapter.usage_parser_version(), Some(USAGE_PARSER_VERSION));
        assert_eq!(crate::adapters::trae_cli::TraeCliAdapter.usage_parser_version(), Some(6));
    }

    #[test]
    fn forked_child_uuid7_turn_id_gate_excludes_copied_parent_usage() {
        let root = tempfile::tempdir().unwrap();
        let parent_id = "019f6a0a-0000-7000-8000-000000000001";
        let parent_turn_id = "019f6a0a-1000-7000-8000-000000000003";
        let child_id = "01a0238a-0000-7000-8000-000000000002";
        let child_turn_id = "01a0238a-1000-7000-8000-000000000004";
        let path = root.path().join(format!("rollout-2026-04-13T10-00-00-{child_id}.jsonl"));
        let lines = [
            serde_json::json!({
                "type": "session_meta",
                "payload": {
                    "id": child_id,
                    "forked_from_id": parent_id,
                    "timestamp": "2026-04-13T10:00:00Z",
                    "cwd": "/tmp/fork"
                }
            }),
            serde_json::json!({
                "type": "session_meta",
                "payload": {
                    "id": parent_id,
                    "timestamp": "2026-04-12T10:00:00Z",
                    "cwd": "/tmp/fork"
                }
            }),
            serde_json::json!({
                "type": "turn_context",
                "payload": {
                    "turn_id": parent_turn_id,
                    "model": "gpt-5.4"
                }
            }),
            serde_json::json!({
                "type": "event_msg",
                "timestamp": "2026-04-12T10:00:05Z",
                "payload": {
                    "type": "token_count",
                    "info": {
                        "total_token_usage": {
                            "input_tokens": 100,
                            "cached_input_tokens": 20,
                            "output_tokens": 10,
                            "reasoning_output_tokens": 2
                        },
                        "last_token_usage": {
                            "input_tokens": 100,
                            "cached_input_tokens": 20,
                            "output_tokens": 10,
                            "reasoning_output_tokens": 2
                        }
                    }
                }
            }),
            serde_json::json!({
                "type": "turn_context",
                "payload": {
                    "turn_id": child_turn_id,
                    "model": "gpt-5.4"
                }
            }),
            serde_json::json!({
                "type": "event_msg",
                "timestamp": "2026-04-13T10:01:00Z",
                "payload": {
                    "type": "token_count",
                    "info": {
                        "total_token_usage": {
                            "input_tokens": 130,
                            "cached_input_tokens": 30,
                            "output_tokens": 15,
                            "reasoning_output_tokens": 3
                        },
                        "last_token_usage": {
                            "input_tokens": 30,
                            "cached_input_tokens": 10,
                            "output_tokens": 5,
                            "reasoning_output_tokens": 1
                        }
                    }
                }
            }),
        ];
        let mut f = fs::File::create(&path).unwrap();
        for line in &lines {
            writeln!(f, "{line}").unwrap();
        }

        let raw = parse_rollout(&path, false, RolloutDialect::Codex).unwrap().unwrap();
        assert_eq!(raw.excluded_codex_usage.len(), 1);
        assert_eq!(raw.excluded_codex_usage[0].total, [100, 20, 0, 10, 2]);
        assert_eq!(raw.usage_events.len(), 1);
        assert_eq!(raw.usage_events[0].input_tokens, 20);
        assert_eq!(raw.usage_events[0].cache_read_tokens, 10);
        assert_eq!(raw.usage_events[0].output_tokens, 4);
        assert_eq!(raw.usage_events[0].reasoning_tokens, 1);
    }

    #[test]
    fn segmented_rollout_groups_and_resets_previous_totals_per_segment() {
        let root = tempfile::tempdir().unwrap();
        let sessions_dir = root.path().join("sessions");
        fs::create_dir_all(&sessions_dir).unwrap();
        let session_uuid = "01a083e8-0000-7000-8000-000000000010";
        let seg_uuid = "01a083e9-0000-7000-8000-000000000011";
        let base_path =
            sessions_dir.join(format!("rollout-2026-04-13T10-00-00-{session_uuid}.jsonl"));
        let seg_path = sessions_dir
            .join(format!("rollout-2026-04-13T10-05-00-{session_uuid}_{seg_uuid}.jsonl"));

        let mut base = fs::File::create(&base_path).unwrap();
        writeln!(
            base,
            "{}",
            serde_json::json!({
                "type": "session_meta",
                "payload": {
                    "id": session_uuid,
                    "timestamp": "2026-04-13T10:00:00Z",
                    "cwd": "/tmp/segmented"
                }
            })
        )
        .unwrap();
        writeln!(
            base,
            "{}",
            serde_json::json!({"type": "turn_context", "payload": {"model": "gpt-5.4"}})
        )
        .unwrap();
        writeln!(
            base,
            "{}",
            serde_json::json!({
                "type": "event_msg",
                "timestamp": "2026-04-13T10:00:05Z",
                "payload": {
                    "type": "token_count",
                    "info": {
                        "total_token_usage": {
                            "input_tokens": 50,
                            "cached_input_tokens": 10,
                            "output_tokens": 10,
                            "reasoning_output_tokens": 2
                        },
                        "last_token_usage": {
                            "input_tokens": 50,
                            "cached_input_tokens": 10,
                            "output_tokens": 10,
                            "reasoning_output_tokens": 2
                        }
                    }
                }
            })
        )
        .unwrap();

        let (entries_before, groups_before) =
            collect_rollout_groups(&[&sessions_dir], RolloutDialect::Codex);
        assert_eq!(entries_before.len(), 1);
        let snap_before = rollout_group_snapshot(&groups_before[session_uuid], false).unwrap();

        let mut seg = fs::File::create(&seg_path).unwrap();
        writeln!(
            seg,
            "{}",
            serde_json::json!({
                "type": "session_meta",
                "payload": {
                    "id": session_uuid,
                    "timestamp": "2026-04-13T10:05:00Z",
                    "cwd": "/tmp/segmented"
                }
            })
        )
        .unwrap();
        writeln!(
            seg,
            "{}",
            serde_json::json!({"type": "turn_context", "payload": {"model": "gpt-5.4"}})
        )
        .unwrap();
        writeln!(
            seg,
            "{}",
            serde_json::json!({
                "type": "event_msg",
                "timestamp": "2026-04-13T10:05:05Z",
                "payload": {
                    "type": "token_count",
                    "info": {
                        "total_token_usage": {
                            "input_tokens": 12,
                            "cached_input_tokens": 2,
                            "output_tokens": 3,
                            "reasoning_output_tokens": 1
                        }
                    }
                }
            })
        )
        .unwrap();

        let (entries_after, groups_after) =
            collect_rollout_groups(&[&sessions_dir], RolloutDialect::Codex);
        assert_eq!(entries_after.len(), 1);
        let components = &groups_after[session_uuid];
        assert_eq!(components.len(), 2);
        let snap_after = rollout_group_snapshot(components, false).unwrap();
        assert_ne!(snap_before, snap_after);

        let raw =
            parse_rollout_components(components, false, RolloutDialect::Codex).unwrap().unwrap();
        assert_eq!(raw.usage_events.len(), 2);
        assert_eq!(raw.usage_events[0].input_tokens, 40);
        assert_eq!(raw.usage_events[1].input_tokens, 10);
        assert_eq!(raw.usage_events[1].cache_read_tokens, 2);
        assert_eq!(raw.usage_events[1].output_tokens, 2);
        assert_eq!(raw.usage_events[1].reasoning_tokens, 1);
        assert_ne!(raw.usage_events[0].event_key, raw.usage_events[1].event_key);
    }

    #[test]
    fn post_compaction_token_usage_record_emits_only_when_token_count_is_unchanged() {
        let root = tempfile::tempdir().unwrap();
        let path = root
            .path()
            .join("rollout-2026-04-13T10-00-00-01a21e37-0000-7000-8000-000000000020.jsonl");
        let lines = [
            serde_json::json!({
                "type": "session_meta",
                "payload": {
                    "id": "01a21e37-0000-7000-8000-000000000020",
                    "timestamp": "2026-04-13T10:00:00Z",
                    "cwd": "/tmp/compact"
                }
            }),
            serde_json::json!({
                "type": "turn_context",
                "payload": {"model": "gpt-5.4"}
            }),
            serde_json::json!({
                "type": "event_msg",
                "timestamp": "2026-04-13T10:00:01Z",
                "payload": {
                    "type": "token_count",
                    "info": {
                        "total_token_usage": {
                            "input_tokens": 10,
                            "cached_input_tokens": 0,
                            "output_tokens": 4,
                            "reasoning_output_tokens": 0
                        },
                        "last_token_usage": {
                            "input_tokens": 10,
                            "cached_input_tokens": 0,
                            "output_tokens": 4,
                            "reasoning_output_tokens": 0
                        }
                    }
                }
            }),
            serde_json::json!({
                "type": "token_usage_record",
                "timestamp": "2026-04-13T10:00:02Z",
                "payload": {
                    "usage": {
                        "input_tokens": 50,
                        "cached_input_tokens": 10,
                        "cache_write_input_tokens": 5,
                        "output_tokens": 12,
                        "reasoning_output_tokens": 2
                    }
                }
            }),
            serde_json::json!({
                "type": "compacted",
                "timestamp": "2026-04-13T10:00:03Z",
                "payload": {}
            }),
            serde_json::json!({
                "type": "turn_context",
                "payload": {"model": "gpt-5.4"}
            }),
            serde_json::json!({
                "type": "event_msg",
                "timestamp": "2026-04-13T10:00:04Z",
                "payload": {
                    "type": "token_count",
                    "info": {
                        "total_token_usage": {
                            "input_tokens": 10,
                            "cached_input_tokens": 0,
                            "output_tokens": 4,
                            "reasoning_output_tokens": 0
                        },
                        "last_token_usage": {
                            "input_tokens": 0,
                            "cached_input_tokens": 0,
                            "output_tokens": 0,
                            "reasoning_output_tokens": 0
                        }
                    }
                }
            }),
            serde_json::json!({
                "type": "token_usage_record",
                "timestamp": "2026-04-13T10:00:05Z",
                "payload": {
                    "usage": {
                        "input_tokens": 15,
                        "cached_input_tokens": 0,
                        "output_tokens": 3,
                        "reasoning_output_tokens": 0
                    }
                }
            }),
            serde_json::json!({
                "type": "compacted",
                "timestamp": "2026-04-13T10:00:06Z",
                "payload": {}
            }),
            serde_json::json!({
                "type": "event_msg",
                "timestamp": "2026-04-13T10:00:07Z",
                "payload": {
                    "type": "token_count",
                    "info": {
                        "total_token_usage": {
                            "input_tokens": 25,
                            "cached_input_tokens": 0,
                            "output_tokens": 7,
                            "reasoning_output_tokens": 0
                        },
                        "last_token_usage": {
                            "input_tokens": 15,
                            "cached_input_tokens": 0,
                            "output_tokens": 3,
                            "reasoning_output_tokens": 0
                        }
                    }
                }
            }),
        ];
        let mut f = fs::File::create(&path).unwrap();
        for line in &lines {
            writeln!(f, "{line}").unwrap();
        }

        let raw = parse_rollout(&path, false, RolloutDialect::Codex).unwrap().unwrap();
        assert_eq!(raw.usage_events.len(), 3);
        let recovered = &raw.usage_events[1];
        assert_eq!(recovered.token_source, crate::types::TokenSource::Observed);
        assert_eq!(recovered.input_tokens, 35);
        assert_eq!(recovered.cache_read_tokens, 10);
        assert_eq!(recovered.cache_write_tokens, 5);
        assert_eq!(recovered.output_tokens, 10);
        assert_eq!(recovered.reasoning_tokens, 2);
        assert_eq!(recovered.model, "gpt-5.4");
        assert_eq!(raw.usage_events[2].input_tokens, 15);
        assert_eq!(raw.usage_events[2].output_tokens, 3);
    }

    #[test]
    fn extracts_effort_across_turn_context_session_meta_and_pending_usage() {
        let root = temp_codex_root("effort");
        let sessions_dir = root.join("sessions");
        fs::create_dir_all(&sessions_dir).unwrap();
        let uuid = "019a4c01-e8f4-7270-bdab-7f19273b2399";
        let path = sessions_dir.join(format!("rollout-2026-04-13T10-00-00-{uuid}.jsonl"));
        let lines = [
            serde_json::json!({
                "type": "session_meta",
                "timestamp": "2026-04-13T10:00:00Z",
                "payload": {
                    "id": uuid,
                    "timestamp": "2026-04-13T10:00:00Z",
                    "cwd": "/tmp/foo"
                }
            }),
            serde_json::json!({
                "type": "event_msg",
                "timestamp": "2026-04-13T10:00:01Z",
                "payload": {
                    "type": "token_count",
                    "info": {
                        "total_token_usage": {
                            "input_tokens": 100,
                            "cached_input_tokens": 50,
                            "output_tokens": 10,
                            "reasoning_output_tokens": 2
                        }
                    }
                }
            }),
            serde_json::json!({
                "type": "turn_context",
                "timestamp": "2026-04-13T10:00:02Z",
                "payload": {
                    "cwd": "/tmp/foo",
                    "model": "gpt-5.4",
                    "effort": "high"
                }
            }),
            serde_json::json!({
                "type": "turn_context",
                "timestamp": "2026-04-13T10:00:03Z",
                "payload": {
                    "cwd": "/tmp/foo",
                    "model": "gpt-5.4",
                    "reasoning_effort": "xhigh"
                }
            }),
            serde_json::json!({
                "type": "event_msg",
                "timestamp": "2026-04-13T10:00:04Z",
                "payload": {
                    "type": "token_count",
                    "info": {
                        "total_token_usage": {
                            "input_tokens": 250,
                            "cached_input_tokens": 150,
                            "output_tokens": 30,
                            "reasoning_output_tokens": 8
                        },
                        "last_token_usage": {
                            "input_tokens": 150,
                            "cached_input_tokens": 100,
                            "output_tokens": 20,
                            "reasoning_output_tokens": 6
                        }
                    }
                }
            }),
        ];
        let mut f = fs::File::create(&path).unwrap();
        for line in &lines {
            writeln!(f, "{line}").unwrap();
        }

        let raw = parse_rollout(&path, false, RolloutDialect::Codex).unwrap().unwrap();
        assert_eq!(raw.usage_events.len(), 2);
        assert_eq!(raw.usage_events[0].effort.as_deref(), Some("high"));
        assert_eq!(raw.usage_events[1].effort.as_deref(), Some("xhigh"));
    }

    #[test]
    fn codex_output_status_detects_structured_failures_without_prose_false_positives() {
        let script_failed = serde_json::json!({
            "type": "custom_tool_call_output",
            "call_id": "c1",
            "output": [
                {"type": "input_text", "text": "Script failed\nWall time 0.1 seconds\nOutput:\n"},
                {"type": "input_text", "text": "Script error:\nCommand blocked by PreToolUse hook"}
            ]
        });
        assert_eq!(codex_output_status(&script_failed).as_deref(), Some("error"));

        let script_ok_with_error_prose = serde_json::json!({
            "type": "custom_tool_call_output",
            "call_id": "c2",
            "output": [
                {"type": "input_text", "text": "Script completed\nWall time 0.2 seconds\nOutput:\n"},
                {"type": "input_text", "text": "fn handle_error() { println!(\"error: failed\"); }"}
            ]
        });
        assert_eq!(codex_output_status(&script_ok_with_error_prose).as_deref(), Some("success"));

        let script_with_nonzero_json_exit = serde_json::json!({
            "type": "custom_tool_call_output",
            "call_id": "c3",
            "output": [
                {"type": "input_text", "text": "Script completed\nWall time 0.4 seconds\nOutput:\n"},
                {"type": "input_text", "text": "{\"chunk_id\":\"ab\",\"exit_code\":2,\"output\":\"boom\"}"}
            ]
        });
        assert_eq!(codex_output_status(&script_with_nonzero_json_exit).as_deref(), Some("error"));

        let shell_nonzero_header = serde_json::json!({
            "type": "function_call_output",
            "call_id": "c4",
            "output": "Process exited with code 1\nOutput:\nfatal: not a git repository"
        });
        assert_eq!(codex_output_status(&shell_nonzero_header).as_deref(), Some("error"));

        let shell_zero_header = serde_json::json!({
            "type": "function_call_output",
            "call_id": "c5",
            "output": "Exit code: 0\nOutput:\nerror count: 0"
        });
        assert_eq!(codex_output_status(&shell_zero_header).as_deref(), Some("success"));

        let json_metadata_exit = serde_json::json!({
            "type": "function_call_output",
            "call_id": "c6",
            "output": "{\"output\":\"denied\",\"metadata\":{\"exit_code\":126}}"
        });
        assert_eq!(codex_output_status(&json_metadata_exit).as_deref(), Some("error"));
    }

    fn export_codex_atif_v2_checked(sessions: Vec<RawSession>) -> Vec<Value> {
        use crate::export::{ExportFormat::AtifV2, MessageMode::All, run_cli_with_format};
        let mut store = setup_store();
        for raw in sessions {
            store = crate::sync::persist_raw_session_for_conformance(store, "codex", raw).unwrap();
        }
        let (mut buf, src, all, tr) = (Vec::new(), Some("codex"), Some("all"), Default::default());
        run_cli_with_format(
            &store, &mut buf, AtifV2, src, None, all, None, 0, None, All, false, false, tr,
        )
        .unwrap();
        let ndjson = String::from_utf8(buf).unwrap();
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("codex.atif.jsonl");
        fs::write(&file, &ndjson).unwrap();
        let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/contract_atif_v2.py");
        let py = if cfg!(windows) { "python" } else { "python3" };
        let out = std::process::Command::new(py).arg(&script).arg(&file).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        ndjson.lines().map(|l| serde_json::from_str(l).unwrap()).collect()
    }

    #[test]
    fn codex_atif_v2_exports_real_spawn_lineage_and_turn_meta() {
        let root = temp_codex_root("atif-l1");
        let dir = root.join("sessions");
        fs::create_dir_all(&dir).unwrap();
        let (p_id, c_id) =
            ("019a4c01-e8f4-7270-bdab-7f19273b2601", "019a4c01-e8f4-7270-bdab-7f19273b2602");
        fs::write(dir.join(format!("rollout-2026-04-13T10-00-00-{p_id}.jsonl")), concat!(
            r#"{"type":"session_meta","timestamp":"2026-04-13T10:00:00Z","payload":{"id":"019a4c01-e8f4-7270-bdab-7f19273b2601","timestamp":"2026-04-13T10:00:00Z","cwd":"/repo"}}"#, "\n",
            r#"{"type":"response_item","timestamp":"2026-04-13T10:00:01Z","payload":{"type":"function_call","name":"spawn_agent","call_id":"call_spawn_real","arguments":"{}"}}"#, "\n",
            r#"{"type":"response_item","timestamp":"2026-04-13T10:00:02Z","payload":{"type":"function_call_output","call_id":"call_spawn_real","output":"{\"task_name\":\"/root/worker\"}"}}"#, "\n",
            r#"{"type":"event_msg","timestamp":"2026-04-13T10:00:03Z","payload":{"type":"agent_message","message":"spawned"}}"#, "\n",
        )).unwrap();
        fs::write(dir.join(format!("rollout-2026-04-13T10-00-10-{c_id}.jsonl")), concat!(
            r#"{"type":"session_meta","timestamp":"2026-04-13T10:00:10Z","payload":{"id":"019a4c01-e8f4-7270-bdab-7f19273b2602","timestamp":"2026-04-13T10:00:10Z","cwd":"/repo","agent_path":"/root/worker","source":{"subagent":{"thread_spawn":{"parent_thread_id":"019a4c01-e8f4-7270-bdab-7f19273b2601","depth":1,"agent_path":"/root/worker"}}}}}"#, "\n",
            r#"{"type":"turn_context","timestamp":"2026-04-13T10:00:11Z","payload":{"model":"gpt-5.4","cwd":"/repo"}}"#, "\n",
            r#"{"type":"event_msg","timestamp":"2026-04-13T10:00:12Z","payload":{"type":"user_message","message":"run check"}}"#, "\n",
            r#"{"type":"response_item","timestamp":"2026-04-13T10:00:13Z","payload":{"type":"message","id":"msg_real_1","role":"assistant","content":[{"type":"output_text","text":"done"}]}}"#, "\n",
            r#"{"type":"token_usage_record","timestamp":"2026-04-13T10:00:13Z","payload":{"response_id":"resp_real_1","model":"gpt-5.4","usage":{"input_tokens":500,"output_tokens":20}}}"#, "\n",
            r#"{"type":"response_item","timestamp":"2026-04-13T10:00:14Z","payload":{"type":"message","id":"msg_real_2","role":"assistant","content":[{"type":"output_text","text":"followup"}]}}"#, "\n",
        )).unwrap();
        let sessions = scan_rollouts(&root, RolloutDialect::Codex);
        let child = sessions.iter().find(|s| s.source_id == c_id).unwrap();
        assert!(child.refresh_session_on_metadata_backfill);
        assert_eq!(child.parent_links[0].parent_action_id.as_deref(), Some("call_spawn_real"));
        let records = export_codex_atif_v2_checked(sessions);
        let key = "io.github.recall-org.recall";
        let traj = records
            .iter()
            .find(|r| r["trajectory"]["extensions"][key]["source_id"] == c_id)
            .unwrap();
        let tid = traj["trajectory_id"].as_str().unwrap();
        assert_eq!(traj["trajectory"]["parent_action_id"], "call_spawn_real");
        assert_eq!(traj["trajectory"]["agent"]["model"]["name"], "gpt-5.4");
        let steps: Vec<&Value> =
            records.iter().filter(|r| r["type"] == "step" && r["trajectory_id"] == tid).collect();
        assert_eq!(steps[1]["step"]["metrics"]["response_id"], "resp_real_1");
        assert_eq!(steps[1]["step"]["model"]["name"], "gpt-5.4");
        assert_eq!(steps[2]["step"]["metrics"]["response_id"], "msg_real_2");
        drop(fs::remove_dir_all(&root));
    }

    #[test]
    fn codex_atif_v2_exports_real_compaction_and_truncation() {
        let root = temp_codex_root("atif-l2");
        let dir = root.join("sessions");
        fs::create_dir_all(&dir).unwrap();
        let sid = "019a4c01-e8f4-7270-bdab-7f19273b2701";
        let big_cmd = format!("{{\"cmd\":\"echo {}\"}}", "a".repeat(4500));
        let big_out = format!(
            "Warning: truncated output (original token count: 12694)\nTotal output lines: 500\n{}",
            "x".repeat(4500)
        );
        let mid_out = "head text…120 tokens truncated…tail text";
        let lines = [
            serde_json::json!({"type":"session_meta","timestamp":"2026-04-13T10:00:00Z","payload":{"id":sid,"timestamp":"2026-04-13T10:00:00Z","cwd":"/repo"}}),
            serde_json::json!({"type":"turn_context","timestamp":"2026-04-13T10:00:01Z","payload":{"model":"gpt-5.4","cwd":"/repo"}}),
            serde_json::json!({"type":"event_msg","timestamp":"2026-04-13T10:00:02Z","payload":{"type":"user_message","message":"inspect logs"}}),
            serde_json::json!({"type":"response_item","timestamp":"2026-04-13T10:00:03Z","payload":{"type":"function_call","name":"exec_command","call_id":"call_big_1","arguments":big_cmd}}),
            serde_json::json!({"type":"response_item","timestamp":"2026-04-13T10:00:04Z","payload":{"type":"function_call_output","call_id":"call_big_1","output":big_out}}),
            serde_json::json!({"type":"response_item","timestamp":"2026-04-13T10:00:04Z","payload":{"type":"function_call","name":"exec_command","call_id":"call_mid_1","arguments":"{\"cmd\":\"ls\"}"}}),
            serde_json::json!({"type":"response_item","timestamp":"2026-04-13T10:00:04Z","payload":{"type":"function_call_output","call_id":"call_mid_1","output":mid_out}}),
            serde_json::json!({"type":"response_item","timestamp":"2026-04-13T10:00:04Z","payload":{"type":"function_call","name":"exec_command","call_id":"call_ok_json","arguments":"{\"cmd\":\"git status\"}"}}),
            serde_json::json!({"type":"response_item","timestamp":"2026-04-13T10:00:04Z","payload":{"type":"function_call_output","call_id":"call_ok_json","output":"{\"exit_code\":0,\"original_token_count\":15,\"output\":\"clean\"}"}}),
            serde_json::json!({"type":"response_item","timestamp":"2026-04-13T10:00:05Z","payload":{"type":"message","id":"msg_after_1","role":"assistant","content":[{"type":"output_text","text":"checked"}]}}),
            serde_json::json!({"type":"compacted","timestamp":"2026-04-13T10:00:10Z","payload":{"message":"","compaction_response_id":"resp_cmp_1","latest_token_usage_record":{"usage":{"input_tokens":145000}}}}),
            serde_json::json!({"type":"event_msg","timestamp":"2026-04-13T10:00:10Z","payload":{"type":"item_completed","started_at_ms":1_776_074_408_000_i64,"completed_at_ms":1_776_074_410_500_i64,"item":{"id":"cmp_1","type":"ContextCompaction"}}}),
        ];
        fs::write(
            dir.join(format!("rollout-2026-04-13T10-00-00-{sid}.jsonl")),
            lines.map(|v| v.to_string()).join("\n"),
        )
        .unwrap();
        let records = export_codex_atif_v2_checked(scan_rollouts(&root, RolloutDialect::Codex));
        let steps: Vec<&Value> = records.iter().filter(|r| r["type"] == "step").collect();
        let find_action = |id: &str| {
            steps
                .iter()
                .flat_map(|s| s["step"]["actions"].as_array().into_iter().flatten())
                .find(|a| a["action_id"] == id)
                .unwrap()
        };
        let big_action = find_action("call_big_1");
        assert!(big_action["modified_fields"].get("arguments").is_none());
        let orig = big_action["modified_fields"]["output"]["truncation"]["original_bytes"]
            .as_u64()
            .unwrap();
        assert!(orig > 4500);
        let mid_action = find_action("call_mid_1");
        assert!(mid_action["modified_fields"]["output"]["truncation"].is_object());
        assert!(
            mid_action["modified_fields"]["output"]["truncation"].get("original_bytes").is_none()
        );
        assert!(find_action("call_ok_json").get("modified_fields").is_none());
        let cmp = steps.iter().find(|s| s["step"]["compaction"].is_object()).unwrap();
        assert_eq!(cmp["step"]["source"], "system");
        assert!(cmp["step"]["compaction"].get("trigger").is_none());
        assert_eq!(cmp["step"]["compaction"]["boundary"], "replace");
        assert_eq!(cmp["step"]["compaction"]["tokens_before"], 145000);
        assert_eq!(cmp["step"]["start_time"], "2026-04-13T10:00:10Z");
        assert_eq!(cmp["step"]["end_time"], "2026-04-13T10:00:10.5Z");
        drop(fs::remove_dir_all(&root));
    }

    #[test]
    fn codex_atif_v2_exports_tool_exit_timing_and_errors() {
        let root = temp_codex_root("atif-l3");
        let dir = root.join("sessions");
        fs::create_dir_all(&dir).unwrap();
        let sid = "019a4c01-e8f4-7270-bdab-7f19273b2801";
        let lines = [
            serde_json::json!({"type":"session_meta","timestamp":"2026-04-13T10:00:00Z","payload":{"id":sid,"timestamp":"2026-04-13T10:00:00Z","cwd":"/repo"}}),
            serde_json::json!({"type":"event_msg","timestamp":"2026-04-13T10:00:01Z","payload":{"type":"user_message","message":"run checks"}}),
            serde_json::json!({"type":"response_item","timestamp":"2026-04-13T10:00:02Z","payload":{"type":"function_call","name":"exec_command","call_id":"call_ok","arguments":"{\"cmd\":\"true\"}"}}),
            serde_json::json!({"type":"response_item","timestamp":"2026-04-13T10:00:03Z","payload":{"type":"function_call_output","call_id":"call_ok","output":"Exit code: 0\nWall time: 0.25 seconds\nOutput:\nok"}}),
            serde_json::json!({"type":"response_item","timestamp":"2026-04-13T10:00:04Z","payload":{"type":"function_call","name":"exec_command","call_id":"call_fail","arguments":"{\"cmd\":\"rg [\"}"}}),
            serde_json::json!({"type":"response_item","timestamp":"2026-04-13T10:00:05Z","payload":{"type":"function_call_output","call_id":"call_fail","output":"Exit code: 2\nWall time: 0.5 seconds\nOutput:\nrg: bad regex"}}),
            serde_json::json!({"type":"response_item","timestamp":"2026-04-13T10:00:06Z","payload":{"type":"custom_tool_call","name":"exec","call_id":"call_multi","input":"Promise.allSettled(...)"}}),
            serde_json::json!({"type":"response_item","timestamp":"2026-04-13T10:00:07Z","payload":{"type":"custom_tool_call_output","call_id":"call_multi","output":[{"type":"input_text","text":"Script completed\nWall time 0.3 seconds\nOutput:\n"},{"type":"input_text","text":"{\"status\":\"fulfilled\",\"value\":{\"exit_code\":0,\"output\":\"ok\"}}"},{"type":"input_text","text":"{\"status\":\"fulfilled\",\"value\":{\"exit_code\":128,\"output\":\"fatal: link failed\"}}"}]}}),
            serde_json::json!({"type":"response_item","timestamp":"2026-04-13T10:00:08Z","payload":{"type":"custom_tool_call","name":"exec","call_id":"call_script_err","input":"bad()"}}),
            serde_json::json!({"type":"response_item","timestamp":"2026-04-13T10:00:09Z","payload":{"type":"custom_tool_call_output","call_id":"call_script_err","output":[{"type":"input_text","text":"Script failed\nWall time 0.1 seconds\nOutput:\n"},{"type":"input_text","text":"{\"exit_code\":0}"},{"type":"input_text","text":"Script error:\nexec_command failed: Rejected"}]}}),
            serde_json::json!({"type":"event_msg","timestamp":"2026-04-13T10:00:10Z","payload":{"type":"item_completed","started_at_ms":1_776_074_409_200_i64,"completed_at_ms":1_776_074_409_900_i64,"item":{"id":"fc_1","type":"FileChange","status":"failed","stdout":"","stderr":"patch failed","changes":{"a.rs":{"type":"update"}}}}}),
            serde_json::json!({"type":"response_item","timestamp":"2026-04-13T10:00:11Z","payload":{"type":"function_call_output","call_id":"call_orphan","output":"Wall time: 1.5 seconds\nOutput:\ndone"}}),
            serde_json::json!({"type":"response_item","timestamp":"2026-04-13T10:00:12Z","payload":{"type":"message","id":"msg_1","role":"assistant","content":[{"type":"output_text","text":"done"}]}}),
        ];
        let body = lines.map(|v| v.to_string()).join("\n");
        fs::write(dir.join(format!("rollout-2026-04-13T10-00-00-{sid}.jsonl")), body).unwrap();
        let sessions = scan_rollouts(&root, RolloutDialect::Codex);
        let ev_code = |id| {
            sessions[0]
                .events
                .iter()
                .find(|e| e.kind == "tool_result" && e.tool_call_id.as_deref() == Some(id))
                .unwrap()
                .exit_code
        };
        assert_eq!((ev_code("call_multi"), ev_code("call_script_err")), (Some(128), None));
        let records = export_codex_atif_v2_checked(sessions);
        let acts: Vec<&Value> = records
            .iter()
            .filter(|r| r["type"] == "step")
            .flat_map(|s| s["step"]["actions"].as_array().into_iter().flatten())
            .collect();
        let act = |id| acts.iter().copied().find(|a| a["action_id"] == id).unwrap();
        assert_eq!(act("call_ok")["canonical"]["shell_command"]["exit_code"], 0);
        assert_eq!(act("call_ok")["errored"], false);
        assert!(act("call_ok").get("error").is_none());
        assert_eq!(act("call_ok")["start_time"], "2026-04-13T10:00:02Z");
        assert_eq!(act("call_ok")["end_time"], "2026-04-13T10:00:03Z");
        assert_eq!(act("call_fail")["canonical"]["shell_command"]["exit_code"], 2);
        assert_eq!(act("call_fail")["errored"], true);
        assert!(act("call_fail")["error"]["message"].as_str().unwrap().contains("rg: bad regex"));
        assert_eq!(act("call_multi")["errored"], true);
        assert_eq!(act("call_multi")["error"]["message"], "fatal: link failed");
        assert_eq!(act("call_script_err")["errored"], true);
        assert_eq!(act("call_script_err")["error"]["message"], "exec_command failed: Rejected");
        assert_eq!(act("call_orphan")["start_time"], "2026-04-13T10:00:09.5Z");
        assert_eq!(act("call_orphan")["end_time"], "2026-04-13T10:00:11Z");
        let fc = acts.iter().copied().find(|a| a["name"] == "FileChange").unwrap();
        assert_eq!(fc["start_time"], "2026-04-13T10:00:09.2Z");
        assert_eq!(fc["end_time"], "2026-04-13T10:00:09.9Z");
        assert_eq!(fc["errored"], true);
        assert_eq!(fc["error"]["message"], "patch failed");
        drop(fs::remove_dir_all(&root));
    }
}
