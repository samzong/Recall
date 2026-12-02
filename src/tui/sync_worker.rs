use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::Duration;

use crate::db::store::Store;
use crate::project_scope::ProjectScope;
use crate::sync::{SyncRunOptions, run_dashboard_sync_job_quiet, run_sync_job_inner};
use crate::utils;

pub(crate) enum SyncRequest {
    Full { sources: Option<Vec<String>>, scope: ProjectScope },
    Dashboard,
}

pub(crate) struct SyncWorker {
    request_tx: Sender<SyncRequest>,
    response_rx: Receiver<Result<(), String>>,
}

impl SyncWorker {
    pub(crate) fn spawn() -> Self {
        let (request_tx, request_rx) = mpsc::channel();
        let (response_tx, response_rx) = mpsc::channel();
        thread::spawn(move || run_worker(request_rx, response_tx));
        Self { request_tx, response_rx }
    }

    pub(crate) fn refresh(&self, request: SyncRequest) -> bool {
        self.request_tx.send(request).is_ok()
    }

    pub(crate) fn try_recv(&self) -> Option<Result<(), String>> {
        self.response_rx.try_recv().ok()
    }
}

fn drain_pending_maintenance() {
    let Ok(path) = Store::default_db_path() else {
        return;
    };
    let Ok(store) = Store::open_at(&path) else {
        return;
    };
    if !store.background_maintenance_pending().unwrap_or(false) {
        return;
    }
    let mut did_maintenance = false;
    loop {
        let Ok(lock) = utils::acquire_sync_lock_quiet() else {
            return;
        };
        match store.run_pending_maintenance_step_locked() {
            Ok(true) => {
                did_maintenance = true;
            }
            Ok(false) => {
                if did_maintenance {
                    store.checkpoint_wal_truncate();
                }
                return;
            }
            Err(_) => return,
        }
        drop(lock);
        thread::sleep(Duration::from_millis(5));
    }
}

fn run_worker(request_rx: Receiver<SyncRequest>, response_tx: Sender<Result<(), String>>) {
    drain_pending_maintenance();
    while let Ok(request) = request_rx.recv() {
        let result = match request {
            SyncRequest::Full { sources, scope } => run_sync_job_inner(SyncRunOptions {
                force: false,
                verbose: false,
                emit: false,
                usage_only: false,
                backfill_events: false,
                sources,
                scope,
                target_session: None,
            }),
            SyncRequest::Dashboard => run_dashboard_sync_job_quiet(),
        }
        .map_err(|error| format!("{error:#}"));
        if response_tx.send(result).is_err() {
            return;
        }
        drain_pending_maintenance();
    }
}
