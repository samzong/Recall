use crate::db::search::{MAX_AROUND_NEIGHBORS, MatchMode, ToolCallGroupBy, ToolCallKindFilter};

use super::{SearchArgs, SearchGroupBy, SearchMode};

impl SearchArgs {
    pub(crate) fn resolve_mode(&self) -> anyhow::Result<SearchMode> {
        let SearchArgs {
            query,
            source,
            time,
            since,
            until,
            project,
            session_id,
            limit,
            format,
            exclude_session,
            invocation_nonce,
            local_only,
            messages,
            role,
            thread_role,
            exclude,
            or_query,
            match_mode,
            per_session_limit,
            around,
            count,
            group_by,
            file,
            target_project,
            kind,
            include_command_candidates,
            cursor,
            calls,
            failed,
            status,
            tool,
        } = self;
        let _ = (source, limit, format);

        if time.is_some() && (since.is_some() || until.is_some()) {
            anyhow::bail!("--time cannot be combined with --since or --until");
        }
        if let Some(a) = around
            && *a > MAX_AROUND_NEIGHBORS
        {
            anyhow::bail!("--around must be between 0 and {MAX_AROUND_NEIGHBORS}");
        }

        let file_mode = file.is_some();
        let calls_mode = *calls || *failed;
        let agg_requested = *count || (group_by.is_some() && !file_mode && !calls_mode);

        if file_mode && calls_mode {
            anyhow::bail!("--file cannot be combined with --calls or --failed");
        }
        if file_mode && *messages {
            anyhow::bail!("--file cannot be combined with --messages");
        }
        if file_mode && *count {
            anyhow::bail!("--file cannot be combined with --count");
        }
        if calls_mode && *messages {
            anyhow::bail!("--calls and --failed cannot be combined with --messages");
        }
        if calls_mode && *count {
            anyhow::bail!(
                "--calls and --failed cannot be combined with --count; use --group-by tool or --group-by session"
            );
        }
        if *failed && status.is_some() {
            anyhow::bail!(
                "--failed cannot be combined with --status; use --calls --status <status>"
            );
        }
        if agg_requested && !*messages {
            anyhow::bail!(
                "--count and --group-by require --messages (or combine --group-by with --file or --calls/--failed)"
            );
        }

        let mode = if file_mode {
            SearchMode::FileHistory
        } else if calls_mode {
            SearchMode::ToolCalls
        } else if agg_requested {
            SearchMode::MessageAggregate
        } else if *messages {
            SearchMode::Messages
        } else {
            SearchMode::Sessions
        };

        let has_query = query.as_deref().is_some_and(|q| !q.trim().is_empty());

        match mode {
            SearchMode::Sessions => {
                reject_if(role.is_some(), "--role requires --messages")?;
                reject_if(per_session_limit.is_some(), "--per-session-limit requires --messages")?;
                reject_if(around.is_some(), "--around requires --messages or --calls/--failed")?;
                reject_if(target_project.is_some(), "--target-project requires --file")?;
                reject_if(kind.is_some(), "--kind requires --file or --calls/--failed")?;
                reject_if(
                    *include_command_candidates,
                    "--include-command-candidates requires --file --target-project",
                )?;
                reject_if(cursor.is_some(), "--cursor requires --file --target-project")?;
                reject_if(status.is_some(), "--status requires --calls")?;
                reject_if(tool.is_some(), "--tool requires --calls or --failed")?;
                reject_if(!has_query, "query is required for session search")?;
                let _ = (
                    project,
                    session_id,
                    exclude_session,
                    invocation_nonce,
                    local_only,
                    thread_role,
                    exclude,
                    or_query,
                    match_mode,
                    count,
                    group_by,
                );
            }
            SearchMode::Messages => {
                reject_if(target_project.is_some(), "--target-project requires --file")?;
                reject_if(kind.is_some(), "--kind requires --file or --calls/--failed")?;
                reject_if(
                    *include_command_candidates,
                    "--include-command-candidates requires --file --target-project",
                )?;
                reject_if(cursor.is_some(), "--cursor requires --file --target-project")?;
                reject_if(status.is_some(), "--status requires --calls")?;
                reject_if(tool.is_some(), "--tool requires --calls or --failed")?;
                reject_if(
                    !has_query,
                    "query is required for message search unless --count or --group-by is set",
                )?;
                let _ = (
                    project,
                    session_id,
                    exclude_session,
                    invocation_nonce,
                    local_only,
                    role,
                    thread_role,
                    exclude,
                    or_query,
                    match_mode,
                    per_session_limit,
                    around,
                    count,
                    group_by,
                );
            }
            SearchMode::MessageAggregate => {
                reject_if(
                    *local_only,
                    "--local-only is not supported with --count/--group-by; aggregation always queries the local index",
                )?;
                reject_if(
                    per_session_limit.is_some(),
                    "--per-session-limit cannot be combined with --count or --group-by",
                )?;
                reject_if(
                    around.is_some(),
                    "--around cannot be combined with --count or --group-by",
                )?;
                reject_if(target_project.is_some(), "--target-project requires --file")?;
                reject_if(kind.is_some(), "--kind requires --file or --calls/--failed")?;
                reject_if(
                    *include_command_candidates,
                    "--include-command-candidates requires --file --target-project",
                )?;
                reject_if(cursor.is_some(), "--cursor requires --file --target-project")?;
                reject_if(status.is_some(), "--status requires --calls")?;
                reject_if(tool.is_some(), "--tool requires --calls or --failed")?;
                reject_if(!has_query && match_mode.is_some(), "--match requires a query")?;
                if let Some(dim) = group_by {
                    dim.to_aggregate()?;
                }
                let _ = (
                    project,
                    session_id,
                    exclude_session,
                    invocation_nonce,
                    role,
                    thread_role,
                    exclude,
                    or_query,
                    count,
                );
            }
            SearchMode::FileHistory => {
                reject_if(query.is_some(), "positional query cannot be combined with --file")?;
                reject_if(!session_id.is_empty(), "--session-id cannot be combined with --file")?;
                reject_if(
                    exclude_session.is_some(),
                    "--exclude-session cannot be combined with --file",
                )?;
                reject_if(
                    invocation_nonce.is_some(),
                    "--invocation-nonce cannot be combined with --file",
                )?;
                reject_if(
                    *local_only,
                    "--local-only is not supported with --file; file history always queries the local index",
                )?;
                reject_if(role.is_some(), "--role cannot be combined with --file")?;
                reject_if(thread_role.is_some(), "--thread-role cannot be combined with --file")?;
                reject_if(!exclude.is_empty(), "--exclude cannot be combined with --file")?;
                reject_if(!or_query.is_empty(), "--or-query cannot be combined with --file")?;
                reject_if(match_mode.is_some(), "--match cannot be combined with --file")?;
                reject_if(
                    per_session_limit.is_some(),
                    "--per-session-limit cannot be combined with --file",
                )?;
                reject_if(around.is_some(), "--around cannot be combined with --file")?;
                reject_if(status.is_some(), "--status cannot be combined with --file")?;
                reject_if(tool.is_some(), "--tool cannot be combined with --file")?;
                reject_if(
                    project.is_some() && target_project.is_some(),
                    "--project and --target-project cannot be combined",
                )?;
                reject_if(
                    *include_command_candidates && target_project.is_none(),
                    "--include-command-candidates requires --target-project",
                )?;
                reject_if(
                    cursor.is_some() && target_project.is_none(),
                    "--cursor requires --target-project",
                )?;
                if let Some(dim) = group_by {
                    reject_if(
                        *dim != SearchGroupBy::Session,
                        "--file supports only --group-by session",
                    )?;
                    reject_if(
                        cursor.is_some(),
                        "--cursor cannot be combined with --group-by session",
                    )?;
                }
                let _ = (kind, count);
            }
            SearchMode::ToolCalls => {
                reject_if(
                    *local_only,
                    "--local-only is not supported with --calls/--failed; tool call search always queries the local index",
                )?;
                reject_if(role.is_some(), "--role cannot be combined with --calls or --failed")?;
                reject_if(
                    !exclude.is_empty(),
                    "--exclude cannot be combined with --calls or --failed",
                )?;
                reject_if(
                    !or_query.is_empty(),
                    "--or-query cannot be combined with --calls or --failed",
                )?;
                reject_if(
                    per_session_limit.is_some(),
                    "--per-session-limit cannot be combined with --calls or --failed",
                )?;
                reject_if(target_project.is_some(), "--target-project requires --file")?;
                reject_if(
                    *include_command_candidates,
                    "--include-command-candidates requires --file --target-project",
                )?;
                reject_if(cursor.is_some(), "--cursor requires --file --target-project")?;
                reject_if(!has_query && match_mode.is_some(), "--match requires a query")?;
                if let Some(mode) = match_mode
                    && !matches!(mode, MatchMode::Literal | MatchMode::Regex)
                {
                    anyhow::bail!(
                        "--calls and --failed support only --match literal or --match regex"
                    );
                }
                if let Some(raw_kind) = kind.as_deref() {
                    ToolCallKindFilter::parse_str(raw_kind)?;
                }
                let effective_group = match group_by {
                    Some(dim) => dim.to_tool_calls()?,
                    None => ToolCallGroupBy::Events,
                };
                if around.is_some_and(|a| a > 0) && effective_group != ToolCallGroupBy::Events {
                    anyhow::bail!("--around is only supported when --group-by events (or omitted)");
                }
                let _ = (
                    project,
                    session_id,
                    exclude_session,
                    invocation_nonce,
                    thread_role,
                    status,
                    tool,
                    count,
                );
            }
        }
        Ok(mode)
    }
}

fn reject_if(condition: bool, message: &str) -> anyhow::Result<()> {
    if condition {
        anyhow::bail!("{message}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    #[derive(Parser)]
    struct TestCli {
        #[command(flatten)]
        args: SearchArgs,
    }

    fn resolve(argv: &[&str]) -> anyhow::Result<SearchMode> {
        let parsed = TestCli::try_parse_from(argv)?;
        parsed.args.resolve_mode()
    }

    #[test]
    fn exhaustive_whitelist_routes_modes_and_rejects_silent_ignores() {
        assert_eq!(resolve(&["search", "auth"]).unwrap(), SearchMode::Sessions);
        assert_eq!(resolve(&["search", "auth", "--messages"]).unwrap(), SearchMode::Messages);
        assert_eq!(
            resolve(&["search", "--messages", "--count", "--group-by", "source"]).unwrap(),
            SearchMode::MessageAggregate
        );
        assert_eq!(
            resolve(&["search", "--file", "src/mcp.rs", "--group-by", "session"]).unwrap(),
            SearchMode::FileHistory
        );
        assert_eq!(
            resolve(&["search", "--failed", "SIGBUS", "--group-by", "tool"]).unwrap(),
            SearchMode::ToolCalls
        );
        assert_eq!(
            resolve(&["search", "--calls", "--status", "error", "--around", "1"]).unwrap(),
            SearchMode::ToolCalls
        );

        assert!(resolve(&["search", "--file", "src/mcp.rs", "--local-only"]).is_err());
        assert!(resolve(&["search", "--messages", "--count", "--local-only"]).is_err());
        assert!(resolve(&["search", "--failed", "--local-only"]).is_err());
        assert!(resolve(&["search", "auth", "--count"]).is_err());
        assert!(resolve(&["search", "auth", "--group-by", "project"]).is_err());
        assert!(resolve(&["search", "--failed", "--status", "error"]).is_err());
        assert!(resolve(&["search", "--failed", "--match", "keywords", "err"]).is_err());
        assert!(resolve(&["search", "--failed", "--group-by", "tool", "--around", "1"]).is_err());
        assert!(resolve(&["search", "auth", "--messages", "--regex"]).is_err());
    }
}
