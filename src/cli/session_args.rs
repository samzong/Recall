use std::ffi::OsString;
use std::path::PathBuf;

use clap::{Args, Subcommand, ValueEnum};

use crate::db::search::ThreadRoleFilter;

#[derive(Args)]
pub(crate) struct SessionSelector {
    #[arg(long, help = "Recall session id")]
    pub(crate) id: Option<String>,
    #[arg(long, help = "Source id or label")]
    pub(crate) source: Option<String>,
    #[arg(long, help = "Source-native session id")]
    pub(crate) source_id: Option<String>,
}

#[derive(Args)]
pub(crate) struct SessionListArgs {
    #[arg(long, help = "Search query text")]
    pub(crate) query: Option<String>,
    #[arg(long, help = "Filter by comma-separated source ids or labels")]
    pub(crate) source: Option<String>,
    #[arg(
        long,
        value_parser = crate::query::parse_time_range_arg,
        conflicts_with_all = ["since", "until"],
        help = "Filter by time range"
    )]
    pub(crate) time: Option<String>,
    #[arg(
        long,
        conflicts_with = "time",
        help = "Inclusive lower active-time bound: today, <N>h, <N>d, week, month, YYYY-MM-DD, or RFC3339"
    )]
    pub(crate) since: Option<String>,
    #[arg(
        long,
        conflicts_with = "time",
        help = "Exclusive upper active-time bound: today, <N>h, <N>d, week, month, YYYY-MM-DD, or RFC3339"
    )]
    pub(crate) until: Option<String>,
    #[arg(long, help = "Filter by a path, owner/repo, a remote URL, or all")]
    pub(crate) project: Option<String>,
    #[arg(long, value_enum, help = "Filter by topology thread role")]
    pub(crate) thread_role: Option<ThreadRoleFilter>,
    #[arg(long, default_value_t = 50, value_parser = parse_session_limit, help = "Maximum sessions to return")]
    pub(crate) limit: usize,
    #[arg(long, default_value_t = 0, help = "Skip sessions for pagination")]
    pub(crate) offset: usize,
    #[arg(long, conflicts_with = "limit", help = "Return all matching sessions")]
    pub(crate) all: bool,
    #[arg(long, help = "Run incremental sync before listing")]
    pub(crate) sync: bool,
    #[arg(long, help = "List only sessions in the local index without contacting Team")]
    pub(crate) local_only: bool,
    #[arg(long, value_enum, help = "Sort order")]
    pub(crate) sort: Option<SessionSort>,
    #[arg(long, value_enum, default_value_t = SessionListFormat::Table)]
    pub(crate) format: SessionListFormat,
}

fn parse_session_limit(value: &str) -> Result<usize, String> {
    let limit = value.parse::<usize>().map_err(|error| error.to_string())?;
    if limit == 0 {
        return Err("--limit must be greater than 0".into());
    }
    Ok(limit)
}

#[derive(Subcommand)]
pub(crate) enum SessionCommands {
    #[command(about = "List indexed sessions")]
    List(SessionListArgs),
    #[command(about = "Show one indexed session")]
    Show {
        #[command(flatten)]
        selector: SessionSelector,
        #[arg(long, help = "Search only the local index without contacting Team")]
        local_only: bool,
        #[arg(long, help = "Include messages in structured output")]
        messages: bool,
        #[arg(long, help = "Comma-separated: metadata,messages,usage,events")]
        include: Option<String>,
        #[arg(long, help = "First message sequence to include")]
        from_seq: Option<u32>,
        #[arg(long, help = "Last message sequence to include")]
        to_seq: Option<u32>,
        #[arg(long, conflicts_with_all = ["from_seq", "to_seq", "cursor"], help = "Show a message and its neighbors (default 3 before and 3 after)")]
        around_seq: Option<u32>,
        #[arg(long, requires = "around_seq", help = "Number of messages before the anchor")]
        before: Option<u32>,
        #[arg(long, requires = "around_seq", help = "Number of messages after the anchor")]
        after: Option<u32>,
        #[arg(long, value_parser = clap::value_parser!(u32).range(1..=32000), help = "Page message content within this Unicode character budget")]
        max_chars: Option<u32>,
        #[arg(long, conflicts_with_all = ["from_seq", "to_seq", "around_seq", "before", "after", "role"], help = "Continue a previous message or evidence page")]
        cursor: Option<String>,
        #[arg(long, value_enum, default_value_t = SessionRoleFilter::All)]
        role: SessionRoleFilter,
        #[arg(
            long,
            conflicts_with_all = ["messages", "include", "from_seq", "to_seq", "around_seq", "before", "after", "max_chars", "role"],
            help = "Read indexed file-event evidence copied from file history"
        )]
        event_ref: Option<String>,
        #[arg(
            long,
            requires = "event_ref",
            value_enum,
            default_value_t = EvidencePartArg::Payload,
            help = "Evidence part to read with --event-ref"
        )]
        evidence_part: EvidencePartArg,
        #[arg(
            long,
            requires = "event_ref",
            value_parser = clap::value_parser!(u32).range(1024..=65536),
            help = "Maximum UTF-8 bytes per evidence page (1024-65536)"
        )]
        max_bytes: Option<u32>,
        #[arg(long, value_enum, default_value_t = SessionDetailFormat::Text)]
        format: SessionDetailFormat,
    },
    #[command(about = "Export selected sessions")]
    Export {
        #[arg(long = "id", help = "Recall session id; may be repeated")]
        ids: Vec<String>,
        #[arg(long, help = "Source id or label")]
        source: Option<String>,
        #[arg(long, help = "Source-native session id")]
        source_id: Option<String>,
        #[arg(long, help = "File containing newline-delimited session ids")]
        ids_file: Option<PathBuf>,
        #[arg(long, value_enum, default_value_t = SessionExportFormat::Jsonl)]
        format: SessionExportFormat,
        #[arg(
            long,
            help = "Comma-separated JSONL fields; messages is required: metadata,messages,usage,events,usage-ownership"
        )]
        include: Option<String>,
        #[arg(long, help = "Output path; stdout when omitted")]
        output: Option<PathBuf>,
        #[arg(long, help = "Refuse output when the credential scan finds secrets")]
        reject_secrets: bool,
        #[arg(
            long,
            conflicts_with = "reject_secrets",
            help = "Redact detected credentials in exported records"
        )]
        redact_secrets: bool,
        #[arg(long, help = "Strip host-specific absolute paths from exported records")]
        strip_host_paths: bool,
    },
    #[command(about = "Share one or more selected sessions")]
    Share {
        #[arg(long = "id", help = "Recall session id. Repeat this flag to include more sessions")]
        ids: Vec<String>,
        #[arg(long, help = "Source id or label")]
        source: Option<String>,
        #[arg(long, help = "Source-native session id")]
        source_id: Option<String>,
        #[arg(long, help = "Include related sessions from the session tree")]
        include_related: bool,
        #[arg(
            long = "exclude-id",
            help = "Recall session id to exclude. Repeat this flag to exclude more sessions"
        )]
        exclude_ids: Vec<String>,
        #[arg(long, help = "Validate and render metadata without deploying")]
        dry_run: bool,
        #[arg(
            long,
            requires = "dry_run",
            help = "Write rendered HTML to this path during a dry run"
        )]
        output: Option<PathBuf>,
        #[arg(long, help = "Open the resulting URL")]
        open: bool,
        #[arg(long, help = "Copy the resulting URL to clipboard")]
        copy_url: bool,
        #[arg(long, help = "Markdown file to render as the share page TL;DR")]
        tldr_file: Option<PathBuf>,
        #[arg(long, help = "Allow sharing when the credential scan finds secrets")]
        allow_secrets: bool,
        #[arg(long, value_enum, default_value_t = SessionActionFormat::Text)]
        format: SessionActionFormat,
    },
    #[command(about = "Resume one selected session in its source CLI")]
    Resume {
        #[command(flatten)]
        selector: SessionSelector,
        #[arg(long, help = "Print the command instead of executing it")]
        print_command: bool,
        #[arg(long, value_enum, default_value_t = SessionActionFormat::Text)]
        format: SessionActionFormat,
    },
    #[command(about = "Open one selected session in its source app")]
    Open {
        #[command(flatten)]
        selector: SessionSelector,
        #[arg(long, help = "Print the command instead of executing it")]
        print_command: bool,
        #[arg(long, value_enum, default_value_t = SessionActionFormat::Text)]
        format: SessionActionFormat,
    },
    #[command(
        about = "Keep one local session out of team sharing and ask the team service to hide it"
    )]
    Retract {
        #[command(flatten)]
        selector: SessionSelector,
        #[arg(long, value_enum, default_value_t = SessionActionFormat::Text)]
        format: SessionActionFormat,
    },
    #[command(about = "List explicit Team retractions in commit order as JSON")]
    Retractions {
        #[arg(long, help = "Read after this operation ID. An unknown ID restarts the list")]
        after: Option<String>,
        #[arg(long, default_value_t = 256, value_parser = clap::value_parser!(u32).range(1..=1000))]
        limit: u32,
    },
    #[command(about = "Handoff one selected session to a new target agent session")]
    Handoff {
        #[command(flatten)]
        selector: SessionSelector,
        #[arg(long, help = "Target agent id")]
        to: String,
        #[arg(long, help = "Print the handoff prompt instead of executing the target")]
        print_prompt: bool,
    },
    #[command(
        about = "Remove sessions from the local index and prevent rescan, import, or remote pull from re-adding them"
    )]
    Forget {
        #[arg(long = "id", help = "Recall session id; may be repeated")]
        ids: Vec<String>,
        #[arg(long, help = "File containing newline-delimited session ids")]
        ids_file: Option<PathBuf>,
        #[arg(long, help = "Source id or label")]
        source: Option<String>,
        #[arg(long, help = "Source-native session id")]
        source_id: Option<String>,
        #[arg(long, help = "List forgotten native sessions and remote sync ids")]
        list: bool,
        #[arg(long, value_enum, default_value_t = SessionActionFormat::Text)]
        format: SessionActionFormat,
    },
    #[command(
        about = "Clear a forgotten session tombstone and optionally restore the session into the index"
    )]
    Unforget {
        #[arg(long, help = "Source id or label")]
        source: Option<String>,
        #[arg(long, help = "Source-native session id")]
        source_id: Option<String>,
        #[arg(long, help = "Remote sync id")]
        sync_id: Option<String>,
        #[arg(
            long,
            help = "Recall export JSONL file for controlled native-first or index-only restore"
        )]
        restore_from: Option<PathBuf>,
        #[arg(long, value_enum, default_value_t = SessionActionFormat::Text)]
        format: SessionActionFormat,
    },
    #[command(
        about = "Delete sessions through the official delete extension",
        disable_help_flag = true
    )]
    Delete {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<OsString>,
    },
    #[command(
        about = "Manage deleted sessions in the trash through the official delete extension",
        disable_help_flag = true
    )]
    Trash {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<OsString>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub(crate) enum SessionListFormat {
    Table,
    Json,
    Jsonl,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub(crate) enum SessionDetailFormat {
    Text,
    Json,
    Jsonl,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub(crate) enum SessionExportFormat {
    Jsonl,
    Text,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub(crate) enum SessionActionFormat {
    Text,
    Json,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub(crate) enum SessionSort {
    Newest,
    Oldest,
    Updated,
    Relevance,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub(crate) enum SessionRoleFilter {
    All,
    User,
    Assistant,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub(crate) enum EvidencePartArg {
    Payload,
    Before,
    After,
}

impl From<EvidencePartArg> for crate::event_evidence::EvidencePart {
    fn from(value: EvidencePartArg) -> Self {
        match value {
            EvidencePartArg::Payload => Self::Payload,
            EvidencePartArg::Before => Self::Before,
            EvidencePartArg::After => Self::After,
        }
    }
}
