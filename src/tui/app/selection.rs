use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;

use super::*;
use crate::share::{MAX_BUNDLE_SESSIONS, ShareRenderOptions};
use crate::tui::share_state::{
    PreviewTarget, SharePickerItem, SharePublishOutcome, SharePublishResponse,
};
use crate::tui::viewing_state::load_bundled_inputs_from_store;
use crate::types::Session;

fn build_selected_share_items(sessions: &[Session]) -> Result<Vec<SharePickerItem>, String> {
    let non_empty: Vec<&Session> =
        sessions.iter().filter(|session| session.message_count > 0).collect();
    if non_empty.is_empty() {
        return Err("Selected sessions have no messages to share".to_string());
    }
    if non_empty.len() > MAX_BUNDLE_SESSIONS {
        return Err(format!(
            "Share bundle supports at most {MAX_BUNDLE_SESSIONS} non-empty sessions; use Export for larger sets"
        ));
    }
    let items = non_empty
        .into_iter()
        .enumerate()
        .map(|(index, session)| {
            let normalized = crate::utils::normalize_single_line_title(&session.title);
            let trimmed = normalized.trim();
            let display_title =
                if trimmed.is_empty() { "(untitled)".to_string() } else { trimmed.to_string() };
            SharePickerItem {
                session: session.clone(),
                parent_id: None,
                depth: 0,
                relation: None,
                via: None,
                role_label: None,
                display_title,
                spawn_anchor: None,
                checked: true,
                is_root: index == 0,
            }
        })
        .collect();
    Ok(items)
}

impl App {
    pub(super) fn toggle_search_selection(&mut self, move_down: bool, store: &Store) {
        let Some(session) = self.results.get(self.selected_index).map(|r| r.session.clone()) else {
            return;
        };
        if crate::team_federation::is_team_session(&session) {
            self.status_message =
                Some("Team remote sessions cannot be added to selection".to_string());
            return;
        }
        self.selection.toggle(session);
        self.status_message = None;
        if move_down {
            self.scroll_result_list_down(store);
        } else {
            self.scroll_result_list_up(store);
        }
    }

    pub(super) fn toggle_viewing_selection(&mut self) {
        if self.viewing.loading || self.viewing.load_error.is_some() {
            return;
        }
        let Some(session) = self.viewing.session.clone() else {
            return;
        };
        if crate::team_federation::is_team_session(&session) {
            self.status_message =
                Some("Team remote sessions cannot be added to selection".to_string());
            return;
        }
        let added = self.selection.toggle(session);
        let count = self.selection.len();
        self.status_message = Some(if added {
            format!("Selected session ({count} selected)")
        } else if count == 0 {
            "Selection cleared".to_string()
        } else {
            format!("Unselected session ({count} selected)")
        });
    }

    pub(super) fn toggle_all_listed_results(&mut self) {
        let outcome = self.selection.select_or_clear_listed(&self.results);
        if outcome.changed == 0 {
            self.status_message = Some(if outcome.skipped_team > 0 {
                "No selectable local sessions in listed results".to_string()
            } else {
                "No listed results to select".to_string()
            });
            return;
        }
        let total = self.selection.len();
        let verb = if outcome.selected_listed { "Selected" } else { "Unselected" };
        let noun = if outcome.changed == 1 { "result" } else { "results" };
        self.status_message =
            Some(format!("{verb} {} listed {noun} ({total} total selected)", outcome.changed));
    }

    pub(super) fn open_selected_sessions_menu(&mut self) {
        if self.selection.is_empty() {
            return;
        }
        self.selection.clamp_cursor();
        self.mode = AppMode::SelectedSessions;
    }

    pub(super) fn handle_selected_sessions_key(&mut self, key: KeyEvent, store: &Store) {
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('d') {
            self.start_selected_sessions_forget(store);
            return;
        }
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => {
                self.mode = AppMode::Search;
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.selection.move_cursor(false);
            }
            KeyCode::Down | KeyCode::Char('j') => {
                self.selection.move_cursor(true);
            }
            KeyCode::Char(' ') | KeyCode::Backspace | KeyCode::Delete => {
                self.selection.remove_at_cursor();
                if self.selection.is_empty() {
                    self.mode = AppMode::Search;
                    self.status_message = Some("Selection cleared".to_string());
                }
            }
            KeyCode::Char('x') | KeyCode::Char('X') => {
                self.selection.clear();
                self.mode = AppMode::Search;
                self.status_message = Some("Selection cleared".to_string());
            }
            KeyCode::Char('e') | KeyCode::Char('E') => {
                let (sessions, missing) = self.revalidate_selection(store);
                if sessions.is_empty() {
                    self.mode = AppMode::Search;
                    self.status_message =
                        Some("All selected sessions are already missing".to_string());
                    return;
                }
                self.start_export_sessions(sessions, ExportOrigin::SelectedSessions);
                if missing > 0 && matches!(self.mode, AppMode::ExportInput) {
                    self.export.skipped_missing = missing;
                }
            }
            KeyCode::Char('f') | KeyCode::Char('F') => {
                self.start_selected_sessions_forget(store);
            }
            KeyCode::Char('c') | KeyCode::Char('C') => {
                let sessions = self.selection.sessions().to_vec();
                self.mode = AppMode::Search;
                self.copy_session_refs(&sessions);
            }
            KeyCode::Char('s') | KeyCode::Char('S') => {
                self.share_selected_sessions(store);
            }
            KeyCode::Char('v') | KeyCode::Char('V') => {
                self.preview_selected_sessions(store);
            }
            KeyCode::Char('o') | KeyCode::Char('O') | KeyCode::Enter => {
                self.open_highlighted_selected_session(store);
            }
            _ => {}
        }
    }

    pub(super) fn prune_missing_results(&mut self, missing_ids: &HashSet<String>, store: &Store) {
        if missing_ids.is_empty() {
            return;
        }
        self.selection.remove_ids(missing_ids);
        let before_len = self.results.len();
        self.results.retain(|result| !missing_ids.contains(&result.session.id));
        if self.results.len() != before_len {
            if self.results.is_empty() {
                self.selected_index = 0;
                self.result_scroll_offset = 0;
                self.panel_focus = PanelFocus::SessionList;
            } else {
                self.selected_index = self.selected_index.min(self.results.len() - 1);
                self.result_scroll_offset = self.result_scroll_offset.min(self.results.len() - 1);
            }
            self.viewing.invalidate_preview();
            self.load_preview(store);
        }
    }

    fn revalidate_selection(&mut self, store: &Store) -> (Vec<Session>, usize) {
        let mut present = Vec::with_capacity(self.selection.len());
        let mut missing_ids = HashSet::new();
        for session in self.selection.sessions() {
            match store.get_session_by_id(&session.id) {
                Ok(Some(fresh)) => present.push(fresh),
                Ok(None) => {
                    missing_ids.insert(session.id.clone());
                }
                Err(_) => present.push(session.clone()),
            }
        }
        let missing_count = missing_ids.len();
        self.prune_missing_results(&missing_ids, store);
        (present, missing_count)
    }

    fn share_selected_sessions(&mut self, store: &Store) {
        if self.share_publish_rx.is_some() {
            return;
        }
        let (present, _) = self.revalidate_selection(store);
        if present.is_empty() {
            self.mode = AppMode::Search;
            self.status_message = Some("All selected sessions are already missing".to_string());
            return;
        }
        let items = match build_selected_share_items(&present) {
            Ok(items) => items,
            Err(message) => {
                self.status_message = Some(message);
                return;
            }
        };
        self.dispatch_bundle_share(store, items, ResumeOrigin::Search);
    }

    fn preview_selected_sessions(&mut self, store: &Store) {
        let (present, _) = self.revalidate_selection(store);
        if present.is_empty() {
            self.mode = AppMode::Search;
            self.status_message = Some("All selected sessions are already missing".to_string());
            return;
        }
        let items = match build_selected_share_items(&present) {
            Ok(items) => items,
            Err(message) => {
                self.status_message = Some(message);
                return;
            }
        };
        let db_path = store.conn.path().filter(|p| !p.is_empty()).map(PathBuf::from);
        let preloaded = if db_path.is_none() {
            Some(load_bundled_inputs_from_store(store, &items).map_err(|e| e.to_string()))
        } else {
            None
        };
        self.dispatch_preview(PreviewTarget::SharePicker, move || {
            let inputs = match db_path {
                Some(path) => Store::open_read_only_at(&path)
                    .and_then(|ro_store| load_bundled_inputs_from_store(&ro_store, &items))
                    .map_err(|error| error.to_string()),
                None => preloaded.unwrap_or_else(|| Err("Preview unavailable".to_string())),
            }?;
            crate::share::create_bundle_preview(&inputs)
                .map(Arc::new)
                .map_err(|error| error.to_string())
        });
    }

    fn open_highlighted_selected_session(&mut self, store: &Store) {
        let Some(session) = self.selection.sessions().get(self.selection.menu_cursor()).cloned()
        else {
            return;
        };
        self.viewing.search_query = self
            .query
            .split(|c: char| !c.is_alphanumeric() && c != '_')
            .filter(|t| !t.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        if self.viewing.load(session, store) {
            self.viewing.stack.clear();
            self.mode = AppMode::Viewing;
        }
    }

    pub(super) fn dispatch_bundle_share(
        &mut self,
        store: &Store,
        selected: Vec<SharePickerItem>,
        origin: ResumeOrigin,
    ) {
        let count = selected.len();
        let config = self.config.clone();
        let db_path = store.conn.path().filter(|p| !p.is_empty()).map(PathBuf::from);
        let preloaded = if db_path.is_none() {
            Some(load_bundled_inputs_from_store(store, &selected).map_err(|e| e.to_string()))
        } else {
            None
        };
        self.share_request_id = self.share_request_id.wrapping_add(1);
        let request_id = self.share_request_id;
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let loaded = match db_path {
                Some(path) => Store::open_read_only_at(&path)
                    .and_then(|s| load_bundled_inputs_from_store(&s, &selected))
                    .map_err(|e| e.to_string()),
                None => preloaded.unwrap_or_else(|| Err("unavailable store".to_string())),
            };
            let result = loaded.and_then(|inputs| {
                crate::share::publish_bundle_with_options(
                    &config,
                    &inputs,
                    &ShareRenderOptions::default(),
                )
                .map(|res| SharePublishOutcome {
                    url: res.url,
                    session_count: res.session_count,
                    bundle_diff: res.bundle_diff,
                })
                .map_err(|e| e.to_string())
            });
            let _ = tx.send(SharePublishResponse { request_id, result });
        });
        self.share_publish_rx = Some(rx);
        self.share_popup = Some(SharePopup {
            url: None,
            message: if count == 1 {
                "Sharing session...".to_string()
            } else {
                format!("Sharing {count} sessions...")
            },
            is_error: false,
            origin,
        });
        self.mode = AppMode::ShareResult;
    }
}

#[cfg(test)]
#[path = "selection_tests.rs"]
mod tests;
