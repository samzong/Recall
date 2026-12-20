use super::batches::{PAYLOAD_BATCH, ReadVersion, Work, busy};
use super::objects::CachedObject;
use super::*;
use rusqlite::{Transaction, TransactionBehavior};

struct Projection {
    revision: Revision,
    data: crate::import::DecodedSession,
}

struct Heads {
    id: String,
    alternatives: usize,
    count: usize,
    chosen: Option<(String, Projection)>,
    bytes: usize,
}
use crate::db::session_store::{
    clear_session_contents_tx, persist_session_with_usage_and_events_tx,
};
use crate::db::store::SessionTopologyWrite;

impl Store {
    fn alias_session(&self, sync_id: &str) -> Result<Option<String>> {
        Ok(self
            .conn
            .query_row("SELECT session_id FROM sync_aliases WHERE sync_id = ?1", [sync_id], |row| {
                row.get(0)
            })
            .optional()?)
    }

    fn legacy_match(&self, revision: &Revision) -> Result<Option<String>> {
        let record = &revision.record["session"];
        let mut stmt = self.conn.prepare("SELECT s.id FROM sessions s JOIN native_bindings n ON n.session_id = s.id WHERE s.is_import = 1 AND n.confirmed = 0 AND s.source = ?1 AND s.source_id = ?2")?;
        let candidates = stmt
            .query_map(params![record["source"].as_str(), record["source_id"].as_str()], |row| {
                row.get::<_, String>(0)
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut matches = Vec::new();
        for id in candidates {
            if let Some(session) = self.get_session_by_id(&id)?
                && self.remote_snapshot(session)? == revision.record
            {
                matches.push(id);
            }
        }
        Ok(if matches.len() == 1 { matches.pop() } else { None })
    }

    fn read_projection(revision: Revision, id: &str) -> Result<Projection> {
        let data = crate::import::decode_remote(revision.record.clone(), id.to_string())?;
        for event in &data.usage_events {
            crate::db::usage_store::validate_usage_event(event)?;
        }
        Ok(Projection { revision, data })
    }

    fn write_remote_projection(
        &self,
        tx: &rusqlite::Transaction<'_>,
        id: &str,
        projection: &Projection,
    ) -> Result<()> {
        ensure!(!self.has_native_binding(id)?, "remote cannot replace a native session");
        let Projection { revision, data } = projection;
        clear_session_contents_tx(tx, id)?;
        persist_session_with_usage_and_events_tx(
            tx,
            &data.session,
            &data.messages,
            (&data.usage_events, None),
            (&data.events, None),
            &SessionTopologyWrite {
                thread_role: data.topology.thread_role,
                parents: &data.topology.parents,
                parser_version: None,
            },
        )?;
        let parent_identities: HashMap<_, _> = revision.record["session"]["topology"]["parents"]
            .as_array()
            .into_iter()
            .flatten()
            .enumerate()
            .filter_map(|(index, parent)| {
                Some((
                    (
                        parent["relation"].as_str()?,
                        parent["source"].as_str()?,
                        parent["source_id"].as_str()?,
                    ),
                    revision.parent_sessions.get(index).and_then(Option::as_deref),
                ))
            })
            .collect();
        for parent in &data.topology.parents {
            let identity = parent_identities
                .get(&(parent.relation.as_str(), parent.source.as_str(), parent.source_id.as_str()))
                .copied()
                .flatten();
            tx.execute("UPDATE session_parent_links SET parent_sync_id = ?5 WHERE session_id = ?1 AND relation = ?2 AND parent_source = ?3 AND parent_source_id = ?4",
                params![id, parent.relation.as_str(), parent.source, parent.source_id, identity])?;
        }
        Ok(())
    }

    pub(crate) fn merge_remote(&self) -> Result<usize> {
        self.merge_aliases()?;
        self.merge_metadata()?;
        self.merge_heads()?;
        Ok(self.conn.query_row(
            "SELECT COUNT(*) FROM session_sync WHERE head_count > 1",
            [],
            |row| row.get(0),
        )?)
    }

    fn merge_aliases(&self) -> Result<()> {
        let mut cursor = String::new();
        loop {
            let hash: Option<String> = self
                .conn
                .query_row(
                    "SELECT digest FROM sync_revisions r
                 WHERE digest > ?1
                   AND NOT EXISTS (SELECT 1 FROM sync_aliases a WHERE a.sync_id = r.sync_id)
                   AND NOT EXISTS (SELECT 1 FROM ignored_sync_ids ig WHERE ig.sync_id = r.sync_id)
                 ORDER BY digest LIMIT 1",
                    [&cursor],
                    |row| row.get(0),
                )
                .optional()?;
            let Some(hash) = hash else {
                return Ok(());
            };
            cursor.clone_from(&hash);
            let mut retries = 0;
            loop {
                let read = self.conn.unchecked_transaction()?;
                let version = ReadVersion::read(self)?;
                let revision = self.remote_revision(&hash)?.context("missing cached revision")?;
                if self.alias_session(&revision.sync_id)?.is_some()
                    || self.is_sync_id_ignored(&revision.sync_id)?
                {
                    break;
                }
                let matched = self.legacy_match(&revision)?;
                let id = matched.clone().unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
                let association = if matched.is_some() {
                    let old: Option<String> = self
                        .conn
                        .query_row(
                            "SELECT current_revision FROM session_sync WHERE session_id = ?1",
                            [&id],
                            |r| r.get(0),
                        )
                        .optional()?
                        .flatten();
                    old.map(|old| -> Result<CachedObject> {
                        let body = serde_json::to_vec(&Metadata::Association {
                            version: 1,
                            left: old,
                            right: hash.clone(),
                        })?;
                        CachedObject::read(
                            &format!("v1/metadata/{}.json", digest(&body)),
                            &body,
                            None,
                        )
                    })
                    .transpose()?
                } else {
                    None
                };
                let sync_id = revision.sync_id.clone();
                let projection = if matched.is_none() {
                    Some(Self::read_projection(revision, &id)?)
                } else {
                    None
                };
                read.commit()?;
                let tx = Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
                if !version.unchanged(self)? {
                    retries += 1;
                    if retries >= 8 {
                        return Err(busy());
                    }
                    continue;
                }
                if let Some(association) = association {
                    association.insert(self)?;
                }
                if let Some(projection) = projection {
                    self.write_remote_projection(&tx, &id, &projection)?;
                }
                tx.execute(
                    "INSERT OR IGNORE INTO session_sync(session_id, sync_id) VALUES (?1, ?2)",
                    params![id, sync_id],
                )?;
                tx.execute(
                    "INSERT INTO sync_aliases(sync_id, session_id) VALUES (?1, ?2)",
                    params![sync_id, id],
                )?;
                tx.commit()?;
                break;
            }
        }
    }

    fn merge_metadata(&self) -> Result<()> {
        let legacy: bool = self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM sync_objects INDEXED BY idx_sync_objects_unprojected WHERE kind IS NULL)",
            [],
            |r| r.get(0),
        )?;
        for associations in [true, false] {
            let mut cursor = String::new();
            loop {
                let next: Option<String> = self.conn.query_row(
                    "SELECT MIN(digest) FROM (
                         SELECT MIN(digest) AS digest FROM sync_pending_metadata WHERE digest>?1
                         UNION ALL SELECT MIN(digest) FROM sync_objects INDEXED BY idx_sync_objects_unprojected
                             WHERE digest>?1 AND kind IS NULL
                         UNION ALL SELECT MIN(digest) FROM sync_objects WHERE ?2 AND digest>?1
                     )",
                    params![cursor,legacy], |r|r.get(0))?;
                let Some(hash) = next else { break };
                cursor.clone_from(&hash);
                match self.metadata_selection(&hash)? {
                    Metadata::Association { left, right, .. } if associations => {
                        let read = self.conn.unchecked_transaction()?;
                        let version = ReadVersion::read(self)?;
                        let proof = self.association_proof(&left, &right)?;
                        read.commit()?;
                        let tx =
                            Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
                        if !version.unchanged(self)? {
                            return Err(busy());
                        }
                        if let Some((a, b)) = proof {
                            self.apply_association(&tx, &a, &b)?;
                            tx.execute(
                                "DELETE FROM sync_pending_metadata WHERE digest=?1",
                                [&hash],
                            )?;
                        }
                        tx.commit()?;
                    }
                    Metadata::Locations { sync_id, .. } if !associations => {
                        if self.is_sync_id_ignored(&sync_id)?
                            || self.alias_session(&sync_id)?.is_none()
                        {
                            continue;
                        }
                        let Metadata::Locations { locations, .. } = self.metadata_body(&hash)?
                        else {
                            anyhow::bail!("expected location metadata for {hash}")
                        };
                        let tx =
                            Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
                        if let Some(id) = self.alias_session(&sync_id)? {
                            for location in locations {
                                crate::host::merge_location(&tx, &id, &location)?;
                            }
                            tx.execute(
                                "DELETE FROM sync_pending_metadata WHERE digest=?1",
                                [&hash],
                            )?;
                        }
                        tx.commit()?;
                    }
                    _ => {}
                }
            }
        }
        Ok(())
    }

    fn merge_heads(&self) -> Result<()> {
        let work = Work::Merge;
        let mut upgrade = work.start(self, REMOTE_MERGE_FORMAT_VERSION)?;
        let mut retries = 0;
        loop {
            let read = self.conn.unchecked_transaction()?;
            let version = ReadVersion::read(self)?;
            let ids = work.candidates(self, &upgrade)?;
            let mut heads = Vec::new();
            let mut bytes = 0;
            for id in ids {
                let head = self.read_heads(&id)?;
                if !heads.is_empty() && bytes + head.bytes > PAYLOAD_BATCH {
                    break;
                }
                bytes += head.bytes;
                heads.push(head);
            }
            read.commit()?;
            let Some(last) = heads.last() else {
                if work.finish_scan(self, &mut upgrade)? {
                    return Ok(());
                }
                continue;
            };
            let tx = Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
            if !work.current(self, &upgrade)? {
                return Err(busy());
            }
            if !version.unchanged(self)? {
                retries += 1;
                if retries >= 8 {
                    return Err(busy());
                }
                continue;
            }
            let last = last.id.clone();
            for head in heads {
                tx.execute("UPDATE session_sync SET alternative_versions = ?2, head_count = ?3 WHERE session_id = ?1", params![head.id, head.alternatives, head.count])?;
                if let Some((chosen, projection)) = head.chosen {
                    self.write_remote_projection(&tx, &head.id, &projection)?;
                    tx.execute("UPDATE session_sync SET current_revision = ?2, alternative_versions = ?3 WHERE session_id = ?1", params![head.id, chosen, head.count.saturating_sub(1)])?;
                }
                tx.execute("DELETE FROM sync_pending_heads WHERE session_id = ?1", [&head.id])?;
            }
            work.advance(self, &mut upgrade, &last)?;
            crate::db::usage_store::flush_dirty_usage_tx(&tx)?;
            crate::db::skill_audit_store::flush_dirty_skill_tx(&tx)?;
            tx.commit()?;
            retries = 0;
        }
    }

    fn read_heads(&self, id: &str) -> Result<Heads> {
        let current: Option<String> = self.conn.query_row(
            "SELECT current_revision FROM session_sync WHERE session_id = ?1",
            [id],
            |r| r.get(0),
        )?;
        let revisions = self.session_revision_summaries(id)?;
        let mut bytes = 0;
        let session = self.get_session_by_id(id)?.context("missing remote session")?;
        for revision in revisions.values() {
            ensure!(
                revision.source == session.source && revision.source_id == session.source_id,
                "remote identity contains different native session IDs"
            );
            if let Some(parent) = &revision.parent
                && let Some(parent_revision) = self.revision_summary(parent)?
            {
                ensure!(
                    self.alias_session(&parent_revision.sync_id)?.as_deref() == Some(id),
                    "remote parent belongs to another session"
                );
            }
        }
        let hashes = revision_heads(&revisions);
        let alternatives = hashes
            .iter()
            .filter(|head| {
                current.as_ref().and_then(|hash| revisions.get(hash)).is_none_or(|selected| {
                    selected.record_fingerprint != revisions[**head].record_fingerprint
                })
            })
            .count();
        let count = hashes.len();
        let chosen = if self.has_native_binding(id)? {
            None
        } else if let Some(current) = &current {
            let descendants: Vec<_> =
                hashes.iter().filter(|head| descends_from(head, current, &revisions)).collect();
            if descendants.len() == 1 { Some((*descendants[0]).clone()) } else { None }
        } else {
            hashes.first().map(|head| (*head).clone())
        };
        let chosen = chosen
            .filter(|hash| Some(hash) != current.as_ref())
            .map(|hash| -> Result<_> {
                let revision = self.remote_revision(&hash)?.context("missing cached revision")?;
                bytes = serde_json::to_vec(&revision)?.len();
                Ok((hash, Self::read_projection(revision, id)?))
            })
            .transpose()?;
        Ok(Heads { id: id.to_string(), alternatives, count, chosen, bytes })
    }

    fn association_proof(&self, left: &str, right: &str) -> Result<Option<(String, String)>> {
        let (Some(left), Some(right)) =
            (self.revision_summary(left)?, self.revision_summary(right)?)
        else {
            return Ok(None);
        };
        if self.is_sync_id_ignored(&left.sync_id)? || self.is_sync_id_ignored(&right.sync_id)? {
            return Ok(None);
        }
        let (Some(a), Some(b)) =
            (self.alias_session(&left.sync_id)?, self.alias_session(&right.sync_id)?)
        else {
            return Ok(None);
        };
        if a != b {
            ensure!(
                left.record_fingerprint == right.record_fingerprint
                    && left.sync_id != right.sync_id,
                "legacy association proof does not match"
            );
        }
        Ok(Some((a, b)))
    }

    fn apply_association(&self, tx: &rusqlite::Transaction<'_>, a: &str, b: &str) -> Result<()> {
        if a == b {
            return Ok(());
        }
        let a_native = self.has_native_binding(a)?;
        let b_native = self.has_native_binding(b)?;
        ensure!(!(a_native && b_native), "legacy association cannot combine two native bindings");
        let (keep, remove) = if b_native || (!a_native && b < a) { (b, a) } else { (a, b) };
        for location in crate::host::locations(tx, remove)? {
            crate::host::merge_location(tx, keep, &location)?;
        }
        tx.execute(
            "UPDATE sync_aliases SET session_id = ?1 WHERE session_id = ?2",
            params![keep, remove],
        )?;
        clear_session_contents_tx(tx, remove)?;
        tx.execute("DELETE FROM sessions WHERE id = ?1", [remove])?;
        Ok(())
    }
}
