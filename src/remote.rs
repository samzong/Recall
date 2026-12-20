mod connect;
mod journal;
mod object;
mod transfer;

use std::collections::{BTreeMap, HashSet};
use std::ffi::OsString;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use clap::Subcommand;
use serde::{Deserialize, Serialize};

use crate::db::store::Store;
use crate::extension::transport::{Operation, Reply};
use crate::host::Host;
use crate::project_scope::ProjectScope;
use transfer::{download_objects, upload_objects};

#[derive(Subcommand)]
pub(crate) enum RemoteCommands {
    #[command(about = "Configure the remote destination, upload scope, and host name")]
    Connect {
        #[arg(long, help = "Installed storage provider (default: r2)")]
        provider: Option<String>,
        #[arg(long, help = "Upload scope: a path, owner/repo, remote URL, or all")]
        project: Option<String>,
        #[arg(long, help = "Readable name of this machine")]
        host_name: Option<String>,
        #[arg(last = true, help = "Provider configuration arguments")]
        provider_args: Vec<OsString>,
    },
    #[command(about = "Show the saved remote connection without contacting storage")]
    Status {
        #[arg(long, value_enum, default_value_t = crate::info::InfoFormat::Text)]
        format: crate::info::InfoFormat,
    },
    #[command(about = "Disconnect while retaining local sessions and remote objects")]
    Disconnect,
    #[command(
        about = "Scan the saved scope and exchange indexed sessions",
        args_conflicts_with_subcommands = true
    )]
    Sync {
        #[command(subcommand)]
        command: Option<RemoteSyncCommands>,
        #[arg(long, value_enum, default_value_t = crate::info::InfoFormat::Text)]
        format: crate::info::InfoFormat,
    },
}

#[derive(Subcommand)]
pub(crate) enum RemoteSyncCommands {
    #[command(about = "Manage scheduled remote sync")]
    Schedule {
        #[command(subcommand)]
        command: crate::schedule::ScheduleCommands,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Connection {
    pub(crate) provider: String,
    pub(crate) scope: ProjectScope,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Settings {
    pub(crate) host: Host,
    pub(crate) connection: Option<Connection>,
}

fn settings_path() -> Result<PathBuf> {
    Ok(crate::config::config_path()?.with_file_name("remote.json"))
}

pub(crate) fn load_settings() -> Result<Option<Settings>> {
    load_from(&settings_path()?)
}

fn load_from(path: &Path) -> Result<Option<Settings>> {
    let file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error).context("cannot read remote configuration"),
    };
    let mut bytes = Vec::new();
    file.take(1024 * 1024 + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= 1024 * 1024, "remote configuration is too large");
    let settings: Settings =
        serde_json::from_slice(&bytes).context("invalid remote configuration")?;
    settings.host.validate()?;
    if let Some(connection) = &settings.connection {
        crate::extension::validate_extension_name(&connection.provider)?;
        validate_scope(&connection.scope)?;
    }
    Ok(Some(settings))
}

fn validate_scope(scope: &ProjectScope) -> Result<()> {
    let path = match scope {
        ProjectScope::Directory(path) => Some(path),
        ProjectScope::Repository { local_root, .. } => local_root.as_ref(),
        ProjectScope::Global => None,
    };
    ensure!(
        path.is_none_or(|path| Path::new(path).is_absolute()),
        "saved upload scope must use an absolute path"
    );
    Ok(())
}

impl Settings {
    fn save_to(&self, path: &Path) -> Result<()> {
        self.host.validate()?;
        let parent = path.parent().context("remote configuration has no parent directory")?;
        std::fs::create_dir_all(parent)?;
        let mut temporary = tempfile::NamedTempFile::new_in(parent)?;
        serde_json::to_writer_pretty(&mut temporary, self)?;
        temporary.flush()?;
        temporary.as_file().sync_all()?;
        temporary.persist(path)?;
        #[cfg(unix)]
        std::fs::File::open(parent)?.sync_all()?;
        Ok(())
    }
}

pub(crate) fn run(command: RemoteCommands) -> Result<()> {
    match command {
        RemoteCommands::Connect { provider, project, host_name, provider_args } => {
            connect::connect(provider, project, host_name, &provider_args)
        }
        RemoteCommands::Status { format } => status(format),
        RemoteCommands::Disconnect => {
            let _lock = crate::utils::acquire_sync_lock()?;
            Store::open()?.rotate_remote_epoch()?;
            if let Some(mut settings) = load_settings()? {
                settings.connection = None;
                settings.save_to(&settings_path()?)?;
            }
            eprintln!("Remote disconnected. Indexed sessions and remote objects were retained.");
            Ok(())
        }
        RemoteCommands::Sync {
            command: Some(RemoteSyncCommands::Schedule { command }), ..
        } => crate::schedule::run(command, crate::schedule::Job::RemoteSync),
        RemoteCommands::Sync { command: None, format } => synchronize(format),
    }
}

fn status(format: crate::info::InfoFormat) -> Result<()> {
    let settings = load_settings()?;
    match format {
        crate::info::InfoFormat::Json => println!("{}", serde_json::to_string(&settings)?),
        crate::info::InfoFormat::Text => match settings {
            Some(settings) => {
                if let Some(connection) = settings.connection {
                    println!(
                        "Remote: {}\nUpload scope: {}",
                        connection.provider,
                        connection.scope.value().unwrap_or("all")
                    );
                } else {
                    println!("Remote: disconnected");
                }
                println!("Host: {}", settings.host.name);
            }
            None => println!("Remote: not configured"),
        },
    }
    Ok(())
}

#[derive(Default, Serialize)]
struct SyncSummary {
    downloaded: usize,
    uploaded: usize,
    sessions_with_alternatives: usize,
}

const TRANSPORT_DEADLINE: Duration = Duration::from_secs(120);
const TRANSFER_RATE_FLOOR: u64 = 64 * 1024;

fn transport_budget(operation: &Operation) -> Duration {
    let bytes = match operation {
        Operation::Get { max_bytes, .. } => *max_bytes,
        Operation::Put { size, .. } => *size,
        Operation::Probe | Operation::List { .. } => 0,
    };
    TRANSPORT_DEADLINE + Duration::from_secs(bytes / TRANSFER_RATE_FLOOR)
}

fn synchronize(format: crate::info::InfoFormat) -> Result<()> {
    let _lock = crate::utils::acquire_sync_lock()?;
    let settings =
        load_settings()?.context("remote is not connected; run recall remote connect")?;
    let connection =
        settings.connection.context("remote is disconnected; run recall remote connect")?;
    let binary = crate::extension::remote_binary(&connection.provider)?;
    let mut progress = crate::sync_progress::SyncProgress::for_phases();
    progress.phase("Scanning sources");
    crate::sync::scan_remote_scope(connection.scope.clone())?;
    let store = Store::open()?;
    let config = crate::config::AppConfig::load()?;
    let excluded = config.build_path_excluder()?;
    let excluded_remotes = config.effective_excluded_remotes()?;
    let excluded_digest = excluded_digest(&config.excluded_paths, &excluded_remotes)?;
    let summary = exchange(
        &store,
        &connection,
        excluded.as_ref(),
        &excluded_remotes,
        &excluded_digest,
        &mut progress,
        &|operation| {
            crate::extension::transport::invoke(&binary, operation, transport_budget(operation))
        },
    )?;
    progress.finish();
    match format {
        crate::info::InfoFormat::Json => println!("{}", serde_json::to_string(&summary)?),
        crate::info::InfoFormat::Text => println!(
            "Downloaded {} objects; uploaded {} objects; {} sessions have alternative versions.",
            summary.downloaded, summary.uploaded, summary.sessions_with_alternatives
        ),
    }
    Ok(())
}

const REMOTE_PREFIXES: [&str; 2] = ["v1/revisions/", "v1/metadata/"];

fn list_prefix(
    transport: &(dyn Fn(&Operation) -> Result<Reply> + Sync),
    prefix: &str,
    pages: &std::sync::mpsc::Sender<Result<Vec<crate::extension::transport::Object>>>,
) {
    if let Err(error) = list_pages(transport, prefix, pages) {
        drop(pages.send(Err(error)));
    }
}

fn list_pages(
    transport: &(dyn Fn(&Operation) -> Result<Reply> + Sync),
    prefix: &str,
    pages: &std::sync::mpsc::Sender<Result<Vec<crate::extension::transport::Object>>>,
) -> Result<()> {
    let mut cursor = None;
    let mut cursors = HashSet::new();
    loop {
        let Reply::Listed(page) =
            transport(&Operation::List { prefix: prefix.into(), cursor, page_size: 1000 })?
        else {
            anyhow::bail!("provider returned an invalid list result");
        };
        cursor = page.next_cursor;
        if pages.send(Ok(page.objects)).is_err() {
            return Ok(());
        }
        let Some(next) = &cursor else {
            return Ok(());
        };
        ensure!(cursors.insert(next.clone()), "remote pagination cursor repeated");
    }
}

fn excluded_paths_digest(paths: &[String]) -> Result<String> {
    if paths.is_empty() {
        return Ok(String::new());
    }
    let mut sorted = paths.to_vec();
    sorted.sort();
    sorted.dedup();
    Ok(crate::db::remote_store::digest(&serde_json::to_vec(&sorted)?))
}

fn excluded_digest(paths: &[String], remotes: &[String]) -> Result<String> {
    if remotes.is_empty() {
        return excluded_paths_digest(paths);
    }
    let mut paths = paths.to_vec();
    paths.sort();
    paths.dedup();
    let mut remotes = remotes.to_vec();
    remotes.sort();
    remotes.dedup();
    Ok(crate::db::remote_store::digest(&serde_json::to_vec(&serde_json::json!({
        "paths": paths,
        "remotes": remotes,
    }))?))
}

fn effective_excluded_digest(excluded_digest: &str, ignored_digest: &str) -> Result<String> {
    if ignored_digest.is_empty() {
        return Ok(excluded_digest.to_string());
    }
    Ok(crate::db::remote_store::digest(&serde_json::to_vec(&serde_json::json!({
        "excluded": excluded_digest,
        "ignored": ignored_digest,
    }))?))
}

fn exchange(
    store: &Store,
    connection: &Connection,
    excluded: Option<&globset::GlobSet>,
    excluded_remotes: &[String],
    excluded_digest: &str,
    progress: &mut crate::sync_progress::SyncProgress,
    transport: &(dyn Fn(&Operation) -> Result<Reply> + Sync),
) -> Result<SyncSummary> {
    let epoch = store
        .bind_remote_epoch(&crate::db::remote_store::digest(&serde_json::to_vec(connection)?))?;
    let effective_digest =
        effective_excluded_digest(excluded_digest, &store.ignored_sync_digest()?)?;
    purge_excluded_sessions(store, excluded, excluded_remotes, false)?;
    store.purge_ignored_remote_sessions()?;
    store.run_bounded_sync_projection(std::time::Duration::from_secs(2))?;
    progress.phase("Preparing sessions");
    store.prepare_remote(&connection.scope, excluded_remotes, &mut |done, total| {
        progress.detail(format!("Preparing sessions {done}/{total}"))
    })?;
    let mut summary = SyncSummary::default();
    let temporary = tempfile::tempdir()?;
    let now_ms = chrono::Utc::now().timestamp_millis();
    let mut observed_writers = HashSet::new();
    let mut fast_remote_keys: Option<HashSet<String>> = None;
    if store.remote_full_scan_fresh(&epoch, &effective_digest, now_ms)? {
        progress.phase("Reading remote journal");
        match journal::discover(store, &epoch, transport, temporary.path(), &mut summary.downloaded)
        {
            Ok(writers) if !writers.is_empty() => {
                observed_writers = writers;
                fast_remote_keys = Some(store.remote_presence_keys(&epoch)?);
            }
            Ok(_) => {
                tracing::debug!(
                    "journal discovery found no writers; falling back to full enumeration"
                );
            }
            Err(error) => {
                tracing::debug!("journal discovery fell back to enumeration: {error:#}");
            }
        }
    }
    let did_full_scan = fast_remote_keys.is_none();
    let remote_keys = match fast_remote_keys {
        Some(keys) => keys,
        None => {
            progress.phase("Enumerating remote objects");
            let cached = store.cached_sizes()?;
            let mut remote_keys = HashSet::new();
            let mut presence = Vec::new();
            let mut downloads = BTreeMap::new();
            let mut listed = 0;
            std::thread::scope(|scope| -> Result<()> {
                let (sender, pages) = std::sync::mpsc::channel();
                for prefix in REMOTE_PREFIXES {
                    let sender = sender.clone();
                    scope.spawn(move || list_prefix(transport, prefix, &sender));
                }
                drop(sender);
                for page in pages {
                    for object in page? {
                        ensure!(
                            object.size <= crate::db::remote_store::OBJECT_LIMIT as u64,
                            "remote object exceeds 512 MiB"
                        );
                        listed += 1;
                        let name = object::Name::parse(&object.key)?;
                        presence.push((
                            name.canonical.clone(),
                            object.key.clone(),
                            object.size,
                            name.base()
                                .and_then(|s| s.strip_prefix("v1/revisions/"))
                                .and_then(|s| s.strip_suffix(".json"))
                                .map(str::to_string),
                        ));
                        remote_keys.insert(name.canonical.clone());
                        if let Some(size) = cached.get(&name.canonical) {
                            ensure!(
                                name.encoding != object::Encoding::Raw || *size == object.size,
                                "remote object size differs from its cached content"
                            );
                            continue;
                        }
                        let full = name.base().is_none();
                        match downloads.entry(name.canonical) {
                            std::collections::btree_map::Entry::Vacant(entry) => {
                                entry.insert(object);
                            }
                            std::collections::btree_map::Entry::Occupied(mut entry) => {
                                if full && object::Name::parse(&entry.get().key)?.base().is_some() {
                                    entry.insert(object);
                                }
                            }
                        }
                    }
                    progress.detail(format!(
                        "Remote objects: {listed} listed, {} new",
                        downloads.len()
                    ));
                }
                Ok(())
            })?;
            progress.phase("Downloading objects");
            summary.downloaded += download_objects(
                store,
                progress,
                transport,
                &downloads.into_values().collect::<Vec<_>>(),
                temporary.path(),
            )?;
            store.reconcile_remote_presence(&epoch, &presence)?;
            match journal::discover(
                store,
                &epoch,
                transport,
                temporary.path(),
                &mut summary.downloaded,
            ) {
                Ok(writers) => observed_writers = writers,
                Err(error) => {
                    tracing::debug!("journal discovery fell back to enumeration: {error:#}")
                }
            }
            remote_keys
        }
    };
    progress.phase("Merging revisions");
    summary.sessions_with_alternatives = store.merge_remote()?;
    purge_excluded_sessions(store, excluded, excluded_remotes, true)?;
    store.purge_ignored_remote_sessions()?;
    if did_full_scan {
        store.mark_remote_full_scan(
            &epoch,
            &effective_digest,
            chrono::Utc::now().timestamp_millis(),
        )?;
    }
    let mut listed_for_upload = remote_keys.clone();
    for key in store.journal_retries(&epoch)? {
        listed_for_upload.remove(&key);
    }
    let uploads = store.remote_uploads(&connection.scope, excluded_remotes, &listed_for_upload)?;
    store.queue_remote_uploads(&epoch, &uploads)?;
    progress.phase("Uploading objects");
    summary.uploaded =
        upload_objects(store, progress, transport, &uploads, &remote_keys, temporary.path())?;
    journal::publish(store, &epoch, &observed_writers, transport, temporary.path())?;
    Ok(summary)
}

fn purge_excluded_sessions(
    store: &Store,
    excluded: Option<&globset::GlobSet>,
    excluded_remotes: &[String],
    preserve_native: bool,
) -> Result<()> {
    if excluded.is_none() && excluded_remotes.is_empty() {
        return Ok(());
    }
    for session in store.list_export_sessions(
        None,
        crate::db::search::TimeRange::All,
        &ProjectScope::Global,
        None,
        None,
    )? {
        let path_matches = excluded.is_some_and(|excluded| {
            session.directory.as_deref().is_some_and(|path| excluded.is_match(path))
                || session.source_file_path.as_deref().is_some_and(|path| {
                    std::path::Path::new(path).ancestors().any(|path| excluded.is_match(path))
                })
        });
        let remote_matches =
            crate::config::is_remote_excluded(session.repo_remote.as_deref(), excluded_remotes);
        let native = store.has_native_binding(&session.id)?;
        if (path_matches && (!preserve_native || !native)) || (remote_matches && !native) {
            store.purge_excluded_session_id(&session.id)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
