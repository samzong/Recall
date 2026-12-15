use std::collections::HashSet;

use anyhow::Result;
use rusqlite::{OptionalExtension, Transaction, params};

use super::UnforgetOutcome;

pub(super) fn unforget_tx(
    tx: &Transaction<'_>,
    source: Option<&str>,
    source_id: Option<&str>,
    sync_id: Option<&str>,
) -> Result<UnforgetOutcome> {
    let mut removed_native = false;
    let mut original_session_id: Option<String> = None;
    let mut primary_sync_id: Option<String> = None;
    let mut team_retracted = false;
    let mut removed_sync_ids = Vec::new();
    let mut seen_sync = HashSet::new();

    if let (Some(source), Some(source_id)) = (source, source_id)
        && let Some((orig, primary, retracted)) = tx
            .query_row(
                "SELECT original_session_id, primary_sync_id, team_retracted
                 FROM ignored_native_sessions
                 WHERE source = ?1 AND source_id = ?2",
                params![source, source_id],
                |row| {
                    Ok((
                        row.get::<_, Option<String>>(0)?,
                        row.get::<_, Option<String>>(1)?,
                        row.get::<_, i64>(2)?,
                    ))
                },
            )
            .optional()?
    {
        original_session_id = orig;
        primary_sync_id = primary;
        team_retracted |= retracted != 0;
        tx.execute(
            "DELETE FROM ignored_native_sessions WHERE source = ?1 AND source_id = ?2",
            params![source, source_id],
        )?;
        removed_native = true;
    }

    if let Some(target_sync) = sync_id
        && let Some((orig, s, sid, retracted)) = tx
            .query_row(
                "SELECT original_session_id, source, source_id, team_retracted
                 FROM ignored_sync_ids
                 WHERE sync_id = ?1",
                [target_sync],
                |row| {
                    Ok((
                        row.get::<_, Option<String>>(0)?,
                        row.get::<_, Option<String>>(1)?,
                        row.get::<_, Option<String>>(2)?,
                        row.get::<_, i64>(3)?,
                    ))
                },
            )
            .optional()?
    {
        if original_session_id.is_none() {
            original_session_id = orig.clone();
        }
        if primary_sync_id.is_none() {
            primary_sync_id = Some(target_sync.to_string());
        }
        team_retracted |= retracted != 0;
        tx.execute("DELETE FROM ignored_sync_ids WHERE sync_id = ?1", [target_sync])?;
        if seen_sync.insert(target_sync.to_string()) {
            removed_sync_ids.push(target_sync.to_string());
        }
        if !removed_native
            && let (Some(s), Some(sid)) = (s.as_deref(), sid.as_deref())
            && let Some((native_orig, native_primary, native_retracted)) = tx
                .query_row(
                    "SELECT original_session_id, primary_sync_id, team_retracted
                     FROM ignored_native_sessions
                     WHERE source = ?1 AND source_id = ?2
                       AND (primary_sync_id = ?3 OR (?4 IS NOT NULL AND original_session_id = ?4))",
                    params![s, sid, target_sync, orig],
                    |row| {
                        Ok((
                            row.get::<_, Option<String>>(0)?,
                            row.get::<_, Option<String>>(1)?,
                            row.get::<_, i64>(2)?,
                        ))
                    },
                )
                .optional()?
        {
            if original_session_id.is_none() {
                original_session_id = native_orig;
            }
            if primary_sync_id.is_none() {
                primary_sync_id = native_primary;
            }
            team_retracted |= native_retracted != 0;
            tx.execute(
                "DELETE FROM ignored_native_sessions WHERE source = ?1 AND source_id = ?2",
                params![s, sid],
            )?;
            removed_native = true;
        }
    }

    if let Some(orig) = original_session_id.as_deref() {
        let linked: Vec<(String, i64)> = tx
            .prepare(
                "SELECT sync_id, team_retracted FROM ignored_sync_ids
                 WHERE original_session_id = ?1
                 ORDER BY sync_id ASC",
            )?
            .query_map([orig], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        for (sid, retracted) in linked {
            team_retracted |= retracted != 0;
            tx.execute("DELETE FROM ignored_sync_ids WHERE sync_id = ?1", [&sid])?;
            if seen_sync.insert(sid.clone()) {
                removed_sync_ids.push(sid);
            }
        }
    } else if removed_native && let (Some(source), Some(source_id)) = (source, source_id) {
        let linked: Vec<(String, i64)> = tx
            .prepare(
                "SELECT sync_id, team_retracted FROM ignored_sync_ids
                 WHERE source = ?1 AND source_id = ?2 AND original_session_id IS NULL
                 ORDER BY sync_id ASC",
            )?
            .query_map(params![source, source_id], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        for (sid, retracted) in linked {
            team_retracted |= retracted != 0;
            tx.execute("DELETE FROM ignored_sync_ids WHERE sync_id = ?1", [&sid])?;
            if seen_sync.insert(sid.clone()) {
                removed_sync_ids.push(sid);
            }
        }
    }

    removed_sync_ids.sort();
    Ok(UnforgetOutcome {
        removed_native,
        removed_sync_ids,
        original_session_id,
        primary_sync_id,
        team_retracted,
    })
}
