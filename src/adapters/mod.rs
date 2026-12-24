#![deny(clippy::print_stdout)]

pub(crate) const SHARED_EVENT_PARSER_EPOCH: u32 = 1;

macro_rules! event_version {
    ($version:literal $(, $visibility:vis)?) => {
        $($visibility)? const EVENT_PARSER_VERSION: u32 =
            $version + crate::adapters::SHARED_EVENT_PARSER_EPOCH + cfg!(windows) as u32;
    };
}

#[macro_use]
pub(crate) mod spec;

pub(crate) mod amp;
pub(crate) mod antigravity;
pub(crate) mod cherry_studio;
pub(crate) mod claude_code;
pub(crate) mod cline;
pub(crate) mod codebuddy;
pub(crate) mod codewhale;
pub(crate) mod codex;
pub(crate) mod copilot;
pub(crate) mod copilot_chat;
pub(crate) mod crush;
pub(crate) mod cursor;
pub(crate) mod deepseek_harness;
pub(crate) mod devin;
pub(crate) mod droid;
pub(crate) mod events;
pub(crate) mod file_scan;
pub(crate) mod gemini;
pub(crate) mod gjc;
pub(crate) mod goose;
pub(crate) mod grok;
pub(crate) mod hermes;
pub(crate) mod invocation_probe;
pub(crate) mod json_util;
pub(crate) mod junie;
pub(crate) mod kilo;
pub(crate) mod kimchi;
pub(crate) mod kimi_code;
pub(crate) mod kiro;
pub(crate) mod mimo_code;
pub(crate) mod minimax_code;
pub(crate) mod mistral_vibe;
pub(crate) mod muse_code;
pub(crate) mod omp;
pub(crate) mod openclaude;
pub(crate) mod opencode;
pub(crate) mod openhands;
pub(crate) mod paths;
pub(crate) mod pi;
mod pi_session;
pub(crate) mod prime_agent;
mod raw_session;
pub(crate) mod scan_cache;
pub(crate) mod senpi;
pub(crate) mod stepcode;
pub(crate) use raw_session::{RawSession, TurnCollector};
pub(crate) mod qoder;
pub(crate) mod qwen;
pub(crate) mod roo;
pub(crate) mod rx_agent;
mod sync_context;
pub(crate) use sync_context::{AdapterSyncContext, AdapterSyncContextParts, SessionSink};
pub(crate) mod sync_state;
pub(crate) mod trae_cli;
pub(crate) mod usage;
pub(crate) mod warp;
pub(crate) mod zcode;
pub(crate) mod zed;

use std::collections::HashSet;
use std::io;
use std::path::{Path, PathBuf};

use crate::types::{RawSessionEvent, RawUsageEvent, Role};

#[derive(Clone, Copy)]
pub(crate) struct ScanSettings {
    pub(crate) since_ts: Option<i64>,
    pub(crate) include_events: bool,
    pub(crate) force: bool,
}

impl ScanSettings {
    pub(crate) const FULL: Self = Self { since_ts: None, include_events: true, force: true };
}

pub(crate) trait SourceAdapter {
    fn id(&self) -> &str;
    fn label(&self) -> &str;
    fn scan(
        &self,
        context: &AdapterSyncContext,
        settings: ScanSettings,
    ) -> anyhow::Result<SyncScanOutput>;
    fn usage_parser_version(&self) -> Option<u32> {
        None
    }
    fn resume_command(&self, source_id: &str) -> Option<ResumeCommand>;
    fn resume_command_for_session(
        &self,
        source_id: &str,
        _source_file_path: Option<&str>,
    ) -> Option<ResumeCommand> {
        self.resume_command(source_id)
    }
    fn app_command(&self, _source_id: &str) -> Option<ResumeCommand> {
        None
    }
    fn start_command(&self, _prompt: String) -> Option<ResumeCommand> {
        None
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub(crate) struct RawMessage {
    pub(crate) role: Role,
    pub(crate) content: String,
    pub(crate) timestamp: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) response_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) model: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) truncated: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) original_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) is_compaction: bool,
}

impl Default for RawMessage {
    fn default() -> Self {
        Self {
            role: Role::User,
            content: String::new(),
            timestamp: None,
            response_id: None,
            model: None,
            truncated: false,
            original_bytes: None,
            is_compaction: false,
        }
    }
}

impl RawMessage {
    pub(crate) fn new(role: Role, content: impl Into<String>, timestamp: Option<i64>) -> Self {
        Self { role, content: content.into(), timestamp, ..Default::default() }
    }

    #[cfg_attr(not(test), expect(dead_code, reason = "Ergonomic builder for Wave 2 adapters"))]
    pub(crate) fn with_turn_meta(
        mut self,
        response_id: Option<String>,
        model: Option<String>,
    ) -> Self {
        self.response_id = response_id;
        self.model = model;
        self
    }

    #[expect(dead_code, reason = "Ergonomic builder for Wave 2 adapters")]
    pub(crate) fn with_response_id(mut self, response_id: Option<String>) -> Self {
        self.response_id = response_id;
        self
    }

    #[expect(dead_code, reason = "Ergonomic builder for Wave 2 adapters")]
    pub(crate) fn with_model(mut self, model: Option<String>) -> Self {
        self.model = model;
        self
    }

    #[cfg_attr(not(test), expect(dead_code, reason = "Ergonomic builder for Wave 2 adapters"))]
    pub(crate) fn with_truncation(mut self, original_bytes: Option<u64>) -> Self {
        self.truncated = true;
        self.original_bytes = original_bytes;
        self
    }

    #[cfg_attr(not(test), expect(dead_code, reason = "Ergonomic builder for Wave 2 adapters"))]
    pub(crate) fn with_compaction(mut self) -> Self {
        self.is_compaction = true;
        self
    }
}

pub(crate) fn first_timestamp(
    meta: Option<i64>,
    messages: &[RawMessage],
    usage_events: &[RawUsageEvent],
    events: &[RawSessionEvent],
) -> Option<i64> {
    meta.or_else(|| messages.first().and_then(|message| message.timestamp))
        .or_else(|| usage_events.first().map(|event| event.timestamp))
        .or_else(|| events.first().and_then(|event| event.timestamp))
}

pub(crate) fn last_timestamp(
    meta: Option<i64>,
    messages: &[RawMessage],
    usage_events: &[RawUsageEvent],
    events: &[RawSessionEvent],
) -> Option<i64> {
    meta.or_else(|| messages.last().and_then(|message| message.timestamp))
        .or_else(|| usage_events.last().map(|event| event.timestamp))
        .or_else(|| events.last().and_then(|event| event.timestamp))
}

#[derive(Default)]
pub(crate) struct SyncScanStats {
    pub(crate) skipped_sessions: u32,
    pub(crate) filtered_sessions: u32,
    pub(crate) unstable_sessions: u32,
    /// Every session the adapter considered, before any filtering. The three
    /// counters below partition it, so `candidates - skipped - filtered -
    /// parsed` is the number an adapter dropped without accounting for it.
    pub(crate) candidates: u32,
    /// Candidates rejected without reading their transcript. This is the
    /// counter a scan-level optimisation has to move; sessions dropped after
    /// parsing cost the same as sessions that were kept.
    pub(crate) rejected_before_parse: u32,
    pub(crate) parsed: u32,
}

#[derive(Default)]
pub(crate) struct SyncScanResult {
    pub(crate) sessions: Vec<RawSession>,
    pub(crate) stats: SyncScanStats,
    pub(crate) observations: Vec<SourceObservation>,
}

impl SyncScanResult {
    pub(crate) fn absorb(&mut self, other: SyncScanResult) {
        self.sessions.extend(other.sessions);
        self.observations.extend(other.observations);
        self.stats.skipped_sessions += other.stats.skipped_sessions;
        self.stats.filtered_sessions += other.stats.filtered_sessions;
        self.stats.unstable_sessions += other.stats.unstable_sessions;
        self.stats.candidates += other.stats.candidates;
        self.stats.rejected_before_parse += other.stats.rejected_before_parse;
        self.stats.parsed += other.stats.parsed;
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct SourceObservation {
    pub(crate) source_id: String,
    pub(crate) source_file_path: Option<String>,
}

#[derive(Default)]
pub(crate) struct SyncScanOutput {
    pub(crate) scan: SyncScanResult,
    pub(crate) reconcile: Option<ReconcilePlan>,
}

impl SyncScanOutput {
    pub(crate) fn from_sessions(sessions: Vec<RawSession>) -> Self {
        let parsed = crate::adapters::sequence(sessions.len());
        SyncScanResult {
            sessions,
            stats: SyncScanStats { candidates: parsed, parsed, ..Default::default() },
            ..Default::default()
        }
        .into()
    }
}

impl From<SyncScanResult> for SyncScanOutput {
    fn from(scan: SyncScanResult) -> Self {
        Self { scan, reconcile: None }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct InventoryIssue {
    pub(crate) path: PathBuf,
    pub(crate) category: io::ErrorKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ReconcilePlan {
    CompleteLiveSet(HashSet<String>),
    ExactTombstones(HashSet<String>),
    PartialInventory(Vec<InventoryIssue>),
    UnavailableInventory(Vec<InventoryIssue>),
}

#[derive(Debug, Clone)]
pub(crate) struct ResumeCommand {
    pub(crate) program: String,
    pub(crate) args: Vec<String>,
}

impl ResumeCommand {
    pub(crate) fn new(program: &str, args: &[&str]) -> Self {
        Self {
            program: program.to_string(),
            args: args.iter().map(|arg| (*arg).to_string()).collect(),
        }
    }

    pub(crate) fn display(&self) -> String {
        let mut out = self.program.clone();
        for arg in &self.args {
            out.push(' ');
            out.push_str(arg);
        }
        out
    }
}

fn session_file<T>(path: &Path, result: std::io::Result<T>) -> anyhow::Result<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) if error.kind() == std::io::ErrorKind::InvalidData => {
            tracing::warn!("invalid session data in {}: {error}", path.display());
            Ok(None)
        }
        Err(error) => {
            Err(anyhow::Error::new(error).context(format!("failed to read {}", path.display())))
        }
    }
}

fn is_read_failure(error: &anyhow::Error) -> bool {
    error.downcast_ref::<std::io::Error>().is_some_and(|error| {
        !matches!(error.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::InvalidData)
    })
}

fn sequence(index: usize) -> u32 {
    u32::try_from(index).unwrap_or(u32::MAX)
}

pub(crate) fn open_readonly_sqlite(path: &Path) -> rusqlite::Result<rusqlite::Connection> {
    let conn = rusqlite::Connection::open_with_flags(
        path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    conn.busy_timeout(std::time::Duration::from_millis(1500))?;
    Ok(conn)
}

#[cfg(test)]
mod sqlite_busy_tests;

pub(crate) fn sqlite_has_table(conn: &rusqlite::Connection, name: &str) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1)",
        [name],
        |row| row.get(0),
    )
}

#[cfg(target_os = "macos")]
pub(crate) fn open_url_command(url: String) -> ResumeCommand {
    ResumeCommand { program: "open".to_string(), args: vec![url] }
}

#[cfg(target_os = "windows")]
pub(crate) fn open_url_command(url: String) -> ResumeCommand {
    ResumeCommand {
        program: "cmd".to_string(),
        args: vec!["/C".to_string(), "start".to_string(), String::new(), url],
    }
}

#[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
pub(crate) fn open_url_command(url: String) -> ResumeCommand {
    ResumeCommand { program: "xdg-open".to_string(), args: vec![url] }
}

pub(crate) fn prompt_start(program: &str, prompt: String) -> ResumeCommand {
    let prompt = if prompt.starts_with('-') { format!(" {prompt}") } else { prompt };
    ResumeCommand { program: program.to_string(), args: vec![prompt] }
}

pub(crate) fn all_adapters() -> Vec<Box<dyn SourceAdapter>> {
    vec![
        Box::new(claude_code::ClaudeCodeAdapter),
        Box::new(openclaude::OpenClaudeAdapter),
        Box::new(cherry_studio::CherryStudioAdapter),
        Box::new(codewhale::CodeWhaleAdapter),
        Box::new(opencode::OpenCodeAdapter),
        Box::new(codex::CodexAdapter),
        Box::new(pi_session::Format::Pi),
        Box::new(pi_session::Format::Omp),
        Box::new(pi_session::Format::PrimeAgent),
        Box::new(pi_session::Format::Gjc),
        Box::new(pi_session::Format::Kimchi),
        Box::new(pi_session::Format::Senpi),
        Box::new(pi_session::Format::StepCode),
        Box::new(rx_agent::RxAgentAdapter),
        Box::new(antigravity::AntigravityAdapter::Cli),
        Box::new(antigravity::AntigravityAdapter::Desktop),
        Box::new(gemini::GeminiAdapter),
        Box::new(grok::GrokAdapter),
        Box::new(kiro::KiroAdapter),
        Box::new(copilot::CopilotAdapter),
        Box::new(copilot_chat::CopilotChatAdapter),
        Box::new(cursor::CursorAdapter),
        Box::new(cline::ClineAdapter),
        Box::new(roo::RooAdapter),
        Box::new(deepseek_harness::DeepSeekHarnessAdapter),
        Box::new(kimi_code::KimiCodeAdapter),
        Box::new(qwen::QwenAdapter),
        Box::new(qoder::QoderAdapter),
        Box::new(kilo::KiloCodeAdapter),
        Box::new(crush::CrushAdapter),
        Box::new(mimo_code::MimoCodeAdapter),
        Box::new(minimax_code::MinimaxCodeAdapter),
        Box::new(mistral_vibe::MistralVibeAdapter),
        Box::new(zcode::ZcodeAdapter),
        Box::new(goose::GooseAdapter),
        Box::new(hermes::HermesAdapter),
        Box::new(droid::DroidAdapter),
        Box::new(amp::AmpAdapter),
        Box::new(openhands::OpenHandsAdapter),
        Box::new(devin::DevinAdapter),
        Box::new(muse_code::MuseCodeAdapter),
        Box::new(codebuddy::CodeBuddyAdapter),
        Box::new(trae_cli::TraeCliAdapter),
        Box::new(junie::JunieAdapter),
        Box::new(zed::ZedAdapter),
        Box::new(warp::WarpAdapter),
    ]
}

pub(crate) fn resume_command_for_session(
    source: &str,
    source_id: &str,
    source_file_path: Option<&str>,
) -> Option<ResumeCommand> {
    all_adapters()
        .iter()
        .find(|a| a.id() == source)
        .and_then(|a| a.resume_command_for_session(source_id, source_file_path))
}

pub(crate) fn app_command_for(source: &str, source_id: &str) -> Option<ResumeCommand> {
    all_adapters().iter().find(|a| a.id() == source).and_then(|a| a.app_command(source_id))
}

pub(crate) fn source_labels() -> Vec<(String, String)> {
    all_adapters().iter().map(|a| (a.id().to_string(), a.label().to_string())).collect()
}

pub(crate) fn source_supports_event_backfill(source_id: &str) -> bool {
    matches!(
        source_id,
        "codex"
            | "claude-code"
            | "openclaude"
            | "cherry-studio"
            | "codewhale"
            | "cursor"
            | "copilot-cli"
            | "opencode"
            | "kilo-code"
            | "crush"
            | "mimo-code"
            | "minimax-code"
            | "mistral-vibe"
            | "zcode"
            | "goose"
            | "hermes-agent"
            | "openhands"
            | "kimi-code"
            | "grok"
            | "copilot-chat"
            | "amp"
            | "droid"
            | "deepseek-harness"
            | "antigravity-cli"
            | "antigravity"
            | "kiro-cli"
            | "cline"
            | "roo"
            | "qwen-code"
            | "qoder"
            | "gemini-cli"
            | "pi"
            | "omp"
            | "prime-agent"
            | "gjc"
            | "kimchi"
            | "senpi"
            | "stepcode"
            | "rx-agent"
            | "muse-code"
            | "codebuddy"
            | "trae-cli"
            | "junie"
            | "zed"
            | "warp"
            | "devin"
    )
}

pub(crate) fn adapter_supports_usage_dashboard(
    adapter: &dyn SourceAdapter,
    backfill_events: bool,
) -> bool {
    if adapter.usage_parser_version().is_some() {
        return true;
    }
    backfill_events && source_supports_event_backfill(adapter.id())
}

pub(crate) fn dashboard_source_labels() -> Vec<(String, String)> {
    all_adapters()
        .iter()
        .filter(|adapter| adapter_supports_usage_dashboard(adapter.as_ref(), true))
        .map(|adapter| (adapter.id().to_string(), adapter.label().to_string()))
        .collect()
}

#[cfg(test)]
pub(crate) mod test_support {
    use crate::db::store::{SessionTopologyWrite, Store};

    pub(super) fn set_modified(path: &std::path::Path, time: std::time::SystemTime) {
        std::fs::File::options().write(true).open(path).unwrap().set_modified(time).unwrap();
    }

    pub(super) fn existing_session(
        source: &str,
        source_id: &str,
        updated_at: i64,
        message_count: u32,
    ) -> crate::types::Session {
        crate::types::Session {
            source: source.to_string(),
            source_id: source_id.to_string(),
            title: "existing".to_string(),
            updated_at: Some(updated_at),
            message_count,
            ..crate::types::test_support::session(&format!("internal-{source_id}"))
        }
    }

    pub(crate) fn store() -> crate::db::store::Store {
        crate::db::store::Store::open_in_memory().unwrap()
    }

    pub(crate) fn seed_empty_usage_state(
        store: &Store,
        source: &str,
        source_id: &str,
        parser_version: u32,
        updated_at: Option<i64>,
    ) {
        store
            .persist_usage_events_for_existing_session(
                source,
                source_id,
                &[],
                parser_version,
                updated_at,
            )
            .unwrap();
    }

    pub(crate) fn seed_empty_event_state(
        store: &Store,
        source: &str,
        source_id: &str,
        parser_version: u32,
        updated_at: Option<i64>,
    ) {
        store
            .persist_session_events_for_existing_session(
                source,
                source_id,
                &[],
                parser_version,
                updated_at,
            )
            .unwrap();
    }

    pub(crate) fn seed_empty_metadata_state(
        store: &Store,
        source: &str,
        source_id: &str,
        parser_version: u32,
    ) {
        store
            .persist_topology_for_existing_session(
                source,
                source_id,
                &SessionTopologyWrite {
                    thread_role: None,
                    parents: &[],
                    parser_version: Some(parser_version),
                },
            )
            .unwrap();
    }
}

#[cfg(test)]
mod reconcile_tests;

#[cfg(test)]
mod tests {
    use super::all_adapters;

    #[test]
    fn all_adapters_includes_amp() {
        let ids: Vec<_> = all_adapters().iter().map(|adapter| adapter.id().to_string()).collect();
        assert!(ids.iter().any(|id| id == "amp"), "amp missing from all_adapters()");
    }
}
