use std::fs;
use std::path::{Path, PathBuf};

use crate::adapters::pi_session::{self, Format, USAGE_PARSER_VERSION};
use crate::adapters::{
    AdapterSyncContext, RawSession, ResumeCommand, SourceAdapter, SyncScanOutput, SyncScanResult,
};

pub(crate) struct PrimeAgentAdapter;

impl SourceAdapter for PrimeAgentAdapter {
    fn id(&self) -> &str {
        "prime-agent"
    }

    fn label(&self) -> &str {
        "PRM"
    }

    fn resume_command(&self, source_id: &str) -> Option<ResumeCommand> {
        if source_id.is_empty() || source_id.starts_with(['-', '@']) {
            return None;
        }
        Some(ResumeCommand::new("prime-agent", &["--resume", source_id]))
    }

    fn start_command(&self, prompt: String) -> Option<ResumeCommand> {
        Some(crate::adapters::prompt_start("prime-agent", prompt))
    }

    fn usage_parser_version(&self) -> Option<u32> {
        Some(USAGE_PARSER_VERSION)
    }

    fn scan(&self) -> anyhow::Result<Vec<RawSession>> {
        pi_session::scan(&resolve_session_dirs()?, Format::PrimeAgent)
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
            Format::PrimeAgent,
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
            Format::PrimeAgent,
        )?))
    }
}

fn resolve_session_dirs() -> anyhow::Result<Vec<PathBuf>> {
    let home = dirs::home_dir().ok_or_else(|| anyhow::anyhow!("no home dir"))?;
    let agent_dir = std::env::var("PRIME_AGENT_CODING_AGENT_DIR")
        .ok()
        .filter(|value| !value.is_empty())
        .map(|value| expand_home_path(&value, &home))
        .unwrap_or_else(|| home.join(".prime/agent"));
    let session_dir = std::env::var("PRIME_AGENT_SESSION_DIR")
        .ok()
        .or_else(|| std::env::var("PRIME_AGENT_CODING_AGENT_SESSION_DIR").ok())
        .filter(|value| !value.is_empty())
        .map(|value| expand_home_path(&value, &home))
        .or_else(|| {
            std::env::current_dir().ok().and_then(|cwd| {
                settings_session_dir(&cwd.join(".prime/agent/settings.json"), &home)
            })
        })
        .or_else(|| settings_session_dir(&agent_dir.join("settings.json"), &home))
        .unwrap_or_else(|| agent_dir.join("sessions"));
    Ok(if session_dir.is_dir() { vec![session_dir] } else { Vec::new() })
}

fn settings_session_dir(path: &Path, home: &Path) -> Option<PathBuf> {
    let content = fs::read_to_string(path).ok()?;
    let settings: serde_json::Value = serde_json::from_str(&content).ok()?;
    Some(expand_home_path(settings.get("sessionDir")?.as_str()?, home))
}

fn expand_home_path(path: &str, home: &Path) -> PathBuf {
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
    PathBuf::from(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::Role;

    #[test]
    fn real_session_preserves_messages_usage_and_repl_events() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("01a22d2d-ea4a-7303-a451-58080351d349.jsonl");
        fs::write(&path, include_str!("../../tests/fixtures/prime-agent/session.jsonl")).unwrap();
        let sessions = pi_session::scan(&[root.path().to_path_buf()], Format::PrimeAgent).unwrap();
        assert_eq!(sessions.len(), 1);
        let session = &sessions[0];
        assert_eq!(session.source_id, "01a22d2d-ea4a-7303-a451-58080351d349");
        assert_eq!(session.directory.as_deref(), Some("/tmp/prime-project"));
        assert_eq!(session.started_at, 1796054313546);
        assert_eq!(session.messages.iter().filter(|m| m.role == Role::User).count(), 1);
        let response = session.messages.iter().find(|m| m.role == Role::Assistant).unwrap();
        assert!(response.content.starts_with("PRIME_RECALL_DONE"));
        assert!(!response.content.contains("input_path.read_text()"));
        assert_eq!(session.usage_events.len(), 2);
        let totals = session.usage_events.iter().fold((0, 0, 0), |acc, event| {
            assert_eq!(event.provider, "tokener");
            assert_eq!(event.model, "gpt-5.4");
            (
                acc.0 + event.input_tokens,
                acc.1 + event.output_tokens,
                acc.2 + event.cache_read_tokens,
            )
        });
        assert_eq!(totals, (9621, 258, 7680));
        assert_eq!(session.events.len(), 2);
        let call = &session.events[0];
        let result = &session.events[1];
        assert_eq!(call.name.as_deref(), Some("python_repl"));
        assert_eq!(call.tool_call_id, result.tool_call_id);
        assert_eq!(result.status.as_deref(), Some("success"));
        let attrs = result.attrs_json.as_deref().unwrap();
        assert!(attrs.contains("PRIME_RECALL_SHELL"));
        assert!(attrs.contains("PRIME_RECALL_INPUT=42"));
        assert!(attrs.contains("bashCommands"));
        assert!(attrs.contains("diffs"));
    }
}
