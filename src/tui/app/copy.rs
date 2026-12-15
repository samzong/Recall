use super::*;
use crate::tui::session_ref::format_session_refs;
use crate::types::Session;

impl App {
    pub(super) fn copy_session_refs(&mut self, sessions: &[Session]) {
        self.copy_session_refs_with(sessions, crate::utils::copy_to_clipboard);
    }

    pub(super) fn copy_session_refs_with(
        &mut self,
        sessions: &[Session],
        copy: impl FnOnce(&str) -> anyhow::Result<()>,
    ) {
        if sessions.is_empty() {
            return;
        }
        let text = format_session_refs(sessions);
        self.status_message = Some(match copy(&text) {
            Ok(()) if sessions.len() == 1 => "Copied session reference".to_string(),
            Ok(()) => format!("Copied {} session references", sessions.len()),
            Err(error) => error.to_string(),
        });
    }

    pub(super) fn copy_selected_search_session_ref(&mut self) {
        let Some(session) = self.results.get(self.selected_index).map(|r| r.session.clone()) else {
            return;
        };
        if crate::team_federation::is_team_session(&session) {
            self.status_message =
                Some("Team remote sessions cannot be copied as local Recall refs".to_string());
            return;
        }
        self.copy_session_refs(&[session]);
    }

    pub(super) fn copy_current_viewing_session_ref(&mut self) {
        if self.viewing.loading || self.viewing.load_error.is_some() {
            return;
        }
        let Some(session) = self.viewing.session.clone() else {
            return;
        };
        if crate::team_federation::is_team_session(&session) {
            self.status_message =
                Some("Team remote sessions cannot be copied as local Recall refs".to_string());
            return;
        }
        self.copy_session_refs(&[session]);
    }
}
