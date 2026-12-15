use anyhow::{Result, bail};

use super::{SyncJob, SyncRunOptions};
use crate::adapters;
use crate::config::AppConfig;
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
            force: false,
            verbose: false,
            emit: false,
            usage_only: false,
            backfill_events: false,
            sources: Some(vec![source.clone()]),
            scope: ProjectScope::Global,
            target_session: Some(native_id.to_string()),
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

pub(crate) struct NativeRestorePayload {
    pub(crate) session: crate::types::Session,
    pub(crate) messages: Vec<crate::types::Message>,
    pub(crate) usage_events: Vec<crate::types::RawUsageEvent>,
    pub(crate) excluded_codex_usage: Vec<crate::types::ExcludedCodexUsage>,
    pub(crate) usage_parser_version: Option<u32>,
    pub(crate) events: Vec<crate::types::RawSessionEvent>,
    pub(crate) event_parser_version: Option<u32>,
    pub(crate) topology: crate::types::SessionTopology,
    pub(crate) metadata_parser_version: Option<u32>,
    pub(crate) source_updated_at: Option<i64>,
    pub(crate) git_branch: Option<String>,
    pub(crate) head_commit: Option<String>,
}

pub(crate) fn scan_native_for_restore(
    store: &Store,
    config: &AppConfig,
    source: &str,
    native_id: &str,
    session_uuid: String,
) -> Result<Option<NativeRestorePayload>> {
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
        super::scan_adapter(
            adapter.as_ref(),
            &context.with_session_sink(&mut sink),
            super::ScanSettings { since_ts: None, include_events: true, force: true },
        )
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
    let source_updated_at = raw.source_updated_at();
    let mut repo_cache = crate::repo_identity::RepoIdentityCache::default();
    let repo_identity = repo_cache.resolve(raw.directory.as_deref())?;
    let (repo_remote, repo_slug, repo_name) = match repo_identity.as_ref() {
        Some(repo) => (Some(repo.remote.clone()), Some(repo.slug.clone()), Some(repo.name.clone())),
        None => (None, None, None),
    };
    for event in &mut raw.events {
        for file in &mut event.files {
            file.target = repo_cache.resolve_file(&file.path, file.cwd.as_deref())?;
        }
        if let Some(target) = event.target.as_mut() {
            *target = crate::ephemeral::strip_ephemeral_no_ingest(target).into_owned();
        }
        if let Some(summary) = event.summary.as_mut() {
            *summary = crate::ephemeral::strip_ephemeral_no_ingest(summary).into_owned();
        }
    }
    for message in &mut raw.messages {
        message.content =
            crate::ephemeral::strip_ephemeral_no_ingest(&message.content).into_owned();
    }
    let custom_title = raw.custom_title.map(|custom_title| {
        crate::ephemeral::strip_ephemeral_no_ingest(&custom_title).into_owned()
    });
    let title = custom_title
        .as_deref()
        .filter(|t| !t.trim().is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| super::persist::generate_title(&raw.messages));
    let msg_count = raw.messages.len() as u32;
    let session = crate::types::Session {
        id: session_uuid.clone(),
        source: source.to_string(),
        source_id: raw.source_id,
        title,
        directory: raw.directory,
        repo_remote,
        repo_slug,
        repo_name,
        started_at: raw.started_at,
        updated_at: raw.updated_at,
        message_count: msg_count,
        entrypoint: raw.entrypoint,
        custom_title,
        summary: raw
            .summary
            .map(|summary| crate::ephemeral::strip_ephemeral_no_ingest(&summary).into_owned()),
        duration_minutes: raw.duration_minutes,
        source_file_path: raw.source_file_path,
        is_import: false,
        locations: Vec::new(),
        alternative_versions: 0,
    };
    let messages = raw
        .messages
        .into_iter()
        .enumerate()
        .map(|(index, message)| crate::types::Message {
            session_id: session_uuid.clone(),
            role: message.role,
            content: message.content,
            timestamp: message.timestamp,
            seq: index as u32,
        })
        .collect();
    let now_ms = super::git_head::current_unix_ms();
    let (git_branch, head_commit) = if super::git_head::session_is_live_for_git_head(
        session.started_at,
        session.updated_at,
        now_ms,
    ) {
        let git_head = repo_cache.resolve_git_head(session.directory.as_deref())?;
        let (branch, commit) = super::git_head::select_live_git_head(
            session.started_at,
            session.updated_at,
            now_ms,
            &git_head,
        );
        (branch.map(str::to_string), commit.map(str::to_string))
    } else {
        (None, None)
    };
    let _ = store;
    Ok(Some(NativeRestorePayload {
        session,
        messages,
        usage_events: raw.usage_events,
        excluded_codex_usage: raw.excluded_codex_usage,
        usage_parser_version: raw.usage_parser_version,
        events: raw.events,
        event_parser_version: raw.event_parser_version,
        topology: crate::types::SessionTopology {
            thread_role: raw.thread_role,
            parents: raw.parent_links,
        },
        metadata_parser_version: raw.metadata_parser_version,
        source_updated_at,
        git_branch,
        head_commit,
    }))
}
