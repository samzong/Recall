use std::collections::{BTreeMap, HashSet};

use anyhow::{Context, Result, ensure};
#[cfg(test)]
use rusqlite::OptionalExtension;
use rusqlite::params;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use super::super::store::Store;
use super::{OBJECT_LIMIT, ZSTD_LEVEL, ZSTD_MAGIC};
use crate::host::Location;

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Revision {
    pub(crate) version: u32,
    pub(crate) sync_id: String,
    pub(crate) parent: Option<String>,
    pub(crate) parent_sessions: Vec<Option<String>>,
    pub(crate) record: Value,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum Metadata {
    Locations { version: u32, sync_id: String, locations: Vec<Location> },
    Association { version: u32, left: String, right: String },
}

pub(crate) fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

pub(crate) fn valid_digest(value: &str) -> bool {
    value.len() == 64
        && value.bytes().all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

pub(super) fn validate_identity(value: &str) -> Result<()> {
    ensure!(uuid::Uuid::parse_str(value)?.to_string() == value, "invalid sync identity");
    Ok(())
}

impl Store {
    #[cfg(test)]
    pub(crate) fn cached_remote_size(&self, key: &str) -> Result<Option<u64>> {
        let (table, hash) = object_parts(key)?;
        Ok(self
            .conn
            .query_row(
                &format!("SELECT COALESCE(size, LENGTH(body)) FROM {table} WHERE digest = ?1"),
                [hash],
                |row| row.get(0),
            )
            .optional()?)
    }

    #[cfg(test)]
    pub(crate) fn cache_remote(&self, key: &str, body: &[u8]) -> Result<()> {
        self.cache_encoded(key, body, None)
    }

    pub(crate) fn cache_encoded(
        &self,
        key: &str,
        body: &[u8],
        stored: Option<&[u8]>,
    ) -> Result<()> {
        CachedObject::read(key, body, stored)?.insert(self)
    }
}

pub(super) struct CachedObject {
    pub(super) hash: String,
    projection: CachedProjection,
    stored: Vec<u8>,
    size: i64,
}

enum CachedProjection {
    Revision(super::projection::RevisionSummary),
    Metadata(Metadata),
}

impl CachedObject {
    pub(super) fn read(key: &str, body: &[u8], stored: Option<&[u8]>) -> Result<Self> {
        ensure!(body.len() <= OBJECT_LIMIT, "remote object exceeds 512 MiB");
        let stored = match stored.filter(|stored| stored.starts_with(&ZSTD_MAGIC)) {
            Some(stored) => stored.to_vec(),
            None => zstd::encode_all(body, ZSTD_LEVEL)?,
        };
        let (table, hash) = object_parts(key)?;
        ensure!(digest(body) == hash, "remote object content hash mismatch");
        let size = body.len() as i64;
        let projection = if table == "sync_revisions" {
            let revision: Revision = serde_json::from_slice(body)?;
            ensure!(revision.version == 1, "unsupported remote revision version");
            validate_identity(&revision.sync_id)?;
            ensure!(revision.parent().is_none_or(valid_digest), "invalid parent revision");
            for identity in revision.parent_sessions.iter().flatten() {
                validate_identity(identity)?;
            }
            crate::import::decode_remote(
                revision.record.clone(),
                uuid::Uuid::new_v4().to_string(),
            )?;
            CachedProjection::Revision(super::projection::RevisionSummary::from_revision(
                &revision,
                body.len(),
            )?)
        } else {
            let metadata: Metadata = serde_json::from_slice(body)?;
            match &metadata {
                Metadata::Locations { version, sync_id, locations } => {
                    ensure!(*version == 1, "unsupported remote metadata version");
                    validate_identity(sync_id)?;
                    let mut hosts = HashSet::new();
                    for location in locations {
                        location.host.validate()?;
                        ensure!(hosts.insert(&location.host.id), "duplicate location host");
                    }
                }
                Metadata::Association { version, left, right } => {
                    ensure!(
                        *version == 1 && left != right && valid_digest(left) && valid_digest(right),
                        "invalid legacy association"
                    );
                }
            }
            CachedProjection::Metadata(metadata)
        };
        Ok(Self { hash: hash.to_string(), projection, stored, size })
    }

    pub(super) fn insert(self, store: &Store) -> Result<()> {
        let tx = if store.conn.is_autocommit() {
            Some(store.conn.unchecked_transaction()?)
        } else {
            None
        };
        match self.projection {
            CachedProjection::Revision(summary) => {
                store.conn.execute(
                    "INSERT OR IGNORE INTO sync_revisions(digest,sync_id,body,size,payload_state) VALUES (?1,?2,?3,?4,'FULL_UNCONFIRMED')",
                    params![self.hash,summary.sync_id,self.stored,self.size],
                )?;
                summary.write(&store.conn, &self.hash)?;
            }
            CachedProjection::Metadata(metadata) => {
                let inserted = store.conn.execute(
                    "INSERT OR IGNORE INTO sync_objects(digest,body,size) VALUES (?1,?2,?3)",
                    params![self.hash, self.stored, self.size],
                )?;
                let missing: bool = store.conn.query_row(
                    "SELECT kind IS NULL FROM sync_objects WHERE digest=?1",
                    [&self.hash],
                    |r| r.get(0),
                )?;
                if inserted > 0 || missing {
                    super::projection::write_metadata(&store.conn, &self.hash, &metadata)?;
                }
            }
        }
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(())
    }
}

pub(crate) trait Topology {
    fn parent(&self) -> Option<&str>;
    fn same_record(&self, other: &Self) -> bool;
}

impl Topology for Revision {
    fn parent(&self) -> Option<&str> {
        self.parent.as_deref()
    }
    fn same_record(&self, other: &Self) -> bool {
        self.record == other.record
    }
}

pub(super) fn descends_from<T: Topology>(
    hash: &str,
    ancestor: &str,
    revisions: &BTreeMap<String, T>,
) -> bool {
    let mut hash = hash;
    let mut seen = HashSet::new();
    while seen.insert(hash) {
        if hash == ancestor {
            return true;
        }
        if let (Some(current), Some(ancestor)) = (revisions.get(hash), revisions.get(ancestor))
            && current.same_record(ancestor)
        {
            return true;
        }
        let Some(parent) = revisions.get(hash).and_then(|revision| revision.parent()) else {
            break;
        };
        hash = parent;
    }
    false
}

pub(crate) fn revision_heads<T: Topology>(revisions: &BTreeMap<String, T>) -> Vec<&String> {
    let parents: HashSet<&str> =
        revisions.values().filter_map(|revision| revision.parent()).collect();
    let mut heads: Vec<&String> = Vec::new();
    for hash in revisions.keys().filter(|hash| !parents.contains(hash.as_str())) {
        if !heads.iter().any(|head| revisions[*head].same_record(&revisions[hash])) {
            heads.push(hash);
        }
    }
    heads
        .iter()
        .copied()
        .filter(|hash| {
            !heads.iter().any(|other| other != hash && descends_from(other, hash, revisions))
        })
        .collect()
}

pub(crate) fn validate_object_key(key: &str) -> Result<()> {
    object_parts(key).map(|_| ())
}

pub(super) fn object_parts(key: &str) -> Result<(&'static str, &str)> {
    let (table, suffix) = if let Some(suffix) = key.strip_prefix("v1/revisions/") {
        ("sync_revisions", suffix)
    } else if let Some(suffix) = key.strip_prefix("v1/metadata/") {
        ("sync_objects", suffix)
    } else {
        anyhow::bail!("unsupported object in remote library: {key}");
    };
    let hash = suffix.strip_suffix(".json").context("invalid remote object name")?;
    ensure!(valid_digest(hash), "invalid remote object name");
    Ok((table, hash))
}
