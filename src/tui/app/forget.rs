use std::collections::HashSet;
use std::path::Path;

use super::*;
use crate::db::session_store::ForgetTarget;
use crate::types::Session;

impl App {
    pub(super) fn start_search_forget(&mut self) {
        if self.panel_focus == PanelFocus::SessionList && !self.selection.is_empty() {
            let sessions = self.selection.sessions().to_vec();
            self.open_forget_confirmation(sessions, ForgetOrigin::Search);
            return;
        }
        let Some(session) = self.results.get(self.selected_index).map(|r| r.session.clone()) else {
            return;
        };
        self.open_forget_confirmation(vec![session], ForgetOrigin::Search);
    }

    pub(super) fn start_selected_sessions_forget(&mut self) {
        let sessions = self.selection.sessions().to_vec();
        self.open_forget_confirmation(sessions, ForgetOrigin::SelectedSessions);
    }

    pub(super) fn start_viewing_forget(&mut self) {
        if self.viewing.loading || self.viewing.load_error.is_some() {
            return;
        }
        let Some(session) = self.viewing.session.clone() else {
            return;
        };
        self.open_forget_confirmation(vec![session], ForgetOrigin::Viewing);
    }

    fn open_forget_confirmation(&mut self, sessions: Vec<Session>, origin: ForgetOrigin) {
        if sessions.is_empty() {
            return;
        }
        let items: Vec<PendingForgetItem> = sessions
            .into_iter()
            .filter(|session| !crate::team_federation::is_team_session(session))
            .map(|session| {
                let normalized = crate::utils::normalize_single_line_title(&session.title);
                let trimmed = normalized.trim();
                let title =
                    if trimmed.is_empty() { "(untitled)".to_string() } else { trimmed.to_string() };
                PendingForgetItem {
                    source_label: self.source_label_for(&session.source).to_string(),
                    session_id: session.id,
                    source: session.source,
                    source_id: session.source_id,
                    title,
                }
            })
            .collect();
        if items.is_empty() {
            self.status_message = Some("Team remote sessions cannot be forgotten locally".into());
            return;
        }
        self.pending_forget = Some(PendingForget { items, origin });
        self.mode = AppMode::ConfirmForget;
    }

    pub(super) fn handle_confirm_forget_key(&mut self, key: KeyEvent, store: &Store) {
        match key.code {
            KeyCode::Char('y') | KeyCode::Char('Y') | KeyCode::Enter => {
                self.confirm_forget(store);
            }
            KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc => {
                let origin = self.pending_forget.take().map_or(ForgetOrigin::Search, |p| p.origin);
                self.restore_mode_from_forget_origin(origin);
            }
            _ => {}
        }
    }

    fn restore_mode_from_forget_origin(&mut self, origin: ForgetOrigin) {
        self.mode = match origin {
            ForgetOrigin::Search => AppMode::Search,
            ForgetOrigin::SelectedSessions if !self.selection.is_empty() => {
                AppMode::SelectedSessions
            }
            ForgetOrigin::SelectedSessions => AppMode::Search,
            ForgetOrigin::Viewing => AppMode::Viewing,
        };
    }

    fn confirm_forget(&mut self, store: &Store) {
        let Some(pending) = self.pending_forget.take() else {
            self.mode = AppMode::Search;
            return;
        };
        if self.sync_in_flight || self.sync_requested {
            self.restore_mode_from_forget_origin(pending.origin);
            self.status_message =
                Some("Sync in progress; try again after sync finishes".to_string());
            return;
        }
        let _sync_lock = if is_default_db_store(store) {
            match crate::utils::try_acquire_sync_lock() {
                Ok(Some(lock)) => Some(lock),
                Ok(None) | Err(_) => {
                    self.restore_mode_from_forget_origin(pending.origin);
                    self.status_message =
                        Some("Another Recall sync is running; try again shortly".to_string());
                    return;
                }
            }
        } else {
            None
        };

        let targets: Vec<ForgetTarget> =
            pending.items.iter().map(|item| ForgetTarget::Id(item.session_id.clone())).collect();
        let outcomes = match store.forget_sessions(&targets) {
            Ok(outcomes) => outcomes,
            Err(error) => {
                self.restore_mode_from_forget_origin(pending.origin);
                self.status_message = Some(format!("Forget failed: {error}"));
                return;
            }
        };
        let _ = store.run_bounded_maintenance_locked(Duration::from_millis(20));

        let forgotten_ids: HashSet<String> =
            pending.items.iter().map(|item| item.session_id.clone()).collect();
        self.selection.remove_ids(&forgotten_ids);

        let prev_idx = self.selected_index;
        let prev_scroll = self.result_scroll_offset;
        self.results.retain(|result| !forgotten_ids.contains(&result.session.id));
        self.project_directories = store.list_project_directories().unwrap_or_default();
        self.update_scope_metrics(store);
        self.viewing.invalidate_preview();
        self.last_opened_preview = None;

        if self.query.trim().is_empty() {
            self.load_recent(store);
            if !self.results.is_empty() {
                self.selected_index = prev_idx.min(self.results.len() - 1);
                self.result_scroll_offset = prev_scroll.min(self.results.len() - 1);
                self.load_preview(store);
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

        match pending.origin {
            ForgetOrigin::Viewing => {
                self.mode = AppMode::Viewing;
                self.viewing.stack.retain(|frame| !forgotten_ids.contains(&frame.session.id));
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

        self.status_message = Some(if outcomes.len() == 1 {
            format!(
                "Forgot {} {} (native files untouched)",
                outcomes[0].source, outcomes[0].source_id
            )
        } else {
            format!("Forgot {} sessions (native files untouched)", outcomes.len())
        });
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
