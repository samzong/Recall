use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use tracing::warn;
use walkdir::WalkDir;

use super::{
    ACP_DIR, AntigravityAdapter, AntigravityScanData, CLI_DIR, DESKTOP_DIR,
    load_history_workspace_map, load_last_conversations_workspace_map,
    load_summaries_workspace_map, read_meta_cwd, resolve_transcript_path_checked,
    scan_for_sync_data,
};
use crate::adapters::file_scan::FileScanEntry;
use crate::adapters::file_scan::reconcile::{
    build_reconcile_plan, missing_indexed_root_issues, retain_live_indexed_paths,
    retain_outside_scanned_roots, unavailable_scan_output,
};
use crate::adapters::{AdapterSyncContext, InventoryIssue, SyncScanOutput, SyncScanResult};

pub(super) fn scan_for_sync_output(
    adapter: AntigravityAdapter,
    context: &AdapterSyncContext,
    since_ts: Option<i64>,
    include_events: bool,
    force: bool,
) -> anyhow::Result<SyncScanOutput> {
    let (roots, missing) = resolve_roots_for_sync(adapter)?;
    scan_roots_for_sync_output(&roots, &missing, adapter, context, since_ts, include_events, force)
}

pub(in crate::adapters) fn scan_roots_for_sync_output(
    roots: &[PathBuf],
    missing: &[PathBuf],
    adapter: AntigravityAdapter,
    context: &AdapterSyncContext,
    since_ts: Option<i64>,
    include_events: bool,
    force: bool,
) -> anyhow::Result<SyncScanOutput> {
    if roots.is_empty() {
        return Ok(unavailable_scan_output(context));
    }
    let mut combined = SyncScanResult::default();
    let mut live = HashSet::new();
    let mut live_files = HashSet::new();
    let mut issues = missing_indexed_root_issues(context, missing);
    context.scoped_force(force, || -> anyhow::Result<()> {
        for root_dir in roots {
            let brain_dir = root_dir.join("brain");
            if !brain_dir.exists() {
                issues.extend(missing_indexed_root_issues(context, &[brain_dir]));
            }
            let (scan_data, root_issues) = collect_antigravity_scan_data_with_issues(root_dir);
            issues.extend(root_issues);
            for entry in &scan_data.entries {
                live.insert(entry.session_id.clone());
                live_files.insert(entry.stat_target.clone());
            }
            let part = scan_for_sync_data(scan_data, adapter, context, since_ts, include_events)?;
            combined.absorb(part);
        }
        Ok(())
    })?;
    retain_live_indexed_paths(&mut live, context, &live_files);
    retain_outside_scanned_roots(&mut live, context, roots);
    Ok(SyncScanOutput { scan: combined, reconcile: Some(build_reconcile_plan(live, issues)) })
}

pub(super) fn collect_antigravity_scan_data_with_issues(
    root_dir: &Path,
) -> (AntigravityScanData, Vec<InventoryIssue>) {
    let mut issues = Vec::new();
    let brain_dir = root_dir.join("brain");
    match fs::metadata(&brain_dir) {
        Ok(meta) if meta.is_dir() => {}
        Ok(_) => {
            issues.push(InventoryIssue { path: brain_dir, category: std::io::ErrorKind::Other });
            return (
                AntigravityScanData {
                    entries: Vec::new(),
                    db_paths: HashMap::new(),
                    live_cascade_ids: HashSet::new(),
                    last_conversation_workspaces: HashMap::new(),
                },
                issues,
            );
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return (
                AntigravityScanData {
                    entries: Vec::new(),
                    db_paths: HashMap::new(),
                    live_cascade_ids: HashSet::new(),
                    last_conversation_workspaces: HashMap::new(),
                },
                issues,
            );
        }
        Err(error) => {
            issues.push(InventoryIssue { path: brain_dir, category: error.kind() });
            return (
                AntigravityScanData {
                    entries: Vec::new(),
                    db_paths: HashMap::new(),
                    live_cascade_ids: HashSet::new(),
                    last_conversation_workspaces: HashMap::new(),
                },
                issues,
            );
        }
    }

    let mut workspace_by_conversation = HashMap::new();
    let summaries_path = root_dir.join("conversation_summaries.db");
    match load_summaries_workspace_map(&summaries_path) {
        Ok(map) => workspace_by_conversation.extend(map),
        Err(err) => {
            crate::adapters::scan_cache::incomplete_read();
            warn!("failed to read Antigravity workspaces {}: {err}", summaries_path.display());
        }
    }
    let history_path = root_dir.join("history.jsonl");
    match load_history_workspace_map(&history_path) {
        Ok(map) => workspace_by_conversation.extend(map),
        Err(err) => {
            crate::adapters::scan_cache::incomplete_read();
            warn!("failed to read Antigravity workspaces {}: {err}", history_path.display());
        }
    }

    let last_conversations_path = root_dir.join("cache").join("last_conversations.json");
    let last_conversation_workspaces =
        match load_last_conversations_workspace_map(&last_conversations_path) {
            Ok(map) => map,
            Err(err) => {
                crate::adapters::scan_cache::incomplete_read();
                warn!(
                    "failed to read Antigravity workspaces {}: {err}",
                    last_conversations_path.display()
                );
                HashMap::new()
            }
        };

    let conversations_dir = root_dir.join("conversations");
    let mut db_paths = HashMap::new();
    let mut live_cascade_ids = HashSet::new();
    if conversations_dir.is_dir() {
        for walk_entry in WalkDir::new(&conversations_dir).min_depth(1).max_depth(1) {
            let walk_entry = match walk_entry {
                Ok(entry) => entry,
                Err(error) => {
                    issues.push(InventoryIssue {
                        path: error.path().unwrap_or(&conversations_dir).to_path_buf(),
                        category: error
                            .io_error()
                            .map_or(std::io::ErrorKind::Other, std::io::Error::kind),
                    });
                    continue;
                }
            };
            let path = walk_entry.path();
            if !path.is_file() {
                continue;
            }
            let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            if uuid::Uuid::try_parse(stem).is_err() {
                continue;
            }
            match path.extension().and_then(|e| e.to_str()) {
                Some("db") => {
                    if fs::metadata(path).is_ok_and(|m| m.len() > 0) {
                        live_cascade_ids.insert(stem.to_string());
                    }
                    db_paths.insert(stem.to_string(), path.to_path_buf());
                }
                Some("meta") => {
                    if let Some(cwd) = read_meta_cwd(path) {
                        workspace_by_conversation.entry(stem.to_string()).or_insert(cwd);
                    }
                }
                _ => {}
            }
        }
    }

    let mut entries = Vec::new();
    for walk_entry in WalkDir::new(&brain_dir).min_depth(1).max_depth(1) {
        let walk_entry = match walk_entry {
            Ok(entry) => entry,
            Err(error) => {
                issues.push(InventoryIssue {
                    path: error.path().unwrap_or(&brain_dir).to_path_buf(),
                    category: error
                        .io_error()
                        .map_or(std::io::ErrorKind::Other, std::io::Error::kind),
                });
                continue;
            }
        };
        let path = walk_entry.path();
        if !path.is_dir() {
            continue;
        }

        let Some(conversation_id) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        if uuid::Uuid::try_parse(conversation_id).is_err() {
            continue;
        }

        let transcript_path = match resolve_transcript_path_checked(path) {
            Ok(Some(transcript_path)) => transcript_path,
            Ok(None) => continue,
            Err(issue) => {
                issues.push(issue);
                continue;
            }
        };

        entries.push(FileScanEntry {
            session_id: conversation_id.to_string(),
            stat_target: transcript_path,
            directory: workspace_by_conversation.get(conversation_id).cloned(),
        });
    }

    (
        AntigravityScanData { entries, db_paths, live_cascade_ids, last_conversation_workspaces },
        issues,
    )
}

fn resolve_roots_for_sync(
    adapter: AntigravityAdapter,
) -> anyhow::Result<(Vec<PathBuf>, Vec<PathBuf>)> {
    let home = crate::dirs::home_dir().ok_or_else(|| anyhow::anyhow!("no home dir"))?;
    let candidates: &[&str] = match adapter {
        AntigravityAdapter::Cli => &[CLI_DIR, ACP_DIR],
        AntigravityAdapter::Desktop => &[DESKTOP_DIR],
    };
    let mut roots = Vec::new();
    let mut missing = Vec::new();
    for rel in candidates {
        let dir = home.join(rel);
        if dir.is_dir() {
            roots.push(dir);
        } else {
            missing.push(dir);
        }
    }
    Ok((roots, missing))
}
