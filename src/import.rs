use std::collections::HashSet;
use std::io::{BufRead, BufReader, Cursor, ErrorKind, Read};

use anyhow::{Result, anyhow, bail};
use serde::Deserialize;

use crate::db::store::{SessionTopologyWrite, Store};
use crate::types::{
    Message, ParentLink, RawSessionEvent, RawUsageEvent, Role, Session, TokenSource,
};

mod atif;

const RECORD_TYPE: &str = "session";
const ARCHIVE_MAGIC_PEEK_BYTES: usize = 512;
const ZSTD_MAGIC: [u8; 4] = [0x28, 0xB5, 0x2F, 0xFD];
const GZIP_MAGIC: [u8; 2] = [0x1F, 0x8B];
const ARCHIVE_EXTENSIONS: &[&str] =
    &[".atif.tar.zst", ".tar.zst", ".zst", ".tar.gz", ".tgz", ".tar"];

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct ImportSummary {
    pub(crate) total: usize,
    pub(crate) imported: usize,
    pub(crate) skipped: usize,
}

pub(crate) fn run_cli(file: &str, dry_run: bool) -> Result<()> {
    if file != "-" {
        reject_archive_path(file)?;
    }
    let _lock = crate::utils::acquire_sync_lock()?;
    let store = if dry_run {
        let path = Store::default_db_path()?;
        if path.try_exists()? { Store::open_read_only_at(&path)? } else { Store::open_in_memory()? }
    } else {
        Store::open()?
    };
    let summary = if file == "-" {
        let stdin = std::io::stdin();
        import_jsonl(&store, dry_run, stdin.lock())?
    } else {
        let f = std::fs::File::open(file).map_err(|e| anyhow!("cannot open {file}: {e}"))?;
        import_jsonl(&store, dry_run, BufReader::new(f))?
    };
    if !dry_run {
        store.run_pending_maintenance_locked()?;
    }

    let suffix = if dry_run { " (dry-run, nothing written)" } else { "" };
    println!(
        "total {} | imported {} | skipped {}{suffix}",
        summary.total, summary.imported, summary.skipped
    );
    Ok(())
}

pub(crate) fn reject_archive_path(path: &str) -> Result<()> {
    let lower = path.trim().to_ascii_lowercase();
    if ARCHIVE_EXTENSIONS.iter().any(|ext| lower.ends_with(ext)) {
        bail!(
            "archive bundle '{path}' is not supported by recall import. Extract the archive and pass a consolidated trajectories .atif.jsonl file."
        );
    }
    Ok(())
}

fn read_magic_prefix<R: Read>(reader: &mut R) -> Result<Vec<u8>> {
    let mut buf = Vec::with_capacity(ARCHIVE_MAGIC_PEEK_BYTES);
    let mut chunk = [0_u8; ARCHIVE_MAGIC_PEEK_BYTES];
    while buf.len() < ARCHIVE_MAGIC_PEEK_BYTES {
        let want = ARCHIVE_MAGIC_PEEK_BYTES - buf.len();
        match reader.read(&mut chunk[..want]) {
            Ok(0) => break,
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
            Err(err) if err.kind() == ErrorKind::Interrupted => continue,
            Err(err) => return Err(anyhow!("line 1: read failed: {err}")),
        }
    }
    Ok(buf)
}

fn reject_archive_magic(prefix: &[u8]) -> Result<()> {
    if prefix.len() >= ZSTD_MAGIC.len() && prefix[..ZSTD_MAGIC.len()] == ZSTD_MAGIC {
        bail!(
            "Zstandard archive bundles (.atif.tar.zst or .zst) are not supported by recall import. Extract the archive and pass a consolidated trajectories .atif.jsonl file."
        );
    }
    if prefix.len() >= GZIP_MAGIC.len() && prefix[..GZIP_MAGIC.len()] == GZIP_MAGIC {
        bail!(
            "Gzip archive bundles (.tar.gz or .tgz) are not supported by recall import. Extract the archive and pass a consolidated trajectories .atif.jsonl file."
        );
    }
    if prefix.len() >= 265
        && &prefix[257..262] == b"ustar"
        && (prefix[262] == 0 || &prefix[262..265] == b"  \0")
        && prefix[..257].contains(&0)
    {
        bail!(
            "Tar archive bundles (.tar) are not supported by recall import. Extract the archive and pass a consolidated trajectories .atif.jsonl file."
        );
    }
    Ok(())
}

#[derive(Deserialize)]
struct ImportEnvelope {
    schema_version: u32,
    record_type: String,
}

#[derive(Deserialize)]
struct ImportRecord {
    schema_version: u32,
    record_type: String,
    session: ImportSession,
    #[serde(default)]
    messages: Vec<ImportMessage>,
    #[serde(default)]
    usage_events: Vec<ImportUsageEvent>,
    #[serde(default)]
    events: Vec<RawSessionEvent>,
}

#[derive(Deserialize)]
struct ImportSession {
    #[serde(default)]
    id: Option<String>,
    source: String,
    source_id: String,
    title: String,
    #[serde(default)]
    directory: Option<String>,
    #[serde(default)]
    repo_remote: Option<String>,
    #[serde(default)]
    repo_slug: Option<String>,
    #[serde(default)]
    repo_name: Option<String>,
    started_at: i64,
    #[serde(default)]
    message_count: u32,
    #[serde(default)]
    updated_at: Option<i64>,
    #[serde(default)]
    entrypoint: Option<String>,
    #[serde(default)]
    custom_title: Option<String>,
    #[serde(default)]
    summary: Option<String>,
    #[serde(default)]
    duration_minutes: Option<u32>,
    #[serde(default)]
    source_file_path: Option<String>,
    #[serde(default)]
    topology: ImportTopology,
    #[serde(default)]
    git_branch: Option<String>,
    #[serde(default)]
    head_commit: Option<String>,
    #[serde(default)]
    local_only: bool,
}

#[derive(Deserialize, Default)]
struct ImportTopology {
    #[serde(default)]
    thread_role: Option<String>,
    #[serde(default)]
    parents: Vec<ImportParentLink>,
}

#[derive(Deserialize)]
struct ImportParentLink {
    relation: String,
    source: String,
    source_id: String,
}

#[derive(Deserialize)]
struct ImportMessage {
    seq: u32,
    role: String,
    #[serde(default)]
    timestamp: Option<i64>,
    content: String,
}

#[derive(Deserialize)]
struct ImportUsageEvent {
    event_key: String,
    event_seq: u32,
    #[serde(default)]
    message_seq: Option<u32>,
    timestamp: i64,
    model: String,
    provider: String,
    #[serde(default)]
    effort: Option<String>,
    input_tokens: i64,
    output_tokens: i64,
    cache_read_tokens: i64,
    cache_write_tokens: i64,
    reasoning_tokens: i64,
    token_source: String,
    #[serde(default)]
    parser_version: u32,
    #[serde(default)]
    source_path: Option<String>,
    #[serde(default)]
    raw_usage_json: Option<String>,
}

pub(crate) fn import_jsonl<R: BufRead>(
    store: &Store,
    dry_run: bool,
    mut reader: R,
) -> Result<ImportSummary> {
    let prefix = read_magic_prefix(&mut reader)?;
    reject_archive_magic(&prefix)?;
    let mut buffered = BufReader::new(Cursor::new(prefix).chain(reader));

    let mut first_line = String::new();
    let mut line_no = 0_usize;
    loop {
        first_line.clear();
        let read = buffered
            .read_line(&mut first_line)
            .map_err(|e| anyhow!("line {}: read failed: {e}", line_no + 1))?;
        if read == 0 {
            return Ok(ImportSummary::default());
        }
        line_no += 1;
        if !first_line.trim().is_empty() {
            break;
        }
    }

    let trimmed_first = first_line.trim_end_matches(['\r', '\n']);
    if atif::is_atif_meta_line(trimmed_first) {
        return atif::import_atif_jsonl(store, dry_run, line_no, trimmed_first, buffered);
    }

    let mut summary = ImportSummary::default();
    let mut seen: HashSet<(String, String)> = HashSet::new();
    import_recall_line(store, dry_run, line_no, trimmed_first, &mut seen, &mut summary)?;

    for line in buffered.lines() {
        line_no += 1;
        let line = line.map_err(|e| anyhow!("line {line_no}: read failed: {e}"))?;
        if line.trim().is_empty() {
            continue;
        }
        import_recall_line(store, dry_run, line_no, &line, &mut seen, &mut summary)?;
    }

    Ok(summary)
}

fn import_recall_line(
    store: &Store,
    dry_run: bool,
    line_no: usize,
    line: &str,
    seen: &mut HashSet<(String, String)>,
    summary: &mut ImportSummary,
) -> Result<()> {
    let envelope: ImportEnvelope =
        serde_json::from_str(line).map_err(|e| anyhow!("line {line_no}: invalid record: {e}"))?;
    if envelope.record_type != RECORD_TYPE {
        bail!("line {line_no}: unsupported record_type '{}'", envelope.record_type);
    }
    if !matches!(envelope.schema_version, 2..=7) {
        bail!("line {line_no}: unsupported schema_version {}", envelope.schema_version);
    }

    let record: ImportRecord =
        serde_json::from_str(line).map_err(|e| anyhow!("line {line_no}: invalid record: {e}"))?;
    if record.messages.is_empty() && record.session.message_count > 0 {
        bail!(
            "line {line_no}: cannot import metadata-only session record (--messages none); export with messages included"
        );
    }
    summary.total += 1;

    let key = (record.session.source.clone(), record.session.source_id.clone());
    if seen.contains(&key)
        || store.is_session_ignored_for_import(
            &record.session.source,
            &record.session.source_id,
            record.session.id.as_deref(),
        )?
        || store.session_meta(&record.session.source, &record.session.source_id)?.is_some()
    {
        summary.skipped += 1;
        return Ok(());
    }
    seen.insert(key);
    summary.imported += 1;
    let data = decode_record(record, uuid::Uuid::new_v4().to_string(), line_no)?;
    if dry_run {
        return Ok(());
    }

    persist_record(store, &data)
}

pub(crate) struct DecodedSession {
    pub(crate) session: Session,
    pub(crate) messages: Vec<Message>,
    pub(crate) usage_events: Vec<RawUsageEvent>,
    pub(crate) events: Vec<RawSessionEvent>,
    pub(crate) topology: crate::types::SessionTopology,
}

pub(crate) struct DecodedRestoreRecord {
    pub(crate) data: DecodedSession,
    pub(crate) exported_id: Option<String>,
    pub(crate) local_only: bool,
    pub(crate) git_branch: Option<String>,
    pub(crate) head_commit: Option<String>,
}

pub(crate) fn decode_restore_jsonl(path: &std::path::Path) -> Result<DecodedRestoreRecord> {
    let file = std::fs::File::open(path)
        .map_err(|e| anyhow!("cannot open restore file {}: {e}", path.display()))?;
    decode_restore_jsonl_reader(std::io::BufReader::new(file))
}

pub(crate) fn decode_restore_jsonl_reader<R: BufRead>(reader: R) -> Result<DecodedRestoreRecord> {
    let mut found: Option<(usize, ImportRecord)> = None;
    for (idx, line) in reader.lines().enumerate() {
        let line_no = idx + 1;
        let line = line.map_err(|e| anyhow!("line {line_no}: read failed: {e}"))?;
        if line.trim().is_empty() {
            continue;
        }
        let envelope: ImportEnvelope = serde_json::from_str(&line)
            .map_err(|e| anyhow!("line {line_no}: invalid record: {e}"))?;
        if envelope.record_type != RECORD_TYPE {
            bail!("line {line_no}: unsupported record_type '{}'", envelope.record_type);
        }
        if !matches!(envelope.schema_version, 2..=7) {
            bail!("line {line_no}: unsupported schema_version {}", envelope.schema_version);
        }
        let record: ImportRecord = serde_json::from_str(&line)
            .map_err(|e| anyhow!("line {line_no}: invalid record: {e}"))?;
        if record.messages.is_empty() && record.session.message_count > 0 {
            bail!(
                "line {line_no}: cannot restore metadata-only session record (--messages none); export with messages included"
            );
        }
        if found.is_some() {
            bail!("--restore-from expects a single session record");
        }
        found = Some((line_no, record));
    }
    let Some((line_no, record)) = found else {
        bail!("--restore-from file contains no session records");
    };
    let exported_id =
        record.session.id.as_deref().map(str::trim).filter(|id| !id.is_empty()).map(str::to_string);
    let local_only = record.session.local_only;
    let git_branch = record.session.git_branch.clone();
    let head_commit = record.session.head_commit.clone();
    let initial_uuid = exported_id.clone().unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    let data = decode_record(record, initial_uuid, line_no)?;
    Ok(DecodedRestoreRecord { data, exported_id, local_only, git_branch, head_commit })
}

pub(crate) fn decode_remote(
    value: serde_json::Value,
    session_uuid: String,
) -> Result<DecodedSession> {
    for field in ["messages", "usage_events", "events"] {
        anyhow::ensure!(value[field].is_array(), "remote record must include {field}");
    }
    anyhow::ensure!(
        value["session"]["message_count"].as_u64()
            == value["messages"].as_array().map(|messages| messages.len() as u64),
        "remote message count mismatch"
    );
    let record: ImportRecord = serde_json::from_value(value)?;
    anyhow::ensure!(
        record.schema_version == crate::export::RECORD_SCHEMA_VERSION
            && record.record_type == RECORD_TYPE,
        "unsupported remote session record"
    );
    let data = decode_record(record, session_uuid, 0)?;
    let sequences: HashSet<_> = data.messages.iter().map(|message| message.seq).collect();
    anyhow::ensure!(sequences.len() == data.messages.len(), "duplicate remote message sequence");
    Ok(data)
}

fn persist_record(store: &Store, data: &DecodedSession) -> Result<()> {
    store.persist_session_with_usage_and_events_with_topology(
        &data.session,
        &data.messages,
        &data.usage_events,
        None,
        &data.events,
        None,
        &SessionTopologyWrite {
            thread_role: data.topology.thread_role,
            parents: &data.topology.parents,
            parser_version: None,
        },
    )
}

fn decode_record(
    record: ImportRecord,
    session_uuid: String,
    line_no: usize,
) -> Result<DecodedSession> {
    let s = record.session;

    let session = Session {
        id: session_uuid,
        source: s.source,
        source_id: s.source_id,
        title: s.title,
        directory: s.directory,
        repo_remote: s.repo_remote,
        repo_slug: s.repo_slug,
        repo_name: s.repo_name,
        started_at: s.started_at,
        updated_at: s.updated_at,
        message_count: u32::try_from(record.messages.len())?,
        entrypoint: s.entrypoint,
        custom_title: s.custom_title,
        summary: s.summary,
        duration_minutes: s.duration_minutes,
        source_file_path: s.source_file_path,
        is_import: true,
        locations: Vec::new(),
        alternative_versions: 0,
    };

    let messages = record
        .messages
        .into_iter()
        .map(|m| {
            let role: Role = m
                .role
                .parse()
                .map_err(|()| anyhow!("line {line_no}: invalid message role '{}'", m.role))?;
            Ok(Message {
                session_id: session.id.clone(),
                role,
                content: m.content,
                timestamp: m.timestamp,
                seq: m.seq,
            })
        })
        .collect::<Result<Vec<_>>>()?;

    let usage_events = record
        .usage_events
        .into_iter()
        .map(|e| {
            let token_source: TokenSource = e.token_source.parse().map_err(|()| {
                anyhow!("line {line_no}: invalid token_source '{}'", e.token_source)
            })?;
            let event = RawUsageEvent {
                event_key: e.event_key,
                event_seq: e.event_seq,
                message_seq: e.message_seq,
                timestamp: e.timestamp,
                model: e.model,
                provider: e.provider,
                effort: e.effort.as_deref().and_then(crate::adapters::usage::normalize_effort),
                input_tokens: e.input_tokens,
                output_tokens: e.output_tokens,
                cache_read_tokens: e.cache_read_tokens,
                cache_write_tokens: e.cache_write_tokens,
                reasoning_tokens: e.reasoning_tokens,
                token_source,
                parser_version: e.parser_version,
                source_path: e.source_path,
                raw_usage_json: e.raw_usage_json,
            };
            crate::db::usage_store::validate_usage_event(&event)?;
            Ok(event)
        })
        .collect::<Result<Vec<_>>>()?;

    let thread_role = s.topology.thread_role.and_then(|role| role.parse().ok());
    let parents: Vec<ParentLink> = s
        .topology
        .parents
        .into_iter()
        .filter_map(|parent| {
            Some(ParentLink {
                relation: parent.relation.parse().ok()?,
                source: parent.source,
                source_id: parent.source_id,
            })
        })
        .collect();
    Ok(DecodedSession {
        session,
        messages,
        usage_events,
        events: record.events,
        topology: crate::types::SessionTopology { thread_role, parents },
    })
}

#[cfg(test)]
mod tests;
