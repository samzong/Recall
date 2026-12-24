use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use rusqlite::Connection;
use serde_json::Value;
use tracing::debug;

use crate::adapters::AdapterSyncContext;
use crate::adapters::file_scan::{self, FileScanEntry, FileScanOptions};
use crate::adapters::json_util::json_i64;
use crate::adapters::paths::file_uri_to_path;
use crate::adapters::{RawMessage, RawSession, ResumeCommand, SyncScanResult};
use crate::types::{ParentLink, ParentRelation, Role, ThreadRole};

use super::METADATA_PARSER_VERSION;

mod paths;
pub(crate) use paths::chats_dir_candidates;
use paths::existing_chats_dirs_from;

pub(super) fn resume_command(source_id: &str) -> Option<ResumeCommand> {
    find_store_db(source_id)?;
    Some(ResumeCommand::new("agent", &["--resume", source_id]))
}

pub(super) fn store_entries() -> anyhow::Result<Vec<FileScanEntry>> {
    let dirs = existing_chats_dirs_from(chats_dir_candidates()?);
    Ok(collect_store_entries_from_dirs(&dirs, &HashSet::new()))
}

pub(super) fn scan_for_sync(
    entries: Vec<FileScanEntry>,
    context: &AdapterSyncContext,
    since_ts: Option<i64>,
    covered: &HashSet<String>,
    usage_parser_version: u32,
    include_events: bool,
) -> anyhow::Result<SyncScanResult> {
    let entries = entries.into_iter().filter(|entry| !covered.contains(&entry.session_id));
    file_scan::run_file_scan_with_options_and_snapshot(
        context,
        since_ts,
        FileScanOptions {
            stream_sessions: false,
            usage_parser_version: Some(usage_parser_version),
            event_parser_version: include_events.then_some(super::EVENT_PARSER_VERSION),
            metadata_parser_version: Some(METADATA_PARSER_VERSION),
        },
        entries,
        |entry| scan_snapshot(&entry.stat_target),
        |entry, mtime_ms| parse_store_entry(&entry, mtime_ms, usage_parser_version, include_events),
    )
}

#[cfg(test)]
fn scan_timestamp_ms(store_db: &Path) -> Option<i64> {
    scan_snapshot(store_db).map(|snapshot| snapshot.effective_mtime_ms())
}

fn scan_snapshot(
    store_db: &Path,
) -> Option<file_scan::FileScanSnapshot<[Option<file_scan::FileMetadataSnapshot>; 3]>> {
    let mut wal = store_db.as_os_str().to_os_string();
    wal.push("-wal");
    let files = [
        file_scan::file_metadata_snapshot(store_db),
        file_scan::file_metadata_snapshot(Path::new(&wal)),
        file_scan::file_metadata_snapshot(&store_db.parent()?.join("meta.json")),
    ];
    files[0].as_ref()?;
    let mtime = files
        .iter()
        .flatten()
        .filter_map(super::super::file_scan::FileMetadataSnapshot::mtime_ms)
        .max()?;
    let updated = read_sidecar_meta(store_db).and_then(|value| json_i64(value.get("updatedAtMs")));
    Some(file_scan::FileScanSnapshot::new(updated.map_or(mtime, |value| value.max(mtime)), files))
}

fn collect_store_entries_from_dirs(
    chats_dirs: &[PathBuf],
    covered: &HashSet<String>,
) -> Vec<FileScanEntry> {
    let mut seen = covered.clone();
    let mut entries = Vec::new();
    for chats_dir in chats_dirs {
        for entry in collect_store_entries(chats_dir, &seen) {
            if seen.insert(entry.session_id.clone()) {
                entries.push(entry);
            }
        }
    }
    entries
}

fn collect_store_entries(chats_dir: &Path, covered: &HashSet<String>) -> Vec<FileScanEntry> {
    let mut entries = Vec::new();
    let workspaces = match fs::read_dir(chats_dir) {
        Ok(read) => read,
        Err(err) => {
            crate::adapters::scan_cache::incomplete_read();
            debug!("cannot read {}: {err}", chats_dir.display());
            return entries;
        }
    };
    for workspace in workspaces
        .filter_map(|w| w.inspect_err(|_| crate::adapters::scan_cache::incomplete_read()).ok())
    {
        let workspace_path = workspace.path();
        if !workspace_path.is_dir() {
            continue;
        }
        let sessions = match fs::read_dir(&workspace_path) {
            Ok(read) => read,
            Err(err) => {
                crate::adapters::scan_cache::incomplete_read();
                debug!("cannot read {}: {err}", workspace_path.display());
                continue;
            }
        };
        for session in sessions
            .filter_map(|s| s.inspect_err(|_| crate::adapters::scan_cache::incomplete_read()).ok())
        {
            let session_path = session.path();
            if !session_path.is_dir() {
                continue;
            }
            let Some(session_id) = session_path.file_name().and_then(|name| name.to_str()) else {
                continue;
            };
            if uuid::Uuid::try_parse(session_id).is_err() {
                continue;
            }
            if covered.contains(session_id) {
                continue;
            }
            let store_db = session_path.join("store.db");
            if !store_db.is_file() {
                continue;
            }
            entries.push(FileScanEntry {
                session_id: session_id.to_string(),
                stat_target: store_db,
                directory: None,
            });
        }
    }
    entries
}

pub(super) fn find_store_db(source_id: &str) -> Option<PathBuf> {
    let dirs = existing_chats_dirs_from(chats_dir_candidates().ok()?);
    find_store_db_in(&dirs, source_id)
}

fn find_store_db_in(chats_dirs: &[PathBuf], source_id: &str) -> Option<PathBuf> {
    if uuid::Uuid::try_parse(source_id).is_err() {
        return None;
    }
    for chats_dir in chats_dirs {
        let Ok(workspaces) = fs::read_dir(chats_dir) else {
            continue;
        };
        for workspace in workspaces.flatten() {
            let store_db = workspace.path().join(source_id).join("store.db");
            if store_db.is_file() {
                return Some(store_db);
            }
        }
    }
    None
}

fn parse_store_entry(
    entry: &FileScanEntry,
    mtime_ms: i64,
    usage_parser_version: u32,
    include_events: bool,
) -> anyhow::Result<Option<RawSession>> {
    parse_store_db(
        &entry.stat_target,
        &entry.session_id,
        mtime_ms,
        usage_parser_version,
        include_events,
    )
}

fn parse_store_db(
    path: &Path,
    session_id: &str,
    mtime_ms: i64,
    usage_parser_version: u32,
    include_events: bool,
) -> anyhow::Result<Option<RawSession>> {
    let conn = match crate::adapters::open_readonly_sqlite(path) {
        Ok(conn) => conn,
        Err(err) => {
            crate::adapters::scan_cache::incomplete_read();
            debug!("cannot open Cursor CLI store {}: {err}", path.display());
            return Ok(None);
        }
    };

    let conn = conn.unchecked_transaction()?;
    let Some(store_meta) = read_store_meta(&conn) else {
        return Ok(None);
    };
    let Some(root_id) = store_meta.get("latestRootBlobId").and_then(Value::as_str) else {
        return Ok(None);
    };
    let Some(root) = read_blob(&conn, root_id) else {
        return Ok(None);
    };
    if root.is_empty() {
        return Ok(None);
    }

    let root_fields = decode_protobuf_fields(&root);
    let directory = first_len_field(&root_fields, 9).and_then(|uri| directory_from_file_uri(&uri));
    let mut messages = Vec::new();
    let mut events = Vec::new();
    let mut prior_message_seq = None;
    let source_path = path.display().to_string();
    for blob_id in message_blob_ids(&root_fields) {
        let Some(blob) = read_blob(&conn, &blob_id) else {
            continue;
        };
        let Ok(value) = serde_json::from_slice::<Value>(&blob) else { continue };
        let message = parse_message_blob(&value);
        let current_message_seq = message.as_ref().and_then(|_| u32::try_from(messages.len()).ok());
        if include_events && let Some(items) = value.get("content").and_then(Value::as_array) {
            super::collect_transcript_content_events(
                items,
                &source_path,
                &blob_id,
                prior_message_seq,
                current_message_seq,
                &mut events,
            );
        }
        if let Some(message) = message {
            messages.push(message);
            prior_message_seq = current_message_seq;
        }
    }
    if messages.is_empty() && events.is_empty() {
        return Ok(None);
    }

    let sidecar = read_sidecar_meta(path);
    let started_at = json_i64(store_meta.get("createdAt"))
        .or_else(|| sidecar.as_ref().and_then(|value| json_i64(value.get("createdAtMs"))))
        .or_else(|| first_varint_field(&root_fields, 26))
        .unwrap_or(mtime_ms);
    let entrypoint = first_len_field(&root_fields, 22).filter(|value| !value.is_empty());

    let mut session = RawSession::search_only(
        session_id.to_string(),
        directory,
        started_at,
        Some(mtime_ms),
        entrypoint,
        messages,
    )
    .with_usage(Vec::new(), usage_parser_version);
    if include_events {
        session = session.with_events(events, super::EVENT_PARSER_VERSION);
    }
    session.source_file_path = path.to_str().map(str::to_string);
    session.custom_title = sidecar
        .as_ref()
        .and_then(|value| value.get("title"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|title| !title.is_empty())
        .map(str::to_string);
    apply_topology(&mut session, &store_meta, sidecar.as_ref(), session_id);
    session.metadata_parser_version = Some(METADATA_PARSER_VERSION);
    session.refresh_session_on_metadata_backfill = true;
    Ok(Some(session))
}

fn apply_topology(
    session: &mut RawSession,
    store_meta: &Value,
    sidecar: Option<&Value>,
    session_id: &str,
) {
    let subagent_info = store_meta.get("subagentInfo").filter(|info| !info.is_null());
    let sidecar_is_subagent =
        sidecar.and_then(|value| value.get("isSubagent")).and_then(Value::as_bool).unwrap_or(false);
    if subagent_info.is_none() && !sidecar_is_subagent {
        session.thread_role = Some(ThreadRole::Primary);
        return;
    }
    session.thread_role = Some(ThreadRole::Subagent);
    session.parent_links = subagent_info
        .and_then(|info| info.get("parentAgentId"))
        .and_then(Value::as_str)
        .filter(|parent| !parent.is_empty() && *parent != session_id)
        .map_or_default(|parent| vec![ParentLink::new(ParentRelation::Spawn, "cursor", parent)]);
}

fn read_store_meta(conn: &Connection) -> Option<Value> {
    let raw: String = conn
        .query_row("SELECT value FROM meta LIMIT 1", [], |row| row.get(0))
        .inspect_err(crate::adapters::scan_cache::check_query)
        .ok()?;
    if let Some(bytes) = decode_hex(&raw)
        && let Ok(value) = serde_json::from_slice::<Value>(&bytes)
    {
        return Some(value);
    }
    serde_json::from_str(&raw).ok()
}

fn read_sidecar_meta(store_db: &Path) -> Option<Value> {
    let path = store_db.parent()?.join("meta.json");
    let raw = fs::read_to_string(path).inspect_err(crate::adapters::scan_cache::check_io).ok()?;
    serde_json::from_str(&raw).inspect_err(|_| crate::adapters::scan_cache::incomplete_read()).ok()
}

fn read_blob(conn: &Connection, id: &str) -> Option<Vec<u8>> {
    conn.query_row("SELECT data FROM blobs WHERE id = ?1", [id], |row| row.get(0))
        .inspect_err(crate::adapters::scan_cache::check_query)
        .ok()
}

fn parse_message_blob(value: &Value) -> Option<RawMessage> {
    let role = match value.get("role").and_then(Value::as_str) {
        Some("user") => Role::User,
        Some("assistant") => Role::Assistant,
        _ => return None,
    };
    let content = render_message_content(value.get("content"), matches!(role, Role::User))?;
    Some(RawMessage::new(role, content, None))
}

fn render_message_content(content: Option<&Value>, is_user: bool) -> Option<String> {
    let rendered = match content? {
        Value::String(text) => extract_visible_text(text, is_user).unwrap_or_default(),
        Value::Array(items) => {
            let mut parts = Vec::new();
            for item in items {
                if item.get("type").and_then(Value::as_str) == Some("text")
                    && let Some(text) = item.get("text").and_then(Value::as_str)
                    && let Some(visible) = extract_visible_text(text, is_user)
                {
                    parts.push(visible);
                }
            }
            parts.join("\n")
        }
        _ => String::new(),
    };
    let trimmed = rendered.trim();
    if trimmed.is_empty() { None } else { Some(trimmed.to_string()) }
}

fn extract_visible_text(text: &str, is_user: bool) -> Option<String> {
    if is_user {
        if let Some(query) = extract_tagged_block(text, "user_query") {
            let trimmed = query.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
        let trimmed = text.trim();
        if trimmed.starts_with("<user_info>")
            || trimmed.starts_with("<system_reminder>")
            || trimmed.starts_with("<agent_skill")
            || trimmed.starts_with("<available_skills>")
            || trimmed.starts_with("<manually_attached")
            || trimmed.starts_with("<cursor_commands>")
        {
            return None;
        }
        let stripped = super::strip_user_query_envelope(trimmed).trim();
        if stripped.is_empty() { None } else { Some(stripped.to_string()) }
    } else {
        let trimmed = text.trim();
        if trimmed.is_empty() { None } else { Some(trimmed.to_string()) }
    }
}

fn extract_tagged_block<'a>(text: &'a str, tag: &str) -> Option<&'a str> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = text.find(&open)? + open.len();
    let end = text[start..].find(&close)? + start;
    Some(&text[start..end])
}

fn directory_from_file_uri(uri: &str) -> Option<String> {
    file_uri_to_path(uri).filter(|path| !path.is_empty())
}

struct ProtoField<'a> {
    number: u64,
    varint: Option<u64>,
    bytes: Option<&'a [u8]>,
}

fn decode_protobuf_fields(data: &[u8]) -> Vec<ProtoField<'_>> {
    let mut fields = Vec::new();
    let mut offset = 0;
    while offset < data.len() {
        let Some((key, next)) = read_varint(data, offset) else {
            break;
        };
        offset = next;
        let field_number = key >> 3;
        match key & 7 {
            0 => {
                let Some((value, next)) = read_varint(data, offset) else {
                    break;
                };
                offset = next;
                fields.push(ProtoField { number: field_number, varint: Some(value), bytes: None });
            }
            1 => {
                if offset + 8 > data.len() {
                    break;
                }
                offset += 8;
            }
            2 => {
                let Some((len, next)) = read_varint(data, offset) else {
                    break;
                };
                offset = next;
                let Some(end) = usize::try_from(len).ok().and_then(|n| offset.checked_add(n))
                else {
                    break;
                };
                if end > data.len() {
                    break;
                }
                fields.push(ProtoField {
                    number: field_number,
                    varint: None,
                    bytes: Some(&data[offset..end]),
                });
                offset = end;
            }
            5 => {
                if offset + 4 > data.len() {
                    break;
                }
                offset += 4;
            }
            _ => break,
        }
    }
    fields
}

fn read_varint(data: &[u8], mut offset: usize) -> Option<(u64, usize)> {
    let mut value = 0u64;
    let mut shift = 0;
    while offset < data.len() {
        let byte = data[offset];
        offset += 1;
        if shift == 63 && byte > 1 {
            return None;
        }
        value |= u64::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            return Some((value, offset));
        }
        shift += 7;
        if shift > 63 {
            return None;
        }
    }
    None
}

fn message_blob_ids(fields: &[ProtoField<'_>]) -> Vec<String> {
    fields
        .iter()
        .filter(|field| field.number == 1)
        .filter_map(|field| field.bytes)
        .filter(|bytes| bytes.len() == 32)
        .map(to_hex)
        .collect()
}

fn first_len_field(fields: &[ProtoField<'_>], number: u64) -> Option<String> {
    fields.iter().find(|field| field.number == number).and_then(|field| {
        field
            .bytes
            .and_then(|bytes| String::from_utf8(bytes.to_vec()).ok())
            .filter(|s| !s.is_empty())
    })
}

fn first_varint_field(fields: &[ProtoField<'_>], number: u64) -> Option<i64> {
    fields
        .iter()
        .find(|field| field.number == number)
        .and_then(|field| field.varint)
        .and_then(|value| i64::try_from(value).ok())
}

fn decode_hex(input: &str) -> Option<Vec<u8>> {
    if input.is_empty() || !input.len().is_multiple_of(2) {
        return None;
    }
    let mut out = Vec::with_capacity(input.len() / 2);
    let bytes = input.as_bytes();
    for pair in bytes.as_chunks::<2>().0 {
        out.push((hex_nibble(pair[0])? << 4) | hex_nibble(pair[1])?);
    }
    Some(out)
}

fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn to_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}

#[cfg(test)]
mod tests;
