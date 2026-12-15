use std::path::PathBuf;

use crate::adapters::pi_session::{self, Format, USAGE_PARSER_VERSION};
use crate::adapters::{
    AdapterSyncContext, RawSession, ResumeCommand, SourceAdapter, SyncScanOutput, SyncScanResult,
};

pub(crate) struct KimchiAdapter;

impl SourceAdapter for KimchiAdapter {
    fn id(&self) -> &str {
        "kimchi"
    }

    fn label(&self) -> &str {
        "KMC"
    }

    fn resume_command(&self, source_id: &str) -> Option<ResumeCommand> {
        if source_id.is_empty() || source_id.starts_with(['-', '@']) {
            return None;
        }
        Some(ResumeCommand::new("kimchi", &["--resume", source_id]))
    }

    fn start_command(&self, prompt: String) -> Option<ResumeCommand> {
        Some(crate::adapters::prompt_start("kimchi", prompt))
    }

    fn usage_parser_version(&self) -> Option<u32> {
        Some(USAGE_PARSER_VERSION)
    }

    fn scan(&self) -> anyhow::Result<Vec<RawSession>> {
        pi_session::scan(&resolve_session_dirs()?, Format::Kimchi)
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
            Format::Kimchi,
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
            Format::Kimchi,
        )?))
    }
}

fn resolve_session_dirs() -> anyhow::Result<Vec<PathBuf>> {
    let home = dirs::home_dir().ok_or_else(|| anyhow::anyhow!("no home dir"))?;
    let sessions = home.join(".config/kimchi/harness/sessions");
    Ok(if sessions.is_dir() { vec![sessions] } else { Vec::new() })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{FileOperation, Role};

    #[test]
    fn real_session_preserves_messages_usage_and_tool_events() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(
            root.path().join("2026-11-30T18-57-55-428Z_01a22dd2-20e4-7245-a3a2-dfe6fcf2998c.jsonl"),
            include_str!("../../tests/fixtures/kimchi/session.jsonl"),
        )
        .unwrap();
        let sessions = pi_session::scan(&[root.path().to_path_buf()], Format::Kimchi).unwrap();
        assert_eq!(sessions.len(), 1);
        let session = &sessions[0];
        assert_eq!(session.source_id, "01a22dd2-20e4-7245-a3a2-dfe6fcf2998c");
        assert_eq!(session.directory.as_deref(), Some("/tmp/kimchi-project"));
        assert_eq!(session.started_at, 1796065075428);
        assert_eq!(session.messages.len(), 3);
        assert_eq!(session.messages[0].role, Role::User);
        assert!(session.messages[2].content.starts_with("KIMCHI_RECALL_DONE"));
        assert!(!session.messages[2].content.contains("oldText"));
        assert_eq!(session.usage_events.len(), 4);
        let totals = session.usage_events.iter().fold((0, 0), |acc, event| {
            assert_eq!(event.provider, "tokener");
            assert_eq!(event.model, "claude-sonnet-4-6");
            (acc.0 + event.input_tokens, acc.1 + event.output_tokens)
        });
        assert_eq!(totals, (55504, 285));
        assert_eq!(session.events.len(), 6);
        for pair in session.events.as_chunks::<2>().0 {
            assert_eq!(pair[0].tool_call_id, pair[1].tool_call_id);
            assert_eq!(pair[1].status.as_deref(), Some("success"));
        }
        assert_eq!(session.events[0].kind, "file_read");
        assert_eq!(session.events[0].files[0].path, "/tmp/kimchi-project/input.txt");
        assert_eq!(session.events[0].files[0].operation, FileOperation::Read);
        assert_eq!(session.events[2].target.as_deref(), Some("printf KIMCHI_RECALL_SHELL"));
        assert_eq!(session.events[4].kind, "file_write");
        assert_eq!(session.events[4].files[0].operation, FileOperation::Write);
        assert_eq!(session.events[4].files[0].cwd.as_deref(), Some("/tmp/kimchi-project"));
    }
}
