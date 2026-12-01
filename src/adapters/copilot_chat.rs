mod parse;
mod replay;
mod usage;

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;
use tracing::debug;

use crate::adapters::AdapterSyncContext;
use crate::adapters::file_scan::{self, FileScanEntry};
use crate::adapters::paths::file_uri_to_path;
use crate::adapters::sync_state::parser_state_is_current_for_mtime;
use crate::adapters::{
    RawSession, ReconcilePlan, ResumeCommand, SourceAdapter, SyncScanOutput, SyncScanResult,
    first_timestamp,
};

use parse::{ChatProvider, classify_chat_provider, messages_from_doc};
use replay::load_chat_document;
use usage::USAGE_PARSER_VERSION;

pub(crate) struct CopilotChatAdapter;

const HOSTS: &[&str] = &["Code", "Code - Insiders", "VSCodium"];
const METADATA_PARSER_VERSION: u32 = 1;
const EVENT_PARSER_VERSION: u32 = 1;

impl SourceAdapter for CopilotChatAdapter {
    fn id(&self) -> &str {
        "copilot-chat"
    }

    fn label(&self) -> &str {
        "CCH"
    }

    fn usage_parser_version(&self) -> Option<u32> {
        Some(USAGE_PARSER_VERSION)
    }

    fn resume_command(&self, _source_id: &str) -> Option<ResumeCommand> {
        None
    }

    fn scan(&self) -> anyhow::Result<Vec<RawSession>> {
        let mut sessions = Vec::new();
        for entry in collect_chat_entries(&vscode_user_roots()) {
            let Some(mtime_ms) = file_scan::stat_mtime_ms(&entry.stat_target) else {
                continue;
            };
            if let Some(raw) = parse_chat_session_for_entry(entry, mtime_ms)? {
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
        Ok(Some(scan_chat_entries_for_sync(
            collect_chat_entries(&vscode_user_roots()),
            context,
            since_ts,
            include_events,
            force,
        )?))
    }
}

fn scan_chat_entries_for_sync(
    entries: Vec<FileScanEntry>,
    context: &AdapterSyncContext,
    since_ts: Option<i64>,
    include_events: bool,
    force: bool,
) -> anyhow::Result<SyncScanOutput> {
    let tombstones = RefCell::new(HashSet::new());
    let scan = if force {
        let mut result = SyncScanResult::default();
        for entry in entries {
            result.stats.candidates += 1;
            let Some(snapshot) = file_scan::file_metadata_snapshot(&entry.stat_target) else {
                result.stats.rejected_before_parse += 1;
                continue;
            };
            let Some(mtime_ms) = snapshot.mtime_ms() else {
                result.stats.rejected_before_parse += 1;
                continue;
            };
            result.stats.parsed += 1;
            let Some(parsed) =
                parse_stable_chat_entry_with(entry, mtime_ms, snapshot, parse_chat_entry)?
            else {
                result.stats.unstable_sessions += 1;
                continue;
            };
            if let Some(source_id) = parsed.other_provider {
                tombstones.borrow_mut().insert(source_id);
            }
            if let Some(session) = parsed.session {
                result.sessions.push(session);
            }
        }
        result
    } else {
        let mut migration = SyncScanResult::default();
        let mut current_entries = Vec::new();
        let unstable = Cell::new(0);
        for entry in entries {
            let Some(snapshot) = file_scan::file_metadata_snapshot(&entry.stat_target) else {
                current_entries.push(entry);
                continue;
            };
            let Some(mtime_ms) = snapshot.mtime_ms() else {
                current_entries.push(entry);
                continue;
            };
            let needs_migration = !context.is_usage_only()
                && context.session_meta().contains_key(&entry.session_id)
                && !parser_state_is_current_for_mtime(
                    Some(METADATA_PARSER_VERSION),
                    context.metadata_state().get(&entry.session_id).copied(),
                    mtime_ms,
                );
            if !needs_migration {
                current_entries.push(entry);
                continue;
            }
            migration.stats.candidates += 1;
            migration.stats.parsed += 1;
            let Some(parsed) =
                parse_stable_chat_entry_with(entry, mtime_ms, snapshot, parse_chat_entry)?
            else {
                migration.stats.unstable_sessions += 1;
                continue;
            };
            if let Some(source_id) = parsed.other_provider {
                tombstones.borrow_mut().insert(source_id);
            }
            if let Some(session) = parsed.session {
                migration.sessions.push(session);
            }
        }
        let effective_since =
            if include_events || context.is_usage_only() { None } else { since_ts };
        let mut result = file_scan::run_file_scan_with_options(
            context,
            effective_since,
            file_scan::FileScanOptions {
                stream_sessions: true,
                usage_parser_version: Some(USAGE_PARSER_VERSION),
                metadata_parser_version: Some(METADATA_PARSER_VERSION),
                event_parser_version: include_events.then_some(EVENT_PARSER_VERSION),
            },
            current_entries,
            |entry, mtime_ms| {
                let Some(snapshot) = file_scan::file_metadata_snapshot(&entry.stat_target) else {
                    unstable.set(unstable.get() + 1);
                    return Ok(None);
                };
                let Some(parsed) =
                    parse_stable_chat_entry_with(entry, mtime_ms, snapshot, parse_chat_entry)?
                else {
                    unstable.set(unstable.get() + 1);
                    return Ok(None);
                };
                if let Some(source_id) = parsed.other_provider {
                    tombstones.borrow_mut().insert(source_id);
                }
                Ok(parsed.session)
            },
        )?;
        result.stats.unstable_sessions += unstable.get();
        result.absorb(migration);
        result
    };
    Ok(SyncScanOutput {
        scan,
        reconcile: Some(ReconcilePlan::ExactTombstones(tombstones.into_inner())),
    })
}

fn parse_stable_chat_entry_with<F>(
    entry: FileScanEntry,
    mtime_ms: i64,
    before: file_scan::FileMetadataSnapshot,
    parse_fn: F,
) -> anyhow::Result<Option<ParsedChatEntry>>
where
    F: FnOnce(FileScanEntry, i64) -> anyhow::Result<ParsedChatEntry>,
{
    let path = entry.stat_target.clone();
    let source_id = entry.session_id.clone();
    let parsed = parse_fn(entry, mtime_ms)?;
    if file_scan::file_metadata_snapshot(&path).as_ref() != Some(&before) {
        debug!(
            "skipping unstable Copilot Chat session {source_id}: source file changed while parsing ({})",
            path.display()
        );
        return Ok(None);
    }
    Ok(Some(parsed))
}

fn vscode_user_roots() -> Vec<PathBuf> {
    let Some(config) = dirs::config_dir() else {
        return Vec::new();
    };
    HOSTS.iter().map(|host| config.join(host).join("User")).filter(|path| path.is_dir()).collect()
}

fn collect_chat_entries(user_roots: &[PathBuf]) -> Vec<FileScanEntry> {
    let mut by_id: HashMap<String, (u8, i64, FileScanEntry)> = HashMap::new();
    for user_root in user_roots {
        collect_session_files(
            &user_root.join("globalStorage").join("emptyWindowChatSessions"),
            None,
            0,
            &mut by_id,
        );
        collect_session_files(
            &user_root.join("globalStorage").join("transferredChatSessions"),
            None,
            1,
            &mut by_id,
        );
        collect_workspace_entries(user_root, &mut by_id);
    }
    by_id.into_values().map(|(_, _, entry)| entry).collect()
}

fn collect_workspace_entries(
    user_root: &Path,
    by_id: &mut HashMap<String, (u8, i64, FileScanEntry)>,
) {
    let storage = user_root.join("workspaceStorage");
    let read = match fs::read_dir(&storage) {
        Ok(read) => read,
        Err(error) => {
            debug!("cannot read {}: {error}", storage.display());
            return;
        }
    };
    for entry in read.flatten() {
        let workspace_dir = entry.path();
        if !workspace_dir.is_dir() {
            continue;
        }
        let directory = workspace_folder(&workspace_dir.join("workspace.json"));
        collect_session_files(&workspace_dir.join("chatSessions"), directory, 2, by_id);
    }
}

fn collect_session_files(
    dir: &Path,
    directory: Option<String>,
    root_rank: u8,
    by_id: &mut HashMap<String, (u8, i64, FileScanEntry)>,
) {
    let read = match fs::read_dir(dir) {
        Ok(read) => read,
        Err(_) => return,
    };
    for entry in read.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let ext = path.extension().and_then(|ext| ext.to_str());
        if ext != Some("jsonl") && ext != Some("json") {
            continue;
        }
        let session_id = match path.file_stem().and_then(|name| name.to_str()) {
            Some(name) if !name.is_empty() => name.to_string(),
            _ => continue,
        };
        let mtime = file_scan::stat_mtime_ms(&path).unwrap_or(0);
        if let Some((existing_rank, existing_mtime, existing)) = by_id.get(&session_id) {
            if *existing_rank > root_rank {
                continue;
            }
            if *existing_rank == root_rank {
                let existing_is_jsonl =
                    existing.stat_target.extension().and_then(|e| e.to_str()) == Some("jsonl");
                if existing_is_jsonl && ext == Some("json") {
                    continue;
                }
                if existing_is_jsonl == (ext == Some("jsonl")) && *existing_mtime >= mtime {
                    continue;
                }
            }
        }
        by_id.insert(
            session_id.clone(),
            (
                root_rank,
                mtime,
                FileScanEntry { session_id, stat_target: path, directory: directory.clone() },
            ),
        );
    }
}

fn workspace_folder(path: &Path) -> Option<String> {
    let content = fs::read_to_string(path).ok()?;
    let value: Value = serde_json::from_str(&content).ok()?;
    file_uri_to_path(value.get("folder").and_then(|folder| folder.as_str())?)
}

fn parse_chat_session_for_entry(
    entry: FileScanEntry,
    mtime_ms: i64,
) -> anyhow::Result<Option<RawSession>> {
    Ok(parse_chat_entry(entry, mtime_ms)?.session)
}

#[derive(Default)]
struct ParsedChatEntry {
    session: Option<RawSession>,
    other_provider: Option<String>,
}

fn parse_chat_entry(entry: FileScanEntry, mtime_ms: i64) -> anyhow::Result<ParsedChatEntry> {
    let source_file_path = entry.stat_target.to_str().map(str::to_string);
    let Some(doc) = load_chat_document(&entry.stat_target) else {
        return Ok(ParsedChatEntry::default());
    };
    match classify_chat_provider(&doc) {
        ChatProvider::Copilot => {}
        ChatProvider::Other => {
            return Ok(ParsedChatEntry {
                other_provider: Some(entry.session_id),
                ..Default::default()
            });
        }
        ChatProvider::Unknown => return Ok(ParsedChatEntry::default()),
    }
    let parsed = messages_from_doc(&doc, mtime_ms, source_file_path.as_deref());
    if parsed.messages.is_empty() && parsed.events.is_empty() && parsed.usage_events.is_empty() {
        return Ok(ParsedChatEntry::default());
    }
    let started_at =
        first_timestamp(parsed.started_at, &parsed.messages, &parsed.usage_events, &parsed.events)
            .unwrap_or(0);
    let updated_at = Some(mtime_ms);
    let mut session = RawSession::search_only(
        entry.session_id,
        entry.directory,
        started_at,
        updated_at,
        None,
        parsed.messages,
    )
    .with_events(parsed.events, EVENT_PARSER_VERSION)
    .with_usage(parsed.usage_events, USAGE_PARSER_VERSION);
    session.source_file_path = source_file_path;
    session.custom_title = parsed.custom_title;
    session.metadata_parser_version = Some(METADATA_PARSER_VERSION);
    Ok(ParsedChatEntry { session: Some(session), other_provider: None })
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod usage_tests;
