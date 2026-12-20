use anyhow::{Result, bail};

use super::{SyncJob, SyncRunOptions};
use crate::adapters;
use crate::config::AppConfig;
use crate::db::session_store::SessionWrite;
use crate::db::store::Store;
use crate::project_scope::ProjectScope;
use crate::query::resolve_source_id;
use crate::utils;

#[derive(Clone, Copy, PartialEq, Eq, Debug, clap::ValueEnum)]
pub(crate) enum SessionSyncFormat {
    Text,
    Json,
}

pub(crate) fn run(source: Option<&str>, native_id: &str, format: SessionSyncFormat) -> Result<()> {
    let native_id = native_id.trim();
    if native_id.is_empty() {
        bail!("--session needs a native session id");
    }
    let config = AppConfig::load()?;
    let source = resolve_source_id(
        source.ok_or_else(|| anyhow::anyhow!("--session requires --source"))?,
        &adapters::source_labels(),
    )?;
    anyhow::ensure!(config.is_source_enabled(&source), "{source} is disabled");

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    let _lock = loop {
        if let Some(lock) = utils::try_acquire_sync_lock()? {
            break lock;
        }
        if std::time::Instant::now() >= deadline {
            bail!("another sync holds the index lock; retry after it finishes");
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    };

    let store = Store::open()?;
    if store.is_native_session_ignored(&source, native_id)? {
        bail!(
            "{source} session {native_id} is forgotten; run `recall session unforget --source {source} --source-id {native_id}` first"
        );
    }

    let available = adapters::all_adapters();
    let mut job = SyncJob::new(
        SyncRunOptions {
            sources: Some(vec![source.clone()]),
            target_session: Some(native_id.to_string()),
            ..SyncRunOptions::new(ProjectScope::Global)
        },
        store,
        config,
        &available,
    )?;
    job.host = crate::remote::load_settings()?.map(|settings| settings.host);

    job.run_with(&available, None)?;

    if job.stats.excluded_out > 0 {
        bail!(
            "{source} session {native_id} matches excluded_paths and is not indexed; any existing index entry for it was removed"
        );
    }
    let Some(session) = job.store.get_native_session(&source, native_id)? else {
        bail!("{source} session {native_id} could not be indexed; the index is unchanged");
    };
    let status = if job.stats.new_sessions > 0 {
        "created"
    } else if job.stats.updated_sessions + job.stats.reprocessed_sessions > 0 {
        "updated"
    } else {
        "unchanged"
    };

    match format {
        SessionSyncFormat::Json => println!(
            "{}",
            serde_json::json!({
                "protocol_version": crate::PROTOCOL_VERSION,
                "source": source,
                "source_session_id": native_id,
                "session_id": session.id,
                "message_count": session.message_count,
                "status": status,
            })
        ),
        SessionSyncFormat::Text => println!(
            "{source} {native_id} -> {} ({status}, {} messages)",
            session.id, session.message_count
        ),
    }
    Ok(())
}

pub(crate) fn scan_native_for_restore(
    config: &AppConfig,
    source: &str,
    native_id: &str,
    session_uuid: String,
) -> Result<Option<SessionWrite>> {
    let available = adapters::all_adapters();
    let Some(adapter) = available.iter().find(|adapter| adapter.id() == source) else {
        return Ok(None);
    };
    if !config.is_source_enabled(source) {
        return Ok(None);
    }
    let path_excluder = config.build_path_excluder()?;
    let context = adapters::AdapterSyncContext::new(
        source.to_string(),
        std::collections::HashMap::new(),
        std::collections::HashMap::new(),
        std::collections::HashSet::new(),
        std::collections::HashMap::new(),
        std::collections::HashMap::new(),
        std::collections::HashMap::new(),
    )
    .restricted_to(native_id);
    let mut matched: Option<adapters::RawSession> = None;
    let scan = {
        let mut sink = |raw: adapters::RawSession| {
            if raw.source_id == native_id && matched.is_none() {
                matched = Some(raw);
            }
            Ok(())
        };
        adapter.scan(&context.with_session_sink(&mut sink), adapters::ScanSettings::FULL)
    };
    let Ok(output) = scan else {
        return Ok(None);
    };
    if matched.is_none() {
        matched = output.scan.sessions.into_iter().find(|raw| raw.source_id == native_id);
    }
    let Some(mut raw) = matched else {
        return Ok(None);
    };
    if let Some(matcher) = &path_excluder
        && super::paths_match_excluded(
            raw.directory.as_deref(),
            raw.source_file_path.as_deref(),
            matcher,
        )
    {
        bail!(
            "{source} session {native_id} matches excluded_paths and cannot be restored natively"
        );
    }
    let mut cache = crate::repo_identity::RepoIdentityCache::default();
    let repo = cache.resolve(raw.directory.as_deref())?;
    super::persist::resolve_files(&mut cache, &mut raw.events)?;
    let mut data = SessionWrite::from_native(source, session_uuid, raw, repo, None)?;
    data.resolve_git_head(&mut cache)?;
    Ok(Some(data))
}
