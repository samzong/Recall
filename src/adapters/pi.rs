use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use tracing::debug;

use crate::adapters::pi_session::{self, Format, USAGE_PARSER_VERSION, push_existing_unique_dir};
use crate::adapters::{
    AdapterSyncContext, RawSession, ResumeCommand, SourceAdapter, SyncScanOutput, SyncScanResult,
};
use serde_json::Value;

pub(crate) struct PiAdapter;

impl SourceAdapter for PiAdapter {
    fn id(&self) -> &str {
        "pi"
    }

    fn label(&self) -> &str {
        "PI"
    }

    fn resume_command(&self, source_id: &str) -> Option<ResumeCommand> {
        Some(ResumeCommand::new("pi", &["--session", source_id]))
    }

    fn start_command(&self, prompt: String) -> Option<ResumeCommand> {
        Some(crate::adapters::prompt_start("pi", prompt))
    }

    fn usage_parser_version(&self) -> Option<u32> {
        Some(USAGE_PARSER_VERSION)
    }

    fn scan(&self) -> anyhow::Result<Vec<RawSession>> {
        pi_session::scan(&resolve_pi_session_dirs()?, Format::Pi)
    }

    fn scan_for_sync(
        &self,
        context: &AdapterSyncContext,
        since_ts: Option<i64>,
        include_events: bool,
    ) -> anyhow::Result<Option<SyncScanResult>> {
        Ok(Some(pi_session::scan_for_sync(
            &resolve_pi_session_dirs()?,
            context,
            since_ts,
            include_events,
            Format::Pi,
        )?))
    }

    fn scan_for_sync_output(
        &self,
        context: &AdapterSyncContext,
        since_ts: Option<i64>,
        include_events: bool,
        force: bool,
    ) -> anyhow::Result<Option<SyncScanOutput>> {
        let (session_dirs, missing_dirs) = resolve_pi_session_dirs_for_sync()?;
        Ok(Some(pi_session::scan_for_sync_output(
            &session_dirs,
            &missing_dirs,
            context,
            since_ts,
            include_events,
            force,
            Format::Pi,
        )?))
    }
}

fn resolve_pi_session_dirs() -> anyhow::Result<Vec<PathBuf>> {
    Ok(resolve_pi_session_dirs_for_sync()?.0)
}

fn resolve_pi_session_dirs_for_sync() -> anyhow::Result<(Vec<PathBuf>, Vec<PathBuf>)> {
    let home = dirs::home_dir().ok_or_else(|| anyhow::anyhow!("no home dir"))?;
    let mut session_dirs = Vec::new();
    let mut missing_dirs = Vec::new();
    let mut seen = HashSet::new();

    let env_session_dir =
        std::env::var("PI_CODING_AGENT_SESSION_DIR").ok().filter(|path| !path.trim().is_empty());
    let agent_dir = std::env::var("PI_CODING_AGENT_DIR")
        .ok()
        .filter(|path| !path.trim().is_empty())
        .map(|path| expand_home_path(path.trim(), &home))
        .unwrap_or_else(|| home.join(".pi").join("agent"));

    if let Some(session_dir) = env_session_dir.as_deref() {
        let candidate = expand_home_path(session_dir.trim(), &home);
        if candidate.is_dir() {
            push_existing_unique_dir(&mut session_dirs, &mut seen, candidate);
        } else {
            missing_dirs.push(candidate);
        }
        if session_dirs.is_empty() {
            debug!("Pi session directory from PI_CODING_AGENT_SESSION_DIR not found, skipping Pi");
            return Ok((session_dirs, missing_dirs));
        }
    } else if let Some(session_dir) = settings_session_dir(&agent_dir, &home) {
        if session_dir.is_dir() {
            push_existing_unique_dir(&mut session_dirs, &mut seen, session_dir);
        } else {
            missing_dirs.push(session_dir);
        }
    }
    if env_session_dir.is_none() {
        let default_dir = agent_dir.join("sessions");
        if default_dir.is_dir() {
            push_existing_unique_dir(&mut session_dirs, &mut seen, default_dir);
        } else {
            missing_dirs.push(default_dir);
        }
    }

    if session_dirs.is_empty() {
        debug!("Pi session directory not found, skipping Pi");
    }

    Ok((session_dirs, missing_dirs))
}

fn settings_session_dir(agent_dir: &Path, home: &Path) -> Option<PathBuf> {
    settings_session_dir_with_cwd(agent_dir, home, std::env::current_dir().ok().as_deref())
}

fn settings_session_dir_with_cwd(
    agent_dir: &Path,
    home: &Path,
    current_dir: Option<&Path>,
) -> Option<PathBuf> {
    let global = session_dir_from_settings(&agent_dir.join("settings.json"), home);
    let Some(current_dir) = current_dir else {
        return global;
    };
    let project_settings_dir = current_dir.join(".pi");
    session_dir_from_settings(&project_settings_dir.join("settings.json"), home).or(global)
}

fn session_dir_from_settings(settings_path: &Path, home: &Path) -> Option<PathBuf> {
    let content = fs::read_to_string(settings_path).ok()?;
    let settings: Value = serde_json::from_str(&content).ok()?;
    let session_dir = settings.get("sessionDir")?.as_str()?.trim();
    if session_dir.is_empty() {
        return None;
    }
    let session_dir = expand_home_path(session_dir, home);
    if session_dir.is_relative() {
        return Some(settings_path.parent()?.join(session_dir));
    }
    Some(session_dir)
}

fn expand_home_path(path: &str, home: &Path) -> PathBuf {
    if path == "~" {
        return home.to_path_buf();
    }
    if let Some(rest) = path.strip_prefix("~/") {
        return home.join(rest);
    }
    PathBuf::from(path)
}

#[cfg(test)]
mod tests;
