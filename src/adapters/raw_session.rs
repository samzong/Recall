use super::RawMessage;
use crate::types::{ExcludedCodexUsage, ParentLink, RawSessionEvent, RawUsageEvent, ThreadRole};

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
