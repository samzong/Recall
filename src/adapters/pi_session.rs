use std::cell::RefCell;
use std::collections::HashSet;
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};

use serde_json::Value;
use tracing::warn;

#[cfg(test)]
use crate::adapters::SyncScanResult;
use crate::adapters::file_scan::{self, FileScanEntry};
use crate::adapters::json_util::{json_i64, jsonl_indexed, rfc3339_ms};
use crate::adapters::{
    AdapterSyncContext, InventoryIssue, RawMessage, RawSession, ResumeCommand, ScanSettings,
    SourceAdapter, SyncScanOutput, first_timestamp, prompt_start,
};
use crate::types::{ParentLink, ParentRelation, RawSessionEvent, RawUsageEvent, Role, ThreadRole};

mod events;
mod messages;
mod paths;
pub(super) use events::extract_events;
#[cfg(test)]
pub(super) use messages::extract_usage_event;
pub(super) use messages::parse_message;
use messages::{extract_bash_execution_content, extract_content};
pub(super) use paths::collect_entries_with_issues;
#[cfg(test)]
pub(super) use paths::decode_session_dir_name;
use paths::extract_session_id_from_filename;
pub(super) use paths::push_existing_unique_dir;

#[cfg(test)]
use crate::types::EvidenceVisibility;

pub(super) const METADATA_PARSER_VERSION: u32 = 3;
pub(super) const USAGE_PARSER_VERSION: u32 = 5;
event_version!(1, pub(super));

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Format {
    Pi,
    Omp,
    PrimeAgent,
    Gjc,
    Kimchi,
    Senpi,
    StepCode,
}

impl Format {
    fn directories(self) -> anyhow::Result<(Vec<PathBuf>, Vec<PathBuf>, Vec<InventoryIssue>)> {
        let dirs = match self {
            Self::Omp => return super::omp::resolve_omp_session_dirs_for_sync(),
            Self::Pi => {
                let (dirs, missing) = super::pi::resolve_pi_session_dirs_for_sync()?;
                return Ok((dirs, missing, Vec::new()));
            }
            Self::PrimeAgent => super::prime_agent::resolve_session_dirs()?,
            Self::Gjc => super::gjc::resolve_session_dirs()?,
            Self::Kimchi => super::kimchi::resolve_session_dirs()?,
            Self::Senpi => super::senpi::resolve_session_dirs()?,
            Self::StepCode => super::stepcode::resolve_session_dirs()?,
        };
        Ok((dirs, Vec::new(), Vec::new()))
    }

    fn event_parser_version(self) -> u32 {
        EVENT_PARSER_VERSION + u32::from(self == Self::Senpi)
    }

    fn source(self) -> &'static str {
        match self {
            Self::Pi => "pi",
            Self::Omp => "omp",
            Self::PrimeAgent => "prime-agent",
            Self::Gjc => "gjc",
            Self::Kimchi => "kimchi",
            Self::Senpi => "senpi",
            Self::StepCode => "stepcode",
        }
    }

    fn program(self) -> &'static str {
        match self {
            Self::StepCode => "step",
            _ => self.source(),
        }
    }
}

impl SourceAdapter for Format {
    fn id(&self) -> &str {
        self.source()
    }

    fn label(&self) -> &str {
        match self {
            Self::Pi => "PI",
            Self::Omp => "OMP",
            Self::PrimeAgent => "PRM",
            Self::Gjc => "GJC",
            Self::Kimchi => "KMC",
            Self::Senpi => "SNP",
            Self::StepCode => "STP",
        }
    }

    fn resume_command(&self, source_id: &str) -> Option<ResumeCommand> {
        if !matches!(self, Self::Pi | Self::Omp)
            && (source_id.is_empty() || source_id.starts_with(['-', '@']))
        {
            return None;
        }
        let flag = if matches!(self, Self::Pi | Self::Senpi) { "--session" } else { "--resume" };
        Some(ResumeCommand::new(self.program(), &[flag, source_id]))
    }

    fn start_command(&self, prompt: String) -> Option<ResumeCommand> {
        Some(prompt_start(self.program(), prompt))
    }

    fn usage_parser_version(&self) -> Option<u32> {
        Some(USAGE_PARSER_VERSION)
    }

    fn scan(
        &self,
        context: &AdapterSyncContext,
        settings: ScanSettings,
    ) -> anyhow::Result<SyncScanOutput> {
        let (dirs, missing, issues) = self.directories()?;
        scan_for_sync_output(&dirs, &missing, issues, context, settings, *self)
    }
}

#[cfg(test)]
pub(super) fn scan(session_dirs: &[PathBuf], format: Format) -> anyhow::Result<Vec<RawSession>> {
    let context = AdapterSyncContext::empty_for_test(format.id());
    Ok(scan_for_sync_output(session_dirs, &[], Vec::new(), &context, ScanSettings::FULL, format)?
        .scan
        .sessions)
}

struct ParsedSession {
    session_id: Option<String>,
    cwd: Option<String>,
    started_at: Option<i64>,
    custom_title: Option<String>,
    messages: Vec<RawMessage>,
    usage_events: Vec<RawUsageEvent>,
    events: Vec<RawSessionEvent>,
    parent_session: Option<String>,
    parent_session_id: Option<String>,
    is_subagent: bool,
}

pub(crate) fn scan_for_sync_output(
    session_dirs: &[PathBuf],
    missing_dirs: &[PathBuf],
    extra_issues: Vec<crate::adapters::InventoryIssue>,
    context: &AdapterSyncContext,
    ScanSettings { since_ts, include_events, force }: ScanSettings,
    format: Format,
) -> anyhow::Result<SyncScanOutput> {
    if session_dirs.is_empty() {
        return Ok(file_scan::reconcile::unavailable_scan_output(context));
    }
    let (entries, mut issues) = collect_entries_with_issues(session_dirs, format);
    issues.extend(extra_issues);
    issues.extend(file_scan::reconcile::missing_indexed_root_issues(context, missing_dirs));
    let mut live: HashSet<String> = entries.iter().map(|entry| entry.session_id.clone()).collect();
    let live_files: HashSet<PathBuf> =
        entries.iter().map(|entry| entry.stat_target.clone()).collect();
    let parsed_ids = RefCell::new(HashSet::new());
    let scan = context.scoped_force(force, || {
        file_scan::run_file_scan_with_options(
            context,
            since_ts,
            file_scan::FileScanOptions {
                stream_sessions: true,
                usage_parser_version: Some(USAGE_PARSER_VERSION),
                event_parser_version: include_events.then_some(format.event_parser_version()),
                metadata_parser_version: include_events.then_some(METADATA_PARSER_VERSION),
            },
            entries,
            |entry, mtime_ms| {
                let raw = parse_session_file(entry, mtime_ms, include_events, format)?;
                if let Some(session) = &raw {
                    parsed_ids.borrow_mut().insert(session.source_id.clone());
                }
                Ok(raw)
            },
        )
    })?;
    live.extend(parsed_ids.into_inner());
    file_scan::reconcile::retain_live_indexed_paths(&mut live, context, &live_files);
    file_scan::reconcile::retain_outside_scanned_roots(&mut live, context, session_dirs);
    Ok(SyncScanOutput {
        scan,
        reconcile: Some(file_scan::reconcile::build_reconcile_plan(live, issues)),
    })
}

fn normalize_parent_id(parent: &str) -> Option<String> {
    let stem = Path::new(parent).file_stem().and_then(|stem| stem.to_str()).unwrap_or(parent);
    extract_session_id_from_filename(stem)
}

pub(super) fn parse_session_file(
    entry: FileScanEntry,
    mtime_ms: i64,
    include_events: bool,
    format: Format,
) -> anyhow::Result<Option<RawSession>> {
    let source_file_path = entry.stat_target.to_str().map(str::to_string);
    let parsed = match parse_session(&entry.stat_target, mtime_ms, include_events, format) {
        Ok(parsed) => parsed,
        Err(err) if crate::adapters::is_read_failure(&err) => {
            return Err(err.context(format!("failed to read {}", entry.stat_target.display())));
        }
        Err(err) => {
            super::scan_cache::incomplete_read();
            warn!(
                "failed to parse {} session {}: {err}",
                format.source(),
                entry.stat_target.display()
            );
            return Ok(None);
        }
    };

    if parsed.messages.is_empty() && parsed.usage_events.is_empty() && parsed.events.is_empty() {
        return Ok(None);
    }

    let started_at =
        first_timestamp(parsed.started_at, &parsed.messages, &parsed.usage_events, &parsed.events)
            .unwrap_or(0);

    let source_id = parsed.session_id.unwrap_or(entry.session_id);
    let mut parent_links = Vec::new();
    if let Some(parent) = parsed
        .parent_session
        .as_deref()
        .and_then(normalize_parent_id)
        .filter(|parent| parent != &source_id)
    {
        parent_links.push(ParentLink {
            relation: ParentRelation::Fork,
            source: format.source().to_string(),
            source_id: parent,
            parent_action_id: None,
        });
    }
    if format == Format::StepCode
        && let Some(parent_id) = parsed.parent_session_id.filter(|parent| parent != &source_id)
    {
        parent_links.push(ParentLink {
            relation: ParentRelation::Spawn,
            source: format.source().to_string(),
            source_id: parent_id,
            parent_action_id: None,
        });
    }
    let is_subagent = format == Format::StepCode
        && (parsed.is_subagent
            || source_id.starts_with("subagent-")
            || source_id.starts_with("workflow-"));
    let thread_role = Some(if is_subagent { ThreadRole::Subagent } else { ThreadRole::Primary });

    Ok(Some(RawSession {
        source_id,
        directory: parsed.cwd.or(entry.directory),
        started_at,
        updated_at: Some(mtime_ms),
        source_updated_at: None,
        entrypoint: None,
        messages: parsed.messages,
        usage_events: parsed.usage_events,
        excluded_codex_usage: Vec::new(),
        usage_parser_version: Some(USAGE_PARSER_VERSION),
        events: parsed.events,
        event_parser_version: include_events.then_some(format.event_parser_version()),
        source_file_path,
        custom_title: parsed.custom_title,
        summary: None,
        duration_minutes: None,
        thread_role,
        parent_links,
        metadata_parser_version: Some(METADATA_PARSER_VERSION),
        refresh_session_metadata: false,
        refresh_session_on_metadata_backfill: true,
    }))
}

fn parse_session(
    path: &Path,
    fallback_timestamp: i64,
    include_events: bool,
    format: Format,
) -> anyhow::Result<ParsedSession> {
    let file = fs::File::open(path)?;
    let reader = BufReader::new(file);
    let source_path = path.to_string_lossy().to_string();

    let mut session_id = None;
    let mut cwd = None;
    let mut started_at = None;
    let mut custom_title = None;
    let mut current_provider: Option<String> = None;
    let mut current_model: Option<String> = None;
    let mut current_effort: Option<String> = None;
    let mut inherited_usage_cutoff = None;
    let mut parent_session = None;
    let mut parent_session_id = None;
    let mut is_subagent = false;
    let mut messages = Vec::new();
    let mut usage_events = Vec::new();
    let mut events = Vec::new();

    for item in jsonl_indexed(reader.lines()) {
        let (line_index, entry) = item?;

        match entry.get("type").and_then(|value| value.as_str()).unwrap_or("") {
            "title" if format == Format::Omp => {
                if custom_title.is_none() {
                    custom_title = non_empty_str(entry.get("title")).map(str::to_string);
                }
            }
            "session_info" if matches!(format, Format::Pi | Format::StepCode) => {
                custom_title = non_empty_str(entry.get("name")).map(|name| name.trim().to_string());
            }
            "session" => {
                let header_timestamp = parse_entry_timestamp(&entry);
                session_id = entry
                    .get("id")
                    .and_then(|value| value.as_str())
                    .filter(|value| !value.trim().is_empty())
                    .map(str::to_string)
                    .or(session_id);
                cwd = entry
                    .get("cwd")
                    .and_then(|value| value.as_str())
                    .filter(|value| !value.trim().is_empty())
                    .map(str::to_string)
                    .or(cwd);
                started_at = header_timestamp.or(started_at);
                if format == Format::Omp && custom_title.is_none() {
                    custom_title = non_empty_str(entry.get("title")).map(str::to_string);
                }
                if format == Format::StepCode {
                    if entry.get("origin").and_then(Value::as_str) == Some("subagent") {
                        is_subagent = true;
                    }
                    if let Some(parent_id) = entry
                        .get("parentSessionId")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|value| !value.is_empty())
                    {
                        parent_session_id = Some(parent_id.to_string());
                    }
                }
                if let Some(parent) = entry
                    .get("parentSession")
                    .and_then(|value| value.as_str())
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                {
                    inherited_usage_cutoff = header_timestamp;
                    parent_session = Some(parent.to_string());
                }
            }
            "model_change" => {
                current_provider = entry
                    .get("provider")
                    .and_then(|value| value.as_str())
                    .filter(|value| !value.trim().is_empty())
                    .map(str::to_string)
                    .or(current_provider);
                current_model = entry
                    .get("modelId")
                    .or_else(|| entry.get("model"))
                    .and_then(|value| value.as_str())
                    .filter(|value| !value.trim().is_empty())
                    .map(str::to_string)
                    .or(current_model);
            }
            "thinking_level_change" => {
                if let Some(effort) = [entry.get("thinkingLevel"), entry.get("level")]
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .find_map(crate::adapters::usage::normalize_effort)
                {
                    current_effort = Some(effort);
                }
            }
            "message" => {
                if let Some(message) = entry.get("message") {
                    let timestamp = json_i64(message.get("timestamp"))
                        .or_else(|| parse_entry_timestamp(&entry))
                        .unwrap_or(fallback_timestamp);
                    if include_events
                        && inherited_usage_cutoff.is_none_or(|cutoff| timestamp > cutoff)
                    {
                        extract_events(
                            &entry,
                            line_index,
                            timestamp,
                            (
                                &source_path,
                                messages.len().checked_sub(1).map(crate::adapters::sequence),
                            ),
                            cwd.as_deref(),
                            format,
                            &mut events,
                        );
                    }
                    parse_message(
                        &entry,
                        message,
                        crate::adapters::sequence(line_index),
                        timestamp,
                        current_provider.as_deref(),
                        current_model.as_deref(),
                        current_effort.as_deref(),
                        &source_path,
                        inherited_usage_cutoff,
                        &mut messages,
                        &mut usage_events,
                    );
                }
            }
            "custom_message"
                if !matches!(
                    format,
                    Format::PrimeAgent | Format::Gjc | Format::Senpi | Format::StepCode
                ) || entry.get("display").and_then(Value::as_bool) != Some(false) =>
            {
                let timestamp = parse_entry_timestamp(&entry).unwrap_or(fallback_timestamp);
                let content = extract_content(entry.get("content"));
                if !content.trim().is_empty() {
                    messages.push(RawMessage {
                        role: Role::User,
                        content,
                        timestamp: Some(timestamp),
                        ..Default::default()
                    });
                }
            }
            "compaction" | "branch_summary" => {
                if let Some(summary) = entry.get("summary").and_then(|value| value.as_str())
                    && !summary.trim().is_empty()
                {
                    let timestamp = parse_entry_timestamp(&entry).unwrap_or(fallback_timestamp);
                    messages.push(RawMessage {
                        role: Role::Assistant,
                        content: summary.to_string(),
                        timestamp: Some(timestamp),
                        ..Default::default()
                    });
                }
            }
            _ => {}
        }
    }

    Ok(ParsedSession {
        session_id,
        cwd,
        started_at,
        custom_title,
        messages,
        usage_events,
        events,
        parent_session,
        parent_session_id,
        is_subagent,
    })
}

fn non_empty_str(value: Option<&Value>) -> Option<&str> {
    value.and_then(|value| value.as_str()).filter(|value| !value.trim().is_empty())
}

fn parse_entry_timestamp(entry: &Value) -> Option<i64> {
    rfc3339_ms(entry.get("timestamp"))
}

#[cfg(test)]
pub(super) mod test_support;
