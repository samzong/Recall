use std::collections::{HashMap, HashSet};

use anyhow::{Context, Result};
use rusqlite::OptionalExtension;

#[cfg(test)]
use super::store::ParserStateMeta;
use super::store::Store;

pub(crate) mod payload;
use crate::types::{
    CommandEvidenceStatus, EvidenceVisibility, RawSessionEvent, SessionEventRecord,
};

impl Store {
    #[cfg(test)]
    pub(crate) fn event_state_meta_map(
        &self,
        source: &str,
    ) -> Result<HashMap<String, ParserStateMeta>> {
        self.parser_state_map(
            "SELECT source_id, parser_version, source_updated_at
             FROM event_session_state
             WHERE source = ?1 AND session_id IN (SELECT session_id FROM native_bindings)",
            source,
        )
    }

    #[cfg(test)]
    pub(crate) fn persist_session_events_for_existing_session(
        &self,
        source: &str,
        source_id: &str,
        session_events: &[RawSessionEvent],
        event_parser_version: u32,
        source_updated_at: Option<i64>,
    ) -> Result<bool> {
        self.persist_session_events_for_existing_session_with_metadata_invalidation(
            source,
            source_id,
            session_events,
            event_parser_version,
            source_updated_at,
            false,
        )
    }

    pub(crate) fn persist_session_events_for_existing_session_with_metadata_invalidation(
        &self,
        source: &str,
        source_id: &str,
        session_events: &[RawSessionEvent],
        event_parser_version: u32,
        source_updated_at: Option<i64>,
        invalidate_metadata: bool,
    ) -> Result<bool> {
        let session_id = self
            .conn
            .query_row(
                "SELECT session_id FROM native_bindings WHERE source = ?1 AND source_id = ?2",
                rusqlite::params![source, source_id],
                |row| row.get::<_, String>(0),
            )
            .optional()?;

        let Some(session_id) = session_id else {
            return Ok(false);
        };

        let tx = self.conn.unchecked_transaction()?;
        let changed = replace_session_events(
            &tx,
            &session_id,
            source,
            source_id,
            session_events,
            Some(event_parser_version),
            source_updated_at,
        )?;
        super::skill_audit_store::flush_dirty_skill_tx(&tx)?;
        if invalidate_metadata {
            super::session_store::invalidate_metadata_parser_state_tx(&tx, &session_id)?;
        } else if changed {
            tx.execute("UPDATE sessions SET metadata_parser_version = metadata_parser_version WHERE id = ?1", [&session_id])?;
        }
        tx.commit()?;
        Ok(true)
    }

    pub(crate) fn list_session_events_for_session(
        &self,
        session_id: &str,
    ) -> Result<Vec<SessionEventRecord>> {
        let _snapshot =
            self.conn.is_autocommit().then(|| self.conn.unchecked_transaction()).transpose()?;
        let has_payload_state: bool = self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('session_events') WHERE name='payload_state')", [], |row| row.get(0),
        )?;
        let has_files: bool = self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'event_files')",
            [], |row| row.get(0),
        )?;
        let files_sql = if has_files {
            "(SELECT json_group_array(json(evidence_json)) FROM
                (SELECT evidence_json FROM event_files
                 WHERE event_id = session_events.id ORDER BY position))"
        } else {
            "'[]'"
        };
        let has_command_status: bool = self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('session_events')
                           WHERE name = 'command_evidence_status')",
            [],
            |row| row.get(0),
        )?;
        let command_status_sql =
            if has_command_status { "command_evidence_status" } else { "NULL" };
        let mut stmt = self.conn.prepare(&format!(
            "SELECT event_seq, timestamp, kind, actor, name, status, target,
                    message_seq, summary, source_path, source_event_id, tool_call_id,
                    is_meta, visibility, attrs_json, parser_version,
                    {files_sql}, {command_status_sql}, id
             FROM session_events
             WHERE session_id = ?1
             ORDER BY event_seq ASC",
        ))?;
        let rows = stmt.query_map(rusqlite::params![session_id], |row| {
            let (attrs_json, summary) = if has_payload_state {
                payload::read(&self.conn, row.get(18)?)?
            } else {
                (row.get(14)?, row.get(8)?)
            };
            Ok(SessionEventRecord {
                command_evidence_status: row
                    .get::<_, Option<String>>(17)?
                    .as_deref()
                    .and_then(CommandEvidenceStatus::parse),
                files: serde_json::from_str(&row.get::<_, String>(16)?).map_err(|error| {
                    rusqlite::Error::FromSqlConversionFailure(
                        16,
                        rusqlite::types::Type::Text,
                        Box::new(error),
                    )
                })?,
                event_seq: row.get(0)?,
                timestamp: row.get(1)?,
                kind: row.get(2)?,
                actor: row.get(3)?,
                name: row.get(4)?,
                status: row.get(5)?,
                target: row.get(6)?,
                message_seq: row.get(7)?,
                summary,
                source_path: row.get(9)?,
                source_event_id: row.get(10)?,
                tool_call_id: row.get(11)?,
                is_meta: row.get(12)?,
                visibility: row
                    .get::<_, Option<String>>(13)?
                    .as_deref()
                    .and_then(EvidenceVisibility::parse),
                attrs_json,
                parser_version: row.get(15)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }
}

pub(crate) fn replace_session_events(
    tx: &rusqlite::Transaction<'_>,
    session_id: &str,
    source: &str,
    source_id: &str,
    session_events: &[RawSessionEvent],
    event_parser_version: Option<u32>,
    source_updated_at: Option<i64>,
) -> Result<bool> {
    write_session_events(
        tx,
        session_id,
        (source, source_id),
        session_events,
        event_parser_version,
        source_updated_at,
        None,
    )
}

pub(super) fn write_session_events(
    tx: &rusqlite::Transaction<'_>,
    session_id: &str,
    (source, source_id): (&str, &str),
    session_events: &[RawSessionEvent],
    event_parser_version: Option<u32>,
    source_updated_at: Option<i64>,
    rollout: Option<&crate::adapters::codex::RolloutUpdate>,
) -> Result<bool> {
    let previous = rollout.and_then(|delta| delta.previous.as_ref());
    let offset = previous.map_or(0, |(count, _)| *count);
    let total = offset.checked_add(session_events.len()).context("session event count overflow")?;
    let prefix = if let Some((count, blob)) = previous {
        anyhow::ensure!(source=="codex" && session_events.iter().enumerate().all(|(i,e)|e.event_seq as usize==offset+i)
            && tx.query_row("SELECT EXISTS(SELECT 1 FROM event_prefixes WHERE session_id=?1 AND event_count=?2 AND rollout=?3)
                 AND NOT EXISTS(SELECT 1 FROM skill_dirty_sessions WHERE session_id=?1)",
                rusqlite::params![session_id,count,blob],|r|r.get::<_,bool>(0))?,
            "Codex session changed during incremental sync. Retry sync.");
        Some(EventPrefix { matched: Some(0), digest: Vec::new() })
    } else {
        event_prefix(tx, session_id, source, source_id, session_events)?
    };
    let start = prefix.as_ref().and_then(|p| p.matched);
    let (unchanged, changed) = match start {
        Some(count) => (HashSet::new(), count < session_events.len()),
        _ => diff_session_events(tx, session_id, source, source_id, session_events)?,
    };
    let start = start.unwrap_or_default();

    let created_at = jiff::Timestamp::now().as_millisecond();
    let mut stmt = tx.prepare(
        "INSERT INTO session_events (
            session_id, source, source_id, event_seq, timestamp,
            kind, actor, name, status, target, message_seq, summary,
            source_path, source_event_id, tool_call_id, is_meta, visibility,
            attrs_json, parser_version, created_at, command_evidence_status, payload_state
         )
         VALUES (
            ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11,
            ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, 1
         )",
    )?;
    let mut file_stmt = tx.prepare(
        "INSERT INTO event_files(event_id, position, path, evidence_json) VALUES (?1, ?2, ?3, ?4)",
    )?;
    let mut encoder = payload::Encoder::default();
    for event in &session_events[start..] {
        if unchanged.contains(&event.event_seq) {
            continue;
        }
        stmt.execute(rusqlite::params![
            session_id,
            source,
            source_id,
            event.event_seq,
            event.timestamp,
            event.kind,
            event.actor,
            event.name,
            event.status,
            event.target,
            event.message_seq,
            Option::<String>::None,
            event.source_path,
            event.source_event_id,
            event.tool_call_id,
            event.is_meta,
            event.visibility.map(EvidenceVisibility::as_str),
            Option::<String>::None,
            event.parser_version,
            created_at,
            event.command_evidence_status.map(CommandEvidenceStatus::as_str),
        ])?;
        let event_id = tx.last_insert_rowid();
        payload::insert(
            tx,
            event_id,
            &encoder.encode(event.attrs_json.as_deref(), event.summary.as_deref())?,
        )?;
        for (position, file) in event.files.iter().enumerate() {
            anyhow::ensure!(!file.path.trim().is_empty(), "file evidence requires a path");
            file_stmt.execute(rusqlite::params![
                event_id,
                i64::try_from(position)?,
                file.path,
                serde_json::to_string(file)?,
            ])?;
        }
    }

    let next = rollout.and_then(|delta| delta.next.as_ref());
    if let Some(EventPrefix { digest, .. }) = prefix
        && (changed || next.is_some())
    {
        tx.execute(
            "INSERT INTO event_prefixes(session_id,event_count,digest,rollout) VALUES (?1,?2,?3,?4)
             ON CONFLICT(session_id) DO UPDATE SET event_count=excluded.event_count,
             digest=excluded.digest, rollout=excluded.rollout",
            rusqlite::params![session_id, total, digest, next],
        )?;
    }
    if let Some(parser_version) = event_parser_version {
        tx.execute(
            "INSERT INTO event_session_state (
                session_id, source, source_id, parser_version,
                source_updated_at, event_count, synced_at
             )
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(session_id) DO UPDATE SET
                source = excluded.source, source_id = excluded.source_id,
                parser_version = excluded.parser_version,
                source_updated_at = excluded.source_updated_at,
                event_count = excluded.event_count,
                synced_at = excluded.synced_at
             WHERE event_session_state.source IS NOT excluded.source
                OR event_session_state.source_id IS NOT excluded.source_id
                OR event_session_state.parser_version IS NOT excluded.parser_version
                OR event_session_state.source_updated_at IS NOT excluded.source_updated_at
                OR event_session_state.event_count IS NOT excluded.event_count",
            rusqlite::params![
                session_id,
                source,
                source_id,
                parser_version,
                source_updated_at,
                u32::try_from(total)?,
                jiff::Timestamp::now().as_millisecond(),
            ],
        )?;
    }

    if changed {
        super::skill_audit_store::write_session_skill_usage_from_raw_tx(
            tx,
            session_id,
            source,
            session_events,
            previous.is_some(),
        )?;
    }

    Ok(changed)
}

struct EventPrefix {
    matched: Option<usize>,
    digest: Vec<u8>,
}

fn event_prefix(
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
    let saved: Option<(usize, Vec<u8>)> = tx.query_row(
        "SELECT event_count,digest FROM event_prefixes WHERE session_id=?1 AND event_count BETWEEN 1 AND ?2",
        rusqlite::params![session_id,events.len()], |r| Ok((r.get(0)?, r.get(1)?)),
    ).optional()?;
    let mut hash = Sha256::new();
    let mut row = serde_json::to_vec(&(session_id, source, source_id))?;
    hash.update(&row);
    let mut matched = None;
    for (i, event) in events.iter().enumerate() {
        row.clear();
        serde_json::to_writer(&mut row, event)?;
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

fn diff_session_events(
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
                command_evidence_status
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

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct EventReference {
    pub(crate) version: u8,
    pub(crate) index_id: String,
    pub(crate) event_id: i64,
}

pub(crate) fn event_reference(
    tx: &rusqlite::Transaction<'_>,
    event_id: i64,
) -> Result<EventReference> {
    let index_id = tx.query_row(
        "SELECT h.index_id FROM file_history_state h JOIN session_events e ON e.id = ?1 WHERE h.id = 1",
        [event_id],
        |row| row.get(0),
    )?;
    Ok(EventReference { version: 1, index_id, event_id })
}

pub(super) fn update_source_timestamp_tx(
    tx: &rusqlite::Transaction<'_>,
    session_id: &str,
    source_updated_at: Option<i64>,
) -> Result<()> {
    tx.execute(
        "UPDATE event_session_state SET source_updated_at = ?2 WHERE session_id = ?1",
        rusqlite::params![session_id, source_updated_at],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod cursor_tests;
