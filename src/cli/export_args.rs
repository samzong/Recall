use clap::Args;

#[derive(clap::Subcommand)]
enum ExportCommand {
    #[command(about = "Wait for committed session changes and return one JSON result")]
    Wait {
        #[arg(
            long,
            required = true,
            help = "Select a remote URL, an absolute directory or all. Repeat for multiple projects"
        )]
        project: Vec<String>,
        #[arg(
            long,
            help = "Wait from this watermark. Omit it to get the initial watermark immediately"
        )]
        after: Option<String>,
        #[arg(long, default_value_t = 60000, value_parser = clap::value_parser!(u64).range(0..=300000), help = "Wait up to 300000 milliseconds. Use 0 for an immediate check")]
        timeout_ms: u64,
    },
}

#[derive(Args)]
#[command(args_conflicts_with_subcommands = true)]
pub(super) struct ExportArgs {
    #[command(subcommand)]
    command: Option<ExportCommand>,
    #[arg(long, help = "Filter by comma-separated source ids or labels")]
    source: Option<String>,
    #[arg(long, value_parser = crate::query::parse_time_range_arg, help = "Filter by time range")]
    time: Option<String>,
    #[arg(long, help = "Filter by a path, owner/repo, a remote URL, or all")]
    project: Option<String>,
    #[arg(long, value_enum, help = "Filter by topology thread role")]
    thread_role: Option<crate::db::search::ThreadRoleFilter>,
    #[arg(long, default_value_t = 0, help = "Maximum sessions to export; 0 means all (default)")]
    limit: usize,
    #[arg(
        long,
        help = "Comma-separated JSONL fields: metadata,messages,usage,events,events-hot,usage-ownership,event-files,skills"
    )]
    include: Option<String>,
    #[arg(long, value_enum, default_value_t = crate::export::MessageMode::All, help = "Export full messages, omit them, or write 512-character message_previews with original lengths")]
    messages: crate::export::MessageMode,
    #[arg(long, help = "Emit a scope record before session records, including empty results")]
    with_scope: bool,
    #[arg(long, help = "Refuse output when the credential scan finds secrets")]
    reject_secrets: bool,
    #[arg(long, help = "Keep only file evidence inside the session project root")]
    filter_event_files_to_project: bool,
    #[arg(
        long,
        conflicts_with = "reject_secrets",
        help = "Redact detected credentials in exported records"
    )]
    redact_secrets: bool,
    #[arg(long, help = "Strip host-specific absolute paths from exported records")]
    strip_host_paths: bool,
    #[arg(
        long,
        value_parser = crate::export::parse_since_cursor,
        help = "Export sessions changed after this cursor, skip retracted sessions, and append a cursor record"
    )]
    since_cursor: Option<i64>,
    #[arg(
        long,
        value_name = "CURSOR",
        requires = "project",
        conflicts_with_all = ["since_cursor", "time", "thread_role", "messages", "with_scope", "reject_secrets"],
        help = "Read redacted changes for a remote URL or all. Start with 0, then use the returned cursor. Add --include metadata,messages,events-hot for session details"
    )]
    changes: Option<String>,
}

impl ExportArgs {
    pub(super) fn run(self) -> anyhow::Result<()> {
        let Self {
            command,
            source,
            time,
            project,
            thread_role,
            limit,
            include,
            messages,
            with_scope,
            reject_secrets,
            filter_event_files_to_project,
            redact_secrets,
            strip_host_paths,
            since_cursor,
            changes,
        } = self;
        if let Some(ExportCommand::Wait { project, after, timeout_ms }) = command {
            return crate::export::wait::run(
                project,
                after.as_deref(),
                std::time::Duration::from_millis(timeout_ms),
            );
        }
        let store = crate::db::store::Store::open()?;
        if let Some(cursor) = changes {
            crate::export::write_changes(
                &store,
                std::io::stdout().lock(),
                project.as_deref().unwrap_or_default(),
                source.as_deref(),
                &cursor,
                limit,
                crate::export::ChangeFields::parse(
                    include.as_deref(),
                    filter_event_files_to_project,
                )?,
            )?;
        } else {
            crate::export::run_cli_with_transform(
                &store,
                std::io::stdout().lock(),
                source.as_deref(),
                time.as_deref(),
                project.as_deref(),
                thread_role,
                limit,
                include.as_deref(),
                messages,
                with_scope,
                reject_secrets,
                crate::export::ExportTransform {
                    filter_event_files_to_project,
                    redact_secrets,
                    strip_host_paths,
                    since_cursor,
                    ..Default::default()
                },
            )?;
        }
        Ok(())
    }
}
