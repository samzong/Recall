use super::events::EventContext;
use super::spec::ScanVersions;
use super::{RawMessage, first_timestamp, last_timestamp, sequence};
use crate::types::{
    ExcludedCodexUsage, ParentLink, RawSessionEvent, RawUsageEvent, Role, ThreadRole,
};

pub(crate) struct RawSession {
    pub(crate) source_id: String,
    pub(crate) directory: Option<String>,
    pub(crate) started_at: i64,
    pub(crate) updated_at: Option<i64>,
    pub(crate) source_updated_at: Option<i64>,
    pub(crate) entrypoint: Option<String>,
    pub(crate) messages: Vec<RawMessage>,
    pub(crate) usage_events: Vec<RawUsageEvent>,
    pub(crate) excluded_codex_usage: Vec<ExcludedCodexUsage>,
    pub(crate) usage_parser_version: Option<u32>,
    pub(crate) events: Vec<RawSessionEvent>,
    pub(crate) event_parser_version: Option<u32>,
    pub(crate) source_file_path: Option<String>,
    pub(crate) custom_title: Option<String>,
    pub(crate) summary: Option<String>,
    pub(crate) duration_minutes: Option<u32>,
    pub(crate) thread_role: Option<ThreadRole>,
    pub(crate) parent_links: Vec<ParentLink>,
    pub(crate) metadata_parser_version: Option<u32>,
    pub(crate) refresh_session_on_metadata_backfill: bool,
    pub(crate) refresh_session_metadata: bool,
}

impl RawSession {
    pub(crate) fn source_updated_at(&self) -> Option<i64> {
        self.source_updated_at.or(self.updated_at)
    }

    pub(crate) fn search_only(
        source_id: impl Into<String>,
        directory: Option<String>,
        started_at: i64,
        updated_at: Option<i64>,
        entrypoint: Option<String>,
        messages: Vec<RawMessage>,
    ) -> Self {
        Self {
            source_id: source_id.into(),
            directory,
            started_at,
            updated_at,
            source_updated_at: None,
            entrypoint,
            messages,
            usage_events: Vec::new(),
            excluded_codex_usage: Vec::new(),
            usage_parser_version: None,
            events: Vec::new(),
            event_parser_version: None,
            source_file_path: None,
            custom_title: None,
            summary: None,
            duration_minutes: None,
            thread_role: None,
            parent_links: Vec::new(),
            metadata_parser_version: None,
            refresh_session_on_metadata_backfill: false,
            refresh_session_metadata: false,
        }
    }

    pub(crate) fn with_usage(
        mut self,
        usage_events: Vec<RawUsageEvent>,
        parser_version: u32,
    ) -> Self {
        self.usage_events = usage_events;
        self.usage_parser_version = Some(parser_version);
        self
    }

    pub(crate) fn with_events(mut self, events: Vec<RawSessionEvent>, parser_version: u32) -> Self {
        self.events = events;
        self.event_parser_version = Some(parser_version);
        self
    }
}

pub(crate) struct TurnCollector {
    pub(crate) messages: Vec<RawMessage>,
    pub(crate) events: Vec<RawSessionEvent>,
    pub(crate) usage_events: Vec<RawUsageEvent>,
    pub(crate) source_path: Option<String>,
    pub(crate) include_events: bool,
    usage_version: Option<u32>,
    event_version: Option<u32>,
}

impl TurnCollector {
    pub(crate) fn new(
        source_path: Option<String>,
        include_events: bool,
        versions: ScanVersions,
    ) -> Self {
        Self {
            messages: Vec::new(),
            events: Vec::new(),
            usage_events: Vec::new(),
            source_path,
            include_events,
            usage_version: versions.usage,
            event_version: versions.event,
        }
    }

    pub(crate) fn push_message(&mut self, role: Role, content: String, timestamp: Option<i64>) {
        if !content.is_empty() {
            self.messages.push(RawMessage::new(role, content, timestamp));
        }
    }

    pub(crate) fn last_message_seq(&self) -> Option<u32> {
        self.messages.len().checked_sub(1).map(sequence)
    }

    pub(crate) fn next_event_seq(&self) -> u32 {
        sequence(self.events.len())
    }

    pub(crate) fn next_usage_seq(&self) -> u32 {
        sequence(self.usage_events.len())
    }

    pub(crate) fn event_context(
        &self,
        timestamp: Option<i64>,
        source_event_id: Option<String>,
    ) -> EventContext {
        EventContext {
            event_seq: self.next_event_seq(),
            timestamp,
            source_path: self.source_path.clone(),
            source_event_id,
            message_seq: self.last_message_seq(),
            parser_version: self.event_version.unwrap_or(0),
        }
    }

    pub(crate) fn push_event(&mut self, event: RawSessionEvent) {
        if self.include_events {
            self.events.push(event);
        }
    }

    pub(crate) fn extend_events(&mut self, iter: impl IntoIterator<Item = RawSessionEvent>) {
        if self.include_events {
            self.events.extend(iter);
        }
    }

    pub(crate) fn push_usage(&mut self, usage: RawUsageEvent) {
        self.usage_events.push(usage);
    }

    pub(crate) fn push_turn_usage(&mut self, mut usage: RawUsageEvent) {
        usage.message_seq = self.last_message_seq();
        self.usage_events.push(usage);
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.messages.is_empty() && self.usage_events.is_empty() && self.events.is_empty()
    }

    pub(crate) fn duration_minutes(&self) -> Option<u32> {
        let first = first_timestamp(None, &self.messages, &self.usage_events, &self.events);
        let last = last_timestamp(None, &self.messages, &self.usage_events, &self.events);
        match (first, last) {
            (Some(first), Some(last)) if last >= first => {
                u32::try_from(last.abs_diff(first) / 60_000).ok()
            }
            _ => None,
        }
    }

    pub(crate) fn into_session(
        self,
        source_id: impl Into<String>,
        directory: Option<String>,
        started_meta: Option<i64>,
        fallback_started_at: i64,
        updated_at: Option<i64>,
        entrypoint: Option<String>,
    ) -> Option<RawSession> {
        if self.is_empty() {
            return None;
        }
        let started_at =
            first_timestamp(started_meta, &self.messages, &self.usage_events, &self.events)
                .unwrap_or(fallback_started_at);
        let mut session = RawSession::search_only(
            source_id,
            directory,
            started_at,
            updated_at,
            entrypoint,
            self.messages,
        );
        session.source_file_path = self.source_path;
        if let Some(version) = self.usage_version {
            session = session.with_usage(self.usage_events, version);
        }
        if self.include_events
            && let Some(version) = self.event_version
        {
            session = session.with_events(self.events, version);
        }
        Some(session)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn turn_collector_respects_empty_usage_and_include_events() {
        let versions = ScanVersions { usage: Some(2), event: Some(3), ..ScanVersions::EMPTY };
        let empty = TurnCollector::new(Some("/tmp/a.jsonl".into()), true, versions);
        assert!(empty.into_session("s0", None, None, 100, Some(100), None).is_none());

        let mut no_events = TurnCollector::new(Some("/tmp/a.jsonl".into()), false, versions);
        no_events.push_message(Role::User, "hi".into(), Some(1_000));
        no_events
            .push_event(no_events.event_context(Some(1_000), None).event("tool_call", "assistant"));
        let session = no_events.into_session("s1", None, None, 999, Some(2_000), None).unwrap();
        assert_eq!(session.started_at, 1_000);
        assert_eq!(session.usage_parser_version, Some(2));
        assert_eq!(session.event_parser_version, None);
        assert!(session.events.is_empty());

        let mut with_events = TurnCollector::new(Some("/tmp/a.jsonl".into()), true, versions);
        with_events.push_message(Role::User, "hi".into(), Some(1_000));
        with_events.push_message(Role::Assistant, "ok".into(), Some(121_000));
        assert_eq!(with_events.duration_minutes(), Some(2));
        let ctx = with_events.event_context(Some(1_500), Some("e1".into()));
        with_events.push_event(ctx.event("tool_call", "assistant"));
        let session = with_events.into_session("s2", None, None, 999, Some(2_000), None).unwrap();
        assert_eq!(session.event_parser_version, Some(3));
        assert_eq!(session.events.len(), 1);
        assert_eq!(session.events[0].message_seq, Some(1));
    }
}
