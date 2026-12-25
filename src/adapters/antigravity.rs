#[cfg(test)]
use rusqlite::Connection;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};

use serde_json::Value;
use tracing::{debug, warn};

use crate::adapters::AdapterSyncContext;
use crate::adapters::file_scan::{self, FileScanEntry};
use crate::adapters::paths::{file_uri_to_path, resolve_home_dir};
use crate::adapters::{
    RawSession, ResumeCommand, ScanSettings, SourceAdapter, SyncScanOutput, SyncScanResult,
};
use crate::db::store::IndexedSessionMeta;

event_version!(4);
const METADATA_PARSER_VERSION: u32 = 3;

const TRANSCRIPT_RELATIVE_PATH: &[&str] = &[".system_generated", "logs", "transcript.jsonl"];
const TRANSCRIPT_FULL_RELATIVE_PATH: &[&str] =
    &[".system_generated", "logs", "transcript_full.jsonl"];
const CLI_DIR: &str = ".gemini/antigravity-cli";
const ACP_DIR: &str = ".gemini/antigravity-acp";
const DESKTOP_DIR: &str = ".gemini/antigravity";

#[derive(Clone, Copy)]
pub(crate) enum AntigravityAdapter {
    Cli,
    Desktop,
}

impl SourceAdapter for AntigravityAdapter {
    fn id(&self) -> &str {
        match self {
            Self::Cli => "antigravity-cli",
            Self::Desktop => "antigravity",
        }
    }

    fn label(&self) -> &str {
        match self {
            Self::Cli => "AGY",
            Self::Desktop => "AGYD",
        }
    }

    fn usage_parser_version(&self) -> Option<u32> {
        Some(usage::USAGE_PARSER_VERSION)
    }

    fn resume_command(&self, source_id: &str) -> Option<ResumeCommand> {
        match self {
            Self::Cli => {
                if is_acp_only_conversation(source_id) {
                    None
                } else {
                    Some(ResumeCommand::new("agy", &["--conversation", source_id]))
                }
            }
            Self::Desktop => None,
        }
    }

    fn start_command(&self, prompt: String) -> Option<ResumeCommand> {
        match self {
            Self::Cli => Some(ResumeCommand {
                program: "agy".to_string(),
                args: vec!["-i".to_string(), prompt],
            }),
            Self::Desktop => None,
        }
    }

    fn scan(
        &self,
        context: &AdapterSyncContext,
        ScanSettings { since_ts, include_events, force }: ScanSettings,
    ) -> anyhow::Result<SyncScanOutput> {
        reconcile::scan_for_sync_output(*self, context, since_ts, include_events, force)
    }
}

fn is_acp_only_conversation(source_id: &str) -> bool {
    let Ok(Some(acp_dir)) = resolve_home_dir(ACP_DIR, "~/.gemini/antigravity-acp not found") else {
        return false;
    };
    let in_acp = acp_dir.join("conversations").join(format!("{source_id}.db")).is_file()
        || acp_dir.join("brain").join(source_id).is_dir();
    if !in_acp {
        return false;
    }
    let Ok(Some(cli_dir)) = resolve_home_dir(CLI_DIR, "~/.gemini/antigravity-cli not found") else {
        return true;
    };
    let in_cli = cli_dir.join("conversations").join(format!("{source_id}.db")).is_file()
        || cli_dir.join("brain").join(source_id).is_dir();
    !in_cli
}

#[cfg(test)]
fn scan_for_sync_impl(
    root_dir: &Path,
    adapter: AntigravityAdapter,
    context: &AdapterSyncContext,
    since_ts: Option<i64>,
    include_events: bool,
) -> anyhow::Result<SyncScanResult> {
    let scan_data = collect_antigravity_scan_data(root_dir);
    scan_for_sync_data(scan_data, adapter, context, since_ts, include_events)
}

pub(super) fn scan_for_sync_data(
    scan_data: AntigravityScanData,
    adapter: AntigravityAdapter,
    context: &AdapterSyncContext,
    since_ts: Option<i64>,
    include_events: bool,
) -> anyhow::Result<SyncScanResult> {
    let db_paths = &scan_data.db_paths;
    let live_cascade_ids = &scan_data.live_cascade_ids;
    let last_workspaces = &scan_data.last_conversation_workspaces;
    let source_path_changed = |entry: &FileScanEntry| -> bool {
        !context.is_usage_only()
            && context
                .session_path(&entry.session_id)
                .and_then(|old| old.source_file_path.as_deref())
                .is_some_and(|old_path| Some(old_path) != entry.stat_target.to_str())
    };
    file_scan::run_file_scan_with_options_and_snapshot(
        context,
        since_ts,
        file_scan::FileScanOptions {
            stream_sessions: true,
            usage_parser_version: Some(usage::USAGE_PARSER_VERSION),
            event_parser_version: include_events.then_some(EVENT_PARSER_VERSION),
            metadata_parser_version: include_events.then_some(METADATA_PARSER_VERSION),
        },
        scan_data.entries,
        |entry| {
            let db_path = db_paths.get(&entry.session_id).map(PathBuf::as_path);
            antigravity_snapshot(entry, db_path).map(|snapshot| {
                let directory_changed = match entry.directory.as_ref() {
                    Some(directory) => context
                        .session_meta()
                        .get(&entry.session_id)
                        .is_some_and(|old| old.directory.as_ref() != Some(directory)),
                    None if last_workspaces.contains_key(&entry.session_id)
                        && (!context.is_usage_only() || include_events) =>
                    {
                        context
                            .session_meta()
                            .get(&entry.session_id)
                            .is_some_and(|old| old.directory.is_none())
                    }
                    None => false,
                };
                snapshot.requiring_parse(directory_changed || source_path_changed(entry))
            })
        },
        |entry, mtime| {
            let db_path = db_paths.get(&entry.session_id).map(PathBuf::as_path);
            let cached_workspace = last_workspaces.get(&entry.session_id).map(String::as_str);
            let path_changed = source_path_changed(&entry);
            let shell_meta = (context.is_usage_only() && !include_events)
                .then(|| context.session_meta().get(&entry.session_id))
                .flatten();
            let mut parsed = parse_antigravity_session_for_entry(
                entry,
                AntigravityEntryContext {
                    db_path,
                    live_cascade_ids,
                    cached_workspace,
                    mtime_ms: mtime,
                    include_events,
                    shell_meta,
                    adapter_id: adapter.id(),
                },
            )?;
            if path_changed && let Some(raw) = parsed.as_mut() {
                raw.refresh_session_metadata = true;
            }
            Ok(parsed)
        },
    )
}

fn wal_path(db_path: &Path) -> PathBuf {
    let mut os = db_path.as_os_str().to_os_string();
    os.push("-wal");
    PathBuf::from(os)
}

pub(super) fn resolve_transcript_path_checked(
    session_dir: &Path,
) -> Result<Option<PathBuf>, crate::adapters::InventoryIssue> {
    let full_path =
        TRANSCRIPT_FULL_RELATIVE_PATH.iter().fold(session_dir.to_path_buf(), |acc, p| acc.join(p));
    let compact_path =
        TRANSCRIPT_RELATIVE_PATH.iter().fold(session_dir.to_path_buf(), |acc, p| acc.join(p));
    let compact_is_file = match fs::metadata(&compact_path) {
        Ok(meta) => meta.is_file(),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
        Err(error) => {
            return Err(crate::adapters::InventoryIssue {
                path: compact_path,
                category: error.kind(),
            });
        }
    };
    match fs::metadata(&full_path) {
        Ok(meta) if meta.is_file() && (meta.len() > 0 || !compact_is_file) => {
            return Ok(Some(full_path));
        }
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => {
            return Err(crate::adapters::InventoryIssue {
                path: full_path,
                category: error.kind(),
            });
        }
    }
    Ok(compact_is_file.then_some(compact_path))
}

fn sibling_compact_transcript_path(stat_target: &Path) -> Option<PathBuf> {
    (stat_target.file_name().and_then(|name| name.to_str()) == Some("transcript_full.jsonl"))
        .then(|| stat_target.with_file_name("transcript.jsonl"))
}

fn antigravity_snapshot(
    entry: &FileScanEntry,
    db_path: Option<&Path>,
) -> Option<file_scan::FileScanSnapshot<[Option<file_scan::FileMetadataSnapshot>; 4]>> {
    let transcript = file_scan::file_metadata_snapshot(&entry.stat_target)?;
    let compact_sibling = sibling_compact_transcript_path(&entry.stat_target)
        .and_then(|path| file_scan::file_metadata_snapshot(&path));
    let db = db_path.and_then(file_scan::file_metadata_snapshot);
    let wal = db_path
        .and_then(|path| file_scan::file_metadata_snapshot(&wal_path(path)))
        .filter(|meta| meta.len() > 0);
    let effective_mtime = [Some(&transcript), compact_sibling.as_ref(), db.as_ref(), wal.as_ref()]
        .into_iter()
        .flatten()
        .filter_map(file_scan::FileMetadataSnapshot::mtime_ms)
        .max()?;
    Some(file_scan::FileScanSnapshot::new(
        effective_mtime,
        [Some(transcript), compact_sibling, db, wal],
    ))
}

pub(super) struct AntigravityScanData {
    pub(super) entries: Vec<FileScanEntry>,
    pub(super) db_paths: HashMap<String, PathBuf>,
    pub(super) live_cascade_ids: HashSet<String>,
    pub(super) last_conversation_workspaces: HashMap<String, String>,
}

#[derive(Clone, Copy)]
struct AntigravityEntryContext<'a> {
    db_path: Option<&'a Path>,
    live_cascade_ids: &'a HashSet<String>,
    cached_workspace: Option<&'a str>,
    mtime_ms: i64,
    include_events: bool,
    shell_meta: Option<&'a IndexedSessionMeta>,
    adapter_id: &'a str,
}

#[cfg(test)]
fn collect_antigravity_entries(cli_dir: &Path, _adapter: AntigravityAdapter) -> Vec<FileScanEntry> {
    collect_antigravity_scan_data(cli_dir).entries
}

#[cfg(test)]
fn collect_antigravity_scan_data(root_dir: &Path) -> AntigravityScanData {
    reconcile::collect_antigravity_scan_data_with_issues(root_dir).0
}

pub(super) fn read_meta_cwd(path: &Path) -> Option<String> {
    let content =
        fs::read_to_string(path).inspect_err(|_| super::scan_cache::incomplete_read()).ok()?;
    let value: Value = serde_json::from_str(&content)
        .inspect_err(|_| super::scan_cache::incomplete_read())
        .ok()?;
    let cwd = value.get("cwd").and_then(Value::as_str)?.trim();
    (!cwd.is_empty()).then(|| cwd.to_string())
}

pub(super) fn load_summaries_workspace_map(path: &Path) -> anyhow::Result<HashMap<String, String>> {
    if !path.is_file() {
        return Ok(HashMap::new());
    }
    let conn = crate::adapters::open_readonly_sqlite(path)?;
    let mut stmt =
        conn.prepare("SELECT conversation_id, workspace_uris FROM conversation_summaries")?;
    let rows =
        stmt.query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)))?;
    let mut map = HashMap::new();
    for row in rows {
        let (id, uris) = row?;
        let Ok(uris) = serde_json::from_str::<Vec<String>>(&uris) else {
            continue;
        };
        if let Some(path) = uris.iter().find_map(|uri| file_uri_to_path(uri)) {
            map.insert(id, path);
        }
    }
    Ok(map)
}

pub(super) fn load_history_workspace_map(path: &Path) -> anyhow::Result<HashMap<String, String>> {
    let file = match fs::File::open(path) {
        Ok(file) => file,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(HashMap::new()),
        Err(err) => return Err(err.into()),
    };

    let reader = BufReader::new(file);
    let mut map = HashMap::new();
    for (line_index, line) in reader.lines().enumerate() {
        let line = match line {
            Ok(line) => line,
            Err(err) => {
                warn!(
                    "cannot read Antigravity history {} line {}: {err}",
                    path.display(),
                    line_index + 1
                );
                if err.kind() == std::io::ErrorKind::InvalidData {
                    continue;
                }
                break;
            }
        };
        let line = line.trim();
        if line.is_empty() {
            continue;
        }

        let Ok(v) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let Some(conversation_id) = v.get("conversationId").and_then(|id| id.as_str()) else {
            continue;
        };
        let Some(workspace) = v.get("workspace").and_then(|workspace| workspace.as_str()) else {
            continue;
        };
        if !workspace.is_empty() {
            map.insert(conversation_id.to_string(), workspace.to_string());
        }
    }
    Ok(map)
}

fn normalize_workspace_key(dir: &str) -> PathBuf {
    if Path::new(dir).is_absolute()
        && let Ok(canonical) = fs::canonicalize(dir)
    {
        return canonical;
    }
    #[cfg(windows)]
    let trimmed = dir.trim_end_matches(['/', '\\']);
    #[cfg(not(windows))]
    let trimmed = dir.trim_end_matches('/');
    if trimmed.is_empty() {
        PathBuf::from(dir)
    } else if cfg!(windows) && trimmed.len() == 2 && trimmed.as_bytes()[1] == b':' {
        PathBuf::from(format!("{trimmed}\\"))
    } else {
        PathBuf::from(trimmed)
    }
}

pub(super) fn load_last_conversations_workspace_map(
    path: &Path,
) -> anyhow::Result<HashMap<String, String>> {
    let content = match fs::read_to_string(path) {
        Ok(content) => content,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(HashMap::new()),
        Err(err) => return Err(err.into()),
    };
    let value: Value = serde_json::from_str(&content)?;
    let Some(entries) = value.as_object() else {
        anyhow::bail!("expected JSON object in {}", path.display());
    };
    let mut resolved: HashMap<String, Option<(String, PathBuf)>> = HashMap::new();
    for (dir, id_value) in entries {
        let Some(conversation_id) = id_value.as_str().map(str::trim) else {
            continue;
        };
        if dir.is_empty() || uuid::Uuid::try_parse(conversation_id).is_err() {
            continue;
        }
        let norm = normalize_workspace_key(dir);
        match resolved.get_mut(conversation_id) {
            None => {
                resolved.insert(conversation_id.to_string(), Some((dir.clone(), norm)));
            }
            Some(slot) => {
                let clear = if let Some((existing_dir, existing_norm)) = slot.as_ref() {
                    if *existing_norm == norm {
                        let norm_str = norm.to_string_lossy();
                        let prefer_new = (dir.as_str() == norm_str.as_ref()
                            && existing_dir.as_str() != norm_str.as_ref())
                            || (dir.as_str() != norm_str.as_ref()
                                && existing_dir.as_str() != norm_str.as_ref()
                                && dir.as_str() < existing_dir.as_str());
                        if prefer_new {
                            *slot = Some((dir.clone(), norm));
                        }
                        false
                    } else {
                        true
                    }
                } else {
                    false
                };
                if clear {
                    *slot = None;
                }
            }
        }
    }
    Ok(resolved.into_iter().filter_map(|(id, choice)| choice.map(|(dir, _)| (id, dir))).collect())
}

#[cfg(unix)]
pub(crate) fn last_conversation_ids(path: &Path) -> Vec<String> {
    let Ok(content) = fs::read_to_string(path) else {
        return Vec::new();
    };
    let Ok(Value::Object(entries)) = serde_json::from_str::<Value>(&content) else {
        return Vec::new();
    };
    entries
        .values()
        .filter_map(Value::as_str)
        .map(str::trim)
        .filter(|id| uuid::Uuid::try_parse(id).is_ok())
        .map(str::to_string)
        .collect()
}

fn parse_antigravity_session_for_entry(
    entry: FileScanEntry,
    ctx: AntigravityEntryContext<'_>,
) -> anyhow::Result<Option<RawSession>> {
    let AntigravityEntryContext {
        db_path,
        live_cascade_ids,
        cached_workspace,
        mtime_ms,
        include_events,
        shell_meta,
        adapter_id,
    } = ctx;
    let source_file_path = entry.stat_target.to_str().map(str::to_string);

    let parsed_db = db_path.and_then(|path| {
        match usage::parse_antigravity_db(
            path,
            &entry.session_id,
            live_cascade_ids,
            shell_meta.map(|meta| meta.started_at.max(mtime_ms)),
        ) {
            Ok(parsed) => Some(parsed),
            Err(err) => {
                crate::adapters::scan_cache::incomplete_read();
                debug!("failed to parse Antigravity usage db {}: {err}", path.display());
                None
            }
        }
    });

    if let Some(meta) = shell_meta {
        let Some(parsed) = parsed_db else {
            return Ok(None);
        };
        let mut raw = RawSession::search_only(
            entry.session_id,
            entry
                .directory
                .or(parsed.workspace_dir)
                .or_else(|| cached_workspace.map(str::to_string)),
            meta.started_at,
            Some(mtime_ms),
            None,
            Vec::new(),
        );
        raw.source_file_path = source_file_path;
        return Ok(Some(raw.with_usage(parsed.usage_events, usage::USAGE_PARSER_VERSION)));
    }

    let usage_available = parsed_db.is_some();
    let (mut usage_events, db_created_at, db_workspace) = match parsed_db {
        Some(parsed) => (parsed.usage_events, parsed.created_at_ms, parsed.workspace_dir),
        None => (Vec::new(), None, None),
    };
    let effective_directory =
        entry.directory.or(db_workspace).or_else(|| cached_workspace.map(str::to_string));

    let raw_transcript = match parse_antigravity_transcript(
        &entry.stat_target,
        &entry.session_id,
        effective_directory.as_deref(),
        include_events,
        adapter_id,
    ) {
        Ok(raw) => raw,
        Err(e) if crate::adapters::is_read_failure(&e) => {
            return Err(e.context(format!("failed to read {}", entry.stat_target.display())));
        }
        Err(e) => {
            crate::adapters::scan_cache::incomplete_read();
            tracing::warn!(
                "failed to parse Antigravity transcript {}: {e}",
                entry.stat_target.display()
            );
            return Ok(None);
        }
    };

    let fallback_ts = raw_transcript
        .as_ref()
        .map(|raw| raw.started_at)
        .filter(|&ts| ts > 0)
        .or(db_created_at)
        .unwrap_or(mtime_ms);
    for event in &mut usage_events {
        if event.timestamp == 0 {
            event.timestamp = fallback_ts;
        }
    }

    let mut raw = match raw_transcript {
        Some(raw) => raw,
        None if !usage_events.is_empty() => RawSession::search_only(
            entry.session_id,
            None,
            db_created_at
                .or_else(|| usage_events.first().map(|event| event.timestamp))
                .unwrap_or(mtime_ms),
            Some(mtime_ms),
            None,
            Vec::new(),
        ),
        None => return Ok(None),
    };

    raw.directory = effective_directory;
    raw.updated_at = Some(mtime_ms);
    raw.source_file_path = source_file_path;
    if usage_available {
        raw = raw.with_usage(usage_events, usage::USAGE_PARSER_VERSION);
    }
    Ok(Some(raw))
}

mod reconcile;
#[cfg(test)]
pub(super) use reconcile::scan_roots_for_sync_output;
mod subagent;
#[cfg(test)]
mod tests;
mod transcript;
mod usage;

use transcript::parse_antigravity_transcript;
#[cfg(test)]
use transcript::parse_antigravity_transcript_reader;
