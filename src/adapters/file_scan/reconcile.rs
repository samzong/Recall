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
    let canonical_files: HashSet<PathBuf> =
        live_files.iter().filter_map(|path| std::fs::canonicalize(path).ok()).collect();
    for indexed in context.session_paths() {
        let Some(path) = indexed.source_file_path.as_deref().map(Path::new) else {
            continue;
        };
        if live_files.contains(path)
            || std::fs::canonicalize(path)
                .ok()
                .is_some_and(|resolved| canonical_files.contains(&resolved))
        {
            live.insert(indexed.source_id.clone());
        }
    }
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
