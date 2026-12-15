use crate::adapters::claude_code::{
    self, SessionRoot, scan_roots, scan_roots_for_sync, scan_roots_for_sync_output,
};
use crate::adapters::paths;
use crate::adapters::{
    AdapterSyncContext, RawSession, ResumeCommand, SourceAdapter, SyncScanOutput, SyncScanResult,
};

pub(crate) struct OpenClaudeAdapter;

const SOURCE: &str = "openclaude";

impl SourceAdapter for OpenClaudeAdapter {
    fn id(&self) -> &str {
        SOURCE
    }

    fn label(&self) -> &str {
        "OCL"
    }

    fn resume_command(&self, source_id: &str) -> Option<ResumeCommand> {
        Some(ResumeCommand::new("openclaude", &["--resume", source_id]))
    }

    fn start_command(&self, prompt: String) -> Option<ResumeCommand> {
        Some(crate::adapters::prompt_start("openclaude", prompt))
    }

    fn usage_parser_version(&self) -> Option<u32> {
        Some(claude_code::USAGE_PARSER_VERSION)
    }

    fn scan(&self) -> anyhow::Result<Vec<RawSession>> {
        scan_roots(&resolve_roots()?, SOURCE)
    }

    fn scan_for_sync(
        &self,
        context: &AdapterSyncContext,
        since_ts: Option<i64>,
        include_events: bool,
    ) -> anyhow::Result<Option<SyncScanResult>> {
        Ok(Some(scan_roots_for_sync(&resolve_roots()?, context, since_ts, include_events, SOURCE)?))
    }

    fn scan_for_sync_output(
        &self,
        context: &AdapterSyncContext,
        since_ts: Option<i64>,
        include_events: bool,
        force: bool,
    ) -> anyhow::Result<Option<SyncScanOutput>> {
        Ok(Some(scan_roots_for_sync_output(
            &resolve_roots()?,
            &[],
            context,
            since_ts,
            include_events,
            force,
            SOURCE,
        )?))
    }
}

fn resolve_roots() -> anyhow::Result<Vec<SessionRoot>> {
    if let Some(dir) = paths::env_path_dir("OPENCLAUDE_PROJECTS_DIR") {
        return Ok(paths::existing_dir(dir).map(SessionRoot::ProjectsDir).into_iter().collect());
    }
    if let Some(dir) = paths::env_path_dir("OPENCLAUDE_CONFIG_DIR") {
        return Ok(paths::existing_dir(dir).map(SessionRoot::ConfigDir).into_iter().collect());
    }
    Ok(paths::resolve_home_dir(".openclaude", "~/.openclaude not found, skipping OpenClaude")?
        .map(SessionRoot::ConfigDir)
        .into_iter()
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    const SESSION_ID: &str = "b2951371-c791-4707-bc39-48f069ec89c2";
    const SESSION: &str = include_str!("../../tests/fixtures/openclaude/session.jsonl");

    #[test]
    fn real_session_preserves_messages_events_usage_and_source_relationships() {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("projects/-tmp-openclaude-acceptance");
        fs::create_dir_all(&project).unwrap();
        fs::write(project.join(format!("{SESSION_ID}.jsonl")), SESSION).unwrap();
        let subagents = project.join(SESSION_ID).join("subagents");
        fs::create_dir_all(&subagents).unwrap();
        fs::write(subagents.join("agent-child.jsonl"), SESSION).unwrap();

        for root in [
            SessionRoot::ConfigDir(dir.path().to_path_buf()),
            SessionRoot::ProjectsDir(dir.path().join("projects")),
        ] {
            let sessions = scan_roots(&[root], SOURCE).unwrap();
            assert_eq!(sessions.len(), 2);
            let raw = sessions.iter().find(|raw| raw.source_id == SESSION_ID).unwrap();
            assert_eq!(raw.directory.as_deref(), Some("/tmp/openclaude-acceptance"));
            assert_eq!(raw.started_at, 1_796_054_977_338);
            assert_eq!(raw.messages[2].timestamp, Some(1_796_054_986_416));
            assert_eq!(raw.messages.len(), 3);
            assert_eq!(raw.messages[2].content, "OPENCLAUDE_ACCEPTANCE_BETA");
            assert!(raw.messages.iter().all(|message| !message.content.contains("old_string")));
            assert_eq!(raw.events.len(), 6);
            let names: Vec<_> =
                raw.events.iter().filter_map(|event| event.name.as_deref()).collect();
            assert_eq!(names, ["Read", "Bash", "Edit"]);
            assert_eq!(raw.usage_events.len(), 3);
            assert!(raw.usage_events.iter().all(|event| event.provider == "unknown"));
            assert_eq!(raw.usage_events.iter().map(|event| event.input_tokens).sum::<i64>(), 3764);
            assert_eq!(raw.usage_events.iter().map(|event| event.output_tokens).sum::<i64>(), 13);
            let child = sessions.iter().find(|raw| raw.source_id == "agent-child").unwrap();
            assert_eq!(child.parent_links.len(), 1);
            assert_eq!(child.parent_links[0].source, SOURCE);
            assert_eq!(child.parent_links[0].source_id, SESSION_ID);
        }
    }
}
