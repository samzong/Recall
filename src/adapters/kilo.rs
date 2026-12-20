use tracing::debug;

use crate::adapters::AdapterSyncContext;
use crate::adapters::opencode;
use crate::adapters::{RawSession, ResumeCommand, SourceAdapter, SyncScanOutput};

pub(crate) struct KiloCodeAdapter;

impl SourceAdapter for KiloCodeAdapter {
    fn id(&self) -> &str {
        "kilo-code"
    }

    fn label(&self) -> &str {
        "KL"
    }

    fn usage_parser_version(&self) -> Option<u32> {
        Some(opencode::USAGE_PARSER_VERSION)
    }

    fn resume_command(&self, source_id: &str) -> Option<ResumeCommand> {
        Some(ResumeCommand::new("kilo", &["--session", source_id]))
    }

    fn start_command(&self, prompt: String) -> Option<ResumeCommand> {
        Some(ResumeCommand {
            program: "kilo".to_string(),
            args: vec!["--prompt".to_string(), prompt],
        })
    }

    fn scan(&self) -> anyhow::Result<Vec<RawSession>> {
        let Some(conn) = open_kilo_db()? else {
            return Ok(vec![]);
        };
        opencode::scan(&conn, true)
    }

    fn scan_for_sync_output(
        &self,
        context: &AdapterSyncContext,
        since_ts: Option<i64>,
        include_events: bool,
        force: bool,
    ) -> anyhow::Result<Option<SyncScanOutput>> {
        Ok(Some(opencode::scan_for_sync_output_with_options(
            open_kilo_db()?,
            context,
            since_ts,
            include_events,
            force,
            opencode::ScanOptions::default(),
        )?))
    }
}

fn open_kilo_db() -> anyhow::Result<Option<rusqlite::Connection>> {
    let Some(db_path) = super::paths::xdg_database("kilo", "KILO_DB") else {
        debug!("Kilo Code DB not found, skipping");
        return Ok(None);
    };
    opencode::open_readonly(&db_path)
}
