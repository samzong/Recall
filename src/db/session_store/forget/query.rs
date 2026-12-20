use anyhow::Result;
use rusqlite::{OptionalExtension, params};

use super::ForgetPreviewInfo;
use crate::db::store::Store;

impl Store {
    pub(crate) fn is_session_ignored_for_import(
        &self,
        source: &str,
        source_id: &str,
        original_session_id: Option<&str>,
    ) -> Result<bool> {
        let original_session_id = original_session_id.map(str::trim).filter(|id| !id.is_empty());
        self.conn
            .query_row(
                "SELECT EXISTS(
                     SELECT 1 FROM ignored_native_sessions
                     WHERE source = ?1 AND source_id = ?2
                 ) OR EXISTS(
                     SELECT 1 FROM ignored_sync_ids
                     WHERE (source = ?1 AND source_id = ?2)
                        OR (original_session_id = ?3
                            AND (source IS NULL OR source = ?1)
                            AND (source_id IS NULL OR source_id = ?2))
                 )",
                params![source, source_id, original_session_id],
                |row| row.get(0),
            )
            .map_err(Into::into)
    }

    pub(crate) fn preview_forget_session(
        &self,
        session_id: &str,
    ) -> Result<Option<ForgetPreviewInfo>> {
        let exists: bool = self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM sessions WHERE id = ?1)",
            [session_id],
            |row| row.get(0),
        )?;
        if !exists {
            return Ok(None);
        }
        let has_any_native_binding: bool = self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM native_bindings WHERE session_id = ?1)",
            [session_id],
            |row| row.get(0),
        )?;
        let primary_sync_id: Option<String> = self
            .conn
            .query_row(
                "SELECT sync_id FROM session_sync WHERE session_id = ?1",
                [session_id],
                |row| row.get(0),
            )
            .optional()?;
        let mut all_sync_ids: Vec<String> = self
            .conn
            .prepare(
                "SELECT sync_id FROM session_sync WHERE session_id = ?1
                 UNION
                 SELECT sync_id FROM sync_aliases WHERE session_id = ?1",
            )?
            .query_map([session_id], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        all_sync_ids.sort();
        all_sync_ids.dedup();
        let native_ignored = has_any_native_binding || all_sync_ids.is_empty();
        let sync_id = if native_ignored {
            None
        } else {
            primary_sync_id.or_else(|| all_sync_ids.into_iter().next())
        };
        Ok(Some(ForgetPreviewInfo { native_ignored, sync_id }))
    }
}
