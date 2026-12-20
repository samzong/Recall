use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError, mpsc};
use std::time::Duration;

use anyhow::{Result, ensure};

use crate::db::store::Store;
use crate::extension::transport::{ErrorCode, Object, Operation, RemoteError, Reply};
use crate::sync_progress::{SyncProgress, format_bytes};

use super::object::{self, Name};

const TRANSFER_CONCURRENCY: usize = 16;
const GET_ATTEMPTS: usize = 3;

type Transport<'a> = dyn Fn(&Operation) -> Result<Reply> + Sync + 'a;

fn fetch(
    transport: &Transport<'_>,
    object: &Object,
    output_path: &Path,
    aborted: &AtomicBool,
) -> Result<()> {
    let get = Operation::Get {
        key: object.key.clone(),
        output_path: output_path.to_path_buf(),
        max_bytes: object.size,
    };
    let mut attempt = 1;
    loop {
        match transport(&get) {
            Err(error)
                if attempt < GET_ATTEMPTS
                    && is_transient(&error)
                    && !aborted.load(Ordering::Relaxed) =>
            {
                attempt += 1;
                if let Err(error) = std::fs::remove_file(output_path)
                    && error.kind() != std::io::ErrorKind::NotFound
                {
                    return Err(error.into());
                }
            }
            reply => {
                let Reply::Downloaded(size) = reply? else {
                    anyhow::bail!("provider returned an invalid get result")
                };
                ensure!(size == object.size, "remote object changed during download");
                return Ok(());
            }
        }
    }
}

fn is_transient(error: &anyhow::Error) -> bool {
    error.downcast_ref::<RemoteError>().is_some_and(|error| error.code == ErrorCode::Transient)
}

pub(super) fn download_objects(
    store: &Store,
    progress: &mut SyncProgress,
    transport: &Transport<'_>,
    downloads: Vec<Object>,
    directory: &Path,
) -> Result<usize> {
    let pending = downloads.len();
    let workers = TRANSFER_CONCURRENCY.min(pending);
    let next = AtomicUsize::new(0);
    let aborted = AtomicBool::new(false);
    let (sender, receiver) = mpsc::sync_channel(workers);

    std::thread::scope(|scope| -> Result<usize> {
        for _ in 0..workers {
            let sender = sender.clone();
            let next = &next;
            let downloads = &downloads;
            let aborted = &aborted;
            scope.spawn(move || {
                while !aborted.load(Ordering::Relaxed) {
                    let index = next.fetch_add(1, Ordering::Relaxed);
                    let Some(object) = downloads.get(index) else { break };
                    let path = directory.join(format!("download-{index}.json"));
                    let fetched = fetch(transport, object, &path, aborted).map(|()| (object, path));
                    if fetched.is_err() {
                        aborted.store(true, Ordering::Relaxed);
                    }
                    if sender.send(fetched).is_err() {
                        break;
                    }
                }
            });
        }
        drop(sender);

        let result = cache_downloads(store, progress, &receiver, pending);
        if result.is_err() {
            aborted.store(true, Ordering::Relaxed);
        }
        drop(receiver);
        result
    })
}

fn cache_downloads(
    store: &Store,
    progress: &mut SyncProgress,
    receiver: &mpsc::Receiver<Result<(&Object, PathBuf)>>,
    pending: usize,
) -> Result<usize> {
    let mut downloaded = 0;
    let mut transferred = 0;
    let mut waiting: HashMap<String, Vec<(Name, Vec<u8>)>> = HashMap::new();
    for fetched in receiver {
        let (object, path) = fetched?;
        let body = std::fs::read(&path)?;
        ensure!(body.len() as u64 == object.size, "downloaded object length mismatch");
        std::fs::remove_file(&path)?;
        transferred += object.size;
        let mut ready = vec![(Name::parse(&object.key)?, body)];
        while let Some((name, body)) = ready.pop() {
            let base = name.base().map(|key| store.cached_remote(key)).transpose()?.flatten();
            if base.is_none()
                && let Some(key) = name.base()
            {
                waiting.entry(key.to_string()).or_default().push((name, body));
                continue;
            }
            let raw = name.decode(&body, base.as_deref())?;
            let stored = (name.encoding == object::Encoding::Zstd).then_some(&body[..]);
            store.cache_encoded(&name.canonical, &raw, stored)?;
            downloaded += 1;
            ready.extend(waiting.remove(&name.canonical).unwrap_or_default());
        }
        progress.detail(format!(
            "Downloading objects {downloaded}/{pending} ({})",
            format_bytes(transferred)
        ));
    }
    let unresolved: usize = waiting.values().map(Vec::len).sum();
    ensure!(
        unresolved == 0,
        "{unresolved} remote delta revision(s) are missing their base object on remote"
    );
    Ok(downloaded)
}

#[derive(Default)]
struct UploadResults {
    confirmed: Vec<(String, u64)>,
    bytes: u64,
    failure: Option<anyhow::Error>,
}

impl UploadResults {
    fn record(&mut self, result: Result<(String, u64)>) {
        match result {
            Ok((key, size)) => {
                self.confirmed.push((key, size));
                self.bytes = self.bytes.wrapping_add(size);
            }
            Err(error) => {
                self.failure.get_or_insert(error);
            }
        }
    }

    fn line(&self, pending: usize) -> String {
        format!(
            "Uploading objects {}/{pending} ({})",
            self.confirmed.len(),
            format_bytes(self.bytes)
        )
    }
    fn confirm(&self, store: &Store) -> Result<()> {
        for (physical, size) in &self.confirmed {
            let name = Name::parse(physical)?;
            let base = name
                .base()
                .and_then(|s| s.strip_prefix("v1/revisions/"))
                .and_then(|s| s.strip_suffix(".json"));
            store.confirm_remote_upload(&name.canonical, physical, *size, base)?;
        }
        Ok(())
    }
}

fn stage_upload(
    store: &Store,
    directory: &Path,
    index: usize,
    canonical: &str,
    available: &HashSet<&str>,
) -> Result<Operation> {
    let (key, body) = object::encode(store, canonical, &|key| available.contains(key))?;
    let input_path = directory.join(format!("upload-{index}"));
    std::fs::write(&input_path, &body)?;
    Ok(Operation::Put {
        key,
        input_path,
        size: body.len() as u64,
        sha256: crate::db::remote_store::digest(&body),
    })
}

fn publish(transport: &Transport<'_>, upload: Operation) -> Result<(String, u64)> {
    let reply = transport(&upload)?;
    ensure!(reply == Reply::Published, "provider returned an invalid put result");
    let Operation::Put { key, input_path, size, .. } = upload else {
        anyhow::bail!("invalid upload operation")
    };
    std::fs::remove_file(input_path)?;
    Ok((key, size))
}

pub(super) fn upload_objects(
    store: &Store,
    progress: &mut SyncProgress,
    transport: &Transport<'_>,
    uploads: Vec<String>,
    available: &HashSet<String>,
    directory: &Path,
) -> Result<usize> {
    let mut confirmed: HashSet<_> = available.iter().map(String::as_str).collect();
    let keys: HashSet<_> = uploads.iter().map(String::as_str).collect();
    let mut pending = uploads
        .iter()
        .map(|key| Ok((key.as_str(), object::parent_key(store, key)?)))
        .collect::<Result<Vec<_>>>()?;
    let mut uploaded = 0;
    while !pending.is_empty() {
        let (mut wave, waiting): (Vec<_>, Vec<_>) = pending.into_iter().partition(|(_, parent)| {
            parent.as_deref().is_none_or(|p| confirmed.contains(p) || !keys.contains(p))
        });
        pending = waiting;
        if wave.is_empty() {
            wave = std::mem::take(&mut pending);
        }
        let wave: Vec<_> = wave.into_iter().map(|(key, _)| key).collect();
        uploaded += upload_wave(store, progress, transport, &wave, &confirmed, directory)?;
        confirmed.extend(wave);
    }
    Ok(uploaded)
}

fn upload_wave(
    store: &Store,
    progress: &mut SyncProgress,
    transport: &Transport<'_>,
    uploads: &[&str],
    available: &HashSet<&str>,
    directory: &Path,
) -> Result<usize> {
    let pending = uploads.len();
    let workers = TRANSFER_CONCURRENCY.min(pending);
    let (sender, receiver) = mpsc::sync_channel(workers);
    let receiver = Mutex::new(receiver);
    let results = Mutex::new(UploadResults::default());
    let state = || results.lock().unwrap_or_else(PoisonError::into_inner);
    let mut staging = Ok(());
    let worker = || loop {
        let next = receiver.lock().expect("upload queue").recv();
        let Ok(upload) = next else { break };
        if state().failure.is_some() {
            continue;
        }
        let published = publish(transport, upload);
        state().record(published);
    };
    std::thread::scope(|scope| -> Result<()> {
        let handles: Vec<_> = (0..workers).map(|_| scope.spawn(worker)).collect();
        for (index, key) in uploads.iter().enumerate() {
            if state().failure.is_some() {
                break;
            }
            match stage_upload(store, directory, index, key, available) {
                Ok(upload) => {
                    if sender.send(upload).is_err() {
                        break;
                    }
                    let line = state().line(pending);
                    progress.detail(line);
                }
                Err(error) => {
                    staging = Err(error);
                    break;
                }
            }
        }
        drop(sender);
        while !handles.iter().all(|handle| handle.is_finished()) {
            let line = state().line(pending);
            progress.detail(line);
            std::thread::sleep(Duration::from_millis(100));
        }
        for handle in handles {
            handle.join().map_err(|_| anyhow::anyhow!("upload worker panicked"))?;
        }
        Ok(())
    })?;
    let results = results.into_inner().map_err(|_| anyhow::anyhow!("upload worker panicked"))?;
    results.confirm(store)?;
    staging?;
    if let Some(error) = results.failure {
        return Err(error);
    }
    progress.detail(results.line(pending));
    Ok(results.confirmed.len())
}
