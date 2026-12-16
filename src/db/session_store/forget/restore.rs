use std::collections::HashSet;

use anyhow::{Result, bail};
use rusqlite::{OptionalExtension, Transaction, TransactionBehavior, params};

use super::super::write::persist_session_with_usage_and_events_tx;
use super::unforget::unforget_tx;
use super::{RestoreIdentity, UnforgetOutcome};
use crate::db::store::{SessionTopologyWrite, Store};
use crate::db::{event_store, skill_audit_store, usage_store};
use crate::types::{ExcludedCodexUsage, Message, RawSessionEvent, RawUsageEvent, Session};

impl Store {
    pub(crate) fn read_restore_identity(
        &self,
        source: &str,
        source_id: &str,
        sync_id: Option<&str>,
        exported_id: Option<&str>,
    ) -> Result<Option<RestoreIdentity>> {
        if let Some(target_sync) = sync_id {
            return self.read_restore_identity_by_sync_id(source, source_id, target_sync);
        }

        let native_row: Option<(Option<String>, Option<String>, i64)> = self
            .conn
            .query_row(
                "SELECT original_session_id, primary_sync_id, team_retracted
                 FROM ignored_native_sessions
                 WHERE source = ?1 AND source_id = ?2",
                params![source, source_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        let matched_native = native_row.is_some();
        let native_orig = native_row.as_ref().and_then(|row| row.0.clone());
        let mut original_session_id = native_orig.clone();
        let mut primary_sync_id = native_row.as_ref().and_then(|row| row.1.clone());
        let mut team_retracted = native_row.as_ref().is_some_and(|row| row.2 != 0);
        let mut sync_ids = Vec::new();
        let mut seen = HashSet::new();

        let lookup_orig = original_session_id.clone().or_else(|| exported_id.map(str::to_string));
        if let Some(orig) = lookup_orig.as_deref() {
            let mut stmt = self.conn.prepare(
                "SELECT sync_id, source, source_id, team_retracted
                 FROM ignored_sync_ids
                 WHERE original_session_id = ?1
                 ORDER BY sync_id ASC",
            )?;
            let rows = stmt.query_map([orig], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, Option<String>>(2)?,
                    row.get::<_, i64>(3)?,
                ))
            })?;
            for row in rows {
                let (sid, rec_source, rec_source_id, retracted) = row?;
                if rec_source.as_deref().is_some_and(|s| s != source)
                    || rec_source_id.as_deref().is_some_and(|sid| sid != source_id)
                {
                    continue;
                }
                if original_session_id.is_none() {
                    original_session_id = Some(orig.to_string());
                }
                team_retracted |= retracted != 0;
                if seen.insert(sid.clone()) {
                    sync_ids.push(sid);
                }
            }
        }

        if matched_native && native_orig.is_none() {
            let mut stmt = self.conn.prepare(
                "SELECT sync_id, team_retracted
                 FROM ignored_sync_ids
                 WHERE source = ?1 AND source_id = ?2 AND original_session_id IS NULL
                 ORDER BY sync_id ASC",
            )?;
            let rows = stmt.query_map(params![source, source_id], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
            })?;
            for row in rows {
                let (sid, retracted) = row?;
                team_retracted |= retracted != 0;
                if seen.insert(sid.clone()) {
                    sync_ids.push(sid);
                }
            }
        } else if !matched_native && sync_ids.is_empty() && exported_id.is_none() {
            let mut stmt = self.conn.prepare(
                "SELECT sync_id, original_session_id, team_retracted
                 FROM ignored_sync_ids
                 WHERE source = ?1 AND source_id = ?2
                 ORDER BY sync_id ASC",
            )?;
            let rows: Vec<(String, Option<String>, i64)> = stmt
                .query_map(params![source, source_id], |row| {
                    Ok((row.get(0)?, row.get(1)?, row.get(2)?))
                })?
                .collect::<rusqlite::Result<_>>()?;
            let distinct_origs: HashSet<&str> =
                rows.iter().filter_map(|(_, orig, _)| orig.as_deref()).collect();
            if distinct_origs.len() > 1 {
                bail!(
                    "multiple forgotten remote sessions exist for {source} {source_id}; pass --sync-id"
                );
            }
            for (sid, orig, retracted) in rows {
                if original_session_id.is_none() {
                    original_session_id = orig;
                }
                team_retracted |= retracted != 0;
                if seen.insert(sid.clone()) {
                    sync_ids.push(sid);
                }
            }
        }

        if primary_sync_id.is_none() {
            primary_sync_id = sync_ids.first().cloned();
        }
        sync_ids.sort();

        if !matched_native && sync_ids.is_empty() {
            return Ok(None);
        }
        Ok(Some(RestoreIdentity {
            original_session_id,
            primary_sync_id,
            sync_ids,
            team_retracted,
            matched_native,
        }))
    }

    fn read_restore_identity_by_sync_id(
        &self,
        source: &str,
        source_id: &str,
        target_sync: &str,
    ) -> Result<Option<RestoreIdentity>> {
        struct IgnoredSyncRow {
            original_session_id: Option<String>,
            source: Option<String>,
            source_id: Option<String>,
            team_retracted: bool,
        }
        let sync_row = self
            .conn
            .query_row(
                "SELECT original_session_id, source, source_id, team_retracted
                 FROM ignored_sync_ids
                 WHERE sync_id = ?1",
                [target_sync],
                |row| {
                    Ok(IgnoredSyncRow {
                        original_session_id: row.get(0)?,
                        source: row.get(1)?,
                        source_id: row.get(2)?,
                        team_retracted: row.get::<_, i64>(3)? != 0,
                    })
                },
            )
            .optional()?;
        if let Some(ref row) = sync_row
            && (row.source.as_deref().is_some_and(|s| s != source)
                || row.source_id.as_deref().is_some_and(|sid| sid != source_id))
        {
            bail!(
                "--sync-id {target_sync} belongs to a different session ({}/{}) than restore file ({source}/{source_id})",
                row.source.as_deref().unwrap_or("-"),
                row.source_id.as_deref().unwrap_or("-")
            );
        }
        if let Some((rev_source, rev_source_id)) = self
            .conn
            .query_row(
                "SELECT source, source_id
                 FROM sync_revisions
                 WHERE sync_id = ?1 AND source IS NOT NULL AND source_id IS NOT NULL
                 LIMIT 1",
                [target_sync],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
            )
            .optional()?
            && (rev_source != source || rev_source_id != source_id)
        {
            bail!(
                "--sync-id {target_sync} belongs to a different remote session ({rev_source}/{rev_source_id}) than restore file ({source}/{source_id})"
            );
        }

        let mut original_session_id =
            sync_row.as_ref().and_then(|row| row.original_session_id.clone());
        let mut primary_sync_id = sync_row.as_ref().map(|_| target_sync.to_string());
        let mut team_retracted = sync_row.as_ref().is_some_and(|row| row.team_retracted);
        let mut sync_ids = Vec::new();
        let mut seen = HashSet::new();
        if sync_row.is_some() && seen.insert(target_sync.to_string()) {
            sync_ids.push(target_sync.to_string());
        }

        let native_row: Option<(Option<String>, Option<String>, i64)> = self
            .conn
            .query_row(
                "SELECT original_session_id, primary_sync_id, team_retracted
                 FROM ignored_native_sessions
                 WHERE source = ?1 AND source_id = ?2
                   AND (primary_sync_id = ?3 OR (?4 IS NOT NULL AND original_session_id = ?4))",
                params![source, source_id, target_sync, original_session_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        let matched_native = native_row.is_some();
        if let Some((native_orig, native_primary, native_retracted)) = native_row {
            if original_session_id.is_none() {
                original_session_id = native_orig;
            }
            if primary_sync_id.is_none() {
                primary_sync_id = native_primary;
            }
            team_retracted |= native_retracted != 0;
        }

        if let Some(orig) = original_session_id.as_deref() {
            let mut stmt = self.conn.prepare(
                "SELECT sync_id, team_retracted
                 FROM ignored_sync_ids
                 WHERE original_session_id = ?1
                 ORDER BY sync_id ASC",
            )?;
            let rows = stmt
                .query_map([orig], |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)))?;
            for row in rows {
                let (sid, retracted) = row?;
                team_retracted |= retracted != 0;
                if seen.insert(sid.clone()) {
                    sync_ids.push(sid);
                }
            }
        }

        if primary_sync_id.is_none() {
            primary_sync_id = sync_ids.first().cloned();
        }
        sync_ids.sort();

        if !matched_native && sync_ids.is_empty() {
            return Ok(None);
        }
        Ok(Some(RestoreIdentity {
            original_session_id,
            primary_sync_id,
            sync_ids,
            team_retracted,
            matched_native,
        }))
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn restore_controlled_session(
        &self,
        session: &Session,
        messages: &[Message],
        usage_events: &[RawUsageEvent],
        excluded_codex_usage: &[ExcludedCodexUsage],
        usage_parser_version: Option<u32>,
        session_events: &[RawSessionEvent],
        event_parser_version: Option<u32>,
        topology: &SessionTopologyWrite<'_>,
        source_updated_at: Option<i64>,
        team_retracted: bool,
        primary_sync_id: Option<&str>,
        sync_ids: &[String],
        unforget_sync_id: Option<&str>,
        unforget_native: bool,
        bind_confirmed_native: bool,
    ) -> Result<UnforgetOutcome> {
        let tx = Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        for table in ["messages", "event_session_state", "session_parent_links"] {
            tx.execute(&format!("DELETE FROM {table} WHERE session_id = ?1"), [&session.id])?;
        }
        if usage_parser_version.is_some() || !usage_events.is_empty() {
            for table in ["usage_events", "usage_session_state"] {
                tx.execute(&format!("DELETE FROM {table} WHERE session_id = ?1"), [&session.id])?;
            }
        }
        persist_session_with_usage_and_events_tx(
            &tx,
            session,
            messages,
            usage_events,
            usage_parser_version,
            session_events,
            event_parser_version,
            topology,
        )?;
        if usage_parser_version.is_some() {
            usage_store::update_source_timestamp_tx(&tx, &session.id, source_updated_at)?;
        }
        if event_parser_version.is_some() {
            event_store::update_source_timestamp_tx(&tx, &session.id, source_updated_at)?;
        }
        if bind_confirmed_native {
            tx.execute(
                "INSERT INTO native_bindings(source, source_id, session_id, confirmed)
                 VALUES (?1, ?2, ?3, 1)
                 ON CONFLICT(source, source_id) DO UPDATE SET
                     confirmed = 1
                 WHERE native_bindings.session_id = excluded.session_id",
                params![session.source, session.source_id, session.id],
            )?;
            let bound: String = tx.query_row(
                "SELECT session_id FROM native_bindings WHERE source = ?1 AND source_id = ?2",
                params![session.source, session.source_id],
                |row| row.get(0),
            )?;
            anyhow::ensure!(
                bound == session.id,
                "native session is already bound to another local UUID"
            );
        } else {
            let existing_binding: Option<String> = tx
                .query_row(
                    "SELECT session_id FROM native_bindings WHERE source = ?1 AND source_id = ?2",
                    params![session.source, session.source_id],
                    |row| row.get(0),
                )
                .optional()?;
            let native_still_ignored = !unforget_native
                && tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM ignored_native_sessions WHERE source = ?1 AND source_id = ?2)",
                    params![session.source, session.source_id],
                    |row| row.get::<_, bool>(0),
                )?;
            if existing_binding.is_none() && !native_still_ignored {
                tx.execute(
                    "INSERT INTO native_bindings(source, source_id, session_id, confirmed)
                     VALUES (?1, ?2, ?3, 0)",
                    params![session.source, session.source_id, session.id],
                )?;
            }
        }
        if team_retracted {
            tx.execute("UPDATE sessions SET team_retracted = 1 WHERE id = ?1", [&session.id])?;
        }

        let mut candidate_sync_ids: Vec<String> = sync_ids.to_vec();
        if let Some(primary) = primary_sync_id
            && !candidate_sync_ids.iter().any(|sid| sid == primary)
        {
            candidate_sync_ids.push(primary.to_string());
        }
        let mut available_sync_ids = Vec::new();
        for sid in &candidate_sync_ids {
            let taken: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM sync_aliases WHERE sync_id = ?1 AND session_id != ?2)
                     OR EXISTS(SELECT 1 FROM session_sync WHERE sync_id = ?1 AND session_id != ?2)",
                params![sid, session.id],
                |row| row.get(0),
            )?;
            if !taken {
                available_sync_ids.push(sid.clone());
            }
        }
        let chosen_primary = primary_sync_id
            .filter(|primary| available_sync_ids.iter().any(|sid| sid == primary))
            .map(str::to_string)
            .or_else(|| available_sync_ids.first().cloned());
        if let Some(primary) = chosen_primary {
            tx.execute(
                "INSERT OR IGNORE INTO session_sync(session_id, sync_id) VALUES (?1, ?2)",
                params![session.id, primary],
            )?;
            for sid in &available_sync_ids {
                tx.execute(
                    "INSERT OR IGNORE INTO sync_aliases(sync_id, session_id) VALUES (?1, ?2)",
                    params![sid, session.id],
                )?;
            }
            tx.execute(
                "INSERT OR IGNORE INTO sync_pending_snapshots(session_id) VALUES (?1)",
                [&session.id],
            )?;
        }
        usage_store::replace_codex_excluded_usage_tx(
            &tx,
            &session.source,
            &session.source_id,
            usage_events,
            excluded_codex_usage,
            usage_parser_version,
        )?;
        let mut outcome = unforget_tx(
            &tx,
            if unforget_native { Some(session.source.as_str()) } else { None },
            if unforget_native { Some(session.source_id.as_str()) } else { None },
            unforget_sync_id,
        )?;
        let mut seen_removed: HashSet<String> = outcome.removed_sync_ids.iter().cloned().collect();
        for sid in sync_ids {
            if available_sync_ids.iter().any(|avail| avail == sid) {
                let deleted =
                    tx.execute("DELETE FROM ignored_sync_ids WHERE sync_id = ?1", [sid])?;
                if deleted > 0 && seen_removed.insert(sid.clone()) {
                    outcome.removed_sync_ids.push(sid.clone());
                }
            }
        }
        outcome.removed_sync_ids.sort();
        tx.execute("DELETE FROM sync_state WHERE key = 'remote_full_scan'", [])?;
        usage_store::flush_dirty_usage_tx(&tx)?;
        skill_audit_store::flush_dirty_skill_tx(&tx)?;
        tx.commit()?;
        Ok(outcome)
    }
}
