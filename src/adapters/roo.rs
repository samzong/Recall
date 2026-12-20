use std::path::PathBuf;

use tracing::debug;

use crate::adapters::AdapterSyncContext;
use crate::adapters::cline;
use crate::adapters::paths;
use crate::adapters::{ResumeCommand, ScanSettings, SourceAdapter, SyncScanOutput};

const EXTENSION_ID: &str = "rooveterinaryinc.roo-cline";

pub(crate) struct RooAdapter;

impl SourceAdapter for RooAdapter {
    fn id(&self) -> &str {
        "roo"
    }

    fn label(&self) -> &str {
        "ROO"
    }

    fn usage_parser_version(&self) -> Option<u32> {
        Some(cline::USAGE_PARSER_VERSION)
    }

    fn resume_command(&self, _source_id: &str) -> Option<ResumeCommand> {
        None
    }

    fn scan(
        &self,
        context: &AdapterSyncContext,
        ScanSettings { since_ts, include_events, force }: ScanSettings,
    ) -> anyhow::Result<SyncScanOutput> {
        if force {
            return Ok(SyncScanOutput::from_sessions(cline::scan_task_dirs(
                &resolve_tasks_dirs(),
                cline::TaskDialect::Roo,
            )?));
        }
        Ok(cline::scan_task_dirs_for_sync(
            &resolve_tasks_dirs(),
            context,
            since_ts,
            include_events,
            cline::TaskDialect::Roo,
        )?
        .into())
    }
}

fn resolve_tasks_dirs() -> Vec<PathBuf> {
    let dirs = paths::vscode_extension_task_dirs(EXTENSION_ID);
    if dirs.is_empty() {
        debug!("Roo tasks directory not found, skipping Roo");
    }
    dirs
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adapters::test_support::{seed_empty_usage_state, store as setup_store};
    use crate::types::Session;
    use std::fs;
    use std::path::Path;

    fn temp_root(label: &str) -> PathBuf {
        let root =
            std::env::temp_dir().join(format!("recall-roo-test-{label}-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&root).unwrap();
        root
    }

    fn write_ui(root: &Path, task_id: &str, records: serde_json::Value) {
        let dir = root.join(task_id);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("ui_messages.json"), records.to_string()).unwrap();
    }

    #[test]
    fn adapter_identity() {
        assert_eq!(RooAdapter.id(), "roo");
        assert_eq!(RooAdapter.label(), "ROO");
        assert_eq!(RooAdapter.usage_parser_version(), Some(cline::USAGE_PARSER_VERSION));
        assert!(RooAdapter.resume_command("1").is_none());
    }

    #[test]
    fn roo_usage_respects_cutoff_and_openai_subtraction_and_only_api_req_started() {
        let root = temp_root("roo-usage");
        write_ui(
            &root,
            "1762041500000",
            serde_json::json!([
                {
                    "type": "say",
                    "say": "api_req_started",
                    "ts": 1_762_041_500_000_i64,
                    "text": serde_json::json!({
                        "tokensIn": 120,
                        "tokensOut": 40,
                        "cacheReads": 900,
                        "cacheWrites": 100
                    }).to_string()
                },
                {
                    "type": "say",
                    "say": "api_req_started",
                    "ts": 1_762_041_500_100_i64,
                    "text": serde_json::json!({
                        "tokensIn": 1000,
                        "tokensOut": 50,
                        "cacheReads": 700,
                        "cacheWrites": 100,
                        "apiProtocol": "openai"
                    }).to_string()
                },
                {
                    "type": "say",
                    "say": "deleted_api_reqs",
                    "ts": 1_762_041_500_200_i64,
                    "text": serde_json::json!({"tokensIn": 999, "tokensOut": 999}).to_string()
                },
                {
                    "type": "say",
                    "say": "api_req_started",
                    "ts": 1_762_041_600_000_i64,
                    "text": serde_json::json!({
                        "tokensIn": 1500,
                        "tokensOut": 80,
                        "cacheReads": 1000,
                        "cacheWrites": 200
                    }).to_string()
                }
            ]),
        );

        let sessions =
            cline::scan_task_dirs(std::slice::from_ref(&root), cline::TaskDialect::Roo).unwrap();
        assert_eq!(sessions.len(), 1);
        let usage = &sessions[0].usage_events;
        assert_eq!(usage.len(), 3);
        assert_eq!(usage[0].input_tokens, 120);
        assert_eq!(usage[0].cache_read_tokens, 900);
        assert_eq!(usage[0].cache_write_tokens, 100);
        assert_eq!(usage[1].input_tokens, 200);
        assert_eq!(usage[1].provider, "openai");
        assert_eq!(usage[2].input_tokens, 300);
        assert_eq!(usage[2].output_tokens, 80);
        assert_eq!(usage[2].cache_read_tokens, 1000);
        assert_eq!(usage[2].cache_write_tokens, 200);

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn roo_usage_only_backfill_skips_after_seed() {
        let root = temp_root("roo-backfill");
        write_ui(
            &root,
            "1765000000000",
            serde_json::json!([
                {
                    "type": "say",
                    "say": "api_req_started",
                    "ts": 1_765_000_000_000_i64,
                    "text": serde_json::json!({"tokensIn": 500, "tokensOut": 20, "cacheReads": 400}).to_string()
                }
            ]),
        );
        let mtime =
            crate::adapters::file_scan::stat_mtime_ms(&root.join("1765000000000/ui_messages.json"));
        let store = setup_store();
        store
            .insert_session(&Session {
                source: "roo".to_string(),
                source_id: "1765000000000".to_string(),
                updated_at: mtime,
                message_count: 0,
                ..crate::types::test_support::session("internal-roo")
            })
            .unwrap();

        let usage_ctx =
            AdapterSyncContext::from_store_for_test(&store, "roo").unwrap().with_usage_only(true);
        let backfill = cline::scan_task_dirs_for_sync(
            std::slice::from_ref(&root),
            &usage_ctx,
            Some(i64::MAX),
            false,
            cline::TaskDialect::Roo,
        )
        .unwrap();
        assert_eq!(backfill.sessions.len(), 1);
        assert_eq!(backfill.sessions[0].usage_events[0].input_tokens, 100);

        seed_empty_usage_state(&store, "roo", "1765000000000", cline::USAGE_PARSER_VERSION, mtime);
        let done_ctx =
            AdapterSyncContext::from_store_for_test(&store, "roo").unwrap().with_usage_only(true);
        let skipped = cline::scan_task_dirs_for_sync(
            std::slice::from_ref(&root),
            &done_ctx,
            None,
            false,
            cline::TaskDialect::Roo,
        )
        .unwrap();
        assert_eq!(skipped.sessions.len(), 0);
        assert_eq!(skipped.stats.skipped_sessions, 1);
        let _ = fs::remove_dir_all(root);
    }
}
