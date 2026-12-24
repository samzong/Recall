use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;
use tracing::warn;

use crate::adapters::file_scan::{self, FileScanEntry, FileScanSnapshot};
use crate::adapters::json_util::rfc3339_ms;
use crate::adapters::spec::{self, ScanVersions};
use crate::adapters::{
    AdapterSyncContext, RawSession, ResumeCommand, ScanSettings, SourceAdapter, SyncScanOutput,
    SyncScanResult, paths,
};

mod legacy;
#[cfg(test)]
mod lineage_tests;
mod parse;
mod storage;
#[cfg(test)]
mod tests;

const USAGE_PARSER_VERSION: u32 = 2;
event_version!(1);

type Fingerprint = Vec<(PathBuf, file_scan::FileMetadataSnapshot)>;

const VERSIONS: ScanVersions = ScanVersions {
    usage: Some(USAGE_PARSER_VERSION),
    event: Some(EVENT_PARSER_VERSION),
    ..ScanVersions::EMPTY
};

adapter_spec!(MistralVibeAdapter {
    id: "mistral-vibe",
    label: "VIBE",
    usage_version: USAGE_PARSER_VERSION,
    resume: |id| Some(ResumeCommand::new("vibe", &["--resume", id])),
    start: |prompt| Some(ResumeCommand::new("vibe", &["--", &prompt])),
    scan(context, settings) {
        let Some(root) = sessions_root() else {
            return Ok(SyncScanOutput::default());
        };
        Ok(scan_with_settings(&root, context, settings)?.into())
    }
});

fn sessions_root() -> Option<PathBuf> {
    let home = paths::env_path_dir("VIBE_HOME")
        .or_else(|| crate::dirs::home_dir().map(|home| home.join(".vibe")))?;
    paths::existing_dir(home.join("logs/session"))
}

fn collect_entries(root: &Path) -> anyhow::Result<Vec<FileScanEntry>> {
    let mut entries = BTreeMap::new();
    for base in [root.to_path_buf(), root.join("unified")] {
        if !base.is_dir() {
            continue;
        }
        for item in fs::read_dir(&base)? {
            let item = item?;
            if !item.file_type()?.is_dir() {
                continue;
            }
            let path = item.path().join("meta.json");
            if !path.is_file() {
                continue;
            }
            match storage::read_json(&path) {
                Ok(meta) => {
                    if let Some(id) = meta.get("session_id").and_then(Value::as_str)
                        && !id.trim().is_empty()
                    {
                        entries.insert(
                            id.to_string(),
                            FileScanEntry {
                                session_id: id.to_string(),
                                stat_target: path,
                                directory: None,
                            },
                        );
                    }
                }
                Err(error) => {
                    warn!("failed to read Mistral Vibe metadata {}: {error}", path.display());
                }
            }
        }
    }
    Ok(entries.into_values().collect())
}

#[cfg(test)]
fn scan_at(
    root: &Path,
    context: &AdapterSyncContext,
    since_ts: Option<i64>,
    include_events: bool,
) -> anyhow::Result<SyncScanResult> {
    scan_with_settings(root, context, ScanSettings { since_ts, include_events, force: false })
}

fn scan_with_settings(
    root: &Path,
    context: &AdapterSyncContext,
    settings: ScanSettings,
) -> anyhow::Result<SyncScanResult> {
    let entries = collect_entries(root)?;
    let parents = legacy::parents(&entries);
    spec::scan_entries(
        context,
        settings,
        VERSIONS,
        entries,
        |entry| {
            let linked = parents.get(&entry.session_id);
            let late_parent = context.session_meta().contains_key(&entry.session_id)
                && linked
                    .is_some_and(|(parent_id, _)| !context.session_meta().contains_key(parent_id));
            let extra_ms = i64::from(context.is_usage_only() && late_parent);
            snapshot(entry, linked.map(|(_, path)| path.as_path()), extra_ms)
                .map(|snap| snap.requiring_parse(late_parent))
        },
        |entry, mtime, include_events| {
            let linked = parents.get(&entry.session_id);
            let late_parent = context.session_meta().contains_key(&entry.session_id)
                && linked
                    .is_some_and(|(parent_id, _)| !context.session_meta().contains_key(parent_id));
            let mut raw =
                parse_entry(&entry, mtime, include_events, linked.map(|(_, p)| p.as_path()));
            if late_parent && let Some(session) = raw.as_mut() {
                session.refresh_session_metadata = true;
            }
            Ok(raw)
        },
    )
}

fn snapshot(
    entry: &FileScanEntry,
    parent: Option<&Path>,
    extra_ms: i64,
) -> Option<FileScanSnapshot<Fingerprint>> {
    let result = (|| -> anyhow::Result<_> {
        let root =
            entry.stat_target.parent().ok_or_else(|| anyhow::anyhow!("no session directory"))?;
        let mut files = vec![entry.stat_target.clone()];
        if root.join("CURRENT").exists() {
            files.extend(storage::Plan::load(root)?.files());
        } else {
            files.push(root.join("messages.jsonl"));
            files.extend(parent.map(Path::to_path_buf));
        }
        let mut fingerprint = Vec::new();
        let mut mtime = None;
        for path in files {
            let stat = file_scan::file_metadata_snapshot(&path)
                .ok_or_else(|| anyhow::anyhow!("cannot stat {}", path.display()))?;
            mtime = mtime.max(stat.mtime_ms());
            fingerprint.push((path, stat));
        }
        Ok(FileScanSnapshot::new(mtime.unwrap_or(0).saturating_add(extra_ms), fingerprint))
    })();
    match result {
        Ok(snapshot) => Some(snapshot),
        Err(error) => {
            warn!(
                "failed to inspect Mistral Vibe session {}: {error}",
                entry.stat_target.display()
            );
            None
        }
    }
}

fn parse_entry(
    entry: &FileScanEntry,
    mtime: i64,
    include_events: bool,
    parent: Option<&Path>,
) -> Option<RawSession> {
    match parse_session(entry, mtime, include_events, parent) {
        Ok(raw) => raw,
        Err(error) => {
            warn!("failed to parse Mistral Vibe session {}: {error}", entry.stat_target.display());
            None
        }
    }
}

fn parse_session(
    entry: &FileScanEntry,
    mtime: i64,
    include_events: bool,
    parent: Option<&Path>,
) -> anyhow::Result<Option<RawSession>> {
    let root = entry.stat_target.parent().ok_or_else(|| anyhow::anyhow!("no session directory"))?;
    let meta = storage::read_json(&entry.stat_target)?;
    anyhow::ensure!(
        meta["session_id"].as_str() == Some(&entry.session_id),
        "session identity changed"
    );
    let mut parsed = parse::Transcript::default();
    let started = rfc3339_ms(meta.get("start_time")).unwrap_or(mtime);
    let directory = parse::text(meta.pointer("/environment/working_directory"));
    let modern = root.join("CURRENT").exists();
    let (usage, usage_timestamp) = if modern {
        let state = storage::Plan::load(root)?.read_projection()?;
        anyhow::ensure!(
            state.pointer("/session/id").and_then(Value::as_str) == Some(&entry.session_id),
            "Vibe session identity mismatch"
        );
        parsed.modern(&state, directory.as_deref(), &entry.stat_target, include_events);
        (
            state.pointer("/session/tokenUsage").cloned(),
            state.pointer("/session/updatedAt").and_then(Value::as_i64).unwrap_or(started),
        )
    } else {
        parsed.legacy(&root.join("messages.jsonl"), directory.as_deref(), include_events)?;
        (legacy::usage(&meta, parent)?, rfc3339_ms(meta.get("end_time")).unwrap_or(started))
    };
    let usage_events = usage
        .as_ref()
        .and_then(|usage| parse::usage(usage, modern, usage_timestamp, &entry.stat_target))
        .into_iter()
        .collect::<Vec<_>>();
    if parsed.messages.is_empty() && parsed.events.is_empty() && usage_events.is_empty() {
        return Ok(None);
    }
    let mut raw = RawSession::search_only(
        entry.session_id.clone(),
        directory,
        started,
        Some(mtime),
        None,
        parsed.messages,
    )
    .with_usage(usage_events, USAGE_PARSER_VERSION);
    raw.source_file_path = entry.stat_target.to_str().map(str::to_string);
    raw.custom_title = parse::text(meta.get("title"));
    Ok(Some(if include_events {
        raw.with_events(parsed.events, EVENT_PARSER_VERSION)
    } else {
        raw
    }))
}
