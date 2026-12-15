use std::collections::HashSet;

use super::{SyncJob, SyncRunOptions};
use crate::adapters::{
    AdapterSyncContext, RawSession, ReconcilePlan, ResumeCommand, SourceAdapter, SyncScanOutput,
    SyncScanResult,
};
use crate::config::AppConfig;
use crate::db::store::Store;
use crate::project_scope::ProjectScope;
use crate::types::Session;

struct StaticReconcileAdapter {
    plan: ReconcilePlan,
}

impl SourceAdapter for StaticReconcileAdapter {
    fn id(&self) -> &str {
        "test"
    }

    fn label(&self) -> &str {
        "TST"
    }

    fn scan(&self) -> anyhow::Result<Vec<RawSession>> {
        Ok(Vec::new())
    }

    fn scan_for_sync_output(
        &self,
        _context: &AdapterSyncContext,
        _since_ts: Option<i64>,
        _include_events: bool,
        _force: bool,
    ) -> anyhow::Result<Option<SyncScanOutput>> {
        Ok(Some(SyncScanOutput {
            scan: SyncScanResult::default(),
            reconcile: Some(self.plan.clone()),
        }))
    }

    fn resume_command(&self, _source_id: &str) -> Option<ResumeCommand> {
        None
    }
}

fn make_session(id: &str, source_id: &str, is_import: bool) -> Session {
    Session {
        source: "test".to_string(),
        source_id: source_id.to_string(),
        is_import,
        ..crate::types::test_support::session(id)
    }
}

fn global_job(usage_only: bool, adapters: &[Box<dyn SourceAdapter>]) -> SyncJob {
    SyncJob::new(
        SyncRunOptions {
            force: false,
            verbose: false,
            emit: false,
            usage_only,
            backfill_events: false,
            sources: None,
            scope: ProjectScope::Global,
            target_session: None,
        },
        Store::open_in_memory().unwrap(),
        AppConfig::default(),
        adapters,
    )
    .unwrap()
}

#[test]
fn complete_live_set_preserves_unconfirmed_imported_sessions() {
    let adapters: Vec<Box<dyn SourceAdapter>> = vec![Box::new(StaticReconcileAdapter {
        plan: ReconcilePlan::CompleteLiveSet(HashSet::from(["keep".to_string()])),
    })];
    let mut job = global_job(false, &adapters);
    job.store.insert_session(&make_session("keep-id", "keep", false)).unwrap();
    job.store.insert_session(&make_session("stale-id", "stale", false)).unwrap();
    job.store.insert_session(&make_session("import-id", "imported", true)).unwrap();

    job.run_with(&adapters, None).unwrap();

    assert!(job.store.session_meta("test", "keep").unwrap().is_some());
    assert!(job.store.session_meta("test", "stale").unwrap().is_none());
    assert!(job.store.session_meta("test", "imported").unwrap().is_some());
}

#[test]
fn usage_only_sync_skips_complete_live_set_reconciliation() {
    let adapters: Vec<Box<dyn SourceAdapter>> = vec![Box::new(StaticReconcileAdapter {
        plan: ReconcilePlan::CompleteLiveSet(HashSet::new()),
    })];
    let mut job = global_job(true, &adapters);
    job.store.insert_session(&make_session("stale-id", "stale", false)).unwrap();

    job.run_with(&adapters, None).unwrap();

    assert!(job.store.session_meta("test", "stale").unwrap().is_some());
}
