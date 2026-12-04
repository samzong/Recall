use crate::db::store::Store;
use crate::db::usage_store::SessionUsage;
use crate::session::related::RelatedSessionGraph;
use crate::share::BundledSessionInput;
use crate::tui::layout::MessagePane;
use crate::tui::share_state::{SharePickerItem, SharePickerState};
use crate::tui::text_layout::wrap_visual_rows;
use crate::tui::viewing_usage_worker::{
    ViewingUsageRequest, ViewingUsageResponse, ViewingUsageWorker,
};
use crate::tui::viewing_worker::{ViewingData, ViewingRequest, ViewingResponse, ViewingWorker};
use crate::types::{
    Message, ParentRelation, Role, Session, SessionEventRecord, SessionUsageEventRecord, ThreadRole,
};

#[derive(Debug, Clone)]
pub(crate) struct ViewingFrame {
    pub(crate) session: Session,
    pub(crate) selected_msg: usize,
    pub(crate) scroll_offset: usize,
}

#[derive(Debug, Clone)]
pub(crate) struct ViewingParent {
    pub(crate) relation: ParentRelation,
    pub(crate) source: String,
    pub(crate) source_id: String,
    pub(crate) indexed: bool,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct ViewingLineage {
    pub(crate) role: Option<ThreadRole>,
    pub(crate) parents: Vec<ViewingParent>,
}

pub(crate) struct SanitizedLine {
    pub(crate) text: String,
    pub(crate) lower: String,
}

pub(crate) fn build_viewing_caches(msgs: &[Message]) -> Vec<Vec<SanitizedLine>> {
    msgs.iter()
        .map(|m| {
            m.content
                .lines()
                .map(|line| {
                    let text = crate::utils::sanitize_line(line);
                    let lower = text.to_lowercase();
                    SanitizedLine { text, lower }
                })
                .collect()
        })
        .collect()
}

#[derive(Debug, Clone, Default)]
pub(crate) struct ViewingSessionSummary {
    pub(crate) user_messages: usize,
    pub(crate) total_messages: usize,
    pub(crate) duration_minutes: Option<u32>,
    pub(crate) usage_events: usize,
    pub(crate) usage: Option<Result<SessionUsage, String>>,
}

impl ViewingSessionSummary {
    pub(crate) fn from_session(
        messages: &[Message],
        duration_minutes: Option<u32>,
        usage_events: usize,
    ) -> Self {
        Self {
            user_messages: messages.iter().filter(|msg| msg.role == Role::User).count(),
            total_messages: messages.len(),
            duration_minutes: duration_minutes.or_else(|| message_span_minutes(messages)),
            usage_events,
            usage: (usage_events == 0).then(|| Ok(SessionUsage::default())),
        }
    }
}

fn message_span_minutes(messages: &[Message]) -> Option<u32> {
    let mut timestamps = messages.iter().filter_map(|msg| msg.timestamp);
    let first = timestamps.next()?;
    let (min_ts, max_ts) =
        timestamps.fold((first, first), |(min_ts, max_ts), ts| (min_ts.min(ts), max_ts.max(ts)));
    Some(max_ts.saturating_sub(min_ts).div_euclid(60_000) as u32)
}

#[derive(Default)]
pub(crate) struct ViewingState {
    pub(crate) messages: Vec<Message>,
    pub(crate) events: Vec<SessionEventRecord>,
    pub(crate) selected_msg: usize,
    pub(crate) scroll_offset: usize,
    pub(crate) summary: Option<ViewingSessionSummary>,
    pub(crate) lineage: Option<ViewingLineage>,
    pub(crate) session: Option<Session>,
    pub(crate) children: Vec<Session>,
    pub(crate) stack: Vec<ViewingFrame>,
    pub(crate) child_selected: usize,
    pub(crate) search_query: String,
    pub(crate) search_input: Option<String>,
    pub(crate) search_cursor: usize,
    pub(crate) search_status: Option<String>,
    pub(crate) lines: Vec<Vec<SanitizedLine>>,
    pub(crate) matches: Vec<usize>,
    pub(crate) local_preview: Option<Result<tempfile::NamedTempFile, String>>,
    preview_session_id: Option<String>,
    pub(crate) loading: bool,
    pub(crate) load_error: Option<String>,
    usage_events: Vec<SessionUsageEventRecord>,
    pending_session: Option<Session>,
    worker: Option<ViewingWorker>,
    request_id: u64,
    restore_position: Option<(usize, usize)>,
    usage_worker: Option<ViewingUsageWorker>,
    usage_request_id: u64,
}

impl ViewingState {
    pub(crate) fn anchor(&mut self, area: ratatui::layout::Rect) {
        self.scroll_offset = self.pane(area.width as usize).scroll_start(
            self.scroll_offset,
            self.selected_msg,
            area.height as usize,
        );
    }

    pub(crate) fn open_child(&mut self, store: &Store, area: ratatui::layout::Rect) -> bool {
        let Some(child) = self.children.get(self.child_selected).cloned() else {
            return false;
        };
        if let Some(session) = self.session.clone() {
            self.stack.push(ViewingFrame {
                session,
                selected_msg: self.selected_msg,
                scroll_offset: self.scroll_offset,
            });
        }
        if self.load(child, store) && !self.loading {
            self.anchor(area);
        }
        true
    }

    pub(crate) fn back(&mut self, store: &Store, area: ratatui::layout::Rect) -> bool {
        let Some(frame) = self.stack.pop() else {
            return false;
        };
        self.reload(frame.session, store, frame.selected_msg, frame.scroll_offset);
        if !self.loading {
            self.anchor(area);
        }
        true
    }

    pub(crate) fn pane(&self, inner_width: usize) -> MessagePane {
        let mut rows = Vec::with_capacity(self.messages.len());
        let mut focus = Vec::with_capacity(self.messages.len());
        for index in 0..self.messages.len() {
            let lines = self.lines.get(index);
            let body: usize = lines
                .map(|lines| {
                    lines.iter().map(|line| wrap_visual_rows(&line.text, inner_width).len()).sum()
                })
                .unwrap_or(0);
            rows.push(body + 2);
            focus.push(1 + usize::from(lines.is_some_and(|lines| !lines.is_empty())));
        }
        MessagePane::new(rows, focus)
    }
    pub(crate) fn search_terms(&self) -> Vec<String> {
        self.search_query.split_whitespace().map(str::to_lowercase).collect()
    }
    pub(crate) fn recompute_matches(&mut self) {
        self.matches.clear();
        let terms = self.search_terms();
        if terms.is_empty() {
            return;
        }
        for (i, msg_lines) in self.lines.iter().enumerate() {
            if msg_lines.iter().any(|l| terms.iter().any(|t| l.lower.contains(t.as_str()))) {
                self.matches.push(i);
            }
        }
    }
    pub(crate) fn jump_match(&mut self, forward: bool) {
        if self.search_query.is_empty() || self.matches.is_empty() {
            if !self.search_query.is_empty() {
                self.search_status = Some("No match".to_string());
            }
            return;
        }
        let current = self.selected_msg;
        let next = if forward {
            self.matches
                .iter()
                .find(|&&i| i > current)
                .copied()
                .or_else(|| self.matches.first().copied())
        } else {
            self.matches
                .iter()
                .rev()
                .find(|&&i| i < current)
                .copied()
                .or_else(|| self.matches.last().copied())
        };
        if let Some(idx) = next {
            self.selected_msg = idx;
            self.search_status = None;
        }
    }
    pub(crate) fn load(&mut self, session: Session, store: &Store) -> bool {
        self.request_id = self.request_id.checked_add(1).expect("viewing request ID exhausted");
        self.usage_request_id = self.usage_request_id.wrapping_add(1);
        self.loading = true;
        self.load_error = None;
        self.restore_position = None;
        self.messages.clear();
        self.events.clear();
        self.usage_events.clear();
        self.lines.clear();
        self.matches.clear();
        self.children.clear();
        self.summary = None;
        self.lineage = None;
        self.invalidate_preview();
        self.selected_msg = 0;
        self.scroll_offset = 0;
        self.search_input = None;
        self.search_cursor = 0;
        self.search_status = None;
        self.session = None;
        self.pending_session = Some(session.clone());
        if let Some(path) = store.conn.path().filter(|path| !path.is_empty()) {
            let worker = self.worker.get_or_insert_with(|| ViewingWorker::spawn(path.into()));
            if !worker.refresh(ViewingRequest { id: self.request_id, session }) {
                self.loading = false;
                self.load_error = Some("Session worker unavailable".into());
            }
            return true;
        }
        let result = ViewingData::load(store, session.clone()).map_err(|error| error.to_string());
        self.apply_viewing_response(
            ViewingResponse { id: self.request_id, session_id: session.id, result },
            store,
        )
    }

    pub(crate) fn reload(
        &mut self,
        session: Session,
        store: &Store,
        selected_msg: usize,
        scroll_offset: usize,
    ) {
        if self.load(session, store) {
            if self.loading {
                self.restore_position = Some((selected_msg, scroll_offset));
            } else {
                self.selected_msg = selected_msg.min(self.messages.len().saturating_sub(1));
                self.scroll_offset = scroll_offset;
            }
        }
    }

    pub(crate) fn reload_current(&mut self, store: &Store) {
        let Some(session) = self.pending_session.as_ref().or(self.session.as_ref()).cloned() else {
            return;
        };
        let position = if self.loading {
            self.restore_position
        } else {
            Some((self.selected_msg, self.scroll_offset))
        };
        if let Some((selected, scroll)) = position {
            self.reload(session, store, selected, scroll);
        } else {
            self.load(session, store);
        }
    }

    pub(crate) fn poll_viewing(&mut self, store: &Store) -> bool {
        let mut changed = false;
        while let Some(worker) = self.worker.as_ref() {
            match worker.try_recv() {
                Ok(response) => changed |= self.apply_viewing_response(response, store),
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    if self.loading {
                        self.loading = false;
                        self.load_error = Some("Session worker unavailable".into());
                    }
                    break;
                }
            }
        }
        changed
    }

    fn apply_viewing_response(&mut self, response: ViewingResponse, store: &Store) -> bool {
        if response.id != self.request_id
            || self.pending_session.as_ref().is_none_or(|session| session.id != response.session_id)
            || !self.loading
        {
            return false;
        }
        self.loading = false;
        let data = match response.result {
            Ok(data) => data,
            Err(error) => {
                self.load_error = Some(error);
                return false;
            }
        };
        self.pending_session = None;
        self.session = Some(data.session);
        self.messages = data.messages;
        self.events = data.events;
        self.usage_events = data.usage_events;
        self.summary = Some(data.summary);
        self.lineage = Some(data.lineage);
        self.children = data.children;
        self.lines = data.lines;
        self.recompute_matches();
        if let Some((selected_msg, scroll_offset)) = self.restore_position.take() {
            self.selected_msg = selected_msg.min(self.messages.len().saturating_sub(1));
            self.scroll_offset = scroll_offset;
        } else if let Some(&first) = self.matches.first() {
            self.selected_msg = first;
        }
        self.request_usage(store, &response.session_id, self.usage_events.len());
        true
    }

    pub(crate) fn invalidate_preview(&mut self) {
        self.local_preview = None;
        self.preview_session_id = None;
    }

    pub(crate) fn ensure_preview(&mut self, store: &Store) {
        if self.loading || self.load_error.is_some() {
            return;
        }
        let Some(session) = self.session.as_ref() else {
            return;
        };
        if self.local_preview.is_some()
            && self.preview_session_id.as_deref() == Some(session.id.as_str())
        {
            return;
        }
        self.preview_session_id = Some(session.id.clone());
        self.local_preview = Some(
            build_session_or_bundle_preview(
                store,
                session,
                Some((&self.messages, &self.events, &self.usage_events)),
            )
            .map_err(|error| error.to_string()),
        );
    }

    pub(crate) fn ensure_preview_for_session(&mut self, store: &Store, session: &Session) {
        if self.local_preview.is_some()
            && self.preview_session_id.as_deref() == Some(session.id.as_str())
        {
            return;
        }
        self.preview_session_id = Some(session.id.clone());
        self.local_preview = Some(
            build_session_or_bundle_preview(store, session, None)
                .map_err(|error| error.to_string()),
        );
    }

    fn request_usage(&mut self, store: &Store, session_id: &str, events: usize) {
        self.usage_request_id = self.usage_request_id.wrapping_add(1);
        if events == 0 {
            return;
        }
        if self.usage_worker.is_none()
            && let Some(path) = store.conn.path().filter(|path| !path.is_empty())
        {
            self.usage_worker = Some(ViewingUsageWorker::spawn(path.into()));
        }
        let sent = self.usage_worker.as_ref().is_some_and(|worker| {
            worker.refresh(ViewingUsageRequest {
                id: self.usage_request_id,
                session_id: session_id.to_string(),
            })
        });
        if !sent && let Some(summary) = self.summary.as_mut() {
            summary.usage = Some(Err("Token totals unavailable".to_string()));
        }
    }

    pub(crate) fn poll_usage(&mut self) {
        while let Some(worker) = self.usage_worker.as_ref() {
            match worker.try_recv() {
                Ok(response) => self.apply_usage_response(response),
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    if let Some(summary) = self.summary.as_mut()
                        && summary.usage.is_none()
                    {
                        summary.usage = Some(Err("Token totals unavailable".to_string()));
                    }
                    break;
                }
            }
        }
    }

    fn apply_usage_response(&mut self, response: ViewingUsageResponse) {
        if response.id == self.usage_request_id
            && self.session.as_ref().is_some_and(|session| session.id == response.session_id)
            && let Some(summary) = self.summary.as_mut()
        {
            summary.usage = Some(response.usage);
        }
    }

    pub(crate) fn clear(&mut self) {
        *self = Self {
            local_preview: self.local_preview.take(),
            preview_session_id: self.preview_session_id.take(),
            worker: self.worker.take(),
            request_id: self.request_id.checked_add(1).expect("viewing request ID exhausted"),
            usage_worker: self.usage_worker.take(),
            usage_request_id: self.usage_request_id,
            child_selected: self.child_selected,
            search_input: self.search_input.take(),
            search_cursor: self.search_cursor,
            ..Self::default()
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usage_response_only_updates_the_requested_session() {
        let mut state = ViewingState {
            session: Some(crate::types::test_support::session("b")),
            summary: Some(ViewingSessionSummary::from_session(&[], None, 1)),
            usage_request_id: 2,
            ..Default::default()
        };
        let response = |id, session_id: &str| ViewingUsageResponse {
            id,
            session_id: session_id.into(),
            usage: Ok(SessionUsage {
                tokens: crate::usage::TokenTotals {
                    input_tokens: 10,
                    total_tokens: 10,
                    ..Default::default()
                },
                ..Default::default()
            }),
        };
        for (id, session_id) in [(1, "a"), (1, "b"), (2, "a")] {
            state.apply_usage_response(response(id, session_id));
            assert!(state.summary.as_ref().unwrap().usage.is_none());
        }
        state.apply_usage_response(response(2, "b"));
        assert_eq!(state.summary.unwrap().usage.unwrap().unwrap().tokens.total_tokens, 10);
    }
}

pub(crate) fn load_bundled_inputs_from_store(
    store: &Store,
    selected: &[SharePickerItem],
) -> anyhow::Result<Vec<BundledSessionInput>> {
    let mut inputs = Vec::with_capacity(selected.len());
    for item in selected {
        let messages = store.get_messages(&item.session.id)?;
        let events = store.list_session_events_for_session(&item.session.id)?;
        let usage_events = store.list_usage_events_for_session(&item.session.id)?;
        let display_meta =
            crate::share::meta::collect_session_display_meta(&item.session, &usage_events);
        inputs.push(BundledSessionInput {
            session: item.session.clone(),
            messages,
            events,
            display_meta,
            parent_id: item.parent_id.clone(),
            depth: item.depth,
            relation: item.relation,
            via: item.via.clone(),
            role_label: item.role_label.clone(),
            display_title: item.display_title.clone(),
            spawn_anchor: item.spawn_anchor,
        });
    }
    Ok(inputs)
}

fn build_session_or_bundle_preview(
    store: &Store,
    session: &Session,
    preloaded: Option<(&[Message], &[SessionEventRecord], &[SessionUsageEventRecord])>,
) -> anyhow::Result<tempfile::NamedTempFile> {
    if let Ok(graph) = RelatedSessionGraph::for_session(store, session) {
        let picker = SharePickerState::from_graph(graph);
        let selected: Vec<SharePickerItem> =
            picker.items.into_iter().filter(|item| item.checked).collect();
        if selected.len() >= 2 {
            let inputs = load_bundled_inputs_from_store(store, &selected)?;
            return crate::share::create_bundle_preview_for(&inputs, Some(&session.id));
        }
    }
    if let Some((messages, events, usage_events)) = preloaded {
        return crate::share::create_session_preview(session, messages, events, usage_events);
    }
    let messages = store.get_messages(&session.id)?;
    let events = store.list_session_events_for_session(&session.id)?;
    let usage_events = store.list_usage_events_for_session(&session.id)?;
    crate::share::create_session_preview(session, &messages, &events, &usage_events)
}

#[cfg(test)]
mod loading_tests;
