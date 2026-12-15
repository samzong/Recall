use std::collections::HashSet;
use std::io;
use std::path::{Path, PathBuf};

use crate::adapters::{
    AdapterSyncContext, InventoryIssue, ReconcilePlan, SyncScanOutput, SyncScanResult,
};

pub(crate) fn retain_live_indexed_paths(
    live: &mut HashSet<String>,
    context: &AdapterSyncContext,
    live_files: &HashSet<PathBuf>,
) {
    if live_files.is_empty() {
        return;
    }
    let mut canonical_files: Option<HashSet<PathBuf>> = None;
    for indexed in context.session_paths() {
        if live.contains(&indexed.source_id) {
            continue;
        }
        let Some(path) = indexed.source_file_path.as_deref().map(Path::new) else {
            continue;
        };
        if live_files.contains(path) {
            live.insert(indexed.source_id.clone());
            continue;
        }
        let canonical = canonical_files.get_or_insert_with(|| {
            live_files.iter().filter_map(|file| std::fs::canonicalize(file).ok()).collect()
        });
        if std::fs::canonicalize(path).ok().is_some_and(|resolved| canonical.contains(&resolved)) {
            live.insert(indexed.source_id.clone());
        }
    }
}

pub(crate) fn retain_outside_scanned_roots(
    live: &mut HashSet<String>,
    context: &AdapterSyncContext,
    scanned_roots: &[PathBuf],
) {
    if scanned_roots.is_empty() {
        return;
    }
    let mut canonical_roots: Option<Vec<PathBuf>> = None;
    for indexed in context.session_paths() {
        if live.contains(&indexed.source_id) {
            continue;
        }
        let Some(path) = indexed.source_file_path.as_deref().map(Path::new) else {
            continue;
        };
        if scanned_roots.iter().any(|root| path.starts_with(root)) {
            continue;
        }
        let roots = canonical_roots.get_or_insert_with(|| {
            scanned_roots.iter().map(|root| resolve_path_for_prefix(root)).collect()
        });
        let resolved = resolve_path_for_prefix(path);
        if !roots.iter().any(|root| resolved.starts_with(root)) {
            live.insert(indexed.source_id.clone());
        }
    }
}

fn resolve_path_for_prefix(path: &Path) -> PathBuf {
    if let Ok(resolved) = std::fs::canonicalize(path) {
        return resolved;
    }
    let mut tail = Vec::new();
    let mut current = path;
    while let Some(name) = current.file_name() {
        tail.push(name.to_os_string());
        let Some(parent) = current.parent() else {
            return path.to_path_buf();
        };
        if let Ok(mut resolved) = std::fs::canonicalize(parent) {
            for part in tail.into_iter().rev() {
                resolved.push(part);
            }
            return resolved;
        }
        current = parent;
    }
    path.to_path_buf()
}

pub(crate) fn missing_indexed_root_issues(
    context: &AdapterSyncContext,
    missing_roots: &[PathBuf],
) -> Vec<InventoryIssue> {
    let mut issues = Vec::new();
    for root in missing_roots {
        let resolved = root
            .parent()
            .and_then(|parent| std::fs::canonicalize(parent).ok())
            .and_then(|parent| root.file_name().map(|name| parent.join(name)))
            .unwrap_or_else(|| root.clone());
        let had_indexed = context.session_paths().any(|indexed| {
            indexed
                .source_file_path
                .as_deref()
                .map(Path::new)
                .is_some_and(|path| path.starts_with(root) || path.starts_with(&resolved))
        });
        if had_indexed {
            issues.push(InventoryIssue { path: root.clone(), category: io::ErrorKind::NotFound });
        }
    }
    issues
}

pub(crate) fn unavailable_scan_output(context: &AdapterSyncContext) -> SyncScanOutput {
    let scan = SyncScanResult::default();
    if context.has_existing_sessions() {
        SyncScanOutput { scan, reconcile: Some(ReconcilePlan::UnavailableInventory(Vec::new())) }
    } else {
        SyncScanOutput { scan, reconcile: None }
    }
}

pub(crate) fn build_reconcile_plan(
    live: HashSet<String>,
    issues: Vec<InventoryIssue>,
) -> ReconcilePlan {
    if issues.is_empty() {
        ReconcilePlan::CompleteLiveSet(live)
    } else {
        ReconcilePlan::PartialInventory(issues)
    }
}
