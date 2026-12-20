use super::batches::{PAYLOAD_BATCH, ReadVersion, Work, busy};
use super::objects::CachedObject;
use super::*;
use rusqlite::{Transaction, TransactionBehavior};

struct Snapshot {
    id: String,
    current: Option<String>,
    revision: Option<CachedObject>,
    metadata: Option<CachedObject>,
    bytes: usize,
}

impl Store {
    pub(crate) fn prepare_remote(
        &self,
        scope: &ProjectScope,
        excluded_remotes: &[String],
        on_progress: &mut dyn FnMut(usize, usize),
    ) -> Result<()> {
        let scope = match scope.clone() {
            ProjectScope::Directory(path) => ProjectScope::Directory(canonical_root(&path)),
            ProjectScope::Repository { filter, local_root } => ProjectScope::Repository {
                filter,
                local_root: local_root.as_deref().map(canonical_root),
            },
            scope => scope,
        };
        let mut target =
            format!("{REMOTE_PREPARE_FORMAT_VERSION} {}", serde_json::to_string(&scope)?);
        if !excluded_remotes.is_empty() {
            target.push(' ');
            target.push_str(&serde_json::to_string(excluded_remotes)?);
        }
        let work = Work::Prepare(&scope, excluded_remotes);
        let mut upgrade = work.start(self, &target)?;
        let total = work.candidate_count(self, &upgrade)?;
        let mut done = 0;
        let mut retries = 0;
        loop {
            let read = self.conn.unchecked_transaction()?;
            let version = ReadVersion::read(self)?;
            let ids = work.candidates(self, &upgrade)?;
            let mut identities = HashMap::new();
            for id in &ids {
                self.snapshot_identity(id, &mut identities)?;
                for parent in self.session_topology(id)?.parents {
                    if let Some(parent) = self.resolve_parent(id, &parent)? {
                        self.snapshot_identity(&parent.id, &mut identities)?;
                    }
                }
            }
            let mut missing_identity = false;
            for (id, identity) in &identities {
                let exists: bool = self.conn.query_row(
                    "SELECT EXISTS(SELECT 1 FROM sync_aliases WHERE session_id = ?1 AND sync_id = ?2)",
                    params![id, identity], |row| row.get(0),
                )?;
                missing_identity |= !exists;
            }
            if missing_identity {
                read.commit()?;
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
                for (id, identity) in identities {
                    tx.execute(
                        "INSERT OR IGNORE INTO session_sync(session_id, sync_id) VALUES (?1, ?2)",
                        params![id, identity],
                    )?;
                    tx.execute(
                        "INSERT OR IGNORE INTO sync_aliases(sync_id, session_id) VALUES (?1, ?2)",
                        params![identity, id],
                    )?;
                }
                tx.commit()?;
                retries = 0;
                continue;
            }
            let mut snapshots = Vec::new();
            let mut bytes = 0;
            for id in &ids {
                let saved = identities.clone();
                let snapshot = self.read_snapshot(id, &mut identities)?;
                if !snapshots.is_empty() && bytes + snapshot.bytes > PAYLOAD_BATCH {
                    identities = saved;
                    break;
                }
                bytes += snapshot.bytes;
                snapshots.push(snapshot);
            }
            read.commit()?;
            let Some(last) = snapshots.last() else {
                if work.finish_scan(self, &mut upgrade)? {
                    return Ok(());
                }
                continue;
            };
            for index in 0..snapshots.len() {
                on_progress(done + index + 1, total.max(done + snapshots.len()));
            }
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
            let count = snapshots.len();
            for snapshot in snapshots {
                if let Some(object) = snapshot.revision {
                    object.insert(self)?;
                    tx.execute(
                        "UPDATE session_sync SET current_revision = ?2 WHERE session_id = ?1",
                        params![snapshot.id, snapshot.current],
                    )?;
                }
                if let Some(object) = snapshot.metadata {
                    object.insert(self)?;
                }
                tx.execute(
                    "DELETE FROM sync_pending_snapshots WHERE session_id = ?1",
                    [&snapshot.id],
                )?;
            }
            work.advance(self, &mut upgrade, &last)?;
            tx.commit()?;
            done += count;
            retries = 0;
        }
    }

    fn snapshot_identity(
        &self,
        id: &str,
        identities: &mut HashMap<String, String>,
    ) -> Result<String> {
        if let Some(identity) = identities.get(id) {
            return Ok(identity.clone());
        }
        let identity: Option<String> = self
            .conn
            .query_row("SELECT sync_id FROM session_sync WHERE session_id = ?1", [id], |r| r.get(0))
            .optional()?;
        let identity = identity.unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
        identities.insert(id.to_string(), identity.clone());
        Ok(identity)
    }

    fn read_snapshot(
        &self,
        id: &str,
        identities: &mut HashMap<String, String>,
    ) -> Result<Snapshot> {
        let session = self.get_session_by_id(id)?.context("missing remote session")?;
        let sync_id = self.snapshot_identity(id, identities)?;
        let current: Option<String> = self
            .conn
            .query_row(
                "SELECT current_revision FROM session_sync WHERE session_id = ?1",
                [id],
                |r| r.get(0),
            )
            .optional()?
            .flatten();
        let mut parent_sessions = Vec::new();
        for parent in self.session_topology(id)?.parents {
            let identity = self
                .resolve_parent(id, &parent)?
                .map(|session| self.snapshot_identity(&session.id, identities))
                .transpose()?;
            parent_sessions.push(identity);
        }
        let locations = session.locations.clone();
        let record = self.remote_snapshot(session)?;
        let mut bytes = serde_json::to_vec(&record)?.len();
        let unchanged = current
            .as_deref()
            .map(|hash| self.remote_revision(hash))
            .transpose()?
            .flatten()
            .is_some_and(|revision| {
                revision.record == record && revision.parent_sessions == parent_sessions
            });
        let locally_indexed = self.has_native_binding(id)?;
        let revision = if !unchanged && (current.is_none() || locally_indexed) {
            let revision = Revision {
                version: 1,
                sync_id: sync_id.clone(),
                parent: current.clone(),
                parent_sessions,
                record,
            };
            let body = serde_json::to_vec(&revision)?;
            bytes = body.len();
            let hash = digest(&body);
            Some(CachedObject::read(&format!("v1/revisions/{hash}.json"), &body, None)?)
        } else {
            None
        };
        let next = revision.as_ref().map(|object| object.hash.clone()).or(current);
        let metadata = if locations.is_empty() {
            None
        } else {
            let body = serde_json::to_vec(&Metadata::Locations { version: 1, sync_id, locations })?;
            bytes += body.len();
            Some(CachedObject::read(&format!("v1/metadata/{}.json", digest(&body)), &body, None)?)
        };
        Ok(Snapshot { id: id.to_string(), current: next, revision, metadata, bytes })
    }
}

fn canonical_root(path: &str) -> String {
    path.strip_suffix(['/', '\\']).unwrap_or(path).to_string()
}
