use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, UNIX_EPOCH};

#[derive(Clone)]
pub(crate) struct ScanFile {
    pub(crate) path: PathBuf,
    pub(crate) parent: PathBuf,
    pub(crate) mtime_ns: i64,
    pub(crate) size: u64,
    pub(crate) ino: u64,
    pub(crate) source_ids: Vec<String>,
}

impl ScanFile {
    pub(crate) fn snapshot(&self) -> Option<super::file_scan::FileMetadataSnapshot> {
        Some(super::file_scan::FileMetadataSnapshot::from_cached(
            UNIX_EPOCH.checked_add(Duration::from_nanos(self.mtime_ns.try_into().ok()?))?,
            self.size,
        ))
    }

    pub(crate) fn is_dirty(&self) -> bool {
        self.mtime_ns < 0
    }

    pub(crate) fn mark_dirty(&mut self) {
        self.mtime_ns = -1;
        self.size = 0;
        self.ino = 0;
    }
}

#[derive(Clone)]
pub(crate) struct ScanRoot {
    pub(crate) path: PathBuf,
    pub(crate) device_uuid: String,
    pub(crate) ino: u64,
    pub(crate) parser_signature: String,
    pub(crate) since_id: u64,
    pub(crate) last_full_scan_ms: i64,
    pub(crate) files: Vec<ScanFile>,
}

#[derive(Default)]
pub(crate) struct ScanPlan {
    pub(crate) roots: Vec<ScanRoot>,
    pub(crate) changed_sources: HashSet<String>,
    pub(crate) issues: Vec<super::InventoryIssue>,
    pub(crate) force: bool,
    pub(crate) dirty_sources: Mutex<HashSet<String>>,
}

impl ScanPlan {
    pub(crate) fn record_dirty_source(&self, source_id: &str) {
        self.dirty_sources
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(source_id.to_string());
    }

    pub(crate) fn persisted_roots(&self) -> Vec<ScanRoot> {
        let dirty = self.dirty_sources.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut roots = self.roots.clone();
        if dirty.is_empty() {
            return roots;
        }
        for root in &mut roots {
            for file in &mut root.files {
                if file.source_ids.iter().any(|id| dirty.contains(id)) {
                    file.mark_dirty();
                }
            }
        }
        roots
    }

    pub(crate) fn reconcile(&self) -> super::ReconcilePlan {
        if self.issues.is_empty() {
            super::ReconcilePlan::CompleteLiveSet(
                self.roots
                    .iter()
                    .flat_map(|root| &root.files)
                    .flat_map(|file| file.source_ids.iter().cloned())
                    .collect(),
            )
        } else {
            super::ReconcilePlan::PartialInventory(self.issues.clone())
        }
    }
}
