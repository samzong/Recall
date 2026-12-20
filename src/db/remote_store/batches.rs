use super::*;
use rusqlite::{Transaction, TransactionBehavior};
use serde::{Deserialize, Serialize};
use std::fmt::Write as _;

pub(super) const SESSION_BATCH: usize = 128;
pub(super) const PAYLOAD_BATCH: usize = 16 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Upgrade {
    target: String,
    cursor: String,
    scanning: bool,
}

#[derive(Clone, Copy)]
pub(super) enum Work<'a> {
    Prepare(&'a ProjectScope, &'a [String]),
    Merge,
}

pub(super) struct ReadVersion {
    data: i64,
    changes: u64,
}

impl ReadVersion {
    pub(super) fn read(store: &Store) -> Result<Self> {
        Ok(Self {
            data: store.conn.query_row("PRAGMA data_version", [], |row| row.get(0))?,
            changes: store.conn.total_changes(),
        })
    }

    pub(super) fn unchanged(&self, store: &Store) -> Result<bool> {
        let current = Self::read(store)?;
        Ok(self.data == current.data && self.changes == current.changes)
    }
}

pub(super) fn busy() -> anyhow::Error {
    rusqlite::Error::SqliteFailure(rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_BUSY), None)
        .into()
}

impl Work<'_> {
    fn state_key(self) -> &'static str {
        match self {
            Self::Prepare(..) => PREPARE_STATE,
            Self::Merge => MERGE_STATE,
        }
    }

    fn job_key(self) -> &'static str {
        match self {
            Self::Prepare(..) => "prepare_upgrade",
            Self::Merge => "merge_upgrade",
        }
    }

    pub(super) fn pending_table(self) -> &'static str {
        match self {
            Self::Prepare(..) => "sync_pending_snapshots",
            Self::Merge => "sync_pending_heads",
        }
    }

    pub(super) fn start(self, store: &Store, target: &str) -> Result<Upgrade> {
        let tx = Transaction::new_unchecked(&store.conn, TransactionBehavior::Immediate)?;
        let saved: Option<String> = tx
            .query_row("SELECT value FROM sync_state WHERE key = ?1", [self.job_key()], |r| {
                r.get(0)
            })
            .optional()?;
        let saved: Option<Upgrade> = saved.map(|value| serde_json::from_str(&value)).transpose()?;
        let upgrade = saved.filter(|saved| saved.target == target).unwrap_or(Upgrade {
            target: target.to_string(),
            cursor: String::new(),
            scanning: !store.sync_state_current(self.state_key(), target)?,
        });
        store.mark_sync_state(self.job_key(), &serde_json::to_string(&upgrade)?)?;
        tx.commit()?;
        Ok(upgrade)
    }

    pub(super) fn current(self, store: &Store, upgrade: &Upgrade) -> Result<bool> {
        store.sync_state_current(self.job_key(), &serde_json::to_string(upgrade)?)
    }

    fn selection(
        self,
        store: &Store,
        upgrade: &Upgrade,
    ) -> Result<(String, Vec<Box<dyn rusqlite::ToSql>>)> {
        let mut sql = match self {
            Self::Prepare(..) if upgrade.scanning =>
                "SELECT s.id FROM sessions s WHERE s.id > ?1".to_string(),
            Self::Prepare(..) =>
                "SELECT s.id FROM sessions s WHERE s.id > ?1 AND s.id IN (
                    SELECT session_id FROM sync_pending_snapshots
                    UNION SELECT s.id FROM sessions s LEFT JOIN session_sync y ON y.session_id = s.id
                    WHERE y.current_revision IS NULL)".to_string(),
            Self::Merge if upgrade.scanning =>
                "SELECT session_id FROM session_sync WHERE session_id > ?1".to_string(),
            Self::Merge =>
                "SELECT session_id FROM sync_pending_heads WHERE session_id > ?1
                 AND session_id IN (SELECT session_id FROM session_sync)".to_string(),
        };
        let mut values: Vec<Box<dyn rusqlite::ToSql>> =
            vec![Box::new(if upgrade.scanning { upgrade.cursor.clone() } else { String::new() })];
        if let Self::Prepare(scope, excluded_remotes) = self {
            super::super::project_store::apply_project_scope(&mut sql, &mut values, &mut 2, scope);
            if !excluded_remotes.is_empty() {
                let remotes: Vec<String> = store
                    .conn
                    .prepare(
                        "SELECT DISTINCT repo_remote FROM sessions WHERE repo_remote IS NOT NULL",
                    )?
                    .query_map([], |row| row.get::<_, String>(0))?
                    .collect::<rusqlite::Result<Vec<_>>>()?
                    .into_iter()
                    .filter(|remote| {
                        crate::config::is_remote_excluded(Some(remote), excluded_remotes)
                    })
                    .collect();
                if !remotes.is_empty() {
                    write!(
                        sql,
                        " AND (s.repo_remote IS NULL OR s.repo_remote NOT IN (SELECT value FROM json_each(?{})))",
                        values.len() + 1
                    )?;
                    values.push(Box::new(serde_json::to_string(&remotes)?));
                }
            }
        }
        Ok((sql, values))
    }

    pub(super) fn candidate_count(self, store: &Store, upgrade: &Upgrade) -> Result<usize> {
        let (sql, values) = self.selection(store, upgrade)?;
        let refs: Vec<&dyn rusqlite::ToSql> = values.iter().map(AsRef::as_ref).collect();
        Ok(store.conn.query_row(
            &format!("SELECT COUNT(*) FROM ({sql})"),
            refs.as_slice(),
            |r| r.get(0),
        )?)
    }

    pub(super) fn candidates(self, store: &Store, upgrade: &Upgrade) -> Result<Vec<String>> {
        let (mut sql, values) = self.selection(store, upgrade)?;
        sql.push_str(match self {
            Self::Prepare(..) => " ORDER BY s.id ASC",
            Self::Merge => " ORDER BY session_id ASC",
        });
        write!(sql, " LIMIT {SESSION_BATCH}")?;
        let refs: Vec<&dyn rusqlite::ToSql> = values.iter().map(AsRef::as_ref).collect();
        Ok(store
            .conn
            .prepare(&sql)?
            .query_map(refs.as_slice(), |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub(super) fn advance(self, store: &Store, upgrade: &mut Upgrade, last: &str) -> Result<()> {
        if upgrade.scanning {
            upgrade.cursor = last.to_string();
        }
        store.mark_sync_state(self.job_key(), &serde_json::to_string(upgrade)?)
    }

    pub(super) fn finish_scan(self, store: &Store, upgrade: &mut Upgrade) -> Result<bool> {
        let tx = Transaction::new_unchecked(&store.conn, TransactionBehavior::Immediate)?;
        if !self.current(store, upgrade)? {
            return Err(busy());
        }
        if !self.candidates(store, upgrade)?.is_empty() {
            return Ok(false);
        }
        if upgrade.scanning {
            upgrade.scanning = false;
            upgrade.cursor.clear();
            store.mark_sync_state(self.job_key(), &serde_json::to_string(upgrade)?)?;
            tx.commit()?;
            return Ok(false);
        }
        let owners = match self {
            Self::Prepare(..) => "SELECT id FROM sessions",
            Self::Merge => "SELECT session_id FROM session_sync",
        };
        tx.execute(
            &format!("DELETE FROM {} WHERE session_id NOT IN ({owners})", self.pending_table()),
            [],
        )?;
        store.mark_sync_state(self.state_key(), &upgrade.target)?;
        tx.execute("DELETE FROM sync_state WHERE key = ?1", [self.job_key()])?;
        if let Self::Merge = self {
            crate::db::usage_store::flush_dirty_usage_tx(&tx)?;
            crate::db::skill_audit_store::flush_dirty_skill_tx(&tx)?;
        }
        tx.commit()?;
        Ok(true)
    }
}
