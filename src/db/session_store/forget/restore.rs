use anyhow::{Result, bail};
use rusqlite::{OptionalExtension, Transaction, TransactionBehavior, params};

use super::super::{SessionWrite, write::bind_native_tx};
use super::{RestoreIdentity, UnforgetOutcome};
use crate::db::store::Store;
use crate::db::{skill_audit_store, usage_store};

#[derive(Clone, Copy)]
pub(super) enum Selection<'a> {
    Direct,
    Archive(Option<&'a str>),
}

impl Store {
    pub(crate) fn read_restore_identity(
        &self,
        source: &str,
        source_id: &str,
        sync_id: Option<&str>,
        exported_id: Option<&str>,
    ) -> Result<Option<RestoreIdentity>> {
        self.resolve_forgotten(source, source_id, sync_id, Selection::Archive(exported_id))
    }

    pub(super) fn resolve_forgotten(
        &self,
        source: &str,
        source_id: &str,
        sync_id: Option<&str>,
        selection: Selection<'_>,
    ) -> Result<Option<RestoreIdentity>> {
        let archive = matches!(selection, Selection::Archive(_));
        let mut id = RestoreIdentity::default();
        if let Some(target) = sync_id {
            self.read_restore_target(&mut id, source, source_id, target, archive)?;
        }
        let native = self
            .conn
            .query_row(
                "SELECT original_session_id, primary_sync_id, team_retracted
                 FROM ignored_native_sessions
                 WHERE source = ?1 AND source_id = ?2
                   AND (?3 IS NULL OR original_session_id = ?4 OR
                        (primary_sync_id = ?3 AND (original_session_id IS NULL OR ?4 IS NULL)))",
                params![source, source_id, sync_id, id.original_session_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get::<_, bool>(2)?)),
            )
            .optional()?;
        if let Some((original, primary, retracted)) = native {
            id.matched_native = true;
            id.original_session_id = id.original_session_id.or(original);
            id.primary_sync_id = id.primary_sync_id.or(primary);
            id.team_retracted |= retracted;
        }
        let fallback = match selection {
            Selection::Archive(exported) if sync_id.is_none() => exported,
            _ => None,
        };
        let original = id.original_session_id.as_deref().or(fallback);
        let by_source = sync_id.is_none()
            && id.original_session_id.is_none()
            && (id.matched_native || (archive && fallback.is_none()));
        if original.is_some() || by_source {
            let mut stmt = self.conn.prepare(
                "SELECT sync_id, original_session_id, team_retracted FROM ignored_sync_ids i
                 WHERE ((original_session_id = ?1 AND (source IS NULL OR source = ?2)
                         AND (source_id IS NULL OR source_id = ?3))
                     OR (?4 AND source = ?2 AND source_id = ?3 AND (NOT ?5 OR original_session_id IS NULL)))
                   AND NOT EXISTS(SELECT 1 FROM sync_revisions r WHERE r.sync_id = i.sync_id
                       AND (r.source != ?2 OR r.source_id != ?3))
                 ORDER BY original_session_id = ?1 DESC, sync_id",
            )?;
            let rows =
                stmt.query(params![original, source, source_id, by_source, id.matched_native])?;
            id.collect_aliases(rows, source, source_id)?;
        }
        if !id.matched_native && id.sync_ids.is_empty() {
            return Ok(None);
        }
        if let Some(primary) = &id.primary_sync_id
            && !id.sync_ids.contains(primary)
            && self.conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM ignored_sync_ids WHERE sync_id = ?1
                    AND (source != ?2 OR source_id != ?3 OR original_session_id != ?4))
                 OR EXISTS(SELECT 1 FROM sync_revisions WHERE sync_id = ?1
                    AND (source != ?2 OR source_id != ?3))",
                params![primary, source, source_id, id.original_session_id],
                |row| row.get::<_, bool>(0),
            )?
        {
            id.primary_sync_id = None;
        }
        if id.primary_sync_id.is_none() {
            id.primary_sync_id = id.sync_ids.first().cloned();
        }
        id.sync_ids.sort();
        id.sync_ids.dedup();
        Ok(Some(id))
    }

    fn read_restore_target(
        &self,
        id: &mut RestoreIdentity,
        source: &str,
        source_id: &str,
        target_sync: &str,
        archive: bool,
    ) -> Result<()> {
        let context = || {
            if archive {
                format!(" than restore file ({source}/{source_id})")
            } else {
                String::new()
            }
        };
        let target = self
            .conn
            .query_row(
                "SELECT original_session_id, source, source_id, team_retracted
                 FROM ignored_sync_ids WHERE sync_id = ?1",
                [target_sync],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get::<_, Option<String>>(1)?,
                        row.get::<_, Option<String>>(2)?,
                        row.get::<_, bool>(3)?,
                    ))
                },
            )
            .optional()?;
        if let Some((original, owner, native, retracted)) = target {
            if owner.as_deref().is_some_and(|s| s != source)
                || native.as_deref().is_some_and(|s| s != source_id)
            {
                bail!(
                    "--sync-id {target_sync} belongs to a different session ({}/{}){}",
                    owner.as_deref().unwrap_or("-"),
                    native.as_deref().unwrap_or("-"),
                    context()
                );
            }
            id.original_session_id = original;
            id.primary_sync_id = Some(target_sync.to_string());
            id.sync_ids.push(target_sync.to_string());
            id.team_retracted = retracted;
        }
        if let Some((rev_source, rev_source_id)) = self
            .conn
            .query_row(
                "SELECT COALESCE(source, '-'), COALESCE(source_id, '-')
                 FROM sync_revisions
                 WHERE sync_id = ?1
                   AND (source != ?2 OR source_id != ?3) LIMIT 1",
                params![target_sync, source, source_id],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
            )
            .optional()?
        {
            bail!(
                "--sync-id {target_sync} belongs to a different remote session ({rev_source}/{rev_source_id}){}",
                context()
            );
        }

        Ok(())
    }

    pub(crate) fn restore_controlled_session(
        &self,
        data: &SessionWrite,
        identity: &RestoreIdentity,
        unforget_sync_id: Option<&str>,
    ) -> Result<UnforgetOutcome> {
        let session = &data.session;
        let unforget_native = unforget_sync_id.is_none() || identity.matched_native;
        let tx = Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        data.replace_contents(&tx)?;
        if !session.is_import {
            bind_native_tx(&tx, session)?;
        } else {
            tx.execute(
                "INSERT INTO native_bindings(source, source_id, session_id, confirmed)
                 SELECT ?1, ?2, ?3, 0 WHERE (?4 OR NOT EXISTS(
                    SELECT 1 FROM ignored_native_sessions WHERE source = ?1 AND source_id = ?2))
                   AND NOT EXISTS(SELECT 1 FROM native_bindings WHERE source = ?1 AND source_id = ?2)",
                params![session.source,session.source_id,session.id,unforget_native],
            )?;
        }
        if identity.team_retracted {
            tx.execute("UPDATE sessions SET team_retracted = 1 WHERE id = ?1", [&session.id])?;
        }

        let available = identity.bind_aliases(&tx, &session.id)?;
        data.replace_exclusions(&tx)?;
        let outcome = identity.unforget_tx(
            &tx,
            &session.source,
            &session.source_id,
            if unforget_sync_id.is_some() || identity.matched_native {
                None
            } else {
                Some(&available)
            },
        )?;
        tx.execute("DELETE FROM sync_state WHERE key = 'remote_full_scan'", [])?;
        usage_store::flush_dirty_usage_tx(&tx)?;
        skill_audit_store::flush_dirty_skill_tx(&tx)?;
        tx.commit()?;
        Ok(outcome)
    }
}

impl RestoreIdentity {
    fn collect_aliases(
        &mut self,
        mut rows: rusqlite::Rows<'_>,
        source: &str,
        source_id: &str,
    ) -> Result<()> {
        while let Some(row) = rows.next()? {
            if let Some(original) = row.get::<_, Option<String>>(1)? {
                if self.original_session_id.as_ref().is_some_and(|id| id != &original) {
                    bail!(
                        "multiple forgotten remote sessions exist for {source} {source_id}; pass --sync-id"
                    );
                }
                self.original_session_id = Some(original);
            }
            self.sync_ids.push(row.get(0)?);
            self.team_retracted |= row.get::<_, bool>(2)?;
        }
        Ok(())
    }

    fn bind_aliases(&self, tx: &Transaction<'_>, session_id: &str) -> Result<Vec<&str>> {
        let extra = self.primary_sync_id.as_ref().filter(|sid| !self.sync_ids.contains(sid));
        let mut available_sync_ids = Vec::new();
        for sid in self.sync_ids.iter().chain(extra) {
            let taken: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM sync_aliases WHERE sync_id = ?1 AND session_id != ?2)
                     OR EXISTS(SELECT 1 FROM session_sync WHERE sync_id = ?1 AND session_id != ?2)",
                params![sid, session_id],
                |row| row.get(0),
            )?;
            if !taken {
                available_sync_ids.push(sid.as_str());
            }
        }
        let chosen_primary = self
            .primary_sync_id
            .as_deref()
            .filter(|sid| available_sync_ids.contains(sid))
            .or_else(|| available_sync_ids.first().copied());
        if let Some(primary) = chosen_primary {
            tx.execute(
                "INSERT OR IGNORE INTO session_sync(session_id, sync_id) VALUES (?1, ?2)",
                params![session_id, primary],
            )?;
            for sid in &available_sync_ids {
                tx.execute(
                    "INSERT OR IGNORE INTO sync_aliases(sync_id, session_id) VALUES (?1, ?2)",
                    params![sid, session_id],
                )?;
            }
            tx.execute(
                "INSERT OR IGNORE INTO sync_pending_snapshots(session_id) VALUES (?1)",
                [&session_id],
            )?;
        }
        Ok(available_sync_ids)
    }
}
