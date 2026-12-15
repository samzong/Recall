use std::path::{Component, Path, PathBuf};

use crate::adapters::pi_session::{self, Format, USAGE_PARSER_VERSION};
use crate::adapters::{
    AdapterSyncContext, RawSession, ResumeCommand, SourceAdapter, SyncScanOutput, SyncScanResult,
};

pub(crate) struct GjcAdapter;

impl SourceAdapter for GjcAdapter {
    fn id(&self) -> &str {
        "gjc"
    }

    fn label(&self) -> &str {
        "GJC"
    }

    fn resume_command(&self, source_id: &str) -> Option<ResumeCommand> {
        if source_id.is_empty() || source_id.starts_with(['-', '@']) {
            return None;
        }
        Some(ResumeCommand::new("gjc", &["--resume", source_id]))
    }

    fn start_command(&self, prompt: String) -> Option<ResumeCommand> {
        Some(crate::adapters::prompt_start("gjc", prompt))
    }

    fn usage_parser_version(&self) -> Option<u32> {
        Some(USAGE_PARSER_VERSION)
    }

    fn scan(&self) -> anyhow::Result<Vec<RawSession>> {
        pi_session::scan(&resolve_session_dirs()?, Format::Gjc)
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
            Format::Gjc,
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
            Format::Gjc,
        )?))
    }
}

fn resolve_session_dirs() -> anyhow::Result<Vec<PathBuf>> {
    let home = dirs::home_dir().ok_or_else(|| anyhow::anyhow!("no home dir"))?;
    let config_dir = ["GJC_CONFIG_DIR", "PI_CONFIG_DIR"]
        .into_iter()
        .filter_map(|key| std::env::var(key).ok())
        .find_map(|value| {
            let value = value.trim();
            if value.is_empty() {
                return None;
            }
            let normalized = normalize_path(Path::new(value));
            let normalized = normalized.to_string_lossy();
            (!normalized.split(['/', '\\']).any(|part| part == ".."))
                .then(|| normalized.trim_start_matches(['/', '\\']).to_string())
        })
        .unwrap_or_else(|| ".gjc".to_string());
    let default_agent = home.join(config_dir).join("agent");
    let agent_dir = ["GJC_CODING_AGENT_DIR", "PI_CODING_AGENT_DIR"]
        .into_iter()
        .filter_map(|key| std::env::var(key).ok())
        .find(|value| !value.is_empty())
        .map(|path| std::env::current_dir().map(|cwd| normalize_path(&cwd.join(path))))
        .transpose()?
        .unwrap_or_else(|| default_agent.clone());
    let session_dir = session_root(
        &agent_dir,
        &default_agent,
        std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).as_deref(),
    );
    Ok(if session_dir.is_dir() { vec![session_dir] } else { Vec::new() })
}

fn normalize_path(path: &Path) -> PathBuf {
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if normalized.file_name().is_some_and(|name| name != "..") {
                    normalized.pop();
                } else if !normalized.has_root() {
                    normalized.push(component.as_os_str());
                }
            }
            component => normalized.push(component.as_os_str()),
        }
    }
    normalized
}

fn session_root(agent_dir: &Path, default_agent: &Path, xdg_data: Option<&Path>) -> PathBuf {
    if cfg!(any(target_os = "linux", target_os = "macos"))
        && agent_dir == default_agent
        && let Some(root) = xdg_data.map(|path| path.join("gjc")).filter(|path| path.exists())
    {
        return root.join("sessions");
    }
    agent_dir.join("sessions")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{FileOperation, Role};

    #[test]
    fn real_session_preserves_messages_usage_and_tool_events() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(
            root.path().join("2026-11-30T17-48-10-583Z_01a22d92-45d7-734f-ad8d-06637180ce01.jsonl"),
            include_str!("../../tests/fixtures/gjc/session.jsonl"),
        )
        .unwrap();
        let sessions = pi_session::scan(&[root.path().to_path_buf()], Format::Gjc).unwrap();
        assert_eq!(sessions.len(), 1);
        let session = &sessions[0];
        assert_eq!(session.source_id, "01a22d92-45d7-734f-ad8d-06637180ce01");
        assert_eq!(session.directory.as_deref(), Some("/tmp/gjc-project"));
        assert_eq!(session.started_at, 1796060890583);
        assert_eq!(session.messages.len(), 2);
        assert_eq!(session.messages[0].role, Role::User);
        assert_eq!(session.messages[1].content, "GJC_RECALL_DONE");
        assert_eq!(session.usage_events.len(), 4);
        let totals = session.usage_events.iter().fold((0, 0, 0), |acc, event| {
            assert_eq!(event.provider, "tokener");
            assert_eq!(event.model, "gpt-5.4");
            (
                acc.0 + event.input_tokens,
                acc.1 + event.output_tokens,
                acc.2 + event.cache_read_tokens,
            )
        });
        assert_eq!(totals, (14154, 147, 32256));
        assert_eq!(session.events.len(), 6);
        for pair in session.events.as_chunks::<2>().0 {
            assert_eq!(pair[0].tool_call_id, pair[1].tool_call_id);
            assert_eq!(pair[1].status.as_deref(), Some("success"));
        }
        assert_eq!(session.events[1].files[0].path, "/tmp/gjc-project/input.txt");
        assert_eq!(session.events[1].files[0].operation, FileOperation::Read);
        assert_eq!(session.events[2].target.as_deref(), Some("printf GJC_RECALL_SHELL"));
        assert_eq!(session.events[4].kind, "file_write");
        assert_eq!(session.events[4].files[0].path, "input.txt");
        assert_eq!(session.events[4].files[0].cwd.as_deref(), Some("/tmp/gjc-project"));
    }
}
