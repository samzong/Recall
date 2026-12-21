use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::Result;

use super::SyncJob;
use crate::adapters::InventoryIssue;
use crate::adapters::codex;
use crate::adapters::scan_cache::{ScanFile, ScanPlan, ScanRoot};
use crate::project_scope::ProjectScope;

#[cfg(target_os = "macos")]
#[expect(unsafe_code, reason = "Bind Core Foundation and FSEvents for change tracking")]
mod fsevents;
#[cfg(target_os = "macos")]
pub(super) use fsevents::current_event_id;

impl SyncJob {
    pub(super) fn prepare_scan_plan(&self, source: &str) -> Result<Option<Arc<ScanPlan>>> {
        if source != "codex"
            || self.options.target_session.is_some()
            || self.options.backfill_events
            || self.options.usage_only
            || !matches!(self.options.scope, ProjectScope::Global)
        {
            return Ok(None);
        }
        let Some(base) = codex::resolve_codex_dir()? else { return Ok(None) };
        self.prepare_scan_plan_for_dir(source, &base)
    }

    pub(super) fn prepare_scan_plan_for_dir(
        &self,
        source: &str,
        base: &Path,
    ) -> Result<Option<Arc<ScanPlan>>> {
        let mut plan = ScanPlan { force: self.options.force, ..Default::default() };
        let signature = codex::scan_parser_signature();
        let mut sampled = HashSet::new();
        for path in [base.join("sessions"), base.join("archived_sessions")] {
            let path = match std::fs::canonicalize(&path) {
                Ok(path) => path,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    let resolved = path
                        .parent()
                        .and_then(|parent| std::fs::canonicalize(parent).ok())
                        .and_then(|parent| path.file_name().map(|name| parent.join(name)))
                        .unwrap_or_else(|| path.clone());
                    let previously_present = self.store.scan_root(source, &resolved)?.is_some()
                        || self.store.session_paths_for_source(source)?.iter().any(|session| {
                            session.source_file_path.as_ref().is_some_and(|file| {
                                Path::new(file).starts_with(&resolved)
                                    || Path::new(file).starts_with(&path)
                            })
                        });
                    if previously_present {
                        plan.issues.push(InventoryIssue { path, category: error.kind() });
                    }
                    continue;
                }
                Err(error) => {
                    plan.issues.push(InventoryIssue { path, category: error.kind() });
                    continue;
                }
            };
            let metadata = match std::fs::metadata(&path) {
                Ok(metadata) => metadata,
                Err(error) => {
                    plan.issues.push(InventoryIssue { path, category: error.kind() });
                    continue;
                }
            };
            let (device_uuid, ino, barrier) = identity(&path, &metadata).unwrap_or_default();
            let cached = self.store.scan_root(source, &path)?;
            let now = jiff::Timestamp::now().as_millisecond();
            let events = cached
                .as_ref()
                .filter(|root| {
                    !self.options.force
                        && (self.since_ts.is_some() || self.path_excluder.is_some())
                        && !device_uuid.is_empty()
                        && root.device_uuid == device_uuid
                        && root.ino == ino
                        && root.parser_signature == signature
                        && root.since_id <= barrier
                        && root.since_id > 0
                        && now >= root.last_full_scan_ms
                        && now.abs_diff(root.last_full_scan_ms) < 86_400_000
                })
                .and_then(|root| replay(&path, root.since_id).ok());
            let mut root = ScanRoot {
                path: path.clone(),
                device_uuid,
                ino,
                parser_signature: signature.clone(),
                since_id: barrier,
                last_full_scan_ms: now,
                files: Vec::new(),
            };
            let old_files: HashMap<_, _> = cached
                .as_ref()
                .map_or_default(|r| r.files.iter().map(|f| (f.path.clone(), f)).collect());
            if let (Some(events), Some(cached)) = (events, cached.as_ref()) {
                if let Some(partitions) = partitions(&path, events) {
                    root.last_full_scan_ms = cached.last_full_scan_ms;
                    root.files = cached
                        .files
                        .iter()
                        .filter(|file| {
                            !partitions.iter().any(|(dir, recursive)| {
                                if *recursive {
                                    file.path.starts_with(dir)
                                } else {
                                    file.parent == *dir
                                }
                            })
                        })
                        .cloned()
                        .collect();
                    let retained = root.files.len();
                    for (dir, recursive) in &partitions {
                        enumerate(dir, *recursive, &mut root.files, &mut plan.issues);
                    }
                    sampled.extend(root.files[retained..].iter().map(|file| file.path.clone()));
                    tracing::debug!(root=%path.display(),cached_files=cached.files.len(),partitions=partitions.len(),"scan cache replay");
                } else {
                    enumerate(&path, true, &mut root.files, &mut plan.issues);
                    sampled.extend(root.files.iter().map(|file| file.path.clone()));
                }
            } else {
                enumerate(&path, true, &mut root.files, &mut plan.issues);
                sampled.extend(root.files.iter().map(|file| file.path.clone()));
                tracing::debug!(root=%path.display(),files=root.files.len(),"scan cache full enumeration");
            }
            if cached.is_some() {
                for file in &root.files {
                    if old_files.get(&file.path).is_none_or(|old| {
                        old.mtime_ns != file.mtime_ns
                            || old.size != file.size
                            || old.ino != file.ino
                    }) {
                        plan.changed_sources.extend(file.source_ids.iter().cloned());
                    }
                }
                let live: HashSet<_> = root.files.iter().map(|f| &f.path).collect();
                for file in old_files.values().filter(|f| !live.contains(&f.path)) {
                    plan.changed_sources.extend(file.source_ids.iter().cloned());
                }
            }
            if let Ok(current) = std::fs::metadata(&path) {
                if identity(&path, &current)
                    .is_ok_and(|(uuid, ino, _)| uuid != root.device_uuid || ino != root.ino)
                {
                    plan.issues.push(InventoryIssue {
                        path: path.clone(),
                        category: std::io::ErrorKind::Other,
                    });
                }
            } else {
                plan.issues.push(InventoryIssue {
                    path: path.clone(),
                    category: std::io::ErrorKind::NotFound,
                });
            }
            plan.roots.push(root);
        }
        for root in &mut plan.roots {
            let mut i = 0;
            while i < root.files.len() {
                let was_dirty = root.files[i].is_dirty();
                let needs_refresh = !sampled.contains(&root.files[i].path)
                    && (was_dirty
                        || root.files[i]
                            .source_ids
                            .iter()
                            .any(|id| plan.changed_sources.contains(id)));
                if needs_refresh {
                    match std::fs::metadata(&root.files[i].path)
                        .and_then(|meta| file_record(&root.files[i].path, &meta))
                    {
                        Ok(Some(current)) => {
                            if was_dirty {
                                plan.changed_sources.extend(current.source_ids.iter().cloned());
                            }
                            sampled.insert(current.path.clone());
                            root.files[i] = current;
                        }
                        Ok(None) => plan.issues.push(InventoryIssue {
                            path: root.files[i].path.clone(),
                            category: std::io::ErrorKind::InvalidData,
                        }),
                        Err(error) if was_dirty && error.kind() == std::io::ErrorKind::NotFound => {
                            let removed = root.files.swap_remove(i);
                            plan.changed_sources.extend(removed.source_ids);
                            continue;
                        }
                        Err(error) => plan.issues.push(InventoryIssue {
                            path: root.files[i].path.clone(),
                            category: error.kind(),
                        }),
                    }
                }
                i += 1;
            }
        }
        tracing::debug!(
            sampled_files = sampled.len(),
            cached_files = plan
                .roots
                .iter()
                .map(|root| root.files.len())
                .sum::<usize>()
                .saturating_sub(sampled.len()),
            "scan cache inventory"
        );
        Ok(Some(Arc::new(plan)))
    }
}

#[cfg(target_os = "macos")]
fn identity(path: &Path, metadata: &std::fs::Metadata) -> Result<(String, u64, u64)> {
    fsevents::identity(path, metadata)
}
#[cfg(not(target_os = "macos"))]
fn identity(_: &Path, _: &std::fs::Metadata) -> Result<(String, u64, u64)> {
    anyhow::bail!("persistent events are unavailable")
}
#[cfg(target_os = "macos")]
fn replay(path: &Path, since: u64) -> Result<Vec<(PathBuf, bool)>> {
    fsevents::replay(path, since)
}
#[cfg(not(target_os = "macos"))]
fn replay(_: &Path, _: u64) -> Result<Vec<(PathBuf, bool)>> {
    anyhow::bail!("persistent events are unavailable")
}

fn partitions(root: &Path, events: Vec<(PathBuf, bool)>) -> Option<Vec<(PathBuf, bool)>> {
    let mut dirs = Vec::new();
    for (path, subtree) in events {
        if !path.starts_with(root) {
            return None;
        }
        if subtree && (path == root || !path.is_dir()) {
            return None;
        }
        let dir = if subtree { path.clone() } else { path.parent()?.to_path_buf() };
        if !dir.starts_with(root) {
            return None;
        }
        dirs.push((dir, subtree));
        if path.is_dir() {
            dirs.push((path, true));
        }
    }
    dirs.sort();
    dirs.dedup();
    let all = dirs.clone();
    dirs.retain(|(dir, recursive)| {
        !all.iter().any(|(other, r)| *r && dir.starts_with(other) && (dir != other || !recursive))
    });
    Some(dirs)
}

fn enumerate(
    path: &Path,
    recursive: bool,
    files: &mut Vec<ScanFile>,
    issues: &mut Vec<InventoryIssue>,
) {
    let walker =
        walkdir::WalkDir::new(path).min_depth(1).max_depth(if recursive { usize::MAX } else { 1 });
    for entry in walker {
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => {
                issues.push(InventoryIssue {
                    path: error.path().unwrap_or(path).to_path_buf(),
                    category: error
                        .io_error()
                        .map_or(std::io::ErrorKind::Other, std::io::Error::kind),
                });
                continue;
            }
        };
        if entry.file_type().is_symlink() {
            issues.push(InventoryIssue {
                path: entry.path().to_path_buf(),
                category: std::io::ErrorKind::Unsupported,
            });
        }
        if codex::scan_source_ids(entry.path()).is_empty() {
            continue;
        }
        if entry.path().to_str().is_none() {
            issues.push(InventoryIssue {
                path: entry.path().to_path_buf(),
                category: std::io::ErrorKind::InvalidInput,
            });
        }
        match std::fs::metadata(entry.path()).and_then(|meta| file_record(entry.path(), &meta)) {
            Ok(Some(file)) => files.push(file),
            Ok(None) => {}
            Err(error) => issues
                .push(InventoryIssue { path: entry.path().to_path_buf(), category: error.kind() }),
        }
    }
}

pub(super) fn file_record(
    path: &Path,
    meta: &std::fs::Metadata,
) -> std::io::Result<Option<ScanFile>> {
    if !meta.is_file() {
        return Ok(None);
    }
    let modified =
        meta.modified()?.duration_since(std::time::UNIX_EPOCH).map_err(std::io::Error::other)?;
    #[cfg(unix)]
    let ino = {
        use std::os::unix::fs::MetadataExt;
        meta.ino()
    };
    #[cfg(not(unix))]
    let ino = 0;
    Ok(Some(ScanFile {
        path: path.to_path_buf(),
        parent: path.parent().unwrap_or(path).to_path_buf(),
        mtime_ns: modified.as_nanos().try_into().map_err(std::io::Error::other)?,
        size: meta.len(),
        ino,
        source_ids: codex::scan_source_ids(path),
    }))
}
