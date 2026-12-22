mod validate;

use clap::{Args, ValueEnum};

use crate::db::search::{
    AggregateGroupBy, MatchMode, MessageRoleFilter, ThreadRoleFilter, ToolCallGroupBy,
    ToolCallStatusFilter,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub(crate) enum SearchGroupBy {
    Project,
    Source,
    Day,
    Week,
    Session,
    Role,
    Tool,
    Events,
}

impl SearchGroupBy {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Project => "project",
            Self::Source => "source",
            Self::Day => "day",
            Self::Week => "week",
            Self::Session => "session",
            Self::Role => "role",
            Self::Tool => "tool",
            Self::Events => "events",
        }
    }

    pub(crate) fn to_aggregate(self) -> anyhow::Result<AggregateGroupBy> {
        match self {
            Self::Project => Ok(AggregateGroupBy::Project),
            Self::Source => Ok(AggregateGroupBy::Source),
            Self::Day => Ok(AggregateGroupBy::Day),
            Self::Week => Ok(AggregateGroupBy::Week),
            Self::Session => Ok(AggregateGroupBy::Session),
            Self::Role => Ok(AggregateGroupBy::Role),
            other => anyhow::bail!(
                "--group-by {} is not supported with --messages; expected project, source, day, week, session, or role",
                other.as_str()
            ),
        }
    }

    pub(crate) fn to_tool_calls(self) -> anyhow::Result<ToolCallGroupBy> {
        match self {
            Self::Events => Ok(ToolCallGroupBy::Events),
            Self::Tool => Ok(ToolCallGroupBy::Tool),
            Self::Session => Ok(ToolCallGroupBy::Session),
            other => anyhow::bail!(
                "--group-by {} is not supported with --calls/--failed; expected events, tool, or session",
                other.as_str()
            ),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SearchMode {
    Sessions,
    Messages,
    MessageAggregate,
    FileHistory,
    ToolCalls,
}

#[derive(Args)]
pub(crate) struct SearchArgs {
    #[arg(
        help = "Search query text (optional with --messages --count/--group-by, --file, or --calls/--failed)"
    )]
    pub(crate) query: Option<String>,

    #[arg(
        long,
        help_heading = "Scope & Output",
        help = "Filter by comma-separated source ids or labels"
    )]
    pub(crate) source: Option<String>,
    #[arg(
        long,
        help_heading = "Scope & Output",
        value_parser = crate::query::parse_time_range_arg,
        help = "Filter by preset time range (legacy; prefer --since/--until)"
    )]
    pub(crate) time: Option<String>,
    #[arg(
        long,
        help_heading = "Scope & Output",
        help = "Inclusive lower time bound: today, <N>h, <N>d, week, month, YYYY-MM-DD, or RFC3339"
    )]
    pub(crate) since: Option<String>,
    #[arg(
        long,
        help_heading = "Scope & Output",
        help = "Exclusive upper time bound: today, <N>h, <N>d, week, month, YYYY-MM-DD, or RFC3339"
    )]
    pub(crate) until: Option<String>,
    #[arg(
        long,
        help_heading = "Scope & Output",
        help = "Filter by a path, owner/repo, a remote URL, @group, or all"
    )]
    pub(crate) project: Option<String>,
    #[arg(
        long = "session-id",
        help_heading = "Scope & Output",
        help = "Limit search to one or more Recall session ids (repeatable or comma-separated)"
    )]
    pub(crate) session_id: Vec<String>,
    #[arg(
        long,
        help_heading = "Scope & Output",
        value_parser = clap::value_parser!(u32).range(1..=50),
        help = "Maximum hits or buckets to return (maximum 50)"
    )]
    pub(crate) limit: Option<u32>,
    #[arg(
        long,
        help_heading = "Scope & Output",
        value_enum,
        default_value_t = crate::query::SearchFormat::Text
    )]
    pub(crate) format: crate::query::SearchFormat,
    #[arg(
        long,
        help_heading = "Scope & Output",
        help = "Exclude this Recall session id from results"
    )]
    pub(crate) exclude_session: Option<String>,
    #[arg(
        long,
        help_heading = "Scope & Output",
        help = "Unique literal copied into this invocation so Recall can exclude the invoking session"
    )]
    pub(crate) invocation_nonce: Option<String>,
    #[arg(
        long,
        help_heading = "Scope & Output",
        help = "Search only the local index without contacting Team (session/message search)"
    )]
    pub(crate) local_only: bool,

    #[arg(
        long,
        help_heading = "Text Search",
        help = "Search individual messages with sequence anchors (required for --count and message --group-by)"
    )]
    pub(crate) messages: bool,
    #[arg(long, help_heading = "Text Search", value_enum, help = "Filter by message speaker role")]
    pub(crate) role: Option<MessageRoleFilter>,
    #[arg(long, help_heading = "Text Search", value_enum, help = "Filter by topology thread role")]
    pub(crate) thread_role: Option<ThreadRoleFilter>,
    #[arg(
        long,
        help_heading = "Text Search",
        help = "Exclude messages containing this term (repeatable)"
    )]
    pub(crate) exclude: Vec<String>,
    #[arg(
        long = "or-query",
        help_heading = "Text Search",
        help = "Additional OR query fused via RRF (repeatable, max 8)"
    )]
    pub(crate) or_query: Vec<String>,
    #[arg(
        long = "match",
        help_heading = "Text Search",
        value_enum,
        help = "Match mode: keywords, all, literal, or regex (calls/failed accept literal or regex)"
    )]
    pub(crate) match_mode: Option<MatchMode>,
    #[arg(
        long,
        help_heading = "Text Search",
        value_parser = clap::value_parser!(u32).range(1..=5),
        help = "Maximum matches per session (1-5, requires --messages)"
    )]
    pub(crate) per_session_limit: Option<u32>,
    #[arg(
        long,
        help_heading = "Text Search",
        value_parser = clap::value_parser!(u32).range(0..=2),
        help = "Include 1 or 2 neighboring messages before and after each match (--messages or --calls/--failed)"
    )]
    pub(crate) around: Option<u32>,
    #[arg(
        long,
        help_heading = "Text Search",
        help = "Aggregate exact message and session counts locally (requires --messages)"
    )]
    pub(crate) count: bool,
    #[arg(
        long,
        help_heading = "Text Search",
        value_enum,
        help = "Group counts by dimension (messages: project/source/day/week/session/role; --file: session; --calls/--failed: events/tool/session)"
    )]
    pub(crate) group_by: Option<SearchGroupBy>,

    #[arg(
        long,
        help_heading = "File History",
        value_name = "PATH",
        help = "Find indexed file history for this path"
    )]
    pub(crate) file: Option<String>,
    #[arg(
        long,
        help_heading = "File History",
        help = "Enable structured file evidence for this target repository or directory (requires --file)"
    )]
    pub(crate) target_project: Option<String>,
    #[arg(
        long,
        help_heading = "File History",
        help = "Filter by event kind (--file: any event kind; --calls/--failed: tool_call or command)"
    )]
    pub(crate) kind: Option<String>,
    #[arg(
        long,
        help_heading = "File History",
        help = "Include command evidence candidates (requires --file --target-project)"
    )]
    pub(crate) include_command_candidates: bool,
    #[arg(
        long,
        help_heading = "File History",
        help = "Opaque continuation cursor from previous --file --target-project output"
    )]
    pub(crate) cursor: Option<String>,

    #[arg(
        long,
        help_heading = "Tool Calls",
        help = "Search indexed tool calls and shell commands by outcome"
    )]
    pub(crate) calls: bool,
    #[arg(
        long,
        help_heading = "Tool Calls",
        help = "Search failed tool calls and shell commands (shorthand for --calls --status error)"
    )]
    pub(crate) failed: bool,
    #[arg(
        long,
        help_heading = "Tool Calls",
        value_enum,
        help = "Filter tool call outcome: error, success, cancelled, or any (requires --calls)"
    )]
    pub(crate) status: Option<ToolCallStatusFilter>,
    #[arg(
        long,
        help_heading = "Tool Calls",
        help = "Filter by comma-separated tool names (requires --calls or --failed)"
    )]
    pub(crate) tool: Option<String>,
}

impl SearchArgs {
    pub(crate) fn effective_match_mode(&self, default_mode: MatchMode) -> MatchMode {
        self.match_mode.unwrap_or(default_mode)
    }

    pub(crate) fn has_explicit_match_mode(&self) -> bool {
        self.match_mode.is_some()
    }

    pub(crate) fn effective_tool_call_status(&self) -> ToolCallStatusFilter {
        if self.failed {
            ToolCallStatusFilter::Error
        } else {
            self.status.unwrap_or(ToolCallStatusFilter::Any)
        }
    }
}
