use std::path::PathBuf;

use crate::adapters::pi_session::{self, Format, USAGE_PARSER_VERSION};
use crate::adapters::{
    AdapterSyncContext, RawSession, ResumeCommand, SourceAdapter, SyncScanOutput, SyncScanResult,
};

pub(crate) struct SenpiAdapter;

impl SourceAdapter for SenpiAdapter {
    fn id(&self) -> &str {
        "senpi"
    }

    fn label(&self) -> &str {
        "SNP"
    }

    fn resume_command(&self, source_id: &str) -> Option<ResumeCommand> {
        if source_id.is_empty() || source_id.starts_with(['-', '@']) {
            return None;
        }
        Some(ResumeCommand::new("senpi", &["--session", source_id]))
    }

    fn start_command(&self, prompt: String) -> Option<ResumeCommand> {
        Some(crate::adapters::prompt_start("senpi", prompt))
    }

    fn usage_parser_version(&self) -> Option<u32> {
        Some(USAGE_PARSER_VERSION)
    }

    fn scan(&self) -> anyhow::Result<Vec<RawSession>> {
        pi_session::scan(&resolve_session_dirs()?, Format::Senpi)
    }

    fn scan_for_sync(
        &self,
        context: &AdapterSyncContext,
        since_ts: Option<i64>,
        include_events: bool,
    ) -> anyhow::Result<Option<SyncScanResult>> {
        Ok(Some(pi_session::scan_for_sync(
            &resolve_session_dirs()?,
            context,
            since_ts,
            include_events,
            Format::Senpi,
        )?))
    }

    fn scan_for_sync_output(
        &self,
        context: &AdapterSyncContext,
        since_ts: Option<i64>,
        include_events: bool,
        force: bool,
    ) -> anyhow::Result<Option<SyncScanOutput>> {
        Ok(Some(pi_session::scan_for_sync_output(
            &resolve_session_dirs()?,
            &[],
            context,
            since_ts,
            include_events,
            force,
            Format::Senpi,
        )?))
    }
}

fn resolve_session_dirs() -> anyhow::Result<Vec<PathBuf>> {
    let home = dirs::home_dir().ok_or_else(|| anyhow::anyhow!("no home dir"))?;
    let cwd = std::env::current_dir()?;
    let agent_override = std::env::var("SENPI_CODING_AGENT_DIR").ok();
    let session_override = std::env::var("SENPI_CODING_AGENT_SESSION_DIR").ok();
    let session_dir =
        session_root(&home, &cwd, agent_override.as_deref(), session_override.as_deref());
    Ok(if session_dir.is_dir() { vec![session_dir] } else { Vec::new() })
}

fn session_root(
    home: &std::path::Path,
    cwd: &std::path::Path,
    agent: Option<&str>,
    sessions: Option<&str>,
) -> PathBuf {
    if let Some(path) = sessions.filter(|path| !path.is_empty()) {
        return expand_path(path, home, cwd);
    }
    let agent = agent
        .filter(|path| !path.is_empty())
        .map(|path| expand_path(path, home, cwd))
        .or_else(|| {
            cwd.ancestors()
                .take_while(|path| *path != home)
                .map(|path| path.join(".senpi/agent"))
                .find(|path| path.is_dir())
        })
        .unwrap_or_else(|| home.join(".senpi/agent"));
    let project = cwd
        .ancestors()
        .take_while(|path| *path != home)
        .map(|path| path.join(".senpi"))
        .find(|path| path.is_dir());
    project
        .as_deref()
        .and_then(|path| settings_session_dir(path, home, cwd))
        .or_else(|| settings_session_dir(&agent, home, cwd))
        .unwrap_or_else(|| agent.join("sessions"))
}

fn expand_path(path: &str, home: &std::path::Path, cwd: &std::path::Path) -> PathBuf {
    if path == "~" {
        return home.to_path_buf();
    }
    if let Some(rest) = path.strip_prefix("~/") {
        return home.join(rest);
    }
    #[cfg(windows)]
    if let Some(rest) = path.strip_prefix("~\\") {
        return home.join(rest);
    }
    cwd.join(path)
}

mod settings;
use settings::settings_session_dir;

#[cfg(test)]
mod tests;
