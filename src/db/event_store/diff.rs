use std::collections::{HashMap, HashSet};

use anyhow::Result;
use rusqlite::OptionalExtension;

use super::payload;
use crate::types::{CommandEvidenceStatus, EvidenceVisibility, RawSessionEvent};

pub(super) struct EventPrefix {
    pub(super) matched: Option<usize>,
    pub(super) digest: Vec<u8>,
}

pub(super) fn event_prefix(
    tx: &rusqlite::Transaction<'_>,
    session_id: &str,
    source: &str,
    source_id: &str,
    events: &[RawSessionEvent],
) -> Result<Option<EventPrefix>> {
    use sha2::{Digest, Sha256};

    if source != "codex"
        || events.is_empty()
        || events.iter().enumerate().any(|(i, e)| e.event_seq as usize != i)
    {
        return Ok(None);
    }
    let saved: Option<(usize, Vec<u8>)> = tx
        .query_row(
            "SELECT event_count,digest FROM event_prefixes WHERE session_id=?1 AND event_count BETWEEN 1 AND ?2",
            rusqlite::params![session_id, events.len()],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let mut hash = Sha256::new();
    let mut row = serde_json::to_vec(&(session_id, source, source_id))?;
    hash.update(&row);
    let mut matched = None;
    for (i, event) in events.iter().enumerate() {
        row.clear();
        serde_json::to_writer(&mut row, event)?;
        serde_json::to_writer(
            &mut row,
            &(
                event.exit_code,
                event.started_at,
                event.ended_at,
                event.error_message.as_deref(),
                event.truncated,
                event.original_bytes,
            ),
        )?;
        hash.update(&row);
        if let Some((count, digest)) = &saved
            && *count == i + 1
            && hash.clone().finalize().as_slice() == digest
        {
            matched = Some(*count);
        }
    }
    Ok(Some(EventPrefix { matched, digest: hash.finalize().to_vec() }))
}

pub(super) fn diff_session_events(
    tx: &rusqlite::Transaction<'_>,
    session_id: &str,
    source: &str,
    source_id: &str,
    events: &[RawSessionEvent],
) -> Result<(HashSet<u32>, bool)> {
    let mut incoming = HashMap::with_capacity(events.len());
    for event in events {
        anyhow::ensure!(
            incoming.insert(event.event_seq, event).is_none(),
            rusqlite::Error::SqliteFailure(
                rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_CONSTRAINT_UNIQUE),
                Some(
                    "UNIQUE constraint failed: session_events.session_id, session_events.event_seq"
                        .into()
                ),
            )
        );
    }
    let mut unchanged = HashSet::with_capacity(events.len());
    let mut removed = Vec::new();
    let mut stmt = tx.prepare(
        "SELECT id, event_seq, source, source_id, timestamp, kind, actor, name,
                status, target, message_seq, summary, source_path, source_event_id,
                tool_call_id, is_meta, visibility, attrs_json, parser_version,
                command_evidence_status, exit_code, started_at, ended_at, error_message,
                truncated, original_bytes
         FROM session_events WHERE session_id = ?1",
    )?;
    let mut files = tx.prepare(
        "SELECT position, path, evidence_json FROM event_files WHERE event_id = ?1 ORDER BY position",
    )?;
    let mut rows = stmt.query([session_id])?;
    while let Some(row) = rows.next()? {
        let id: i64 = row.get(0)?;
        let seq: u32 = row.get(1)?;
        let same = if let Some(event) = incoming.get(&seq) {
            let values = rusqlite::params![
                source,
                source_id,
                event.timestamp,
                event.kind,
                event.actor,
                event.name,
                event.status,
                event.target,
                event.message_seq,
                event.summary,
                event.source_path,
                event.source_event_id,
                event.tool_call_id,
                event.is_meta,
                event.visibility.map(EvidenceVisibility::as_str),
                event.attrs_json,
                event.parser_version,
                event.command_evidence_status.map(CommandEvidenceStatus::as_str),
                event.exit_code,
                event.started_at,
                event.ended_at,
                event.error_message,
                event.truncated,
                event.original_bytes,
            ];
            let (attrs, summary) = payload::read(tx, id)?;
            attrs == event.attrs_json
                && summary == event.summary
                && row_matches(row, values)?
                && files_match(&mut files, id, &event.files)?
        } else {
            false
        };
        if same {
            unchanged.insert(seq);
        } else {
            removed.push(id);
        }
    }
    let changed = !removed.is_empty() || unchanged.len() != events.len();
    let mut delete = tx.prepare("DELETE FROM session_events WHERE id = ?1")?;
    for id in removed {
        delete.execute([id])?;
    }
    Ok((unchanged, changed))
}

fn row_matches(row: &rusqlite::Row<'_>, values: &[&dyn rusqlite::ToSql]) -> Result<bool> {
    for (index, value) in values.iter().enumerate() {
        if matches!(index + 2, 11 | 17) {
            continue;
        }
        let value = value.to_sql()?;
        let expected = match &value {
            rusqlite::types::ToSqlOutput::Borrowed(value) => *value,
            rusqlite::types::ToSqlOutput::Owned(value) => value.into(),
            _ => return Err(rusqlite::Error::InvalidQuery.into()),
        };
        if row.get_ref(index + 2)? != expected {
            return Ok(false);
        }
    }
    Ok(true)
}

fn files_match(
    stmt: &mut rusqlite::Statement<'_>,
    event_id: i64,
    files: &[crate::types::FileEvidence],
) -> Result<bool> {
    let mut rows = stmt.query([event_id])?;
    for (position, file) in files.iter().enumerate() {
        let Some(row) = rows.next()? else { return Ok(false) };
        if row.get::<_, i64>(0)? != i64::try_from(position)?
            || row.get_ref(1)?.as_str()? != file.path
            || serde_json::from_str::<crate::types::FileEvidence>(row.get_ref(2)?.as_str()?)?
                != *file
        {
            return Ok(false);
        }
    }
    Ok(rows.next()?.is_none())
}
