use crate::adapters::claude_code::{
    self, SessionRoot, scan_roots, scan_roots_for_sync, scan_roots_for_sync_output,
};
use crate::adapters::paths;
use crate::adapters::{
    AdapterSyncContext, RawSession, ResumeCommand, SourceAdapter, SyncScanOutput, SyncScanResult,
};
use std::path::PathBuf;

pub(crate) struct CherryStudioAdapter;

const SOURCE: &str = "cherry-studio";

impl SourceAdapter for CherryStudioAdapter {
    fn id(&self) -> &str {
        SOURCE
    }

    fn label(&self) -> &str {
        "CS"
    }

    fn resume_command(&self, _source_id: &str) -> Option<ResumeCommand> {
        None
    }

    fn usage_parser_version(&self) -> Option<u32> {
        Some(claude_code::USAGE_PARSER_VERSION)
    }

    fn scan(&self) -> anyhow::Result<Vec<RawSession>> {
        scan_roots(&resolve_roots(), SOURCE)
    }

    fn scan_for_sync(
        &self,
        context: &AdapterSyncContext,
        since_ts: Option<i64>,
        include_events: bool,
    ) -> anyhow::Result<Option<SyncScanResult>> {
        Ok(Some(scan_roots_for_sync(&resolve_roots(), context, since_ts, include_events, SOURCE)?))
    }

    fn scan_for_sync_output(
        &self,
        context: &AdapterSyncContext,
        since_ts: Option<i64>,
        include_events: bool,
        force: bool,
    ) -> anyhow::Result<Option<SyncScanOutput>> {
        Ok(Some(scan_roots_for_sync_output(
            &resolve_roots(),
            &[],
            context,
            since_ts,
            include_events,
            force,
            SOURCE,
        )?))
    }
}

fn resolve_roots() -> Vec<SessionRoot> {
    let data_dir = paths::env_path_dir("CHERRY_STUDIO_DATA_DIR")
        .or_else(|| dirs::config_dir().map(|dir| dir.join("CherryStudio")));
    roots_for_data_dir(data_dir)
}

fn roots_for_data_dir(data_dir: Option<PathBuf>) -> Vec<SessionRoot> {
    data_dir
        .and_then(|dir| paths::existing_dir(dir.join("Data/Agents/.claude/projects")))
        .map(SessionRoot::ProjectsDir)
        .into_iter()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    const SESSION_ID: &str = "ce44bd17-4750-410d-8c42-8a832c0c13f2";
    const SESSION: &str = include_str!("../../tests/fixtures/cherry-studio/session.jsonl");

    #[test]
    fn real_agent_session_preserves_messages_events_and_deduplicated_usage() {
        let dir = tempfile::tempdir().unwrap();
        let project =
            dir.path().join("Data/Agents/.claude/projects/-fixture-cherry-studio-acceptance");
        fs::create_dir_all(&project).unwrap();
        fs::write(project.join(format!("{SESSION_ID}.jsonl")), SESSION).unwrap();
        for other in ["Data/chats", "Data/Agents/.pi/sessions", ".claude/projects"] {
            let path = dir.path().join(other);
            fs::create_dir_all(&path).unwrap();
            fs::write(path.join("plain-chat.jsonl"), SESSION).unwrap();
        }
        let sessions = scan_roots(&roots_for_data_dir(Some(dir.path().into())), SOURCE).unwrap();
        assert_eq!(sessions.len(), 1);
        let raw = &sessions[0];
        assert_eq!(raw.source_id, SESSION_ID);
        assert_eq!(raw.directory.as_deref(), Some("/fixture/cherry-studio-acceptance"));
        assert_eq!(raw.messages.last().unwrap().content, "CHERRY_STUDIO_ACCEPTANCE_BETA");
        assert!(raw.messages.iter().all(|message| !message.content.contains("old_string")));
        let names: Vec<_> = raw.events.iter().filter_map(|event| event.name.as_deref()).collect();
        assert_eq!(names, ["Read", "Bash", "Edit"]);
        assert_eq!(raw.events.len(), 6);
        assert_eq!(raw.usage_events.len(), 4);
        assert!(raw.usage_events.iter().all(|event| event.provider == "unknown"));
        assert_eq!(raw.usage_events.iter().map(|event| event.input_tokens).sum::<i64>(), 5);
        assert_eq!(raw.usage_events.iter().map(|event| event.output_tokens).sum::<i64>(), 389);
        assert_eq!(
            raw.usage_events.iter().map(|event| event.cache_read_tokens).sum::<i64>(),
            36964
        );
        assert_eq!(
            raw.usage_events.iter().map(|event| event.cache_write_tokens).sum::<i64>(),
            18962
        );
    }
}
