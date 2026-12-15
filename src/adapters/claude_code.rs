use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};

use serde_json::Value;
use tracing::debug;
use walkdir::WalkDir;

use crate::adapters::AdapterSyncContext;
use crate::adapters::events as session_events;
use crate::adapters::file_scan::{self, FileScanEntry};
use crate::adapters::invocation_probe::{
    InvocationProbeBudget, ProviderInvocationProbe, is_discovery_tool, nonce_matches_input,
    probe_recent_files,
};
use crate::adapters::json_util::{jsonl_indexed, rfc3339_ms};
use crate::adapters::paths;
use crate::adapters::{
    InventoryIssue, RawMessage, RawSession, ResumeCommand, SourceAdapter, SyncScanOutput,
    SyncScanResult, first_timestamp,
};
use crate::types::{
    EvidenceVisibility, FileEvidence, FileEvidenceKind, FileOperation, ParentLink, ParentRelation,
    RawSessionEvent, RawUsageEvent, Role, ThreadRole,
};

pub(crate) struct ClaudeCodeAdapter;

pub(super) const USAGE_PARSER_VERSION: u32 = 8;
const EVENT_PARSER_VERSION: u32 = 8;
const METADATA_PARSER_VERSION: u32 = 5;

impl SourceAdapter for ClaudeCodeAdapter {
    fn id(&self) -> &str {
        "claude-code"
    }
    fn label(&self) -> &str {
        "CC"
    }

    fn resume_command(&self, source_id: &str) -> Option<ResumeCommand> {
        Some(ResumeCommand::new("claude", &["--resume", source_id]))
    }

    fn start_command(&self, prompt: String) -> Option<ResumeCommand> {
        Some(crate::adapters::prompt_start("claude", prompt))
    }

    fn usage_parser_version(&self) -> Option<u32> {
        Some(USAGE_PARSER_VERSION)
    }

    fn scan(&self) -> anyhow::Result<Vec<RawSession>> {
        scan_claude_dirs(&resolve_claude_dirs()?)
    }

    fn scan_for_sync(
        &self,
        context: &AdapterSyncContext,
        since_ts: Option<i64>,
        include_events: bool,
    ) -> anyhow::Result<Option<SyncScanResult>> {
        Ok(Some(scan_claude_dirs_for_sync(
            &resolve_claude_dirs()?,
            context,
            since_ts,
            include_events,
        )?))
    }

    fn scan_for_sync_output(
        &self,
        context: &AdapterSyncContext,
        since_ts: Option<i64>,
        include_events: bool,
        force: bool,
    ) -> anyhow::Result<Option<SyncScanOutput>> {
        let (roots, missing) = resolve_claude_roots_for_sync()?;
        Ok(Some(scan_roots_for_sync_output(
            &roots,
            &missing,
            context,
            since_ts,
            include_events,
            force,
            "claude-code",
        )?))
    }
}

fn resolve_claude_dirs() -> anyhow::Result<Vec<PathBuf>> {
    let (roots, _) = resolve_claude_roots_for_sync()?;
    Ok(roots
        .into_iter()
        .map(|root| match root {
            SessionRoot::ConfigDir(dir) | SessionRoot::ProjectsDir(dir) => dir,
        })
        .collect())
}

fn resolve_claude_roots_for_sync() -> anyhow::Result<(Vec<SessionRoot>, Vec<PathBuf>)> {
    if let Some(dir) = paths::env_path_dir("CLAUDE_CONFIG_DIR") {
        let Some(existing) = paths::existing_dir(dir.clone()) else {
            debug!("CLAUDE_CONFIG_DIR not found, skipping Claude Code");
            return Ok((Vec::new(), vec![dir]));
        };
        return Ok((vec![SessionRoot::ConfigDir(existing)], Vec::new()));
    }
    let mut dirs = Vec::new();
    let mut missing = Vec::new();
    if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME").filter(|value| !value.is_empty()) {
        let candidate = PathBuf::from(xdg).join("claude-code");
        if let Some(dir) = paths::existing_dir(candidate.clone()) {
            dirs.push(dir);
        } else {
            missing.push(candidate);
        }
    }
    if let Some(home) = dirs::home_dir() {
        let candidate = home.join(".claude");
        if let Some(dir) = paths::existing_dir(candidate.clone()) {
            if !dirs.iter().any(|existing| existing == &dir) {
                dirs.push(dir);
            }
        } else {
            debug!("~/.claude not found, skipping Claude Code");
            missing.push(candidate);
        }
    } else {
        anyhow::bail!("no home dir");
    }
    Ok((dirs.into_iter().map(SessionRoot::ConfigDir).collect(), missing))
}

mod events;
mod parse;
mod probe;
mod scan;
mod usage;

use events::*;
use parse::claude_topology;
pub(crate) use parse::parse_conversation_jsonl;
pub(crate) use probe::probe_invocation_nonce;
#[cfg(test)]
use probe::probe_invocation_nonce_in;
#[cfg(test)]
pub(crate) use scan::parse_conformance_fixture;
use scan::*;
pub(super) use scan::{SessionRoot, scan_roots, scan_roots_for_sync, scan_roots_for_sync_output};
use usage::*;

#[cfg(test)]
mod tests;
