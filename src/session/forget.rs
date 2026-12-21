use std::path::{Path, PathBuf};

use anyhow::{Result, bail};

use super::SessionActionFormat;
use crate::adapters;
use crate::config::AppConfig;
use crate::db::session_store::{ForgetTarget, RestoreIdentity, SessionWrite};
use crate::db::store::Store;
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
        return list_forgotten(resolved_source.as_deref(), format);
    }

    if let Some(path) = ids_file {
        ids.extend(super::read_ids_file(&path)?);
    }

    let mut targets = Vec::new();
    for id in ids {
        let id = id.trim();
        if id.is_empty() {
            bail!("--id requires a non-empty Recall session id");
        }
        targets.push(ForgetTarget::Id(id.to_string()));
    }
    if let Some((source, source_id)) = resolve_pair(source, source_id, &sources)? {
        targets.push(ForgetTarget::SourcePair { source, source_id });
    }
    if targets.is_empty() {
        bail!("missing session selector: pass --id, --ids-file, or --source with --source-id");
    }

    let _lock = utils::acquire_sync_lock()?;
    let store = Store::open()?;
    let outcomes = store.forget_sessions(&targets)?;
    store.run_pending_maintenance_locked()?;

    match format {
        SessionActionFormat::Json => println!(
            "{:#}",
            serde_json::json!({
                "protocol_version": crate::PROTOCOL_VERSION,
                "forgotten": outcomes,
            })
        ),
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
    let sync_id = sync_id.map(str::trim).filter(|value| !value.is_empty());

    if let Some(path) = restore_from {
        return cmd_session_unforget_restore(&path, source, source_id, sync_id, format);
    }

    let (source, source_id) = resolve_pair(source, source_id, &adapters::source_labels())?.unzip();
    if source.is_none() && sync_id.is_none() {
        bail!("missing selector: pass --source with --source-id, --sync-id, or --restore-from");
    }

    let _lock = utils::acquire_sync_lock()?;
    let store = Store::open()?;
    let outcome = store.unforget_session(source.as_deref(), source_id.as_deref(), sync_id)?;

    match format {
        SessionActionFormat::Json => println!(
            "{:#}",
            serde_json::json!({
                "protocol_version": crate::PROTOCOL_VERSION,
                "removed_native": outcome.removed_native,
                "removed_sync_ids": outcome.removed_sync_ids,
                "restored_mode": null,
                "session_id": null,
            })
        ),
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
    format: SessionActionFormat,
) -> Result<()> {
    let decoded = import::decode_restore_jsonl(path)?;
    let (source, source_id) = restore_source(&decoded, source_arg, source_id_arg)?;
    let _lock = utils::acquire_sync_lock()?;
    let store = Store::open()?;
    let config = AppConfig::load()?;
    let mut identity = store
        .read_restore_identity(&source, &source_id, sync_id, decoded.exported_id.as_deref())?
        .unwrap_or_default();

    let session_uuid = select_restore_session_uuid(
        &store,
        &source,
        &source_id,
        &identity,
        decoded.exported_id.as_deref(),
    )?;
    identity.team_retracted |= decoded.local_only;
    let native = if sync_id.is_none() || identity.matched_native {
        sync::scan_native_for_restore(&config, &source, &source_id, session_uuid.clone())?
    } else {
        None
    };
    let data = restore_data(native, decoded, &session_uuid, &source);
    let is_import = data.session.is_import;
    let native_bound = !is_import;
    let restored_mode = if native_bound { "native" } else { "index_only" };
    let unforget_outcome = store.restore_controlled_session(&data, &identity, sync_id)?;
    data.save_git_head(&store)?;
    if native_bound && let Some(settings) = crate::remote::load_settings()? {
        settings.host.observe(&store.conn, &source, &source_id)?;
    }
    store.run_pending_maintenance_locked()?;

    match format {
        SessionActionFormat::Json => println!(
            "{:#}",
            serde_json::json!({
                "protocol_version": crate::PROTOCOL_VERSION,
                "removed_native": unforget_outcome.removed_native,
                "removed_sync_ids": unforget_outcome.removed_sync_ids,
                "restored_mode": restored_mode,
                "session_id": session_uuid,
                "source": source,
                "source_id": source_id,
                "native_bound": native_bound,
                "is_import": is_import,
            })
        ),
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
    identity: &RestoreIdentity,
    exported_id: Option<&str>,
) -> Result<String> {
    for candidate in [identity.original_session_id.as_deref(), exported_id].into_iter().flatten() {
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

fn resolve_pair(
    source: Option<&str>,
    source_id: Option<&str>,
    sources: &[(String, String)],
) -> Result<Option<(String, String)>> {
    Ok(match (source, source_id) {
        (Some(source), Some(source_id)) => {
            let source = resolve_source_id(source, sources)?;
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
    })
}

fn list_forgotten(source: Option<&str>, format: SessionActionFormat) -> Result<()> {
    let store = Store::open()?;
    let native = store.list_ignored_native_sessions(source)?;
    let remote = store.list_ignored_sync_ids(source)?;
    match format {
        SessionActionFormat::Json => println!(
            "{:#}",
            serde_json::json!({
                "protocol_version": crate::PROTOCOL_VERSION,
                "native": native,
                "remote": remote,
            })
        ),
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
    Ok(())
}

fn restore_source(
    decoded: &import::DecodedRestoreRecord,
    source_arg: Option<&str>,
    source_id_arg: Option<&str>,
) -> Result<(String, String)> {
    let sources = &adapters::source_labels();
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

    Ok((source, source_id))
}

fn restore_data(
    native: Option<SessionWrite>,
    decoded: import::DecodedRestoreRecord,
    session_uuid: &str,
    source: &str,
) -> SessionWrite {
    let mut data = native.unwrap_or_else(|| {
        let import::DecodedSession { mut session, mut messages, usage_events, events, topology } =
            decoded.data;
        session.id = session_uuid.to_string();
        session.source = source.to_string();
        session.is_import = true;
        for message in &mut messages {
            message.session_id.clone_from(&session.id);
        }
        SessionWrite {
            session,
            messages,
            usage_events,
            events,
            topology,
            excluded_codex_usage: Vec::new(),
            usage_parser_version: None,
            event_parser_version: None,
            metadata_parser_version: None,
            source_updated_at: None,
            rollout: None,
            git_branch: None,
            head_commit: None,
        }
    });
    data.git_branch = data.git_branch.or(decoded.git_branch);
    data.head_commit = data.head_commit.or(decoded.head_commit);
    data
}
