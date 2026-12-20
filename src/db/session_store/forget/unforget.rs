use anyhow::{Result, bail};
use rusqlite::{OptionalExtension, Transaction, TransactionBehavior, params};

use super::{RestoreIdentity, UnforgetOutcome, restore::Selection};
use crate::db::store::Store;

impl Store {
    pub(crate) fn unforget_session(
        &self,
        source: Option<&str>,
        source_id: Option<&str>,
        sync_id: Option<&str>,
    ) -> Result<UnforgetOutcome> {
        let tx = Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        let owner: Option<(String, String)> = if source.is_none() {
            tx.query_row(
                "SELECT source, source_id FROM ignored_sync_ids
                 WHERE sync_id = ?1 AND source IS NOT NULL AND source_id IS NOT NULL",
                [sync_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?
        } else {
            None
        };
        let pair = source
            .zip(source_id)
            .or_else(|| owner.as_ref().map(|(s, id)| (s.as_str(), id.as_str())));
        let outcome = if let Some((source, source_id)) = pair {
            let identity = self
                .resolve_forgotten(source, source_id, sync_id, Selection::Direct)?
                .unwrap_or_default();
            identity.unforget_tx(&tx, source, source_id, None)?
        } else {
            let removed_sync_ids = tx
                .prepare("DELETE FROM ignored_sync_ids WHERE sync_id = ?1 RETURNING sync_id")?
                .query_map([sync_id], |row| row.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            UnforgetOutcome { removed_native: false, removed_sync_ids }
        };
        if !outcome.removed_native && outcome.removed_sync_ids.is_empty() {
            bail!("session is not forgotten");
        }
        tx.execute("DELETE FROM sync_state WHERE key = 'remote_full_scan'", [])?;
        tx.commit()?;
        Ok(outcome)
    }
}

impl RestoreIdentity {
    pub(super) fn unforget_tx(
        &self,
        tx: &Transaction<'_>,
        source: &str,
        source_id: &str,
        available: Option<&[&str]>,
    ) -> Result<UnforgetOutcome> {
        let removed_native = self.matched_native
            && tx.execute(
                "DELETE FROM ignored_native_sessions WHERE source = ?1 AND source_id = ?2",
                params![source, source_id],
            )? != 0;
        let mut removed_sync_ids = Vec::new();
        for sid in &self.sync_ids {
            if available.is_some_and(|ids| !ids.contains(&sid.as_str())) {
                continue;
            }
            if tx.execute("DELETE FROM ignored_sync_ids WHERE sync_id = ?1", [sid])? != 0 {
                removed_sync_ids.push(sid.clone());
            }
        }
        Ok(UnforgetOutcome { removed_native, removed_sync_ids })
    }
}
