use super::projection::project_coverage;
use super::{
    EMPTY_INDEX, EventList, FileHistoryTarget, MCP_INLINE_MAX_BYTES, SEARCH_EMPTY, Store,
    enforce_inline_budget, iso8601, sanitize_lossy_text, store_is_empty, truncate_chars,
    truncate_json_bytes,
};

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(in crate::mcp) struct McpFileHistorySession {
    pub(in crate::mcp) session_id: String,
    pub(in crate::mcp) source: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(in crate::mcp) project: Option<String>,
    pub(in crate::mcp) title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(in crate::mcp) first_timestamp: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(in crate::mcp) last_timestamp: Option<String>,
    pub(in crate::mcp) writes: u64,
    pub(in crate::mcp) reads: u64,
    pub(in crate::mcp) commands: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(in crate::mcp) latest_event_ref: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(in crate::mcp) discussion_seq: Option<u32>,
}

pub(super) fn build_grouped_event_list(
    store: &Store,
    summary: crate::db::search::FileHistorySessionSummary,
    target_file: Option<FileHistoryTarget>,
    explicit_limit: Option<u32>,
    index_scope: Option<String>,
) -> Result<EventList, String> {
    let sessions: Vec<McpFileHistorySession> = summary
        .sessions
        .into_iter()
        .map(|item| McpFileHistorySession {
            session_id: item.session_id,
            source: item.source,
            project: item.project,
            title: truncate_chars(&sanitize_lossy_text(&item.title), 160).0,
            first_timestamp: item.first_timestamp.map(iso8601),
            last_timestamp: item.last_timestamp.map(iso8601),
            writes: item.writes,
            reads: item.reads,
            commands: item.commands,
            latest_event_ref: item.latest_event_ref,
            discussion_seq: item.discussion_seq,
        })
        .collect();
    let message = if sessions.is_empty() {
        Some(if store_is_empty(store) {
            EMPTY_INDEX.to_string()
        } else if target_file.is_some() {
            "No matching file evidence.".to_string()
        } else {
            SEARCH_EMPTY.to_string()
        })
    } else {
        None
    };
    let mut list = EventList {
        message,
        events: Vec::new(),
        index_scope,
        total_events: Some(summary.total_events),
        total_writes: Some(summary.total_writes),
        total_reads: Some(summary.total_reads),
        total_sessions: Some(summary.total_sessions),
        sessions,
        target_file,
        coverage: summary.coverage.map(project_coverage),
        ..Default::default()
    };
    if explicit_limit.is_none() {
        let budget = MCP_INLINE_MAX_BYTES;
        if enforce_inline_budget(&list, budget).is_err() {
            for item in &mut list.sessions {
                item.title = truncate_json_bytes(&item.title, 48);
                if let Some(project) = item.project.as_mut() {
                    *project = truncate_json_bytes(project, 64);
                }
            }
            while list.sessions.len() > 1 && enforce_inline_budget(&list, budget).is_err() {
                list.sessions.pop();
            }
        }
        enforce_inline_budget(&list, budget)?;
    }
    Ok(list)
}
