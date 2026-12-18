use anyhow::Result;
use rusqlite::{OptionalExtension, params};

use super::store::Store;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct TeamMeta {
    pub(crate) git_branch: Option<String>,
    pub(crate) head_commit: Option<String>,
    pub(crate) team_retracted: bool,
    pub(crate) mutation_seq: i64,
}

#[derive(Debug, Clone, serde::Serialize)]
pub(crate) struct Retraction {
    pub(crate) operation_id: String,
    pub(crate) session_key: String,
}

#[derive(Debug, serde::Serialize)]
pub(crate) struct RetractionPage {
    index_id: String,
    reset: bool,
    records: Vec<Retraction>,
    has_more: bool,
}

fn index_id(conn: &rusqlite::Connection) -> Result<String> {
    Ok(conn.query_row("SELECT generation FROM export_index", [], |row| row.get(0))?)
}

impl Store {
    pub(crate) fn set_git_head(
        &self,
        session_id: &str,
        branch: Option<&str>,
        head_commit: Option<&str>,
    ) -> Result<()> {
        if branch.is_none() && head_commit.is_none() {
            return Ok(());
        }
        self.conn.execute(
            "UPDATE sessions
             SET git_branch = COALESCE(?2, git_branch),
                 head_commit = COALESCE(?3, head_commit)
             WHERE id = ?1
               AND ((?2 IS NOT NULL AND git_branch IS NOT ?2)
                    OR (?3 IS NOT NULL AND head_commit IS NOT ?3))",
            params![session_id, branch, head_commit],
        )?;
        Ok(())
    }

    pub(crate) fn team_meta(&self, session_id: &str) -> Result<TeamMeta> {
        Ok(self
            .conn
            .query_row(
                "SELECT git_branch, head_commit, team_retracted, mutation_seq
                 FROM sessions WHERE id = ?1",
                [session_id],
                |row| {
                    Ok(TeamMeta {
                        git_branch: row.get(0)?,
                        head_commit: row.get(1)?,
                        team_retracted: row.get::<_, i64>(2)? != 0,
                        mutation_seq: row.get(3)?,
                    })
                },
            )
            .optional()?
            .unwrap_or_default())
    }

    pub(crate) fn git_observations(
        &self,
        session_id: &str,
    ) -> Result<Vec<crate::git_observations::GitCommandObservation>> {
        let mut stmt = self.conn.prepare(
            "SELECT event_seq, target, summary FROM session_events
             WHERE session_id = ?1
               AND (target LIKE '%git %' OR summary LIKE '%git %'
                    OR target LIKE '%gh pr%' OR summary LIKE '%gh pr%')
             ORDER BY event_seq ASC",
        )?;
        let rows = stmt
            .query_map([session_id], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(crate::git_observations::extract_from_rows(rows))
    }

    pub(crate) fn mark_session_retracted(
        &self,
        session_id: &str,
    ) -> Result<Option<(String, Retraction)>> {
        let tx = self.conn.unchecked_transaction()?;
        tx.execute(
            "UPDATE sessions SET team_retracted = 1 WHERE id = ?1 AND team_retracted = 0",
            [session_id],
        )?;
        let session_key = super::remote_store::digest(session_id.as_bytes());
        let operation_id = tx
            .query_row(
                "INSERT INTO team_retractions(operation_id, session_key)
             SELECT ?1, ?2 FROM sessions WHERE id = ?3
             ON CONFLICT(session_key) DO UPDATE SET session_key = excluded.session_key
             RETURNING operation_id",
                params![uuid::Uuid::new_v4().to_string(), session_key, session_id],
                |row| row.get(0),
            )
            .optional()?;
        let index_id = index_id(&tx)?;
        tx.commit()?;
        Ok(operation_id.map(|operation_id| (index_id, Retraction { operation_id, session_key })))
    }

    pub(crate) fn retractions(&self, after: Option<&str>, limit: u32) -> Result<RetractionPage> {
        let tx = self.conn.unchecked_transaction()?;
        let position: Option<i64> = tx
            .query_row(
                "SELECT position FROM team_retractions WHERE operation_id = ?1",
                [after],
                |row| row.get(0),
            )
            .optional()?;
        let mut records = tx
            .prepare(
                "SELECT operation_id, session_key FROM team_retractions
                 WHERE position > ?1 ORDER BY position LIMIT ?2",
            )?
            .query_map(params![position.unwrap_or(0), limit + 1], |row| {
                Ok(Retraction { operation_id: row.get(0)?, session_key: row.get(1)? })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let has_more = records.len() > limit as usize;
        records.truncate(limit as usize);
        Ok(RetractionPage {
            index_id: index_id(&tx)?,
            reset: after.is_some() && position.is_none(),
            records,
            has_more,
        })
    }
}

#[cfg(test)]
mod tests {
    use crate::db::store::Store;
    use crate::types::test_support::session;

    #[test]
    fn git_head_round_trips_and_retraction_is_sticky() {
        let store = Store::open_in_memory().unwrap();
        store.insert_session(&session("a")).unwrap();
        store.set_git_head("a", Some("feat/x"), Some("abc")).unwrap();
        let meta = store.team_meta("a").unwrap();
        assert_eq!(meta.git_branch.as_deref(), Some("feat/x"));
        assert_eq!(meta.head_commit.as_deref(), Some("abc"));
        assert!(!meta.team_retracted);
        let before = meta.mutation_seq;
        store.set_git_head("a", Some("feat/x"), Some("abc")).unwrap();
        assert_eq!(store.team_meta("a").unwrap().mutation_seq, before);
        store.set_git_head("a", Some("feat/y"), None).unwrap();
        let partial = store.team_meta("a").unwrap();
        assert_eq!(partial.git_branch.as_deref(), Some("feat/y"));
        assert_eq!(partial.head_commit.as_deref(), Some("abc"));
        assert!(partial.mutation_seq > before);
        let after_partial = partial.mutation_seq;
        store.set_git_head("a", Some("feat/y"), None).unwrap();
        assert_eq!(store.team_meta("a").unwrap().mutation_seq, after_partial);
        assert!(store.mark_session_retracted("a").unwrap().is_some());
        assert!(store.team_meta("a").unwrap().team_retracted);
        assert!(store.mark_session_retracted("missing").unwrap().is_none());
    }
}
