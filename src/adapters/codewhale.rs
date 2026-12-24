use std::collections::HashSet;
use std::fs;
use std::path::PathBuf;

use anyhow::{Result, bail};

use crate::adapters::file_scan::{self, FileScanEntry, FileScanSnapshot};
use crate::adapters::spec::{self, ScanVersions};
use crate::adapters::{
    AdapterSyncContext, ResumeCommand, ScanSettings, SourceAdapter, SyncScanOutput, SyncScanResult,
    paths,
};

mod parse;
#[cfg(test)]
mod tests;

const PARSER_VERSION: u32 = 1;
event_version!(1);
const VERSIONS: ScanVersions = ScanVersions {
    usage: Some(PARSER_VERSION),
    event: Some(EVENT_PARSER_VERSION),
    metadata: Some(PARSER_VERSION),
    metadata_requires_events: true,
    ..ScanVersions::EMPTY
};

adapter_spec!(CodeWhaleAdapter {
    id: "codewhale",
    label: "CWH",
    usage_version: PARSER_VERSION,
    resume: |id| Some(ResumeCommand::new("codewhale", &["--resume", id])),
    start: |prompt| Some(crate::adapters::prompt_start("codewhale", prompt)),
    scan(context, settings) {
        Ok(scan_roots(&resolve_roots()?, context, settings)?.into())
    }
});

fn resolve_roots() -> Result<Vec<PathBuf>> {
    if let Some(root) = paths::env_path_dir("CODEWHALE_HOME") {
        if !root.is_absolute() {
            bail!("CODEWHALE_HOME must be an absolute path");
        }
        return Ok(vec![root.join("sessions")]);
    }
    let home = crate::dirs::home_dir().ok_or_else(|| anyhow::anyhow!("no home dir"))?;
    Ok(vec![home.join(".codewhale/sessions"), home.join(".deepseek/sessions")])
}

fn collect_entries(roots: &[PathBuf]) -> Result<Vec<FileScanEntry>> {
    let mut seen = HashSet::new();
    let mut entries = Vec::new();
    for root in roots {
        let files = match fs::read_dir(root) {
            Ok(files) => files,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(anyhow::anyhow!("cannot read {}: {error}", root.display())),
        };
        for file in files {
            let file = file?;
            let path = file.path();
            if path.extension().and_then(|ext| ext.to_str()) != Some("json") || !path.is_file() {
                continue;
            }
            let Some(id) = path.file_stem().and_then(|id| id.to_str()) else {
                continue;
            };
            if id == "session_boot_owners" || !seen.insert(id.to_string()) {
                continue;
            }
            entries.push(FileScanEntry {
                session_id: id.to_string(),
                stat_target: path,
                directory: None,
            });
        }
    }
    entries.sort_by(|left, right| left.session_id.cmp(&right.session_id));
    Ok(entries)
}

fn scan_roots(
    roots: &[PathBuf],
    context: &AdapterSyncContext,
    settings: ScanSettings,
) -> Result<SyncScanResult> {
    spec::scan_entries(
        context,
        settings,
        VERSIONS,
        collect_entries(roots)?,
        |entry| {
            let snapshot = file_scan::file_metadata_snapshot(&entry.stat_target)?;
            let changed_path = context
                .session_path(&entry.session_id)
                .is_some_and(|old| old.source_file_path.as_deref() != entry.stat_target.to_str());
            Some(
                FileScanSnapshot::new(snapshot.mtime_ms()?, snapshot).requiring_parse(changed_path),
            )
        },
        |entry, mtime, include_events| parse::session(&entry, mtime, include_events),
    )
}
