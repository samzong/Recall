use std::collections::HashSet;
use std::ffi::OsString;
use std::path::Path;
use std::process::Output;
use std::sync::mpsc;

use super::*;
use crate::db::session_store::ForgetTarget;
use crate::types::Session;

pub(super) struct TrashTask {
    pub(super) count: usize,
    rx: mpsc::Receiver<TrashOutcome>,
}

struct TrashOutcome {
    target_ids: Vec<String>,
    origin: ForgetOrigin,
    result: anyhow::Result<Option<Output>>,
}

impl App {
    pub(super) fn start_search_forget(&mut self, store: &Store) {
        if self.panel_focus == PanelFocus::SessionList && !self.selection.is_empty() {
            let sessions = self.selection.sessions().to_vec();
            self.open_forget_confirmation(sessions, ForgetOrigin::Search, store);
            return;
        }
        let Some(session) = self.results.get(self.selected_index).map(|r| r.session.clone()) else {
            return;
        };
        self.open_forget_confirmation(vec![session], ForgetOrigin::Search, store);
    }

    pub(super) fn start_selected_sessions_forget(&mut self, store: &Store) {
        let sessions = self.selection.sessions().to_vec();
        self.open_forget_confirmation(sessions, ForgetOrigin::SelectedSessions, store);
    }

    pub(super) fn start_viewing_forget(&mut self, store: &Store) {
        if self.viewing.loading || self.viewing.load_error.is_some() {
            return;
        }
        let Some(session) = self.viewing.session.clone() else {
            return;
        };
        self.open_forget_confirmation(vec![session], ForgetOrigin::Viewing, store);
    }

    fn open_forget_confirmation(
        &mut self,
        sessions: Vec<Session>,
        origin: ForgetOrigin,
        store: &Store,
    ) {
        if sessions.is_empty() {
            return;
        }
        let items: Vec<PendingForgetItem> = sessions
            .into_iter()
            .filter(|session| !crate::team_federation::is_team_session(session))
            .map(|session| {
                let title = crate::utils::display_session_title(&session.title);
                let preview = store.preview_forget_session(&session.id).ok().flatten();
                let native_ignored = preview.as_ref().is_none_or(|info| info.native_ignored);
                let sync_id = preview.and_then(|info| info.sync_id);
                PendingForgetItem {
                    source_label: self.source_label_for(&session.source).to_string(),
                    session_id: session.id,
                    source: session.source,
                    source_id: session.source_id,
                    title,
                    native_ignored,
                    sync_id,
                }
            })
            .collect();
        if items.is_empty() {
            self.status_message = Some("Team remote sessions cannot be forgotten locally".into());
            return;
        }
        let can_trash_native = is_default_db_store(store)
            && items.iter().any(|item| item.native_ignored)
            && crate::extension::has_managed_extension("delete");
        self.pending_forget = Some(PendingForget { items, origin, can_trash_native });
        self.mode = AppMode::ConfirmForget;
    }

    pub(super) fn handle_confirm_forget_key(&mut self, key: KeyEvent, store: &Store) {
        match key.code {
            KeyCode::Char('y' | 'Y') => {
                self.confirm_forget(store);
            }
            KeyCode::Char('t' | 'T')
                if self.pending_forget.as_ref().is_some_and(|pending| pending.can_trash_native) =>
            {
                self.confirm_trash_via_extension();
            }
            KeyCode::Char('n' | 'N') | KeyCode::Esc => {
                let origin = self.pending_forget.take().map_or(ForgetOrigin::Search, |p| p.origin);
                self.restore_mode_from_forget_origin(origin);
            }
            _ => {}
        }
    }

    fn restore_mode_from_forget_origin(&mut self, origin: ForgetOrigin) {
        self.mode = match origin {
            ForgetOrigin::SelectedSessions if !self.selection.is_empty() => {
                AppMode::SelectedSessions
            }
            ForgetOrigin::Search | ForgetOrigin::SelectedSessions => AppMode::Search,
            ForgetOrigin::Viewing => AppMode::Viewing,
        };
    }

    fn confirm_forget(&mut self, store: &Store) {
        let Some(pending) = self.pending_forget.take() else {
            self.mode = AppMode::Search;
            return;
        };
        if self.trash_task.is_some() {
            self.restore_mode_from_forget_origin(pending.origin);
            self.status_message = Some("Trash in progress; please wait".to_string());
            return;
        }
        if self.sync_in_flight || self.sync_requested {
            self.restore_mode_from_forget_origin(pending.origin);
            self.status_message =
                Some("Sync in progress; try again after sync finishes".to_string());
            return;
        }
        let _sync_lock = if is_default_db_store(store) {
            if let Ok(Some(lock)) = crate::utils::try_acquire_sync_lock() {
                Some(lock)
            } else {
                self.restore_mode_from_forget_origin(pending.origin);
                self.status_message =
                    Some("Another Recall sync is running; try again shortly".to_string());
                return;
            }
        } else {
            None
        };

        let mut present_targets = Vec::with_capacity(pending.items.len());
        let mut missing_ids = HashSet::new();
        for item in &pending.items {
            match store.get_session_by_id(&item.session_id) {
                Ok(Some(_)) => present_targets.push(ForgetTarget::Id(item.session_id.clone())),
                Ok(None) => {
                    missing_ids.insert(item.session_id.clone());
                }
                Err(error) => {
                    self.restore_mode_from_forget_origin(pending.origin);
                    self.status_message = Some(format!("Forget failed: {error}"));
                    return;
                }
            }
        }

        let missing_count = missing_ids.len();
        let outcomes = if present_targets.is_empty() {
            Vec::new()
        } else {
            match store.forget_sessions(&present_targets) {
                Ok(outcomes) => outcomes,
                Err(error) => {
                    self.restore_mode_from_forget_origin(pending.origin);
                    self.status_message = Some(format!("Forget failed: {error}"));
                    return;
                }
            }
        };
        if !outcomes.is_empty() {
            drop(store.run_bounded_maintenance_locked(Duration::from_millis(20)));
        }

        let removed_ids: HashSet<String> =
            pending.items.iter().map(|item| item.session_id.clone()).collect();
        self.finish_forget_ui_refresh(store, &removed_ids, pending.origin);

        self.status_message =
            Some(format_forget_status(&outcomes, missing_count, pending.items.len()));
    }

    fn confirm_trash_via_extension(&mut self) {
        let Some(pending) = self.pending_forget.take() else {
            self.mode = AppMode::Search;
            return;
        };
        if self.trash_task.is_some() {
            self.restore_mode_from_forget_origin(pending.origin);
            self.status_message = Some("Trash already in progress; please wait".to_string());
            return;
        }
        if self.sync_in_flight || self.sync_requested {
            self.restore_mode_from_forget_origin(pending.origin);
            self.status_message =
                Some("Sync in progress; try again after sync finishes".to_string());
            return;
        }
        let target_ids: Vec<String> = pending
            .items
            .iter()
            .filter(|item| item.native_ignored)
            .map(|item| item.session_id.clone())
            .collect();
        if target_ids.is_empty() {
            self.restore_mode_from_forget_origin(pending.origin);
            self.status_message = Some("No local native sessions selected to trash".to_string());
            return;
        }

        let count = target_ids.len();
        let origin = pending.origin;
        self.restore_mode_from_forget_origin(origin);

        let mut args = Vec::with_capacity(count * 2 + 2);
        for id in &target_ids {
            args.push(OsString::from("--id"));
            args.push(OsString::from(id));
        }
        args.push(OsString::from("--format"));
        args.push(OsString::from("json"));

        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let result = crate::extension::run_managed_subcommand_output("delete", "delete", &args);
            drop(tx.send(TrashOutcome { target_ids, origin, result }));
        });
        self.trash_task = Some(TrashTask { count, rx });
    }

    pub(crate) fn poll_trash(&mut self, store: &Store) {
        let Some(task) = self.trash_task.take() else {
            return;
        };
        match task.rx.try_recv() {
            Ok(outcome) => self.apply_trash_outcome(store, outcome),
            Err(mpsc::TryRecvError::Empty) => {
                self.trash_task = Some(task);
            }
            Err(mpsc::TryRecvError::Disconnected) => {
                self.status_message = Some("Trash worker stopped unexpectedly".to_string());
            }
        }
    }

    fn apply_trash_outcome(&mut self, store: &Store, outcome: TrashOutcome) {
        let output = match outcome.result {
            Ok(Some(output)) => output,
            Ok(None) => {
                self.status_message = Some("recall-delete extension is not installed".to_string());
                return;
            }
            Err(error) => {
                self.status_message = Some(format!("Trash failed: {error}"));
                return;
            }
        };

        let removed_ids: HashSet<String> = if output.status.success() {
            outcome.target_ids.iter().cloned().collect()
        } else {
            outcome
                .target_ids
                .iter()
                .filter(|id| matches!(store.get_session_by_id(id), Ok(None)))
                .cloned()
                .collect()
        };

        if !removed_ids.is_empty() {
            self.finish_forget_ui_refresh(store, &removed_ids, outcome.origin);
        }

        if output.status.success() {
            let trash_id = extract_trash_id(&output.stdout);
            self.status_message =
                Some(format_trash_status(outcome.target_ids.len(), trash_id.as_deref()));
        } else {
            let detail = extract_extension_error(&output.stderr, &output.stdout);
            if removed_ids.is_empty() {
                self.status_message = Some(format!("Trash failed: {detail}"));
            } else {
                self.status_message = Some(format!(
                    "Trashed {} session(s), but error occurred: {detail}",
                    removed_ids.len()
                ));
            }
        }
    }

    fn finish_forget_ui_refresh(
        &mut self,
        store: &Store,
        removed_ids: &HashSet<String>,
        origin: ForgetOrigin,
    ) {
        self.selection.remove_ids(removed_ids);

        let prev_idx = self.selected_index;
        let prev_scroll = self.result_scroll_offset;
        self.results.retain(|result| !removed_ids.contains(&result.session.id));
        self.project_directories = store.list_project_directories().unwrap_or_default();
        self.update_scope_metrics(store);
        self.viewing.invalidate_preview();
        self.last_opened_preview = None;

        if self.query.trim().is_empty() {
            self.load_recent(store);
            if !self.results.is_empty() {
                self.selected_index = prev_idx.min(self.results.len() - 1);
                self.result_scroll_offset = prev_scroll.min(self.results.len() - 1);
                if self.selected_index != 0 {
                    self.load_preview(store);
                }
            }
        } else {
            if self.results.is_empty() {
                self.selected_index = 0;
                self.result_scroll_offset = 0;
                self.panel_focus = PanelFocus::SessionList;
            } else {
                self.selected_index = prev_idx.min(self.results.len() - 1);
                self.result_scroll_offset = prev_scroll.min(self.results.len() - 1);
            }
            self.load_preview(store);
            self.queue_search_now();
        }

        match origin {
            ForgetOrigin::Viewing => {
                self.mode = AppMode::Viewing;
                self.viewing.stack.retain(|frame| !removed_ids.contains(&frame.session.id));
                self.back_out_of_viewing(store);
            }
            ForgetOrigin::SelectedSessions => {
                self.mode = if self.selection.is_empty() {
                    AppMode::Search
                } else {
                    AppMode::SelectedSessions
                };
            }
            ForgetOrigin::Search => {
                self.mode = AppMode::Search;
            }
        }
    }
}

fn extract_trash_id(stdout: &[u8]) -> Option<String> {
    let value: serde_json::Value = serde_json::from_slice(stdout).ok()?;
    value
        .get("trash_id")
        .or_else(|| value.get("id"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
}

fn format_trash_status(count: usize, trash_id: Option<&str>) -> String {
    let subject = if count == 1 { "1 session".to_string() } else { format!("{count} sessions") };
    match trash_id {
        Some(id) => format!("Trashed {subject} to recall-delete trash ({id})"),
        None => format!("Trashed {subject} to recall-delete trash"),
    }
}

fn extract_extension_error(stderr: &[u8], stdout: &[u8]) -> String {
    let stderr_text = String::from_utf8_lossy(stderr);
    if let Some(line) = stderr_text.lines().map(str::trim).find(|line| !line.is_empty()) {
        return line.to_string();
    }
    let stdout_text = String::from_utf8_lossy(stdout);
    if let Some(line) = stdout_text.lines().map(str::trim).find(|line| !line.is_empty()) {
        return line.to_string();
    }
    "recall-delete exited with an error".to_string()
}

fn format_forget_status(
    outcomes: &[crate::db::session_store::ForgetOutcome],
    missing_count: usize,
    requested_count: usize,
) -> String {
    if outcomes.is_empty() {
        return if requested_count <= 1 {
            "Selected session is already missing".to_string()
        } else {
            "All selected sessions are already missing".to_string()
        };
    }
    if outcomes.len() == 1 {
        let outcome = &outcomes[0];
        if missing_count == 0 {
            if outcome.native_ignored {
                return format!(
                    "Forgot {} {} (native files untouched)",
                    outcome.source, outcome.source_id
                );
            }
            if let Some(sync_id) = outcome.ignored_sync_ids.first() {
                return format!(
                    "Forgot {} {} (--sync-id {sync_id}, index only)",
                    outcome.source, outcome.source_id
                );
            }
            return format!("Forgot {} {} (index only)", outcome.source, outcome.source_id);
        }
        if outcome.native_ignored {
            return format!(
                "Forgot 1 session ({missing_count} already missing, native files untouched)"
            );
        }
        if let Some(sync_id) = outcome.ignored_sync_ids.first() {
            return format!(
                "Forgot 1 session (--sync-id {sync_id}, {missing_count} already missing, index only)"
            );
        }
        return format!("Forgot 1 session ({missing_count} already missing, index only)");
    }
    let any_native = outcomes.iter().any(|outcome| outcome.native_ignored);
    let scope_note = if any_native { "native files untouched" } else { "index only" };
    if missing_count == 0 {
        format!("Forgot {} sessions ({scope_note})", outcomes.len())
    } else {
        format!(
            "Forgot {} sessions ({missing_count} already missing, {scope_note})",
            outcomes.len()
        )
    }
}

fn is_default_db_store(store: &Store) -> bool {
    let Some(store_path) = store.conn.path().filter(|path| !path.is_empty()).map(Path::new) else {
        return false;
    };
    let Ok(default_path) = Store::default_db_path() else {
        return false;
    };
    paths_match_same_file(store_path, &default_path)
}

pub(super) fn paths_match_same_file(left: &Path, right: &Path) -> bool {
    if left == right {
        return true;
    }
    match (std::fs::canonicalize(left), std::fs::canonicalize(right)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

#[cfg(test)]
#[path = "forget_tests.rs"]
mod tests;
