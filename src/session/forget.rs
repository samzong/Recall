use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Result, bail};

use super::SessionActionFormat;
use crate::adapters;
use crate::config::AppConfig;
use crate::db::session_store::{ForgetTarget, RestoreIdentity};
use crate::db::store::{SessionTopologyWrite, Store};
use crate::import;
use crate::query::resolve_source_id;
use crate::sync;
use crate::utils;

pub(super) fn cmd_session_forget(
    mut ids: Vec<String>,
    ids_file: Option<PathBuf>,
    source: Option<&str>,
    source_id: Option<&str>,
    list: bool,
    format: SessionActionFormat,
) -> Result<()> {
    let sources = adapters::source_labels();
    if list {
        if !ids.is_empty() || ids_file.is_some() || source_id.is_some() {
            bail!("--list cannot be combined with --id, --ids-file, or --source-id");
        }
        let resolved_source = source.map(|value| resolve_source_id(value, &sources)).transpose()?;
        let store = Store::open()?;
        let native = store.list_ignored_native_sessions(resolved_source.as_deref())?;
        let remote = store.list_ignored_sync_ids(resolved_source.as_deref())?;
        match format {
            SessionActionFormat::Json => {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "protocol_version": crate::PROTOCOL_VERSION,
                        "native": native,
                        "remote": remote,
                    }))?
                );
            }
            SessionActionFormat::Text => {
                if native.is_empty() && remote.is_empty() {
                    println!("No forgotten sessions.");
                } else {
                    for entry in &native {
                        println!(
                            "native  {}  {}  (ignored_at={})",
                            entry.source, entry.source_id, entry.ignored_at
                        );
                    }
                    for entry in &remote {
                        println!(
                            "remote  {}  {}  {}  (ignored_at={})",
                            entry.sync_id,
                            entry.source.as_deref().unwrap_or("-"),
                            entry.source_id.as_deref().unwrap_or("-"),
                            entry.ignored_at
                        );
                    }
                }
            }
        }
        return Ok(());
    }

    if let Some(path) = ids_file {
        let content = fs::read_to_string(&path)?;
        ids.extend(
            content
                .lines()
                .map(str::trim)
                .filter(|line| !line.is_empty() && !line.starts_with('#'))
                .map(String::from),
        );
    }

    let mut targets = Vec::new();
    for id in ids {
        let id = id.trim();
        if id.is_empty() {
            bail!("--id requires a non-empty Recall session id");
        }
        targets.push(ForgetTarget::Id(id.to_string()));
    }
    match (source, source_id) {
        (Some(source), Some(source_id)) => {
            let source = resolve_source_id(source, &sources)?;
            let source_id = source_id.trim();
            if source_id.is_empty() {
                bail!("--source-id requires a non-empty source session id");
            }
            targets.push(ForgetTarget::SourcePair { source, source_id: source_id.to_string() });
        }
        (Some(_), None) | (None, Some(_)) => {
            bail!("--source and --source-id must be provided together");
        }
        (None, None) => {}
    }
    if targets.is_empty() {
        bail!("missing session selector: pass --id, --ids-file, or --source with --source-id");
    }

    let _lock = utils::acquire_sync_lock()?;
    let store = Store::open()?;
    let outcomes = store.forget_sessions(&targets)?;
    store.run_pending_maintenance_locked()?;

    match format {
        SessionActionFormat::Json => {
            println!(
                "{}",
                serde_json::to_string_pretty(&serde_json::json!({
                    "protocol_version": crate::PROTOCOL_VERSION,
                    "forgotten": outcomes,
                }))?
            );
        }
        SessionActionFormat::Text => {
            for outcome in &outcomes {
                let state =
                    if outcome.already_forgotten { "already forgotten" } else { "forgotten" };
                let label = outcome.session_id.as_deref().unwrap_or(&outcome.source_id);
                println!("{state}: {} {} ({label})", outcome.source, outcome.source_id);
            }
        }
    }
    Ok(())
}

pub(super) fn cmd_session_unforget(
    source: Option<&str>,
    source_id: Option<&str>,
    sync_id: Option<&str>,
    restore_from: Option<PathBuf>,
    format: SessionActionFormat,
) -> Result<()> {
    let sources = adapters::source_labels();
    let sync_id = sync_id.map(str::trim).filter(|value| !value.is_empty());

    if let Some(path) = restore_from {
        return cmd_session_unforget_restore(&path, source, source_id, sync_id, &sources, format);
    }

    let resolved_pair = match (source, source_id) {
        (Some(source), Some(source_id)) => {
            let source = resolve_source_id(source, &sources)?;
            let source_id = source_id.trim();
            if source_id.is_empty() {
                bail!("--source-id requires a non-empty source session id");
            }
            Some((source, source_id.to_string()))
        }
        (Some(_), None) | (None, Some(_)) => {
            bail!("--source and --source-id must be provided together");
        }
        (None, None) => None,
    };
    if resolved_pair.is_none() && sync_id.is_none() {
        bail!("missing selector: pass --source with --source-id, --sync-id, or --restore-from");
    }

    let _lock = utils::acquire_sync_lock()?;
    let store = Store::open()?;
    let outcome = store.unforget_session(
        resolved_pair.as_ref().map(|(source, _)| source.as_str()),
        resolved_pair.as_ref().map(|(_, source_id)| source_id.as_str()),
        sync_id,
    )?;

    match format {
        SessionActionFormat::Json => {
            println!(
                "{}",
                serde_json::to_string_pretty(&serde_json::json!({
                    "protocol_version": crate::PROTOCOL_VERSION,
                    "removed_native": outcome.removed_native,
                    "removed_sync_ids": outcome.removed_sync_ids,
                    "restored_mode": serde_json::Value::Null,
                    "session_id": serde_json::Value::Null,
                }))?
            );
        }
        SessionActionFormat::Text => {
            println!(
                "Unforgot session (native={}, sync_ids={}).",
                outcome.removed_native,
                outcome.removed_sync_ids.len()
            );
        }
    }
    Ok(())
}

fn cmd_session_unforget_restore(
    path: &Path,
    source_arg: Option<&str>,
    source_id_arg: Option<&str>,
    sync_id: Option<&str>,
    sources: &[(String, String)],
    format: SessionActionFormat,
) -> Result<()> {
    let decoded = import::decode_restore_jsonl(path)?;
    let source = resolve_source_id(&decoded.data.session.source, sources)
        .unwrap_or_else(|_| decoded.data.session.source.clone());
    let source_id = decoded.data.session.source_id.clone();

    if let Some(given_source) = source_arg {
        let given_source = resolve_source_id(given_source, sources)?;
        anyhow::ensure!(
            given_source == source,
            "--source ({given_source}) does not match restore file source ({source})"
        );
    }
    if let Some(given_source_id) = source_id_arg {
        let given_source_id = given_source_id.trim();
        anyhow::ensure!(
            given_source_id == source_id,
            "--source-id ({given_source_id}) does not match restore file source_id ({source_id})"
        );
    }

    let _lock = utils::acquire_sync_lock()?;
    let store = Store::open()?;
    let config = AppConfig::load()?;
    let identity = store.read_restore_identity(
        &source,
        &source_id,
        sync_id,
        decoded.exported_id.as_deref(),
    )?;

    let session_uuid = select_restore_session_uuid(
        &store,
        &source,
        &source_id,
        identity.as_ref(),
        decoded.exported_id.as_deref(),
    )?;
    let team_retracted =
        identity.as_ref().is_some_and(|id| id.team_retracted) || decoded.local_only;
    let primary_sync_id = identity.as_ref().and_then(|id| id.primary_sync_id.as_deref());
    let sync_ids: &[String] = identity.as_ref().map(|id| id.sync_ids.as_slice()).unwrap_or(&[]);
    let allow_native = sync_id.is_none() || identity.as_ref().is_some_and(|id| id.matched_native);

    let native_payload = if allow_native {
        sync::scan_native_for_restore(&config, &source, &source_id, session_uuid.clone())?
    } else {
        None
    };

    let (restored_mode, native_bound, is_import, unforget_outcome) =
        if let Some(native) = native_payload {
            let topology = SessionTopologyWrite {
                thread_role: native.topology.thread_role,
                parents: &native.topology.parents,
                parser_version: native.metadata_parser_version,
            };
            let outcome = store.restore_controlled_session(
                &native.session,
                &native.messages,
                &native.usage_events,
                &native.excluded_codex_usage,
                native.usage_parser_version,
                &native.events,
                native.event_parser_version,
                &topology,
                native.source_updated_at,
                team_retracted,
                primary_sync_id,
                sync_ids,
                sync_id,
                allow_native,
                true,
            )?;
            let git_branch = native.git_branch.as_deref().or(decoded.git_branch.as_deref());
            let head_commit = native.head_commit.as_deref().or(decoded.head_commit.as_deref());
            if git_branch.is_some() || head_commit.is_some() {
                store.set_git_head(&session_uuid, git_branch, head_commit)?;
            }
            if let Some(settings) = crate::remote::load_settings()? {
                settings.host.observe(&store.conn, &source, &source_id)?;
            }
            ("native", true, false, outcome)
        } else {
            let mut session = decoded.data.session;
            session.id = session_uuid.clone();
            session.source = source.clone();
            session.is_import = true;
            let mut messages = decoded.data.messages;
            for message in &mut messages {
                message.session_id = session_uuid.clone();
            }
            let topology = SessionTopologyWrite {
                thread_role: decoded.data.topology.thread_role,
                parents: &decoded.data.topology.parents,
                parser_version: None,
            };
            let outcome = store.restore_controlled_session(
                &session,
                &messages,
                &decoded.data.usage_events,
                &[],
                None,
                &decoded.data.events,
                None,
                &topology,
                None,
                team_retracted,
                primary_sync_id,
                sync_ids,
                sync_id,
                allow_native,
                false,
            )?;
            if decoded.git_branch.is_some() || decoded.head_commit.is_some() {
                store.set_git_head(
                    &session_uuid,
                    decoded.git_branch.as_deref(),
                    decoded.head_commit.as_deref(),
                )?;
            }
            ("index_only", false, true, outcome)
        };
    store.run_pending_maintenance_locked()?;

    match format {
        SessionActionFormat::Json => {
            println!(
                "{}",
                serde_json::to_string_pretty(&serde_json::json!({
                    "protocol_version": crate::PROTOCOL_VERSION,
                    "removed_native": unforget_outcome.removed_native,
                    "removed_sync_ids": unforget_outcome.removed_sync_ids,
                    "restored_mode": restored_mode,
                    "session_id": session_uuid,
                    "source": source,
                    "source_id": source_id,
                    "native_bound": native_bound,
                    "is_import": is_import,
                }))?
            );
        }
        SessionActionFormat::Text => {
            println!("Restored {source} {source_id} as {session_uuid} ({restored_mode}).");
        }
    }
    Ok(())
}

fn select_restore_session_uuid(
    store: &Store,
    source: &str,
    source_id: &str,
    identity: Option<&RestoreIdentity>,
    exported_id: Option<&str>,
) -> Result<String> {
    for candidate in [identity.and_then(|id| id.original_session_id.as_deref()), exported_id]
        .into_iter()
        .flatten()
    {
        match store.get_session_by_id(candidate)? {
            None => return Ok(candidate.to_string()),
            Some(existing) if existing.source == source && existing.source_id == source_id => {
                return Ok(candidate.to_string());
            }
            Some(_) => {}
        }
    }
    Ok(uuid::Uuid::new_v4().to_string())
}
