use clap::Args;

use crate::db::search::{MatchMode, MessageRoleFilter, ThreadRoleFilter};

#[derive(Args)]
pub(crate) struct SearchArgs {
    #[arg(help = "Search query text")]
    pub(crate) query: String,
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
        help = "Maximum hits to return (default 10 for --messages, 20 for sessions, maximum 50)"
    )]
    pub(crate) limit: Option<u32>,
    #[arg(long, requires = "messages", value_enum, help = "Filter by message speaker role")]
    pub(crate) role: Option<MessageRoleFilter>,
    #[arg(long, value_enum, help = "Filter by topology thread role")]
    pub(crate) thread_role: Option<ThreadRoleFilter>,
    #[arg(long, help = "Exclude messages containing this term (repeatable)")]
    pub(crate) exclude: Vec<String>,
    #[arg(long = "or-query", help = "Additional OR query fused via RRF (repeatable, max 8)")]
    pub(crate) or_query: Vec<String>,
    #[arg(long = "match", value_enum, default_value_t = MatchMode::Keywords, help = "Match mode")]
    pub(crate) match_mode: MatchMode,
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
