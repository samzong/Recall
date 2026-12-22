use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, UNIX_EPOCH};

thread_local! {
    static INCOMPLETE_READS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

pub(crate) fn incomplete_read() {
    INCOMPLETE_READS.set(INCOMPLETE_READS.get().wrapping_add(1));
}

pub(crate) fn check_io(err: &std::io::Error) {
    if err.kind() != std::io::ErrorKind::NotFound {
        incomplete_read();
    }
}

pub(crate) fn check_query(err: &rusqlite::Error) {
    if !matches!(err, rusqlite::Error::QueryReturnedNoRows) {
        incomplete_read();
    }
}

#[cfg(unix)]
pub(crate) fn incomplete_reads() -> u64 {
    INCOMPLETE_READS.get()
}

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

#[derive(Clone, Default)]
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
    pub(crate) codex_titles: Option<std::collections::HashMap<String, String>>,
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

#[cfg(unix)]
pub(crate) use target::{Stamp, TargetFiles, stamp};

#[cfg(unix)]
mod target {
    use std::{
        cell::RefCell,
        collections::BTreeMap,
        fs,
        io::ErrorKind,
        os::unix::fs::MetadataExt,
        path::{Path, PathBuf},
    };

    #[derive(serde::Serialize, serde::Deserialize, PartialEq, Eq)]
    pub(crate) struct Stamp(u64, u64, u64, i64, i64, i64, i64, u32);

    impl Stamp {
        pub(crate) fn is_dir(&self) -> bool {
            self.7 & 0o170000 == 0o040000
        }

        pub(crate) fn is_empty(&self) -> bool {
            self.2 == 0
        }
    }

    impl From<&fs::Metadata> for Stamp {
        fn from(m: &fs::Metadata) -> Self {
            Stamp(
                m.dev(),
                m.ino(),
                m.len(),
                m.mtime(),
                m.mtime_nsec(),
                m.ctime(),
                m.ctime_nsec(),
                m.mode(),
            )
        }
    }

    pub(crate) fn stamp(path: &Path) -> std::io::Result<Option<Stamp>> {
        match fs::metadata(path) {
            Ok(m) => Ok(Some(Stamp::from(&m))),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }

    #[derive(Default)]
    pub(crate) struct TargetFiles {
        pub(crate) rollouts: Option<super::ScanPlan>,
        pub(crate) previous: BTreeMap<PathBuf, Option<Stamp>>,
        pub(crate) current: RefCell<BTreeMap<PathBuf, Option<Stamp>>>,
    }

    impl TargetFiles {
        pub(crate) fn observe(&self, path: &Path) {
            match stamp(path) {
                Ok(value) => {
                    self.current.borrow_mut().insert(path.to_owned(), value);
                }
                Err(_) => super::incomplete_read(),
            }
        }
        pub(crate) fn changed(&self) -> bool {
            let current = self.current.borrow();
            !self.previous.is_empty()
                && (current.iter().any(|(path, value)| {
                    value.as_ref() != self.previous.get(path).and_then(Option::as_ref)
                }) || self
                    .previous
                    .iter()
                    .any(|(path, value)| value.is_some() && !current.contains_key(path)))
        }
    }
}
