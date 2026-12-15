use anyhow::Result;
use rusqlite::params;

use crate::db::store::Store;
use crate::db::{skill_audit_store, usage_store};

impl Store {
    pub(crate) fn purge_excluded_session_data(&self, source: &str, source_id: &str) -> Result<()> {
        let tx = rusqlite::Transaction::new_unchecked(
            &self.conn,
            rusqlite::TransactionBehavior::Immediate,
        )?;
        let ids = tx
            .prepare("SELECT session_id FROM native_bindings WHERE source = ?1 AND source_id = ?2")?
            .query_map(params![source, source_id], |row| row.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for id in ids {
            purge_session_tx(&tx, &id)?;
        }
        usage_store::flush_dirty_usage_tx(&tx)?;
        skill_audit_store::flush_dirty_skill_tx(&tx)?;
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn purge_excluded_session_id(&self, id: &str) -> Result<()> {
        let tx = rusqlite::Transaction::new_unchecked(
            &self.conn,
            rusqlite::TransactionBehavior::Immediate,
        )?;
        purge_session_tx(&tx, id)?;
        usage_store::flush_dirty_usage_tx(&tx)?;
        skill_audit_store::flush_dirty_skill_tx(&tx)?;
        tx.commit()?;
        Ok(())
    }
}

pub(super) fn purge_session_tx(tx: &rusqlite::Transaction<'_>, id: &str) -> Result<()> {
    let identities = tx
        .prepare(
            "SELECT sync_id FROM session_sync WHERE session_id = ?1
        UNION SELECT sync_id FROM sync_aliases WHERE session_id = ?1",
        )?
        .query_map([id], |row| row.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for table in ["native_bindings", "sync_aliases", "session_sync"] {
        tx.execute(&format!("DELETE FROM {table} WHERE session_id = ?1"), [id])?;
    }
    tx.execute("DELETE FROM sessions WHERE id = ?1", [id])?;
    for table in ["sync_pending_snapshots", "sync_pending_heads"] {
        tx.execute(&format!("DELETE FROM {table} WHERE session_id = ?1"), [id])?;
    }
    for identity in identities {
        let orphan_digests = tx
            .prepare(
                "SELECT digest FROM sync_revisions WHERE sync_id = ?1
                 AND NOT EXISTS (SELECT 1 FROM session_sync WHERE sync_id = ?1)
                 AND NOT EXISTS (SELECT 1 FROM sync_aliases WHERE sync_id = ?1)
                 AND digest NOT IN (SELECT current_revision FROM session_sync WHERE current_revision IS NOT NULL)",
            )?
            .query_map([&identity], |row| row.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        tx.execute("DELETE FROM sync_revisions WHERE sync_id = ?1
            AND NOT EXISTS (SELECT 1 FROM session_sync WHERE sync_id = ?1)
            AND NOT EXISTS (SELECT 1 FROM sync_aliases WHERE sync_id = ?1)
            AND digest NOT IN (SELECT current_revision FROM session_sync WHERE current_revision IS NOT NULL)", [&identity])?;
        for digest in orphan_digests {
            let key = format!("v1/revisions/{digest}.json");
            tx.execute("DELETE FROM remote_outbox WHERE canonical_key = ?1", [&key])?;
            tx.execute("DELETE FROM remote_journal_outbox WHERE canonical_key = ?1", [&key])?;
        }
    }
    tx.execute("DELETE FROM sync_state WHERE key = 'remote_full_scan'", [])?;
    Ok(())
}
