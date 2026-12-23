use std::collections::{BTreeMap, HashMap, HashSet};

use anyhow::{Context, Result, ensure};
use rusqlite::{OptionalExtension, params};
use serde_json::Value;

use super::store::{ReadVersion, Store};
use crate::project_scope::ProjectScope;
use crate::types::Session;

mod batches;
mod codec;
mod compression;
pub(crate) mod journal;
mod merge;
mod objects;
mod prepare;
mod presence;
mod projection;

#[cfg(test)]
mod tests;

pub(crate) use codec::{decode_zstd, encode_delta};
use objects::{Metadata, descends_from, object_parts};
pub(crate) use objects::{Revision, digest, revision_heads, valid_digest, validate_object_key};

const SQLITE_MAX_LENGTH: usize = 1_000_000_000;
pub(crate) const OBJECT_LIMIT: usize = 512 * 1024 * 1024;
const _: () = assert!(OBJECT_LIMIT < SQLITE_MAX_LENGTH);
pub(crate) const ZSTD_MAGIC: [u8; 4] = [0x28, 0xb5, 0x2f, 0xfd];
pub(crate) const ZSTD_LEVEL: i32 = 3;
const PREPARE_STATE: &str = "prepare_version";
const MERGE_STATE: &str = "merge_version";
const REMOTE_PREPARE_FORMAT_VERSION: &str = "1";
const REMOTE_MERGE_FORMAT_VERSION: &str = "1";

#[cfg(test)]
thread_local! { static BODY_READS: std::cell::Cell<(usize,usize)> = const { std::cell::Cell::new((0,0)) }; }

fn decode_revision_body(body: Vec<u8>) -> Result<Vec<u8>> {
    #[cfg(test)]
    BODY_READS.with(|reads| {
        let (metadata, revisions) = reads.get();
        reads.set((metadata, revisions + 1));
    });
    decode_stored(body)
}

pub(crate) fn decode_stored(body: Vec<u8>) -> Result<Vec<u8>> {
    if body.starts_with(&ZSTD_MAGIC) { decode_zstd(&body, None) } else { Ok(body) }
}

#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "Serde passes a reference to skip_serializing_if"
)]
pub(crate) fn is_zero(value: &u32) -> bool {
    *value == 0
}

pub(crate) fn alternative_versions(conn: &rusqlite::Connection, id: &str) -> rusqlite::Result<u32> {
    Ok(conn
        .query_row(
            "SELECT alternative_versions FROM session_sync WHERE session_id = ?1",
            [id],
            |row| row.get(0),
        )
        .optional()?
        .unwrap_or(0))
}

pub(crate) fn alternative_versions_batch(
    conn: &rusqlite::Connection,
    session_ids: &[&str],
) -> rusqlite::Result<HashMap<String, u32>> {
    let ids: Vec<_> = session_ids
        .iter()
        .copied()
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect();
    let mut versions = HashMap::new();
    for ids in ids.chunks(900) {
        let placeholders = std::iter::repeat_n("?", ids.len()).collect::<Vec<_>>().join(",");
        let mut stmt = conn.prepare(&format!(
            "SELECT session_id, alternative_versions FROM session_sync WHERE session_id IN ({placeholders})"
        ))?;
        let rows =
            stmt.query_map(rusqlite::params_from_iter(ids), |row| Ok((row.get(0)?, row.get(1)?)))?;
        for row in rows {
            let (id, count) = row?;
            versions.insert(id, count);
        }
    }
    Ok(versions)
}

impl Store {
    pub(crate) fn remote_snapshot(&self, session: Session) -> Result<Value> {
        let id = &session.id;
        let topology = self.session_topology(id)?;
        let messages = self.get_messages(id)?;
        let usage = self.list_usage_events_for_session(id)?;
        let events = self.list_session_events_for_session(id)?;
        let mut value =
            crate::export::session_record_value(session, topology, messages, usage, events)?;
        value["session"].as_object_mut().context("missing session object")?.remove("id");
        Ok(value)
    }

    fn sync_state_current(&self, key: &str, state: &str) -> Result<bool> {
        let value: Option<String> = self
            .conn
            .query_row("SELECT value FROM sync_state WHERE key = ?1", [key], |row| row.get(0))
            .optional()?;
        Ok(value.as_deref() == Some(state))
    }

    fn mark_sync_state(&self, key: &str, state: &str) -> Result<()> {
        self.conn.execute(
            "INSERT INTO sync_state(key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, state],
        )?;
        Ok(())
    }

    pub(crate) fn remote_revision(&self, hash: &str) -> Result<Option<Revision>> {
        let body: Option<Vec<u8>> = self
            .conn
            .query_row("SELECT body FROM sync_revisions WHERE digest = ?1", [hash], |row| {
                row.get(0)
            })
            .optional()?;
        body.map(|body| Ok(serde_json::from_slice(&decode_revision_body(body)?)?)).transpose()
    }

    pub(crate) fn cached_remote(&self, key: &str) -> Result<Option<Vec<u8>>> {
        self.cached_stored(key)?.map(decode_stored).transpose()
    }

    pub(crate) fn cached_stored(&self, key: &str) -> Result<Option<Vec<u8>>> {
        let (table, hash) = object_parts(key)?;
        Ok(self
            .conn
            .query_row(&format!("SELECT body FROM {table} WHERE digest = ?1"), [hash], |row| {
                row.get(0)
            })
            .optional()?)
    }

    #[cfg(test)]
    pub(crate) fn session_revisions(&self, id: &str) -> Result<BTreeMap<String, Revision>> {
        self.session_revisions_with_bytes(id).map(|(revisions, _)| revisions)
    }

    #[cfg(test)]
    fn session_revisions_with_bytes(
        &self,
        id: &str,
    ) -> Result<(BTreeMap<String, Revision>, usize)> {
        let mut stmt = self.conn.prepare("SELECT r.digest, r.body FROM sync_revisions r JOIN sync_aliases a ON a.sync_id = r.sync_id WHERE a.session_id = ?1")?;
        let rows = stmt
            .query_map([id], |row| Ok((row.get::<_, String>(0)?, row.get::<_, Vec<u8>>(1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut bytes = 0;
        let revisions = rows
            .into_iter()
            .map(|(hash, body)| -> Result<_> {
                let body = decode_stored(body)?;
                bytes += body.len();
                Ok((hash, serde_json::from_slice(&body)?))
            })
            .collect::<Result<_>>()?;
        Ok((revisions, bytes))
    }

    pub(crate) fn revision_summaries(&self, id: &str) -> Result<Vec<Value>> {
        let revisions = self.session_revision_summaries(id)?;
        let current: Option<String> = self
            .conn
            .query_row(
                "SELECT current_revision FROM session_sync WHERE session_id = ?1",
                [id],
                |row| row.get(0),
            )
            .optional()?
            .flatten();
        let mut hashes = revision_heads(&revisions);
        if let Some(current) = current.as_ref()
            && let Some((hash, _)) = revisions.get_key_value(current)
            && !hashes.contains(&hash)
        {
            hashes.push(hash);
        }
        Ok(hashes
            .into_iter()
            .map(|hash| {
                serde_json::json!({
                    "digest": hash, "current": Some(hash) == current.as_ref(),
                    "parent": revisions[hash].parent,
                    "message_count": revisions[hash].message_count,
                    "updated_at": revisions[hash].updated_at,
                })
            })
            .collect())
    }

    pub(crate) fn remote_uploads(
        &self,
        scope: &ProjectScope,
        excluded_remotes: &[String],
        listed: &HashSet<String>,
    ) -> Result<Vec<String>> {
        let scoped: HashSet<String> = self
            .list_export_sessions(None, super::search::TimeRange::All, scope, None, None)?
            .into_iter()
            .filter(|session| {
                !crate::config::is_remote_excluded(session.repo_remote.as_deref(), excluded_remotes)
            })
            .map(|session| session.id)
            .collect();
        let identities: HashSet<String> = self
            .conn
            .prepare("SELECT sync_id, session_id FROM sync_aliases")?
            .query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)))?
            .filter_map(|row| match row {
                Ok((sync_id, session)) => scoped.contains(&session).then_some(Ok(sync_id)),
                Err(error) => Some(Err(error)),
            })
            .collect::<rusqlite::Result<_>>()?;
        let mut owners = HashMap::new();
        let mut keys = Vec::new();
        let mut stmt = self.conn.prepare("SELECT digest, sync_id FROM sync_revisions")?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let (hash, sync_id): (String, String) = (row.get(0)?, row.get(1)?);
            let key = format!("v1/revisions/{hash}.json");
            if identities.contains(&sync_id) && !listed.contains(&key) {
                keys.push(key);
            }
            owners.insert(hash, sync_id);
        }
        let owned = |hash: &str| owners.get(hash).is_some_and(|id| identities.contains(id));
        let mut stmt = self.conn.prepare("SELECT digest FROM sync_objects")?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let hash: String = row.get(0)?;
            let key = format!("v1/metadata/{hash}.json");
            if listed.contains(&key) {
                continue;
            }
            let include = match self.metadata_selection(&hash)? {
                Metadata::Locations { sync_id, .. } => identities.contains(&sync_id),
                Metadata::Association { left, right, .. } => owned(&left) && owned(&right),
            };
            if include {
                keys.push(key);
            }
        }
        keys.sort();
        Ok(keys)
    }

    pub(crate) fn cached_sizes(&self) -> Result<HashMap<String, u64>> {
        let mut sizes = HashMap::new();
        for (table, prefix) in
            [("sync_revisions", "v1/revisions/"), ("sync_objects", "v1/metadata/")]
        {
            let mut stmt = self
                .conn
                .prepare(&format!("SELECT digest, COALESCE(size, LENGTH(body)) FROM {table}"))?;
            let mut rows = stmt.query([])?;
            while let Some(row) = rows.next()? {
                sizes.insert(format!("{prefix}{}.json", row.get::<_, String>(0)?), row.get(1)?);
            }
        }
        Ok(sizes)
    }
}
