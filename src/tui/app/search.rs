use super::*;

impl App {
    pub(crate) fn load_recent(&mut self, store: &Store) {
        let source_ids = self.source_filter_ids();
        let recent = store
            .list_recent_sessions_for_search_scope(
                source_ids.as_deref(),
                self.filters.active.time,
                &self.filters.active.scope,
                None,
                200,
            )
            .unwrap_or_default();
        self.results =
            recent.into_iter().map(|session| SearchResult { session, snippet: None }).collect();
        self.refresh_subagent_counts(store);
        self.selected_index = 0;
        self.result_scroll_offset = 0;
        self.panel_focus = PanelFocus::SessionList;
        self.search_pending = false;
        self.search_feedback = None;
        self.invalidate_active_search();
        self.load_preview(store);
    }

    pub(crate) fn try_search(&mut self, worker: &SearchWorker) {
        if !self.search_pending {
            return;
        }
        let query = self.query.trim();
        let elapsed = self.last_keystroke.elapsed();
        if elapsed < Duration::from_millis(SEARCH_DEBOUNCE_MS)
            && (elapsed < Duration::from_millis(50)
                || query.is_empty()
                || query
                    .split_whitespace()
                    .any(|term| term.chars().filter(|c| c.is_alphanumeric()).nth(3).is_none())
                || crate::team_federation::is_installed())
        {
            return;
        }
        self.search_pending = false;
        let query = query.to_string();

        let request_id = self.next_search_request_id();
        let request = SearchRequest { id: request_id, query, filters: self.search_filters() };

        if worker.search(request) {
            self.active_search_id = request_id;
            self.search_feedback = Some("Searching...".to_string());
        } else {
            self.search_feedback = None;
            self.status_message = Some("Search worker unavailable".to_string());
        }
    }

    pub(crate) fn apply_search_response(&mut self, store: &Store, response: SearchResponse) {
        if response.id != self.active_search_id || response.query != self.query.trim() {
            return;
        }

        match response.result {
            Ok(mut results) => {
                let previous = response
                    .preserve_selection
                    .then(|| {
                        self.results
                            .get(self.selected_index)
                            .map(|result| result.session.id.clone())
                    })
                    .flatten();
                let scroll = self.result_scroll_offset;
                self.apply_sort(&mut results);
                self.results = results;
                self.refresh_subagent_counts(store);
                let restored = previous
                    .as_deref()
                    .and_then(|id| self.results.iter().position(|result| result.session.id == id));
                if let Some(index) = restored {
                    self.selected_index = index;
                    self.result_scroll_offset = scroll.min(self.results.len().saturating_sub(1));
                } else {
                    self.selected_index = 0;
                    self.result_scroll_offset = 0;
                    self.panel_focus = PanelFocus::SessionList;
                    self.load_preview(store);
                }
                self.search_feedback = None;
            }
            Err(error) => {
                self.results.clear();
                self.subagent_counts.clear();
                self.preview_messages.clear();
                self.search_feedback = None;
                self.status_message = Some(error);
            }
        }
    }

    pub(super) fn refresh_subagent_counts(&mut self, store: &Store) {
        let refs: Vec<&crate::types::Session> = self.results.iter().map(|r| &r.session).collect();
        self.subagent_counts = store.child_subagent_counts(&refs).unwrap_or_default();
    }

    fn next_search_request_id(&mut self) -> u64 {
        self.search_request_id = self.search_request_id.saturating_add(1);
        self.search_request_id
    }

    pub(super) fn invalidate_active_search(&mut self) {
        self.active_search_id = self.next_search_request_id();
    }

    fn search_filters(&self) -> SearchFilters {
        SearchFilters {
            sources: self.source_filter_ids(),
            time_range: self.filters.active.time,
            ..SearchFilters::new(self.filters.active.scope.clone())
        }
    }

    pub(super) fn queue_search(&mut self) {
        self.queue_search_with_feedback("Search queued...");
    }

    pub(super) fn queue_search_now(&mut self) {
        let now = Instant::now();
        self.last_keystroke =
            now.checked_sub(Duration::from_millis(SEARCH_DEBOUNCE_MS)).unwrap_or(now);
        self.search_pending = true;
        self.search_feedback = Some("Search queued...".to_string());
        self.panel_focus = PanelFocus::SessionList;
    }

    pub(super) fn queue_search_with_feedback(&mut self, feedback: &str) {
        self.last_keystroke = Instant::now();
        self.search_pending = true;
        self.search_feedback = Some(feedback.to_string());
    }

    pub(super) fn update_scope_metrics(&mut self, store: &Store) {
        let scope = self.filters.active.scope.clone();
        if let Ok((sessions, messages)) = store.stats_for_search_scope(
            self.source_filter_ids().as_deref(),
            self.filters.active.time,
            &scope,
        ) {
            self.total_sessions = sessions;
            self.total_messages = messages;
        }
    }

    pub(super) fn apply_sort(&self, results: &mut [SearchResult]) {
        if self.effective_sort_order() == SortOrder::Newest {
            results.sort_by_key(|b| {
                std::cmp::Reverse((
                    b.session.updated_at.unwrap_or(b.session.started_at),
                    b.session.started_at,
                ))
            });
        }
    }
}

#[cfg(test)]
mod race_tests {
    use super::*;

    #[test]
    fn load_recent_discards_in_flight_empty_query_response() {
        let store = Store::open_in_memory().unwrap();
        let mut app = App::new(&store, Vec::new(), AppConfig::default());
        let request_id = app.next_search_request_id();
        app.active_search_id = request_id;
        app.search_feedback = Some("Searching...".into());
        app.load_recent(&store);
        app.apply_search_response(
            &store,
            SearchResponse {
                id: request_id,
                query: String::new(),
                result: Err("stale response".into()),
                preserve_selection: false,
            },
        );
        assert_eq!(app.status_message, None);
        assert_eq!(app.search_feedback, None);
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 24)).unwrap();
        terminal.draw(|frame| crate::tui::ui::render(frame, &app)).unwrap();
        let screen: String =
            terminal.backend().buffer().content.iter().map(ratatui::buffer::Cell::symbol).collect();
        assert!(screen.contains("Type to search..."));
    }

    #[test]
    fn subagent_badge_renders_left_of_right_aligned_age() {
        use crate::db::store::SessionTopologyWrite;
        use crate::types::{ParentLink, ParentRelation, ThreadRole};

        let store = Store::open_in_memory().unwrap();
        let mut plain = crate::types::test_support::session("p0");
        plain.source = "codex".to_string();
        plain.source_id = "src-p0".to_string();
        plain.title = "Short".to_string();
        plain.started_at = 3000;
        plain.updated_at = Some(3000);
        store.persist_session_with_usage(&plain, &[], &[], None).unwrap();

        let mut parent = crate::types::test_support::session("p1");
        parent.source = "codex".to_string();
        parent.source_id = "src-p1".to_string();
        parent.title = "Parent Session".to_string();
        parent.started_at = 2000;
        parent.updated_at = Some(2000);
        store.persist_session_with_usage(&parent, &[], &[], None).unwrap();

        for (id, sid, ts) in [("c1", "src-c1", 2100), ("c2", "src-c2", 2200)] {
            let mut child = crate::types::test_support::session(id);
            child.source = "codex".to_string();
            child.source_id = sid.to_string();
            child.title = format!("Subagent {id}");
            child.started_at = ts;
            child.updated_at = Some(ts);
            store
                .persist_session_with_usage_and_events_with_topology(
                    &child,
                    &[],
                    &[],
                    None,
                    &[],
                    None,
                    &SessionTopologyWrite {
                        thread_role: Some(ThreadRole::Subagent),
                        parents: &[ParentLink::new(
                            ParentRelation::Spawn,
                            "codex".to_string(),
                            "src-p1".to_string(),
                        )],
                        parser_version: Some(1),
                    },
                )
                .unwrap();
        }

        let mut app =
            App::new(&store, vec![("codex".to_string(), "CDX".to_string())], AppConfig::default());
        app.filters.active.scope = ProjectScope::Global;
        app.load_recent(&store);

        assert_eq!(app.results.len(), 2);
        assert_eq!(app.subagent_counts.get("p1"), Some(&2));
        let screen = crate::tui::ui::tests::render_to_text(&app, 110, 24);
        let parent_line =
            screen.lines().find(|line| line.contains("Parent Session")).expect("parent row");
        let title_pos = parent_line.find("Parent Session").unwrap();
        let badge_pos = parent_line.find("↳2").expect("subagent badge");
        assert!(badge_pos > title_pos, "badge must appear after title:\n{parent_line}");
    }
}
