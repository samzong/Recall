use std::collections::HashSet;

use crate::types::{SearchResult, Session};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ListedToggleOutcome {
    pub(crate) changed: usize,
    pub(crate) selected_listed: bool,
    pub(crate) skipped_team: usize,
}

#[derive(Default)]
pub(crate) struct SelectionState {
    items: Vec<Session>,
    menu_cursor: usize,
}

impl SelectionState {
    pub(crate) fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub(crate) fn len(&self) -> usize {
        self.items.len()
    }

    pub(crate) fn contains(&self, session_id: &str) -> bool {
        self.items.iter().any(|session| session.id == session_id)
    }

    pub(crate) fn sessions(&self) -> &[Session] {
        &self.items
    }

    pub(crate) fn non_empty_count(&self) -> usize {
        self.items.iter().filter(|session| session.message_count > 0).count()
    }

    pub(crate) fn menu_cursor(&self) -> usize {
        self.menu_cursor
    }

    pub(crate) fn clamp_cursor(&mut self) {
        if self.items.is_empty() {
            self.menu_cursor = 0;
        } else if self.menu_cursor >= self.items.len() {
            self.menu_cursor = self.items.len() - 1;
        }
    }

    pub(crate) fn move_cursor(&mut self, down: bool) {
        if self.items.is_empty() {
            self.menu_cursor = 0;
            return;
        }
        if down {
            if self.menu_cursor + 1 < self.items.len() {
                self.menu_cursor += 1;
            }
        } else {
            self.menu_cursor = self.menu_cursor.saturating_sub(1);
        }
    }

    pub(crate) fn toggle(&mut self, session: Session) -> bool {
        if let Some(pos) = self.items.iter().position(|existing| existing.id == session.id) {
            self.items.remove(pos);
            self.clamp_cursor();
            false
        } else {
            self.items.push(session);
            true
        }
    }

    pub(crate) fn select_or_clear_listed(
        &mut self,
        results: &[SearchResult],
    ) -> ListedToggleOutcome {
        let mut selectable = Vec::new();
        let mut skipped_team = 0usize;
        for result in results {
            if crate::team_federation::is_team_session(&result.session) {
                skipped_team += 1;
            } else {
                selectable.push(&result.session);
            }
        }
        if selectable.is_empty() {
            return ListedToggleOutcome { changed: 0, selected_listed: false, skipped_team };
        }

        let all_selected = selectable.iter().all(|session| self.contains(&session.id));
        if all_selected {
            let listed_ids: HashSet<&str> =
                selectable.iter().map(|session| session.id.as_str()).collect();
            let before = self.items.len();
            self.items.retain(|session| !listed_ids.contains(session.id.as_str()));
            let removed = before - self.items.len();
            self.clamp_cursor();
            ListedToggleOutcome { changed: removed, selected_listed: false, skipped_team }
        } else {
            let mut added = 0usize;
            for session in selectable {
                if !self.contains(&session.id) {
                    self.items.push(session.clone());
                    added += 1;
                }
            }
            ListedToggleOutcome { changed: added, selected_listed: true, skipped_team }
        }
    }

    pub(crate) fn remove_at_cursor(&mut self) -> Option<Session> {
        if self.items.is_empty() {
            return None;
        }
        self.clamp_cursor();
        let removed = self.items.remove(self.menu_cursor);
        self.clamp_cursor();
        Some(removed)
    }

    pub(crate) fn remove_ids(&mut self, ids: &HashSet<String>) {
        if ids.is_empty() {
            return;
        }
        self.items.retain(|session| !ids.contains(&session.id));
        self.clamp_cursor();
    }

    pub(crate) fn clear(&mut self) {
        self.items.clear();
        self.menu_cursor = 0;
    }
}
