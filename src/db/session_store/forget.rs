mod restore;
#[cfg(test)]
mod tests;
mod unforget;

use std::collections::HashSet;

use anyhow::{Result, bail};
use rusqlite::{OptionalExtension, Transaction, TransactionBehavior, params};
use serde::Serialize;

use super::purge::purge_session_tx;
use crate::db::store::Store;
use crate::db::{skill_audit_store, usage_store};
use unforget::unforget_tx;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ForgetTarget {
    Id(String),
    SourcePair { source: String, source_id: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct IgnoredNativeEntry {
    pub(crate) source: String,
    pub(crate) source_id: String,
    pub(crate) original_session_id: Option<String>,
    pub(crate) primary_sync_id: Option<String>,
    pub(crate) team_retracted: bool,
    pub(crate) ignored_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct IgnoredSyncEntry {
    pub(crate) sync_id: String,
    pub(crate) original_session_id: Option<String>,
    pub(crate) source: Option<String>,
    pub(crate) source_id: Option<String>,
    pub(crate) team_retracted: bool,
    pub(crate) ignored_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct ForgetOutcome {
    pub(crate) session_id: Option<String>,
    pub(crate) source: String,
    pub(crate) source_id: String,
    pub(crate) native_ignored: bool,
    pub(crate) ignored_sync_ids: Vec<String>,
    pub(crate) purged_index: bool,
    pub(crate) already_forgotten: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct UnforgetOutcome {
    pub(crate) removed_native: bool,
    pub(crate) removed_sync_ids: Vec<String>,
    pub(crate) original_session_id: Option<String>,
    pub(crate) primary_sync_id: Option<String>,
    pub(crate) team_retracted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RestoreIdentity {
    pub(crate) original_session_id: Option<String>,
    pub(crate) primary_sync_id: Option<String>,
    pub(crate) sync_ids: Vec<String>,
    pub(crate) team_retracted: bool,
}

impl Store {
    pub(crate) fn forget_sessions(&self, targets: &[ForgetTarget]) -> Result<Vec<ForgetOutcome>> {
        let tx = Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        let now_ms = chrono::Utc::now().timestamp_millis();
        let mut outcomes = Vec::with_capacity(targets.len());
        for target in targets {
            outcomes.push(forget_target_tx(&tx, target, now_ms)?);
        }
        usage_store::flush_dirty_usage_tx(&tx)?;
        skill_audit_store::flush_dirty_skill_tx(&tx)?;
        tx.commit()?;
        Ok(outcomes)
    }

    pub(crate) fn unforget_session(
        &self,
        source: Option<&str>,
        source_id: Option<&str>,
        sync_id: Option<&str>,
    ) -> Result<UnforgetOutcome> {
        let tx = Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        let outcome = unforget_tx(&tx, source, source_id, sync_id)?;
        if !outcome.removed_native && outcome.removed_sync_ids.is_empty() {
            bail!("session is not forgotten");
        }
        tx.execute("DELETE FROM sync_state WHERE key = 'remote_full_scan'", [])?;
        tx.commit()?;
        Ok(outcome)
    }

    fn has_ignored_tables(&self) -> Result<bool> {
        self.conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'ignored_native_sessions')",
                [],
                |row| row.get(0),
            )
            .map_err(Into::into)
    }

    pub(crate) fn ignored_native_source_ids(&self, source: &str) -> Result<HashSet<String>> {
        if !self.has_ignored_tables()? {
            return Ok(HashSet::new());
        }
        let mut stmt =
            self.conn.prepare("SELECT source_id FROM ignored_native_sessions WHERE source = ?1")?;
        let rows = stmt.query_map([source], |row| row.get(0))?;
        rows.collect::<rusqlite::Result<HashSet<_>>>().map_err(Into::into)
    }

    pub(crate) fn is_native_session_ignored(&self, source: &str, source_id: &str) -> Result<bool> {
        if !self.has_ignored_tables()? {
            return Ok(false);
        }
        self.conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM ignored_native_sessions WHERE source = ?1 AND source_id = ?2)",
                params![source, source_id],
                |row| row.get(0),
            )
            .map_err(Into::into)
    }

    pub(crate) fn is_sync_id_ignored(&self, sync_id: &str) -> Result<bool> {
        if !self.has_ignored_tables()? {
            return Ok(false);
        }
        self.conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM ignored_sync_ids WHERE sync_id = ?1)",
                [sync_id],
                |row| row.get(0),
            )
            .map_err(Into::into)
    }

    pub(crate) fn ignored_sync_digest(&self) -> Result<String> {
        if !self.has_ignored_tables()? {
            return Ok(String::new());
        }
        let mut stmt =
            self.conn.prepare("SELECT sync_id FROM ignored_sync_ids ORDER BY sync_id ASC")?;
        let ids: Vec<String> =
            stmt.query_map([], |row| row.get(0))?.collect::<rusqlite::Result<_>>()?;
        if ids.is_empty() {
            return Ok(String::new());
        }
        Ok(crate::db::remote_store::digest(&serde_json::to_vec(&ids)?))
    }

    pub(crate) fn list_ignored_native_sessions(
        &self,
        source: Option<&str>,
    ) -> Result<Vec<IgnoredNativeEntry>> {
        if !self.has_ignored_tables()? {
            return Ok(Vec::new());
        }
        let mut stmt = self.conn.prepare(
            "SELECT source, source_id, original_session_id, primary_sync_id, team_retracted, ignored_at
             FROM ignored_native_sessions
             WHERE (?1 IS NULL OR source = ?1)
             ORDER BY ignored_at DESC, source ASC, source_id ASC",
        )?;
        let rows = stmt.query_map([source], |row| {
            Ok(IgnoredNativeEntry {
                source: row.get(0)?,
                source_id: row.get(1)?,
                original_session_id: row.get(2)?,
                primary_sync_id: row.get(3)?,
                team_retracted: row.get::<_, i64>(4)? != 0,
                ignored_at: row.get(5)?,
            })
        })?;
        rows.collect::<rusqlite::Result<_>>().map_err(Into::into)
    }

    pub(crate) fn list_ignored_sync_ids(
        &self,
        source: Option<&str>,
    ) -> Result<Vec<IgnoredSyncEntry>> {
        if !self.has_ignored_tables()? {
            return Ok(Vec::new());
        }
        let mut stmt = self.conn.prepare(
            "SELECT sync_id, original_session_id, source, source_id, team_retracted, ignored_at
             FROM ignored_sync_ids
             WHERE (?1 IS NULL OR source = ?1)
             ORDER BY ignored_at DESC, sync_id ASC",
        )?;
        let rows = stmt.query_map([source], |row| {
            Ok(IgnoredSyncEntry {
                sync_id: row.get(0)?,
                original_session_id: row.get(1)?,
                source: row.get(2)?,
                source_id: row.get(3)?,
                team_retracted: row.get::<_, i64>(4)? != 0,
                ignored_at: row.get(5)?,
            })
        })?;
        rows.collect::<rusqlite::Result<_>>().map_err(Into::into)
    }

    pub(crate) fn purge_ignored_remote_sessions(&self) -> Result<usize> {
        let tx = Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        let session_ids: Vec<String> = tx
            .prepare(
                "SELECT DISTINCT session_id FROM session_sync WHERE sync_id IN (SELECT sync_id FROM ignored_sync_ids)
                 UNION
                 SELECT DISTINCT session_id FROM sync_aliases WHERE sync_id IN (SELECT sync_id FROM ignored_sync_ids)",
            )?
            .query_map([], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        let count = session_ids.len();
        for id in session_ids {
            purge_session_tx(&tx, &id)?;
        }
        if count > 0 {
            usage_store::flush_dirty_usage_tx(&tx)?;
            skill_audit_store::flush_dirty_skill_tx(&tx)?;
        }
        tx.commit()?;
        Ok(count)
    }

    pub(crate) fn purge_ignored_native_sessions_for_source(&self, source: &str) -> Result<u32> {
        let tx = Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        let session_ids: Vec<String> = tx
            .prepare(
                "SELECT nb.session_id
                 FROM native_bindings nb
                 JOIN ignored_native_sessions ig
                   ON ig.source = nb.source AND ig.source_id = nb.source_id
                 WHERE nb.source = ?1",
            )?
            .query_map([source], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        let count = session_ids.len() as u32;
        for id in session_ids {
            purge_session_tx(&tx, &id)?;
        }
        if count > 0 {
            usage_store::flush_dirty_usage_tx(&tx)?;
            skill_audit_store::flush_dirty_skill_tx(&tx)?;
        }
        tx.commit()?;
        Ok(count)
    }
}

fn forget_target_tx(
    tx: &Transaction<'_>,
    target: &ForgetTarget,
    now_ms: i64,
) -> Result<ForgetOutcome> {
    match target {
        ForgetTarget::Id(id) => {
            let row: Option<(String, String, i64)> = tx
                .query_row(
                    "SELECT source, source_id, team_retracted FROM sessions WHERE id = ?1",
                    [id],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .optional()?;
            let Some((source, source_id, team_retracted)) = row else {
                if let Some((source, source_id, primary_sync_id)) = tx
                    .query_row(
                        "SELECT source, source_id, primary_sync_id
                         FROM ignored_native_sessions
                         WHERE original_session_id = ?1
                         LIMIT 1",
                        [id],
                        |row| {
                            Ok((
                                row.get::<_, String>(0)?,
                                row.get::<_, String>(1)?,
                                row.get::<_, Option<String>>(2)?,
                            ))
                        },
                    )
                    .optional()?
                {
                    let mut sync_ids: Vec<String> = tx
                        .prepare(
                            "SELECT sync_id FROM ignored_sync_ids
                             WHERE original_session_id = ?1
                             ORDER BY sync_id ASC",
                        )?
                        .query_map([id], |row| row.get(0))?
                        .collect::<rusqlite::Result<_>>()?;
                    if let Some(primary) = primary_sync_id
                        && !sync_ids.contains(&primary)
                    {
                        sync_ids.push(primary);
                        sync_ids.sort();
                    }
                    return Ok(ForgetOutcome {
                        session_id: Some(id.clone()),
                        source,
                        source_id,
                        native_ignored: true,
                        ignored_sync_ids: sync_ids,
                        purged_index: false,
                        already_forgotten: true,
                    });
                }
                let existing_sync: Vec<(String, Option<String>, Option<String>)> = tx
                    .prepare(
                        "SELECT sync_id, source, source_id
                         FROM ignored_sync_ids
                         WHERE original_session_id = ?1
                         ORDER BY sync_id ASC",
                    )?
                    .query_map([id], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
                    .collect::<rusqlite::Result<_>>()?;
                if !existing_sync.is_empty() {
                    let source = existing_sync[0].1.clone().unwrap_or_default();
                    let source_id = existing_sync[0].2.clone().unwrap_or_default();
                    let sync_ids = existing_sync.into_iter().map(|(sid, _, _)| sid).collect();
                    return Ok(ForgetOutcome {
                        session_id: Some(id.clone()),
                        source,
                        source_id,
                        native_ignored: false,
                        ignored_sync_ids: sync_ids,
                        purged_index: false,
                        already_forgotten: true,
                    });
                }
                bail!("session not found: {id}");
            };
            forget_indexed_session_tx(tx, id, &source, &source_id, team_retracted != 0, now_ms)
        }
        ForgetTarget::SourcePair { source, source_id } => {
            let mut stmt = tx.prepare(
                "SELECT id, team_retracted FROM sessions WHERE source = ?1 AND source_id = ?2 LIMIT 2",
            )?;
            let rows: Vec<(String, i64)> = stmt
                .query_map(params![source, source_id], |row| Ok((row.get(0)?, row.get(1)?)))?
                .collect::<rusqlite::Result<_>>()?;
            if rows.len() > 1 {
                bail!("session source ID is ambiguous; use its local UUID");
            }
            if let Some((id, team_retracted)) = rows.into_iter().next() {
                return forget_indexed_session_tx(
                    tx,
                    &id,
                    source,
                    source_id,
                    team_retracted != 0,
                    now_ms,
                );
            }
            let already_forgotten: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM ignored_native_sessions WHERE source = ?1 AND source_id = ?2)",
                params![source, source_id],
                |row| row.get(0),
            )?;
            tx.execute(
                "INSERT INTO ignored_native_sessions(source, source_id, original_session_id, primary_sync_id, team_retracted, ignored_at)
                 VALUES (?1, ?2, NULL, NULL, 0, ?3)
                 ON CONFLICT(source, source_id) DO UPDATE SET ignored_at = excluded.ignored_at",
                params![source, source_id, now_ms],
            )?;
            tx.execute("DELETE FROM sync_state WHERE key = 'remote_full_scan'", [])?;
            Ok(ForgetOutcome {
                session_id: None,
                source: source.clone(),
                source_id: source_id.clone(),
                native_ignored: true,
                ignored_sync_ids: Vec::new(),
                purged_index: false,
                already_forgotten,
            })
        }
    }
}

fn forget_indexed_session_tx(
    tx: &Transaction<'_>,
    id: &str,
    source: &str,
    source_id: &str,
    team_retracted: bool,
    now_ms: i64,
) -> Result<ForgetOutcome> {
    let has_any_native_binding: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM native_bindings WHERE session_id = ?1)",
        [id],
        |row| row.get(0),
    )?;
    let primary_sync_id: Option<String> = tx
        .query_row("SELECT sync_id FROM session_sync WHERE session_id = ?1", [id], |row| row.get(0))
        .optional()?;
    let mut all_sync_ids: Vec<String> = tx
        .prepare(
            "SELECT sync_id FROM session_sync WHERE session_id = ?1
             UNION
             SELECT sync_id FROM sync_aliases WHERE session_id = ?1",
        )?
        .query_map([id], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    all_sync_ids.sort();
    all_sync_ids.dedup();

    let native_ignored = has_any_native_binding || all_sync_ids.is_empty();
    let retracted_int = i64::from(team_retracted);
    if native_ignored {
        tx.execute(
            "INSERT INTO ignored_native_sessions(source, source_id, original_session_id, primary_sync_id, team_retracted, ignored_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(source, source_id) DO UPDATE SET
                 original_session_id = COALESCE(excluded.original_session_id, ignored_native_sessions.original_session_id),
                 primary_sync_id = COALESCE(excluded.primary_sync_id, ignored_native_sessions.primary_sync_id),
                 team_retracted = MAX(ignored_native_sessions.team_retracted, excluded.team_retracted),
                 ignored_at = excluded.ignored_at",
            params![source, source_id, id, primary_sync_id, retracted_int, now_ms],
        )?;
    }

    let mut recorded_sync_ids = Vec::new();
    for sid in &all_sync_ids {
        let shared: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM session_sync WHERE sync_id = ?1 AND session_id != ?2)
                 OR EXISTS(SELECT 1 FROM sync_aliases WHERE sync_id = ?1 AND session_id != ?2)",
            params![sid, id],
            |row| row.get(0),
        )?;
        if shared {
            continue;
        }
        tx.execute(
            "INSERT INTO ignored_sync_ids(sync_id, original_session_id, source, source_id, team_retracted, ignored_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(sync_id) DO UPDATE SET
                 original_session_id = COALESCE(excluded.original_session_id, ignored_sync_ids.original_session_id),
                 source = COALESCE(excluded.source, ignored_sync_ids.source),
                 source_id = COALESCE(excluded.source_id, ignored_sync_ids.source_id),
                 team_retracted = MAX(ignored_sync_ids.team_retracted, excluded.team_retracted),
                 ignored_at = excluded.ignored_at",
            params![sid, id, source, source_id, retracted_int, now_ms],
        )?;
        recorded_sync_ids.push(sid.clone());
    }

    purge_session_tx(tx, id)?;
    Ok(ForgetOutcome {
        session_id: Some(id.to_string()),
        source: source.to_string(),
        source_id: source_id.to_string(),
        native_ignored,
        ignored_sync_ids: recorded_sync_ids,
        purged_index: true,
        already_forgotten: false,
    })
}
