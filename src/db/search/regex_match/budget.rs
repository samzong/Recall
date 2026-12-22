use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

const DEFAULT_SCAN_MAX_BYTES: usize = 256 * 1024 * 1024;
const DEFAULT_SCAN_MAX_SECS: u64 = 5;

#[derive(Debug, Clone, Copy)]
pub(in crate::db::search) struct RegexScanBudget {
    pub(in crate::db::search) max_bytes: usize,
    pub(in crate::db::search) max_duration: Duration,
}

impl Default for RegexScanBudget {
    fn default() -> Self {
        Self {
            max_bytes: DEFAULT_SCAN_MAX_BYTES,
            max_duration: Duration::from_secs(DEFAULT_SCAN_MAX_SECS),
        }
    }
}

pub(in crate::db::search) struct InterruptGuard {
    state: Arc<(Mutex<bool>, Condvar)>,
    worker: Option<std::thread::JoinHandle<()>>,
}

impl InterruptGuard {
    pub(in crate::db::search) fn start(
        handle: rusqlite::InterruptHandle,
        timeout: Duration,
    ) -> Self {
        let state = Arc::new((Mutex::new(false), Condvar::new()));
        let thread_state = Arc::clone(&state);
        let worker = std::thread::spawn(move || {
            let (lock, cvar) = &*thread_state;
            let guard = lock.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            let (done, _) = cvar
                .wait_timeout_while(guard, timeout, |done| !*done)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if !*done {
                handle.interrupt();
            }
        });
        Self { state, worker: Some(worker) }
    }
}

impl Drop for InterruptGuard {
    fn drop(&mut self) {
        let (lock, cvar) = &*self.state;
        let mut done = lock.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        *done = true;
        cvar.notify_one();
        drop(done);
        if let Some(worker) = self.worker.take() {
            let _joined = worker.join();
        }
    }
}

pub(in crate::db::search) struct ScanTracker {
    budget: RegexScanBudget,
    started_at: Instant,
    scanned_bytes: usize,
    rows_checked: usize,
}

impl ScanTracker {
    pub(in crate::db::search) fn new(budget: RegexScanBudget) -> Self {
        Self { budget, started_at: Instant::now(), scanned_bytes: 0, rows_checked: 0 }
    }

    pub(in crate::db::search) fn charge(&mut self, bytes: usize) -> anyhow::Result<()> {
        self.scanned_bytes = self.scanned_bytes.saturating_add(bytes);
        self.rows_checked = self.rows_checked.saturating_add(1);
        if self.scanned_bytes > self.budget.max_bytes {
            return Err(self.budget_error());
        }
        if bytes >= 16_384 || self.rows_checked.is_multiple_of(64) {
            self.check_elapsed()?;
        }
        Ok(())
    }

    pub(in crate::db::search) fn tick_skip(&mut self) -> anyhow::Result<()> {
        self.rows_checked = self.rows_checked.saturating_add(1);
        if self.rows_checked.is_multiple_of(64) {
            self.check_elapsed()?;
        }
        Ok(())
    }

    pub(in crate::db::search) fn check_elapsed(&self) -> anyhow::Result<()> {
        if self.started_at.elapsed() >= self.budget.max_duration {
            return Err(self.budget_error());
        }
        Ok(())
    }

    pub(in crate::db::search) fn budget_error(&self) -> anyhow::Error {
        let elapsed_ms = self.started_at.elapsed().as_millis();
        let scanned_kib = self.scanned_bytes / 1024;
        let max_mib = self.budget.max_bytes / (1024 * 1024);
        let max_secs = self.budget.max_duration.as_secs();
        anyhow::anyhow!(
            "regex scan budget exceeded ({scanned_kib} KiB scanned in {elapsed_ms} ms; limits: {max_mib} MiB, {max_secs}s). Narrow the search with project, source, since/until, or session_id/session_ids."
        )
    }
}

pub(in crate::db::search) fn map_sqlite_interrupt(
    error: rusqlite::Error,
    tracker: &ScanTracker,
) -> anyhow::Error {
    if matches!(
        error,
        rusqlite::Error::SqliteFailure(ref err, _)
            if err.code == rusqlite::ErrorCode::OperationInterrupted
    ) {
        return tracker.budget_error();
    }
    error.into()
}
