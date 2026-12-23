use std::fs;
use std::io::{BufRead, BufReader};
use std::path::PathBuf;

use anyhow::ensure;
use tracing::warn;

use crate::adapters::file_scan::{self, FileScanEntry, FileScanOptions};
use crate::adapters::json_util::{json_i64, jsonl_indexed, rfc3339_ms};
use crate::adapters::pi_session::{self, EVENT_PARSER_VERSION, Format, USAGE_PARSER_VERSION};
use crate::adapters::{
    AdapterSyncContext, RawSession, ResumeCommand, ScanSettings, SourceAdapter, SyncScanOutput,
};

const METADATA_PARSER_VERSION: u32 = 1;

pub(crate) struct RxAgentAdapter;

impl SourceAdapter for RxAgentAdapter {
    fn id(&self) -> &str {
        "rx-agent"
    }

    fn label(&self) -> &str {
        "rx-agent"
    }

    fn resume_command(&self, source_id: &str) -> Option<ResumeCommand> {
        Some(ResumeCommand::new("rx-agent", &["--resume", source_id]))
    }

    fn usage_parser_version(&self) -> Option<u32> {
        Some(USAGE_PARSER_VERSION)
    }

    fn scan(
        &self,
        context: &AdapterSyncContext,
        ScanSettings { since_ts, include_events, force }: ScanSettings,
    ) -> anyhow::Result<SyncScanOutput> {
        if force {
            let mut sessions = Vec::new();
            for entry in entries()? {
                if let Some(mtime) = file_scan::stat_mtime_ms(&entry.stat_target)
                    && let Some(raw) = parse_entry(&entry, mtime, true)
                {
                    sessions.push(raw);
                }
            }
            return Ok(SyncScanOutput::from_sessions(sessions));
        }
        Ok(file_scan::run_file_scan_with_options(
            context,
            since_ts,
            FileScanOptions {
                stream_sessions: true,
                usage_parser_version: Some(USAGE_PARSER_VERSION),
                event_parser_version: include_events.then_some(EVENT_PARSER_VERSION),
                metadata_parser_version: Some(METADATA_PARSER_VERSION),
            },
            entries()?,
            |entry, mtime| Ok(parse_entry(&entry, mtime, include_events)),
        )?
        .into())
    }
}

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
    ensure!(line == 0 && header["type"] == "session", "missing session header");
    ensure!(header["v"].as_u64() == Some(1), "unsupported session log version");
    let id = header["id"].as_str().filter(|id| uuid::Uuid::try_parse(id).is_ok());
    let cwd = header["cwd"].as_str().filter(|cwd| !cwd.is_empty());
    let started_at = rfc3339_ms(header.get("createdAt"));
    let (Some(id), Some(cwd), Some(started_at)) = (id, cwd, started_at) else {
        anyhow::bail!("invalid session header");
    };
    ensure!(id == entry.session_id, "session id does not match filename");
    let path = entry.stat_target.to_string_lossy().to_string();
    let mut raw = RawSession::search_only(
        id.to_string(),
        Some(cwd.to_string()),
        started_at,
        Some(mtime),
        None,
        Vec::new(),
    );
    for record in records {
        let (line, record) = record?;
        if record["type"] != "message" {
            continue;
        }
        let message = &record["message"];
        let timestamp = json_i64(message.get("timestamp"))
            .or_else(|| rfc3339_ms(record.get("at")))
            .unwrap_or(raw.started_at);
        if include_events {
            pi_session::extract_events(
                &record,
                line,
                timestamp,
                (&path, raw.messages.len().checked_sub(1).and_then(|n| u32::try_from(n).ok())),
                Some(cwd),
                Format::Pi,
                &mut raw.events,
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
            &mut raw.messages,
            &mut raw.usage_events,
        );
    }
    raw.usage_parser_version = Some(USAGE_PARSER_VERSION);
    raw.event_parser_version = include_events.then_some(EVENT_PARSER_VERSION);
    raw.metadata_parser_version = Some(METADATA_PARSER_VERSION);
    raw.source_file_path = Some(path);
    raw.thread_role = Some(crate::types::ThreadRole::Primary);
    Ok((!raw.messages.is_empty() || !raw.usage_events.is_empty() || !raw.events.is_empty())
        .then_some(raw))
}
