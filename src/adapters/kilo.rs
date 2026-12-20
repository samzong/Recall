use tracing::debug;

use crate::adapters::AdapterSyncContext;
use crate::adapters::opencode;
use crate::adapters::{ResumeCommand, ScanSettings, SourceAdapter, SyncScanOutput};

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

    fn scan(
        &self,
        context: &AdapterSyncContext,
        ScanSettings { since_ts, include_events, force }: ScanSettings,
    ) -> anyhow::Result<SyncScanOutput> {
        opencode::scan_for_sync_output_with_options(
            open_kilo_db()?,
            context,
            since_ts,
            include_events,
            force,
            opencode::ScanOptions::default(),
        )
    }
}

fn open_kilo_db() -> anyhow::Result<Option<rusqlite::Connection>> {
    let Some(db_path) = super::paths::xdg_database("kilo", "KILO_DB") else {
        debug!("Kilo Code DB not found, skipping");
        return Ok(None);
    };
    opencode::open_readonly(&db_path)
}
