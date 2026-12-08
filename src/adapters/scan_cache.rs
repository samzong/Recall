use std::collections::HashSet;
use std::path::PathBuf;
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
}

impl ScanPlan {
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
