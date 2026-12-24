use std::fs;
use std::io::{BufRead, BufReader};
use std::path::PathBuf;

use anyhow::ensure;
use tracing::warn;

use crate::adapters::file_scan::FileScanEntry;
use crate::adapters::json_util::{ValueExt, jsonl_indexed};
use crate::adapters::pi_session::{self, EVENT_PARSER_VERSION, Format, USAGE_PARSER_VERSION};
use crate::adapters::spec::{self, ScanVersions};
use crate::adapters::{
    AdapterSyncContext, RawSession, ResumeCommand, ScanSettings, SourceAdapter, SyncScanOutput,
    TurnCollector,
};

const METADATA_PARSER_VERSION: u32 = 1;

const VERSIONS: ScanVersions = ScanVersions {
    usage: Some(USAGE_PARSER_VERSION),
    event: Some(EVENT_PARSER_VERSION),
    metadata: Some(METADATA_PARSER_VERSION),
    ..ScanVersions::EMPTY
};

adapter_spec!(RxAgentAdapter {
    id: "rx-agent",
    label: "rx-agent",
    usage_version: USAGE_PARSER_VERSION,
    resume: |id| Some(ResumeCommand::new("rx-agent", &["--resume", id])),
    scan(context, settings) {
        Ok(spec::scan_entries(
            context,
            settings,
            VERSIONS,
            entries()?,
            spec::mtime_only_snapshot,
            |e, m, ev| Ok(parse_entry(&e, m, ev)),
        )?
        .into())
    }
});

fn entries() -> anyhow::Result<Vec<FileScanEntry>> {
    let home = std::env::var_os("RX_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| crate::dirs::home_dir().map(|home| home.join(".rx")))
        .ok_or_else(|| anyhow::anyhow!("no home dir"))?;
    let (entries, issues) =
        pi_session::collect_entries_with_issues(&[home.join("sessions")], Format::Pi);
    if !issues.is_empty() {
        super::scan_cache::incomplete_read();
    }
    Ok(entries)
}

fn parse_entry(entry: &FileScanEntry, mtime: i64, include_events: bool) -> Option<RawSession> {
    match parse_session(entry, mtime, include_events) {
        Ok(raw) => raw,
        Err(error) => {
            super::scan_cache::incomplete_read();
            warn!("failed to parse rx-agent session {}: {error}", entry.stat_target.display());
            None
        }
    }
}

pub(crate) fn parse_session(
    entry: &FileScanEntry,
    mtime: i64,
    include_events: bool,
) -> anyhow::Result<Option<RawSession>> {
    let mut reader = BufReader::new(fs::File::open(&entry.stat_target)?);
    let lines = std::iter::from_fn(move || {
        let mut line = String::new();
        match reader.read_line(&mut line) {
            Ok(0) => None,
            Ok(_) if !line.ends_with('\n') => None,
            Ok(_) => Some(Ok(line)),
            Err(error) => Some(Err(error)),
        }
    });
    let mut records = jsonl_indexed(lines);
    let Some(header) = records.next().transpose()? else {
        return Ok(None);
    };
    let (line, header) = header;
    ensure!(line == 0 && header.str_at("type") == Some("session"), "missing session header");
    ensure!(header.u64_at("v") == Some(1), "unsupported session log version");
    let id = header.str_at("id").filter(|id| uuid::Uuid::try_parse(id).is_ok());
    let cwd = header.nonempty_at("cwd");
    let started_at = header.rfc3339_at("createdAt");
    let (Some(id), Some(cwd), Some(started_at)) = (id, cwd, started_at) else {
        anyhow::bail!("invalid session header");
    };
    ensure!(id == entry.session_id, "session id does not match filename");
    let path = entry.stat_target.to_string_lossy().to_string();
    let mut turns = TurnCollector::new(Some(path.clone()), include_events, VERSIONS);
    for record in records {
        let (line, record) = record?;
        if record.str_at("type") != Some("message") {
            continue;
        }
        let message = &record["message"];
        let timestamp =
            message.ts_at("timestamp").or_else(|| record.rfc3339_at("at")).unwrap_or(started_at);
        if include_events {
            pi_session::extract_events(
                &record,
                line,
                timestamp,
                (&path, turns.last_message_seq()),
                Some(cwd),
                Format::Pi,
                &mut turns.events,
            );
        }
        pi_session::parse_message(
            &record,
            message,
            u32::try_from(line)?,
            timestamp,
            None,
            None,
            None,
            &path,
            None,
            &mut turns.messages,
            &mut turns.usage_events,
        );
    }
    let Some(mut raw) = turns.into_session(
        id,
        Some(cwd.to_string()),
        Some(started_at),
        started_at,
        Some(mtime),
        None,
    ) else {
        return Ok(None);
    };
    raw.metadata_parser_version = Some(METADATA_PARSER_VERSION);
    raw.thread_role = Some(crate::types::ThreadRole::Primary);
    Ok(Some(raw))
}
