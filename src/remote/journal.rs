use std::collections::{HashMap, HashSet};
use std::path::Path;

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};

use super::{list_pages, object};
use crate::db::remote_store::journal::{
    JOURNAL_ENTRIES, JOURNAL_LIMIT, JournalChunk, JournalEntry, JournalObject,
};
use crate::db::remote_store::{OBJECT_LIMIT, digest, valid_digest};
use crate::db::store::Store;
use crate::extension::transport::{ErrorCode, Operation, RemoteError, Reply};

type Transport<'a> = &'a (dyn Fn(&Operation) -> Result<Reply> + Sync);

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Writer {
    version: u32,
    writer_epoch: String,
    initial_seq: u64,
}

fn writer_id(value: &str) -> bool {
    uuid::Uuid::parse_str(value).is_ok_and(|id| id.to_string() == value)
}

fn is_error(error: &anyhow::Error, code: &ErrorCode) -> bool {
    error.downcast_ref::<RemoteError>().is_some_and(|error| &error.code == code)
}

fn get(
    transport: Transport<'_>,
    key: &str,
    max_bytes: usize,
    dir: &Path,
) -> Result<Option<Vec<u8>>> {
    let path = dir.join(format!("journal-get-{}", uuid::Uuid::new_v4()));
    let result = transport(&Operation::Get {
        key: key.to_string(),
        output_path: path.clone(),
        max_bytes: max_bytes as u64,
    });
    match result {
        Err(error) => {
            if path.exists() {
                std::fs::remove_file(&path)?;
            }
            if is_error(&error, &ErrorCode::ObjectMissing) { Ok(None) } else { Err(error) }
        }
        result => {
            let Reply::Downloaded(size) = result? else {
                anyhow::bail!("invalid journal get reply");
            };
            ensure!(size <= max_bytes as u64, "remote journal download exceeds limit");
            let body = std::fs::read(&path)?;
            std::fs::remove_file(path)?;
            ensure!(body.len() as u64 == size, "remote journal download length mismatch");
            Ok(Some(body))
        }
    }
}

fn put(transport: Transport<'_>, key: String, body: &[u8], dir: &Path) -> Result<()> {
    let path = dir.join("journal-put");
    std::fs::write(&path, body)?;
    let reply = transport(&Operation::Put {
        key,
        input_path: path.clone(),
        size: body.len() as u64,
        sha256: digest(body),
    })?;
    ensure!(reply == Reply::Published, "invalid journal put reply");
    std::fs::remove_file(path)?;
    Ok(())
}

pub(super) fn publish(
    store: &Store,
    epoch: &str,
    observed_writers: &HashSet<String>,
    transport: Transport<'_>,
    dir: &Path,
) -> Result<()> {
    let mut rotations = 0;
    let mut registered_this_sync = observed_writers.clone();
    while let Some(pending) = store.freeze_journal(epoch)? {
        let needs_registration =
            !(pending.writer_registered && registered_this_sync.contains(&pending.writer));
        let chunk_key = format!("v1-index/journal/{}/{:020}.json", pending.writer, pending.seq);
        let result = if needs_registration {
            let writer = serde_json::to_vec(&Writer {
                version: 1,
                writer_epoch: pending.writer.clone(),
                initial_seq: 1,
            })?;
            put(transport, format!("v1-index/writers/{}.json", pending.writer), &writer, dir)
                .and_then(|()| put(transport, chunk_key, &pending.body, dir))
        } else {
            put(transport, chunk_key, &pending.body, dir)
        };
        match result {
            Err(error) if is_error(&error, &ErrorCode::Conflict) && rotations < 3 => {
                store.rotate_journal_writer(epoch)?;
                rotations += 1;
            }
            result => {
                result?;
                registered_this_sync.insert(pending.writer.clone());
                store.confirm_journal(epoch, &pending)?;
            }
        }
    }
    Ok(())
}

pub(super) fn discover(
    store: &Store,
    epoch: &str,
    transport: Transport<'_>,
    dir: &Path,
    downloaded: &mut usize,
) -> Result<HashSet<String>> {
    let (sender, pages) = std::sync::mpsc::channel();
    list_pages(transport, "v1-index/writers/", &sender)?;
    drop(sender);
    let mut observed_writers = HashSet::new();
    for page in pages {
        for object in page? {
            let id = object
                .key
                .strip_prefix("v1-index/writers/")
                .and_then(|s| s.strip_suffix(".json"))
                .context("invalid writer registration key")?;
            ensure!(writer_id(id) && object.size <= 4096, "invalid writer registration");
            observed_writers.insert(id.to_string());
            let (seq, _) = store.journal_cursor(epoch, id)?;
            if seq == 1 {
                let body = get(transport, &object.key, 4096, dir)?
                    .context("writer registration disappeared")?;
                let writer: Writer = serde_json::from_slice(&body)?;
                ensure!(
                    writer.version == 1 && writer.writer_epoch == id && writer.initial_seq == 1,
                    "invalid writer registration"
                );
            }
            read_writer(store, epoch, id, transport, dir, downloaded)?;
        }
    }
    Ok(observed_writers)
}

fn validate_entry(entry: &JournalEntry) -> Result<object::Name> {
    let name = object::Name::parse(&entry.key)?;
    let prefix = match entry.kind.as_str() {
        "revision" => "v1/revisions/",
        "metadata" => "v1/metadata/",
        _ => anyhow::bail!("invalid journal object kind"),
    };
    ensure!(
        valid_digest(&entry.digest) && name.canonical == format!("{prefix}{}.json", entry.digest),
        "journal digest differs from object key"
    );
    ensure!(
        entry.raw_size <= OBJECT_LIMIT as u64 && entry.wire_size <= OBJECT_LIMIT as u64,
        "journal payload exceeds limit"
    );
    let base = entry.base.as_ref().map(|hash| format!("v1/revisions/{hash}.json"));
    ensure!(
        entry.base.as_deref().is_none_or(valid_digest) && name.base() == base.as_deref(),
        "journal delta base mismatch"
    );
    Ok(name)
}

fn read_writer(
    store: &Store,
    epoch: &str,
    writer: &str,
    transport: Transport<'_>,
    dir: &Path,
    downloaded: &mut usize,
) -> Result<()> {
    let (mut seq, mut prev) = store.journal_cursor(epoch, writer)?;
    loop {
        let temporary = tempfile::tempdir_in(dir)?;
        let dir = temporary.path();
        let key = format!("v1-index/journal/{writer}/{seq:020}.json");
        let Some(body) = get(transport, &key, JOURNAL_LIMIT, dir)? else { break };
        let chunk: JournalChunk = serde_json::from_slice(&body)?;
        ensure!(
            chunk.version == 1
                && chunk.writer_epoch == writer
                && chunk.seq == seq
                && seq < i64::MAX as u64
                && chunk.prev_digest == prev,
            "invalid journal sequence or digest chain"
        );
        ensure!(
            !chunk.entries.is_empty() && chunk.entries.len() <= JOURNAL_ENTRIES,
            "invalid journal chunk size"
        );
        let mut entries = HashMap::new();
        for entry in &chunk.entries {
            let name = validate_entry(entry)?;
            ensure!(entries.insert(name.canonical, entry).is_none(), "duplicate journal object");
        }
        let mut fetched = HashMap::new();
        for entry in &chunk.entries {
            fetch_payload(store, entry, &entries, &mut fetched, transport, dir, 0)?;
        }
        let count = fetched.len();
        let hash = digest(&body);
        store.commit_journal_read(
            epoch,
            &chunk,
            &hash,
            &fetched.into_iter().collect::<Vec<_>>(),
        )?;
        *downloaded += count;
        seq += 1;
        prev = Some(hash);
    }
    Ok(())
}

fn fetch_payload(
    store: &Store,
    entry: &JournalEntry,
    entries: &HashMap<String, &JournalEntry>,
    fetched: &mut HashMap<String, JournalObject>,
    transport: Transport<'_>,
    dir: &Path,
    depth: usize,
) -> Result<()> {
    ensure!(depth <= 128, "remote delta dependency depth exceeded");
    let name = validate_entry(entry)?;
    if let Some(size) = fetched
        .get(&name.canonical)
        .map(|object| std::fs::metadata(&object.raw_path).map(|meta| meta.len()))
        .transpose()?
        .or(store.cached_remote_size(&name.canonical)?)
    {
        ensure!(size == entry.raw_size, "journal raw size mismatch");
        return Ok(());
    }
    let base = if let Some(base) = name.base() {
        if !fetched.contains_key(base) && store.cached_remote(base)?.is_none() {
            if let Some(entry) = entries.get(base) {
                fetch_payload(store, entry, entries, fetched, transport, dir, depth + 1)?;
            } else {
                fetch_base(store, base, fetched, transport, dir)?;
            }
        }
        Some(match fetched.get(base) {
            Some(object) => std::fs::read(&object.raw_path)?,
            None => store.cached_remote(base)?.context("missing journal base")?,
        })
    } else {
        None
    };
    let wire = get(transport, &entry.key, usize::try_from(entry.wire_size)?, dir)?
        .context("journal payload is missing")?;
    ensure!(wire.len() as u64 == entry.wire_size, "journal wire size mismatch");
    let raw = name.decode(&wire, base.as_deref())?;
    ensure!(
        raw.len() as u64 == entry.raw_size && digest(&raw) == entry.digest,
        "journal payload integrity mismatch"
    );
    fetched.insert(
        name.canonical,
        stage_raw(dir, &raw, (name.encoding == object::Encoding::Zstd).then_some(wire.as_slice()))?,
    );
    Ok(())
}

fn stage_raw(dir: &Path, raw: &[u8], stored: Option<&[u8]>) -> Result<JournalObject> {
    let id = uuid::Uuid::new_v4();
    let raw_path = dir.join(format!("journal-raw-{id}"));
    let stored_path = dir.join(format!("journal-stored-{id}"));
    std::fs::write(&raw_path, raw)?;
    match stored {
        Some(stored) => std::fs::write(&stored_path, stored)?,
        None => std::fs::write(
            &stored_path,
            zstd::encode_all(raw, crate::db::remote_store::ZSTD_LEVEL)?,
        )?,
    }
    Ok(JournalObject { raw_path, stored_path })
}

fn fetch_base(
    store: &Store,
    canonical: &str,
    fetched: &mut HashMap<String, JournalObject>,
    transport: Transport<'_>,
    dir: &Path,
) -> Result<()> {
    if fetched.contains_key(canonical) || store.cached_remote_size(canonical)?.is_some() {
        return Ok(());
    }
    for key in [canonical.to_string(), format!("{canonical}.zst")] {
        if let Some(wire) = get(transport, &key, OBJECT_LIMIT, dir)? {
            let name = object::Name::parse(&key)?;
            let raw = name.decode(&wire, None)?;
            ensure!(
                digest(&raw)
                    == canonical
                        .strip_prefix("v1/revisions/")
                        .and_then(|s| s.strip_suffix(".json"))
                        .context("invalid journal base key")?,
                "journal delta base hash mismatch"
            );
            fetched.insert(
                canonical.to_string(),
                stage_raw(
                    dir,
                    &raw,
                    (name.encoding == object::Encoding::Zstd).then_some(wire.as_slice()),
                )?,
            );
            return Ok(());
        }
    }
    anyhow::bail!("journal delta base is missing")
}
