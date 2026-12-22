use super::super::filters::{MatchMode, TimeBounds};
use super::super::neighbors::NeighborExcerpt;
use super::super::{ThreadRoleFilter, TimeRange};
use crate::project_scope::ProjectScope;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, clap::ValueEnum)]
pub(crate) enum ToolCallStatusFilter {
    Error,
    Success,
    Cancelled,
    #[default]
    Any,
}

impl ToolCallStatusFilter {
    pub(crate) fn parse_str(value: &str) -> anyhow::Result<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "error" | "failed" => Ok(Self::Error),
            "success" | "completed" => Ok(Self::Success),
            "cancelled" | "canceled" => Ok(Self::Cancelled),
            "any" => Ok(Self::Any),
            other => anyhow::bail!(
                "invalid status '{other}'; expected error, success, cancelled, or any"
            ),
        }
    }

    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Error => "error",
            Self::Success => "success",
            Self::Cancelled => "cancelled",
            Self::Any => "any",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, clap::ValueEnum)]
pub(crate) enum ToolCallGroupBy {
    #[default]
    Events,
    Tool,
    Session,
}

impl ToolCallGroupBy {
    pub(crate) fn parse_str(value: &str) -> anyhow::Result<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "events" => Ok(Self::Events),
            "tool" => Ok(Self::Tool),
            "session" => Ok(Self::Session),
            other => anyhow::bail!("invalid group_by '{other}'; expected events, tool, or session"),
        }
    }

    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Events => "events",
            Self::Tool => "tool",
            Self::Session => "session",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub(crate) enum ToolCallKindFilter {
    #[value(name = "tool_call")]
    ToolCall,
    Command,
}

impl ToolCallKindFilter {
    pub(crate) fn parse_str(value: &str) -> anyhow::Result<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "tool_call" => Ok(Self::ToolCall),
            "command" => Ok(Self::Command),
            other => anyhow::bail!("invalid kind '{other}'; expected tool_call or command"),
        }
    }

    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::ToolCall => "tool_call",
            Self::Command => "command",
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct ToolCallSearchQuery {
    pub(crate) status: ToolCallStatusFilter,
    pub(crate) tools: Vec<String>,
    pub(crate) kind: Option<ToolCallKindFilter>,
    pub(crate) query: Option<String>,
    pub(crate) match_mode: MatchMode,
    pub(crate) sources: Option<Vec<String>>,
    pub(crate) scope: ProjectScope,
    pub(crate) time_range: TimeRange,
    pub(crate) time_bounds: TimeBounds,
    pub(crate) session_ids: Option<Vec<String>>,
    pub(crate) thread_role: Option<ThreadRoleFilter>,
    pub(crate) excluded_session_id: Option<String>,
    pub(crate) group_by: ToolCallGroupBy,
    pub(crate) around: u32,
    pub(crate) limit: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub(crate) struct NextSameTool {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) status: Option<String>,
    pub(crate) event_seq: u32,
}

#[derive(Debug, Clone, serde::Serialize)]
pub(crate) struct ToolCallHit {
    pub(crate) session_id: String,
    pub(crate) source: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) project: Option<String>,
    pub(crate) title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) timestamp: Option<i64>,
    pub(crate) event_seq: u32,
    pub(crate) tool: String,
    pub(crate) kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) target: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) status: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) error_excerpt: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) event_ref: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) message_seq: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) next_same_tool: Option<NextSameTool>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) context_before: Vec<NeighborExcerpt>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) context_after: Vec<NeighborExcerpt>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub(crate) struct ToolCallToolBucket {
    pub(crate) tool: String,
    pub(crate) count: u64,
    pub(crate) sessions: u64,
    pub(crate) top_session_ids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub(crate) struct ToolCallSessionBucket {
    pub(crate) session_id: String,
    pub(crate) source: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) project: Option<String>,
    pub(crate) title: String,
    pub(crate) count: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) last_timestamp: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) latest_event_ref: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub(crate) struct ToolCallSearchResult {
    pub(crate) index_scope: &'static str,
    pub(crate) status: &'static str,
    pub(crate) group_by: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) search_scope: Option<&'static str>,
    pub(crate) scan_complete: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) total_calls: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) total_sessions: Option<u64>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(crate) buckets_truncated: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) calls: Vec<ToolCallHit>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) tool_buckets: Vec<ToolCallToolBucket>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) session_buckets: Vec<ToolCallSessionBucket>,
}
