use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub(crate) mod reconcile;

use anyhow::Result;
use tracing::debug;

use crate::adapters::sync_state::parser_state_is_current_for_mtime;
use crate::adapters::{
    AdapterSyncContext, RawSession, SourceObservation, SyncScanResult, SyncScanStats,
};

#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct FileScanOptions {
    pub(crate) usage_parser_version: Option<u32>,
    pub(crate) event_parser_version: Option<u32>,
    pub(crate) metadata_parser_version: Option<u32>,
    pub(crate) stream_sessions: bool,
}

#[derive(Clone)]
pub(crate) struct FileScanEntry {
    pub(crate) session_id: String,
    pub(crate) stat_target: PathBuf,
    pub(crate) directory: Option<String>,
}

impl FileScanEntry {
    pub(super) fn parsed<T>(&self, result: Result<T>) -> Result<Option<T>> {
        match result {
            Ok(value) => Ok(Some(value)),
            Err(error) if super::is_read_failure(&error) => {
                Err(error.context(format!("failed to read {}", self.stat_target.display())))
            }
            Err(error) => {
                tracing::warn!("failed to parse {}: {error}", self.stat_target.display());
                Ok(None)
            }
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct FileScanSnapshot<T> {
    effective_mtime_ms: i64,
    fingerprint: T,
    requires_parse: bool,
}

impl<T> FileScanSnapshot<T> {
    pub(crate) fn new(effective_mtime_ms: i64, fingerprint: T) -> Self {
        Self { effective_mtime_ms, fingerprint, requires_parse: false }
    }

    pub(crate) fn requiring_parse(mut self, requires_parse: bool) -> Self {
        self.requires_parse = requires_parse;
        self
    }

    pub(crate) fn effective_mtime_ms(&self) -> i64 {
        self.effective_mtime_ms
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FileMetadataSnapshot {
    modified: SystemTime,
    len: u64,
}

impl FileMetadataSnapshot {
    pub(crate) fn from_cached(modified: SystemTime, len: u64) -> Self {
        Self { modified, len }
    }

    pub(crate) fn from_metadata(metadata: &fs::Metadata) -> Option<Self> {
        Some(Self { modified: metadata.modified().ok()?, len: metadata.len() })
    }

    pub(crate) fn modified(&self) -> SystemTime {
        self.modified
    }

    pub(crate) fn mtime_ms(&self) -> Option<i64> {
        let duration = self.modified.duration_since(UNIX_EPOCH).ok()?;
        i64::try_from(duration.as_millis()).ok()
    }

    pub(crate) fn len(&self) -> u64 {
        self.len
    }
}

pub(crate) fn run_file_scan_with_options<I, F>(
    context: &AdapterSyncContext,
    since_ts: Option<i64>,
    options: FileScanOptions,
    entries: I,
    parse_fn: F,
) -> Result<SyncScanResult>
where
    I: IntoIterator<Item = FileScanEntry>,
    F: Fn(FileScanEntry, i64) -> Result<Option<RawSession>>,
{
    run_file_scan_with_options_and_mtime(
        context,
        since_ts,
        options,
        entries,
        |entry| stat_mtime_ms(&entry.stat_target),
        parse_fn,
    )
}

pub(crate) fn run_file_scan_with_options_and_mtime<I, F, M>(
    context: &AdapterSyncContext,
    since_ts: Option<i64>,
    options: FileScanOptions,
    entries: I,
    mtime_fn: M,
    parse_fn: F,
) -> Result<SyncScanResult>
where
    I: IntoIterator<Item = FileScanEntry>,
    F: Fn(FileScanEntry, i64) -> Result<Option<RawSession>>,
    M: Fn(&FileScanEntry) -> Option<i64>,
{
    run_file_scan_with_observations(
        context,
        since_ts,
        options,
        entries,
        |entry| mtime_fn(entry).map(|mtime_ms| FileScanSnapshot::new(mtime_ms, ())),
        |entry, mtime_ms, _| Ok((parse_fn(entry, mtime_ms)?, true)),
    )
}

pub(crate) fn run_file_scan_with_options_and_snapshot<I, F, S, T>(
    context: &AdapterSyncContext,
    since_ts: Option<i64>,
    options: FileScanOptions,
    entries: I,
    snapshot_fn: S,
    parse_fn: F,
) -> Result<SyncScanResult>
where
    I: IntoIterator<Item = FileScanEntry>,
    F: Fn(FileScanEntry, i64) -> Result<Option<RawSession>>,
    S: Fn(&FileScanEntry) -> Option<FileScanSnapshot<T>>,
    T: PartialEq,
{
    run_file_scan_with_cached_snapshot(
        context,
        since_ts,
        options,
        entries,
        &snapshot_fn,
        &snapshot_fn,
        parse_fn,
    )
}

pub(crate) fn run_file_scan_with_cached_snapshot<I, F, S, R, T>(
    context: &AdapterSyncContext,
    since_ts: Option<i64>,
    options: FileScanOptions,
    entries: I,
    snapshot_fn: S,
    revalidate_fn: R,
    parse_fn: F,
) -> Result<SyncScanResult>
where
    I: IntoIterator<Item = FileScanEntry>,
    F: Fn(FileScanEntry, i64) -> Result<Option<RawSession>>,
    S: Fn(&FileScanEntry) -> Option<FileScanSnapshot<T>>,
    R: Fn(&FileScanEntry) -> Option<FileScanSnapshot<T>>,
    T: PartialEq,
{
    run_file_scan_with_observations(
        context,
        since_ts,
        options,
        entries,
        |entry| snapshot_fn(entry),
        |entry, mtime_ms, before| {
            let revalidate_entry = entry.clone();
            let raw = parse_fn(entry, mtime_ms)?;
            let stable = revalidate_fn(&revalidate_entry).as_ref() == Some(&before);
            if !stable {
                debug!(
                    "skipping unstable {} session {}: source files changed while parsing ({})",
                    context.source(),
                    revalidate_entry.session_id,
                    revalidate_entry.stat_target.display()
                );
            }
            Ok((raw, stable))
        },
    )
}

fn run_file_scan_with_observations<I, F, S, T>(
    context: &AdapterSyncContext,
    since_ts: Option<i64>,
    options: FileScanOptions,
    entries: I,
    snapshot_fn: S,
    parse_fn: F,
) -> Result<SyncScanResult>
where
    I: IntoIterator<Item = FileScanEntry>,
    F: Fn(FileScanEntry, i64, FileScanSnapshot<T>) -> Result<(Option<RawSession>, bool)>,
    S: Fn(&FileScanEntry) -> Option<FileScanSnapshot<T>>,
{
    let existing = context.session_meta();
    let usage_state = context.usage_state();
    let event_state = context.event_state();
    let metadata_state = context.metadata_state();
    let mut sessions = Vec::new();
    let mut observations = Vec::new();
    let mut stats = SyncScanStats::default();

    let target = context.target_source_id();
    for entry in entries {
        if target.is_some_and(|target| target != entry.session_id) {
            continue;
        }
        stats.candidates += 1;
        #[cfg(unix)]
        let target_changed = context.target_files.as_ref().is_some_and(|files| {
            files.observe(&entry.stat_target);
            if context.source() == "claude-code"
                && entry.stat_target.components().any(|c| c.as_os_str() == "subagents")
            {
                files.observe(&entry.stat_target.with_extension("meta.json"));
            }
            files.changed()
        });
        #[cfg(not(unix))]
        let target_changed = false;
        let Some(snapshot) = snapshot_fn(&entry) else {
            super::scan_cache::incomplete_read();
            stats.rejected_before_parse += 1;
            if let Some(plan) = context.scan_plan() {
                plan.record_dirty_source(&entry.session_id);
            }
            continue;
        };
        let changed = target_changed
            || context.changed_paths.contains(&entry.stat_target)
            || context.changed_ids.contains(&entry.session_id);
        let changed = changed || (context.source() == "grok" && snapshot.requires_parse);
        let mtime_ms = snapshot.effective_mtime_ms();
        let observation = existing.contains_key(&entry.session_id).then(|| SourceObservation {
            source_id: entry.session_id.clone(),
            source_file_path: entry.stat_target.to_str().map(str::to_string),
        });

        if !context.is_force()
            && let Some(cutoff) = since_ts
            && mtime_ms < cutoff
        {
            observations.extend(observation);
            stats.filtered_sessions += 1;
            stats.rejected_before_parse += 1;
            continue;
        }

        if !context.is_force()
            && let Some(old) = existing.get(&entry.session_id)
            && !changed
            && !snapshot.requires_parse
            && (context.is_usage_only()
                || old.updated_at == Some(mtime_ms)
                || (options.event_parser_version.is_some()
                    && options.metadata_parser_version.is_some()))
            && parser_state_is_current_for_mtime(
                options.usage_parser_version,
                usage_state.get(&entry.session_id).copied(),
                mtime_ms,
            )
            && parser_state_is_current_for_mtime(
                options.event_parser_version,
                event_state.get(&entry.session_id).copied(),
                mtime_ms,
            )
            && (context.is_usage_only()
                || parser_state_is_current_for_mtime(
                    options.metadata_parser_version,
                    metadata_state.get(&entry.session_id).copied(),
                    mtime_ms,
                ))
        {
            observations.extend(observation);
            stats.skipped_sessions += 1;
            stats.rejected_before_parse += 1;
            continue;
        }

        stats.parsed += 1;
        let session_id = entry.session_id.clone();
        let (raw, stable) = parse_fn(entry, mtime_ms, snapshot)?;
        if !stable {
            stats.unstable_sessions += 1;
            if let Some(plan) = context.scan_plan() {
                plan.record_dirty_source(&session_id);
            }
            continue;
        }
        if let Some(mut raw) = raw {
            raw.refresh_session_metadata |= changed;
            raw.source_updated_at = Some(mtime_ms);
            observations.extend(observation);
            let raw =
                if options.stream_sessions { context.stream_session(raw)? } else { Some(raw) };
            sessions.extend(raw);
        }
    }

    Ok(SyncScanResult { sessions, stats, observations })
}

pub(crate) fn stat_mtime_ms(path: &Path) -> Option<i64> {
    file_metadata_snapshot(path)?.mtime_ms()
}

pub(crate) fn file_metadata_snapshot(path: &Path) -> Option<FileMetadataSnapshot> {
    let meta = fs::metadata(path).ok()?;
    FileMetadataSnapshot::from_metadata(&meta)
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::*;
    use crate::adapters::test_support::{seed_empty_usage_state, store as setup_store};
    use crate::adapters::{RawMessage, RawSession};
    use crate::db::store::Store;
    use crate::types::{Role, Session};

    fn sync_context(store: &Store) -> AdapterSyncContext<'static> {
        AdapterSyncContext::from_store_for_test(store, "test-source").unwrap()
    }

    fn make_session(
        id: &str,
        source_id: &str,
        updated_at: Option<i64>,
        message_count: u32,
    ) -> Session {
        Session {
            source: "test-source".to_string(),
            source_id: source_id.to_string(),
            title: "existing".to_string(),
            updated_at,
            message_count,
            ..crate::types::test_support::session(id)
        }
    }

    fn temp_file_with_mtime(name: &str) -> PathBuf {
        let path =
            std::env::temp_dir().join(format!("recall-filescan-{}-{}", name, uuid::Uuid::new_v4()));
        let mut f = fs::File::create(&path).unwrap();
        writeln!(f, "dummy").unwrap();
        path
    }

    fn stub_raw_session(source_id: &str, mtime_ms: i64) -> RawSession {
        RawSession::search_only(
            source_id,
            None,
            mtime_ms,
            Some(mtime_ms),
            None,
            vec![RawMessage {
                role: Role::User,
                content: "hi".to_string(),
                timestamp: Some(mtime_ms),
                ..Default::default()
            }],
        )
    }

    #[test]
    fn new_entry_triggers_parse_fn() {
        let store = setup_store();
        let path = temp_file_with_mtime("new");
        let entry = FileScanEntry {
            session_id: "sess-new".to_string(),
            stat_target: path.clone(),
            directory: None,
        };

        for restricted in [false, true] {
            let context = sync_context(&store);
            let context = if restricted { context.restricted_to("sess-new") } else { context };
            let other = FileScanEntry {
                session_id: "other".to_string(),
                stat_target: path.join("missing.jsonl"),
                directory: None,
            };
            let result = run_file_scan_with_options(
                &context,
                None,
                FileScanOptions::default(),
                vec![entry.clone(), other],
                |entry, mtime_ms| Ok(Some(stub_raw_session(&entry.session_id, mtime_ms))),
            )
            .unwrap();
            assert_eq!(result.sessions.len(), 1);
            assert!(result.observations.is_empty());
            assert_eq!(result.sessions[0].source_id, "sess-new");
            assert_eq!(result.stats.skipped_sessions, 0);
            assert_eq!(result.stats.rejected_before_parse, u32::from(!restricted));
        }
        fs::remove_file(&path).unwrap();
    }

    #[test]
    fn parse_rejection_does_not_return_observation() {
        let store = setup_store();
        let path = temp_file_with_mtime("parse-rejection");
        store.insert_session(&make_session("s1", "sess-rejected", Some(0), 1)).unwrap();
        let entry = FileScanEntry {
            session_id: "sess-rejected".to_string(),
            stat_target: path.clone(),
            directory: None,
        };

        let result = run_file_scan_with_options(
            &sync_context(&store),
            None,
            FileScanOptions::default(),
            vec![entry],
            |_, _| Ok(None),
        )
        .unwrap();

        assert!(result.sessions.is_empty());
        assert!(result.observations.is_empty());
        fs::remove_file(&path).unwrap();
    }

    #[test]
    fn matching_mtime_reparses_until_usage_state_is_current() {
        let store = setup_store();
        let path = temp_file_with_mtime("usage-backfill");
        let mtime_ms = stat_mtime_ms(&path).unwrap();
        store.insert_session(&make_session("s1", "sess-usage", Some(mtime_ms), 1)).unwrap();

        let entry = FileScanEntry {
            session_id: "sess-usage".to_string(),
            stat_target: path.clone(),
            directory: None,
        };
        let result = run_file_scan_with_options(
            &sync_context(&store),
            None,
            FileScanOptions {
                stream_sessions: false,
                usage_parser_version: Some(1),
                event_parser_version: None,
                metadata_parser_version: None,
            },
            vec![entry],
            |entry, mtime_ms| Ok(Some(stub_raw_session(&entry.session_id, mtime_ms))),
        )
        .unwrap();
        assert_eq!(result.sessions.len(), 1);
        assert_eq!(result.stats.skipped_sessions, 0);

        seed_empty_usage_state(&store, "test-source", "sess-usage", 1, Some(mtime_ms));
        let entry = FileScanEntry {
            session_id: "sess-usage".to_string(),
            stat_target: path.clone(),
            directory: None,
        };
        let result = run_file_scan_with_options(
            &sync_context(&store),
            None,
            FileScanOptions {
                stream_sessions: false,
                usage_parser_version: Some(1),
                event_parser_version: None,
                metadata_parser_version: None,
            },
            vec![entry],
            |_, _| panic!("current usage state should skip parsing"),
        )
        .unwrap();
        assert_eq!(result.sessions.len(), 0);
        assert_eq!(result.stats.skipped_sessions, 1);
        fs::remove_file(&path).unwrap();
    }

    #[test]
    fn since_ts_filters_old_entries() {
        let store = setup_store();
        let path = temp_file_with_mtime("old");
        let mtime_ms = stat_mtime_ms(&path).unwrap();
        let future_cutoff = mtime_ms + 10_000_000;
        store.insert_session(&make_session("s1", "sess-old", Some(mtime_ms), 1)).unwrap();

        let entry = FileScanEntry {
            session_id: "sess-old".to_string(),
            stat_target: path.clone(),
            directory: None,
        };

        let result = run_file_scan_with_options(
            &sync_context(&store),
            Some(future_cutoff),
            FileScanOptions::default(),
            vec![entry],
            |_, _| panic!("parse should not be called for filtered entry"),
        )
        .unwrap();

        assert_eq!(result.sessions.len(), 0);
        assert_eq!(result.stats.filtered_sessions, 1);
        assert_eq!(result.observations.len(), 1);
        assert_eq!(result.observations[0].source_id, "sess-old");
        assert_eq!(result.observations[0].source_file_path.as_deref(), path.to_str());
        fs::remove_file(&path).unwrap();
    }

    #[test]
    fn missing_stat_target_is_skipped_silently() {
        let store = setup_store();
        let bogus =
            std::env::temp_dir().join(format!("recall-filescan-bogus-{}", uuid::Uuid::new_v4()));
        let entry = FileScanEntry {
            session_id: "sess-missing".to_string(),
            stat_target: bogus,
            directory: None,
        };

        let result = run_file_scan_with_options(
            &sync_context(&store),
            None,
            FileScanOptions::default(),
            vec![entry],
            |_, _| panic!("parse should not be called for missing stat target"),
        )
        .unwrap();

        assert_eq!(result.sessions.len(), 0);
        assert_eq!(result.stats.skipped_sessions, 0);
        assert_eq!(result.stats.filtered_sessions, 0);
    }

    #[test]
    fn usage_only_scan_skips_stale_session_metadata_when_usage_state_matches() {
        let store = setup_store();
        let path = temp_file_with_mtime("usage-only");
        let mtime_ms = stat_mtime_ms(&path).unwrap();
        store
            .insert_session(&make_session("s-usage-only", "sess-u1", Some(mtime_ms - 5000), 1))
            .unwrap();
        seed_empty_usage_state(&store, "test-source", "sess-u1", 1, Some(mtime_ms));

        let entry = FileScanEntry {
            session_id: "sess-u1".to_string(),
            stat_target: path.clone(),
            directory: None,
        };
        let usage_ctx = sync_context(&store).with_usage_only(true);
        let usage_result = run_file_scan_with_options(
            &usage_ctx,
            None,
            FileScanOptions {
                stream_sessions: false,
                usage_parser_version: Some(1),
                event_parser_version: None,
                metadata_parser_version: Some(1),
            },
            vec![entry.clone()],
            |_, _| panic!("usage-only scan must skip parsing when usage state matches mtime"),
        )
        .unwrap();
        assert_eq!(usage_result.stats.skipped_sessions, 1);
        assert_eq!(usage_result.sessions.len(), 0);

        let full_ctx = sync_context(&store).with_usage_only(false);
        let full_result = run_file_scan_with_options(
            &full_ctx,
            None,
            FileScanOptions {
                stream_sessions: false,
                usage_parser_version: Some(1),
                event_parser_version: None,
                metadata_parser_version: Some(1),
            },
            vec![entry],
            |entry, mtime| Ok(Some(stub_raw_session(&entry.session_id, mtime))),
        )
        .unwrap();
        assert_eq!(full_result.stats.skipped_sessions, 0);
        assert_eq!(full_result.sessions.len(), 1);
        fs::remove_file(&path).unwrap();
    }

    mod snapshots;
}
