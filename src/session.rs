use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};

use crate::adapters;
use crate::config::AppConfig;
use crate::db::message_store::{MessageRead, MessageWindow};
use crate::db::search::{SearchEngine, SearchFilters, TimeRange};
use crate::db::store::{SessionListSort, Store};
use crate::export::{ExportIncludes, ExportOptions};
use crate::handoff;
use crate::project_scope::ProjectScope;
use crate::query::{parse_time_range, resolve_source_filter};
use crate::session_action::{self, SessionAction};
use crate::types::Session;
use crate::{sync::SyncRunOptions, sync::run_sync_job_inner, transcript};
use anyhow::Result;

pub(crate) use crate::cli::session_args::*;

mod actions;
mod detail;
mod export;
mod forget;
mod list;
pub(crate) mod related;
mod retract;

use actions::*;
use detail::*;
pub(crate) use export::write_file_atomically;
use export::*;
use forget::{cmd_session_forget, cmd_session_unforget};
pub(crate) use list::{print_search_results_json, run_session_list};
use retract::cmd_session_retract;

pub(crate) fn cmd_session(command: SessionCommands) -> Result<()> {
    match command {
        SessionCommands::List(args) => run_session_list(&args),
        SessionCommands::Show {
            local_only,
            selector,
            messages,
            include,
            from_seq,
            to_seq,
            around_seq,
            before,
            after,
            max_chars,
            cursor,
            role,
            event_ref,
            evidence_part,
            max_bytes,
            format,
        } => {
            if let Some(event_ref) = event_ref {
                return cmd_session_show_event_evidence(
                    &selector,
                    &event_ref,
                    evidence_part.into(),
                    cursor.as_deref(),
                    max_bytes,
                    format,
                );
            }
            cmd_session_show(
                local_only,
                &selector,
                messages,
                include.as_deref(),
                &MessageWindow { from_seq, to_seq, around_seq, before, after },
                max_chars,
                cursor.as_deref(),
                role,
                format,
            )
        }
        SessionCommands::Export {
            ids,
            source,
            source_id,
            ids_file,
            format,
            include,
            output,
            reject_secrets,
            redact_secrets,
            strip_host_paths,
        } => cmd_session_export(
            ids,
            source.as_deref(),
            source_id.as_deref(),
            ids_file,
            format,
            include.as_deref(),
            output,
            reject_secrets,
            redact_secrets,
            strip_host_paths,
        ),
        SessionCommands::Share {
            ids,
            source,
            source_id,
            include_related,
            exclude_ids,
            dry_run,
            output,
            open,
            copy_url,
            tldr_file,
            allow_secrets,
            format,
        } => cmd_session_share(
            ids,
            source.as_deref(),
            source_id.as_deref(),
            include_related,
            exclude_ids,
            dry_run,
            output.as_deref(),
            open,
            copy_url,
            tldr_file.as_deref(),
            allow_secrets,
            format,
        ),
        SessionCommands::Resume { selector, print_command, format } => {
            cmd_session_command(&selector, print_command, format, SessionAction::Resume)
        }
        SessionCommands::Open { selector, print_command, format } => {
            cmd_session_command(&selector, print_command, format, SessionAction::OpenApp)
        }
        SessionCommands::Retract { selector, format } => cmd_session_retract(&selector, format),
        SessionCommands::Retractions { after, limit } => {
            let page = Store::open()?.retractions(after.as_deref(), limit)?;
            let mut value = serde_json::to_value(page)?;
            value["protocol_version"] = crate::PROTOCOL_VERSION.into();
            value["retraction_version"] = 1.into();
            println!("{value}");
            Ok(())
        }
        SessionCommands::Handoff { selector, to, print_prompt } => {
            cmd_session_handoff(&selector, &to, print_prompt)
        }
        SessionCommands::Forget { ids, ids_file, source, source_id, list, format } => {
            cmd_session_forget(ids, ids_file, source.as_deref(), source_id.as_deref(), list, format)
        }
        SessionCommands::Unforget { source, source_id, sync_id, restore_from, format } => {
            cmd_session_unforget(
                source.as_deref(),
                source_id.as_deref(),
                sync_id.as_deref(),
                restore_from,
                format,
            )
        }
        SessionCommands::Delete { args } => {
            cmd_session_managed_extension("delete", "delete", &args)
        }
        SessionCommands::Trash { args } => cmd_session_managed_extension("delete", "trash", &args),
    }
}

fn cmd_session_managed_extension(
    ext_name: &str,
    subcommand: &str,
    args: &[OsString],
) -> Result<()> {
    if let Some(status) = crate::extension::run_managed_subcommand(ext_name, subcommand, args)? {
        if !status.success() {
            std::process::exit(status.code().unwrap_or(1));
        }
        return Ok(());
    }
    if is_uninstalled_help_request(args) {
        println!(
            "Usage: recall session {subcommand} [ARGS]...\n\nRequires the official {ext_name} extension. Install it with:\n  recall ext install {ext_name}"
        );
        return Ok(());
    }
    anyhow::bail!(
        "session {subcommand} requires the official {ext_name} extension; install it with: recall ext install {ext_name}"
    );
}

fn is_uninstalled_help_request(args: &[OsString]) -> bool {
    for arg in args {
        if arg == "--" {
            return false;
        }
        if arg == "-h" || arg == "--help" {
            return true;
        }
        if arg.to_str().is_some_and(|value| value.starts_with('-')) {
            return false;
        }
    }
    false
}

fn resolve_session_ref(
    store: &Store,
    sources: &[(String, String)],
    selector: &SessionSelector,
) -> Result<Session> {
    match (selector.id.as_deref(), selector.source.as_deref(), selector.source_id.as_deref()) {
        (Some(id), None, None) => {
            store.get_session_by_id(id)?.ok_or_else(|| anyhow::anyhow!("session not found: {id}"))
        }
        (None, Some(source), Some(source_id)) => {
            let source = crate::query::resolve_source_id(source, sources)?;
            store.get_session_by_source_id(&source, source_id)?.ok_or_else(|| {
                anyhow::anyhow!("session not found: source={source} source_id={source_id}")
            })
        }
        (Some(_), Some(_), _) | (Some(_), _, Some(_)) => {
            anyhow::bail!("use either --id or --source with --source-id, not both")
        }
        (None, Some(_), None) | (None, None, Some(_)) => {
            anyhow::bail!("--source and --source-id must be provided together")
        }
        (None, None, None) => {
            anyhow::bail!("missing session selector: pass --id or --source with --source-id")
        }
    }
}

fn read_ids_file(path: &Path) -> Result<Vec<String>> {
    let content = fs::read_to_string(path)?;
    Ok(content
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(String::from)
        .collect())
}

fn resolve_session_refs(
    store: &Store,
    sources: &[(String, String)],
    mut ids: Vec<String>,
    source_filter: Option<&str>,
    source_id: Option<&str>,
    ids_file: Option<PathBuf>,
) -> Result<Vec<Session>> {
    if let Some(path) = ids_file {
        ids.extend(read_ids_file(&path)?);
    }

    let mut sessions = Vec::new();
    for id in ids {
        sessions.push(resolve_session_ref(
            store,
            sources,
            &SessionSelector { id: Some(id), source: None, source_id: None },
        )?);
    }
    if source_filter.is_some() || source_id.is_some() {
        sessions.push(resolve_session_ref(
            store,
            sources,
            &SessionSelector {
                id: None,
                source: source_filter.map(str::to_string),
                source_id: source_id.map(str::to_string),
            },
        )?);
    }
    Ok(sessions)
}

fn session_ref_json(session: &Session) -> serde_json::Value {
    serde_json::json!({
        "id": session.id,
        "source": session.source,
        "source_id": session.source_id,
        "title": session.title
    })
}

fn source_label_for<'a>(source: &'a str, sources: &'a [(String, String)]) -> &'a str {
    sources.iter().find(|(id, _)| id == source).map_or(source, |(_, label)| label.as_str())
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uninstalled_help_detection_rejects_flag_values_and_double_dash() {
        let to_os = |items: &[&str]| items.iter().map(OsString::from).collect::<Vec<_>>();
        assert!(is_uninstalled_help_request(&to_os(&["--help"])));
        assert!(is_uninstalled_help_request(&to_os(&["-h"])));
        assert!(is_uninstalled_help_request(&to_os(&["list", "--help"])));
        assert!(!is_uninstalled_help_request(&to_os(&["--id", "--help"])));
        assert!(!is_uninstalled_help_request(&to_os(&["--", "--help"])));
        assert!(!is_uninstalled_help_request(&to_os(&["--id", "abc"])));
        assert!(!is_uninstalled_help_request(&[]));
    }

    #[test]
    fn handoff_working_directory_keeps_existing_directory() {
        let directory = std::env::temp_dir().to_string_lossy().into_owned();

        assert_eq!(handoff_working_directory(Some(directory.as_str())), Some(directory.as_str()));
    }

    #[test]
    fn read_tldr_file_trims_blank_and_content() {
        let path = std::env::temp_dir().join(format!("recall-tldr-{}.md", uuid::Uuid::new_v4()));
        fs::write(&path, "  **Summary**  \n").unwrap();

        assert_eq!(read_tldr_file(&path).as_deref(), Some("**Summary**"));

        fs::write(&path, " \n\t").unwrap();
        assert_eq!(read_tldr_file(&path), None);

        drop(fs::remove_file(path));
    }

    #[test]
    fn jsonl_file_export_replaces_target_only_after_success() {
        let dir = tempfile::tempdir().unwrap();
        let target_path = dir.path().join("export.jsonl");
        fs::write(&target_path, "keep").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&target_path, fs::Permissions::from_mode(0o640)).unwrap();
        }
        #[cfg(unix)]
        let path = {
            let path = dir.path().join("export-link.jsonl");
            std::os::unix::fs::symlink("export.jsonl", &path).unwrap();
            path
        };
        #[cfg(not(unix))]
        let path = target_path.clone();
        let store = Store::open_in_memory().unwrap();
        let mut options = ExportOptions {
            session_ids: vec!["missing".to_string()],
            sources: None,
            time_range: TimeRange::All,
            scope: ProjectScope::Global,
            thread_role: None,
            limit: None,
            includes: ExportIncludes::full(),
        };

        assert!(write_jsonl_file(&store, &options, &path).is_err());
        assert_eq!(fs::read_to_string(&target_path).unwrap(), "keep");

        options.session_ids.clear();
        write_jsonl_file(&store, &options, &path).unwrap();
        assert_eq!(fs::read_to_string(&target_path).unwrap(), "");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert!(fs::symlink_metadata(&path).unwrap().file_type().is_symlink());
            assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
            assert_eq!(fs::metadata(target_path).unwrap().permissions().mode() & 0o777, 0o640);
        }
        #[cfg(not(unix))]
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }
}
