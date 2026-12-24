use std::path::{Path, PathBuf};

use anyhow::Result;

use super::file_scan::{
    FileMetadataSnapshot, FileScanEntry, FileScanOptions, FileScanSnapshot, file_metadata_snapshot,
    run_file_scan_with_options_and_snapshot, stat_mtime_ms,
};
use super::{AdapterSyncContext, RawSession, ScanSettings, SyncScanResult};

macro_rules! adapter_spec {
    (
        $adapter:ident {
            id: $id:expr,
            label: $label:expr,
            $(usage_version: $usage_version:expr,)?
            $(resume: |$rid:ident| $resume:expr,)?
            $(resume_for_session: |$rsid:ident, $rpath:ident| $rsess:expr,)?
            $(app: |$aid:ident| $app:expr,)?
            $(start: |$sprompt:ident| $start:expr,)?
            scan($ctx:ident, $settings:pat) $scan:block
        }
    ) => {
        pub(crate) struct $adapter;

        impl SourceAdapter for $adapter {
            fn id(&self) -> &str { $id }
            fn label(&self) -> &str { $label }
            $(fn usage_parser_version(&self) -> Option<u32> { Some($usage_version) })?
            fn resume_command(&self, source_id: &str) -> Option<ResumeCommand> {
                adapter_spec!(@resume source_id $(, |$rid| $resume)?)
            }
            $(fn resume_command_for_session(
                &self,
                $rsid: &str,
                $rpath: Option<&str>,
            ) -> Option<ResumeCommand> { $rsess })?
            $(fn app_command(&self, $aid: &str) -> Option<ResumeCommand> { $app })?
            $(fn start_command(&self, $sprompt: String) -> Option<ResumeCommand> { $start })?
            fn scan(
                &self,
                $ctx: &AdapterSyncContext,
                $settings: ScanSettings,
            ) -> anyhow::Result<SyncScanOutput> $scan
        }
    };
    (@resume $id:ident) => {{ let _ = $id; None }};
    (@resume $id:ident, |$rid:ident| $resume:expr) => {{ let $rid = $id; $resume }};
}

#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct ScanVersions {
    pub(crate) usage: Option<u32>,
    pub(crate) event: Option<u32>,
    pub(crate) metadata: Option<u32>,
    pub(crate) metadata_requires_events: bool,
    pub(crate) buffered: bool,
}

impl ScanVersions {
    pub(crate) const EMPTY: Self = Self {
        usage: None,
        event: None,
        metadata: None,
        metadata_requires_events: false,
        buffered: false,
    };
}

pub(crate) fn single_file_snapshot(
    entry: &FileScanEntry,
) -> Option<FileScanSnapshot<FileMetadataSnapshot>> {
    let snapshot = file_metadata_snapshot(&entry.stat_target)?;
    Some(FileScanSnapshot::new(snapshot.mtime_ms()?, snapshot))
}

pub(crate) type MultiFileFingerprint = Vec<(PathBuf, Option<FileMetadataSnapshot>)>;

pub(crate) fn primary_and_sidecars_snapshot(
    primary: &Path,
    sidecars: impl IntoIterator<Item = PathBuf>,
) -> Option<FileScanSnapshot<MultiFileFingerprint>> {
    let primary_snap = file_metadata_snapshot(primary)?;
    let mut mtime_ms = primary_snap.mtime_ms()?;
    let mut files = vec![(primary.to_path_buf(), Some(primary_snap))];
    for path in sidecars {
        let snap = file_metadata_snapshot(&path);
        if let Some(sidecar_mtime) = snap.as_ref().and_then(FileMetadataSnapshot::mtime_ms) {
            mtime_ms = mtime_ms.max(sidecar_mtime);
        }
        files.push((path, snap));
    }
    Some(FileScanSnapshot::new(mtime_ms, files))
}

pub(crate) fn mtime_only_snapshot(entry: &FileScanEntry) -> Option<FileScanSnapshot<()>> {
    stat_mtime_ms(&entry.stat_target).map(|mtime_ms| FileScanSnapshot::new(mtime_ms, ()))
}

pub(crate) fn scan_entries<I, F, S, T>(
    context: &AdapterSyncContext,
    settings: ScanSettings,
    versions: ScanVersions,
    entries: I,
    snapshot_fn: S,
    parse_fn: F,
) -> Result<SyncScanResult>
where
    I: IntoIterator<Item = FileScanEntry>,
    F: Fn(FileScanEntry, i64, bool) -> Result<Option<RawSession>>,
    S: Fn(&FileScanEntry) -> Option<FileScanSnapshot<T>>,
    T: PartialEq,
{
    let include_events = settings.include_events || settings.force;
    let options = FileScanOptions {
        stream_sessions: !versions.buffered,
        usage_parser_version: versions.usage,
        event_parser_version: include_events.then_some(versions.event).flatten(),
        metadata_parser_version: (!versions.metadata_requires_events || include_events)
            .then_some(versions.metadata)
            .flatten(),
    };
    context.scoped_force(settings.force, || {
        run_file_scan_with_options_and_snapshot(
            context,
            settings.since_ts,
            options,
            entries,
            snapshot_fn,
            |entry, mtime_ms| parse_fn(entry, mtime_ms, include_events),
        )
    })
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::*;
    use crate::adapters::RawMessage;
    use crate::adapters::test_support::{
        existing_session, seed_empty_event_state, seed_empty_usage_state, store as setup_store,
    };
    use crate::types::Role;

    #[test]
    fn scan_entries_forces_reparse_when_settings_force_is_true() {
        let store = setup_store();
        let mut file = tempfile::NamedTempFile::new().unwrap();
        writeln!(file, "dummy").unwrap();
        let path = file.path().to_path_buf();
        let mtime_ms = stat_mtime_ms(&path).unwrap();
        store.insert_session(&existing_session("test-source", "sess-force", mtime_ms, 1)).unwrap();
        seed_empty_usage_state(&store, "test-source", "sess-force", 1, Some(mtime_ms));
        seed_empty_event_state(&store, "test-source", "sess-force", 1, Some(mtime_ms));
        let entry =
            FileScanEntry { session_id: "sess-force".into(), stat_target: path, directory: None };
        let versions = ScanVersions { usage: Some(1), event: Some(1), ..Default::default() };
        let res = scan_entries(
            &AdapterSyncContext::from_store_for_test(&store, "test-source").unwrap(),
            ScanSettings::FULL,
            versions,
            vec![entry],
            single_file_snapshot,
            |e, m, ev| {
                let msg = vec![RawMessage::new(Role::User, "hi", Some(m))];
                Ok(ev.then(|| RawSession::search_only(&e.session_id, None, m, Some(m), None, msg)))
            },
        )
        .unwrap();
        assert_eq!((res.stats.parsed, res.stats.skipped_sessions, res.sessions.len()), (1, 0, 1));
    }

    #[test]
    fn primary_and_sidecars_tracks_missing_and_newer_sidecar() {
        let dir = tempfile::tempdir().unwrap();
        let primary = dir.path().join("primary.jsonl");
        let sidecar = dir.path().join("sidecar.json");
        assert!(primary_and_sidecars_snapshot(&primary, [sidecar.clone()]).is_none());

        std::fs::write(&primary, "a\n").unwrap();
        let before = primary_and_sidecars_snapshot(&primary, [sidecar.clone()]).unwrap();
        std::fs::write(&sidecar, "{}\n").unwrap();
        let after = primary_and_sidecars_snapshot(&primary, [sidecar]).unwrap();
        assert_ne!(before, after);
        assert!(after.effective_mtime_ms() >= before.effective_mtime_ms());
    }
}
