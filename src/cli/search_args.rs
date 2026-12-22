use clap::Args;

use crate::db::search::{AggregateGroupBy, MatchMode, MessageRoleFilter, ThreadRoleFilter};

#[derive(Args)]
pub(crate) struct SearchArgs {
    #[arg(help = "Search query text (optional with --file, --count, or --group-by)")]
    pub(crate) query: Option<String>,
    #[arg(long, help = "Filter by comma-separated source ids or labels")]
    pub(crate) source: Option<String>,
    #[arg(
        long,
        value_parser = crate::query::parse_time_range_arg,
        conflicts_with_all = ["since", "until"],
        help = "Filter by preset time range"
    )]
    pub(crate) time: Option<String>,
    #[arg(
        long,
        conflicts_with = "time",
        help = "Inclusive lower time bound: today, <N>h, <N>d, week, month, YYYY-MM-DD, or RFC3339"
    )]
    pub(crate) since: Option<String>,
    #[arg(
        long,
        conflicts_with = "time",
        help = "Exclusive upper time bound: today, <N>h, <N>d, week, month, YYYY-MM-DD, or RFC3339"
    )]
    pub(crate) until: Option<String>,
    #[arg(long, help = "Filter by a path, owner/repo, a remote URL, @group, or all")]
    pub(crate) project: Option<String>,
    #[arg(long, value_enum, default_value_t = crate::query::SearchFormat::Text)]
    pub(crate) format: crate::query::SearchFormat,
    #[arg(long, help = "Return keyword matches with message sequence anchors")]
    pub(crate) messages: bool,
    #[arg(
        long = "session-id",
        help = "Limit search to one or more Recall session ids (repeatable or comma-separated)"
    )]
    pub(crate) session_id: Vec<String>,
    #[arg(
        long,
        value_parser = clap::value_parser!(u32).range(1..=50),
        help = "Maximum hits or buckets to return (maximum 50)"
    )]
    pub(crate) limit: Option<u32>,
    #[arg(long, value_enum, help = "Filter by message speaker role")]
    pub(crate) role: Option<MessageRoleFilter>,
    #[arg(long, value_enum, help = "Filter by topology thread role")]
    pub(crate) thread_role: Option<ThreadRoleFilter>,
    #[arg(long, help = "Exclude messages containing this term (repeatable)")]
    pub(crate) exclude: Vec<String>,
    #[arg(long = "or-query", help = "Additional OR query fused via RRF (repeatable, max 8)")]
    pub(crate) or_query: Vec<String>,
    #[arg(
        long = "match",
        value_enum,
        help = "Match mode (defaults to keywords, or all with --count/--group-by)"
    )]
    pub(crate) match_mode: Option<MatchMode>,
    #[arg(
        long,
        conflicts_with_all = ["match_mode", "file"],
        help = "Treat query as a bounded regular expression (shorthand for --match regex)"
    )]
    pub(crate) regex: bool,
    #[arg(
        long,
        requires = "messages",
        value_parser = clap::value_parser!(u32).range(1..=5),
        help = "Maximum matches per session (1-5)"
    )]
    pub(crate) per_session_limit: Option<u32>,
    #[arg(
        long,
        requires = "messages",
        value_parser = clap::value_parser!(u32).range(0..=2),
        help = "Include 1 or 2 neighboring messages before and after each match"
    )]
    pub(crate) around: Option<u32>,
    #[arg(
        long,
        conflicts_with = "file",
        help = "Aggregate exact message and session counts locally"
    )]
    pub(crate) count: bool,
    #[arg(long, value_enum, help = "Group counts by dimension (use session with --file)")]
    pub(crate) group_by: Option<AggregateGroupBy>,
    #[arg(
        long,
        value_name = "PATH",
        conflicts_with_all = ["query", "messages", "role", "thread_role", "session_id", "exclude_session", "invocation_nonce", "match_mode", "regex", "around", "per_session_limit", "count", "or_query", "exclude"],
        help = "Find indexed file history for this path"
    )]
    pub(crate) file: Option<String>,
    #[arg(
        long,
        requires = "file",
        conflicts_with = "project",
        help = "Enable structured file evidence for this target repository or directory"
    )]
    pub(crate) target_project: Option<String>,
    #[arg(long, requires = "file", help = "Filter file history by event kind")]
    pub(crate) kind: Option<String>,
    #[arg(
        long,
        requires = "target_project",
        help = "Include command evidence candidates for --file --target-project"
    )]
    pub(crate) include_command_candidates: bool,
    #[arg(
        long,
        requires = "target_project",
        help = "Opaque continuation cursor from previous --file --target-project output"
    )]
    pub(crate) cursor: Option<String>,
    #[arg(long, help = "Exclude this Recall session id from results")]
    pub(crate) exclude_session: Option<String>,
    #[arg(
        long,
        help = "Unique literal copied into this invocation so Recall can exclude the invoking session"
    )]
    pub(crate) invocation_nonce: Option<String>,
    #[arg(long, help = "Search only the local index without contacting Team")]
    pub(crate) local_only: bool,
}

impl SearchArgs {
    pub(crate) fn effective_match_mode(&self, default_mode: MatchMode) -> MatchMode {
        if self.regex { MatchMode::Regex } else { self.match_mode.unwrap_or(default_mode) }
    }

    pub(crate) fn has_explicit_match_mode(&self) -> bool {
        self.regex || self.match_mode.is_some()
    }
}
