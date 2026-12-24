use tracing::debug;

use crate::adapters::AdapterSyncContext;
use crate::adapters::opencode;
use crate::adapters::{ResumeCommand, ScanSettings, SourceAdapter, SyncScanOutput};

adapter_spec!(KiloCodeAdapter {
    id: "kilo-code",
    label: "KL",
    usage_version: opencode::USAGE_PARSER_VERSION,
    resume: |id| Some(ResumeCommand::new("kilo", &["--session", id])),
    start: |prompt| {
        Some(ResumeCommand { program: "kilo".into(), args: vec!["--prompt".into(), prompt] })
    },
    scan(context, ScanSettings { since_ts, include_events, force }) {
        opencode::scan_for_sync_output_with_options(
            open_kilo_db()?,
            context,
            since_ts,
            include_events,
            force,
            opencode::ScanOptions::default(),
        )
    }
});

fn open_kilo_db() -> anyhow::Result<Option<rusqlite::Connection>> {
    let Some(db_path) = super::paths::xdg_database("kilo", "KILO_DB") else {
        debug!("Kilo Code DB not found, skipping");
        return Ok(None);
    };
    opencode::open_readonly(&db_path)
}
