use super::*;
use rusqlite::{Connection, Transaction, TransactionBehavior};

const JOB: &str = "sync_projection";

pub(super) struct RevisionSummary {
    pub(super) sync_id: String,
    pub(super) parent: Option<String>,
    pub(super) parent_sessions_json: String,
    pub(super) record_fingerprint: String,
    pub(super) source: String,
    pub(super) source_id: String,
    pub(super) message_count: Option<i64>,
    pub(super) updated_at: Option<i64>,
    raw_size: i64,
}

impl objects::Topology for RevisionSummary {
    fn parent(&self) -> Option<&str> {
        self.parent.as_deref()
    }
    fn same_record(&self, other: &Self) -> bool {
        self.record_fingerprint == other.record_fingerprint
    }
}

pub(super) fn record_fingerprint(record: &Value) -> Result<String> {
    fn canonical(value: &Value) -> Value {
        match value {
            Value::Object(object) => {
                let ordered: BTreeMap<_, _> =
                    object.iter().map(|(k, v)| (k.clone(), canonical(v))).collect();
                Value::Object(ordered.into_iter().collect())
            }
            Value::Array(array) => Value::Array(array.iter().map(canonical).collect()),
            Value::Number(number) if number.is_f64() && number.as_f64() == Some(0.0) => {
                serde_json::json!(0.0)
            }
            value => value.clone(),
        }
    }
    Ok(digest(&serde_json::to_vec(&canonical(record))?))
}

impl RevisionSummary {
    pub(super) fn from_revision(revision: &Revision, raw_size: usize) -> Result<Self> {
        let session = &revision.record["session"];
        Ok(Self {
            sync_id: revision.sync_id.clone(),
            parent: revision.parent.clone(),
            parent_sessions_json: serde_json::to_string(&revision.parent_sessions)?,
            record_fingerprint: record_fingerprint(&revision.record)?,
            source: session["source"].as_str().context("missing revision source")?.to_string(),
            source_id: session["source_id"]
                .as_str()
                .context("missing revision source_id")?
                .to_string(),
            message_count: session["message_count"].as_i64(),
            updated_at: session["updated_at"].as_i64(),
            raw_size: i64::try_from(raw_size)?,
        })
    }

    pub(super) fn write(&self, conn: &Connection, hash: &str) -> Result<()> {
        conn.execute(
            "UPDATE sync_revisions SET parent=?2,parent_sessions_json=?3,record_fingerprint=?4,
             source=?5,source_id=?6,message_count=?7,updated_at=?8,raw_size=?9 WHERE digest=?1",
            params![
                hash,
                self.parent,
                self.parent_sessions_json,
                self.record_fingerprint,
                self.source,
                self.source_id,
                self.message_count,
                self.updated_at,
                self.raw_size
            ],
        )?;
        Ok(())
    }
}

pub(super) fn write_metadata(conn: &Connection, hash: &str, metadata: &Metadata) -> Result<()> {
    let (kind, sync_id, left, right, version) = match metadata {
        Metadata::Locations { version, sync_id, .. } => {
            ("locations", Some(sync_id), None, None, version)
        }
        Metadata::Association { version, left, right } => {
            ("association", None, Some(left), Some(right), version)
        }
    };
    conn.execute(
        "UPDATE sync_objects SET kind=?2,sync_id=?3,left_digest=?4,right_digest=?5,metadata_format=?6 WHERE digest=?1",
        params![hash,kind,sync_id,left,right,version],
    )?;
    conn.execute(
        "INSERT INTO sync_pending_metadata VALUES (?1,'projection') ON CONFLICT DO NOTHING",
        [hash],
    )?;
    Ok(())
}

impl Store {
    pub(crate) fn revision_parent(&self, hash: &str) -> Result<Option<String>> {
        Ok(self.revision_summary(hash)?.and_then(|r| r.parent))
    }

    pub(crate) fn sync_projection_pending(&self) -> Result<bool> {
        Ok(self
            .conn
            .query_row("SELECT phase!='done' FROM background_job_state WHERE job=?1", [JOB], |r| {
                r.get(0)
            })
            .optional()?
            .unwrap_or(true))
    }

    pub(super) fn revision_summary(&self, hash: &str) -> Result<Option<RevisionSummary>> {
        if !self.sync_projection_pending()? {
            let projected = self.conn.query_row(
                "SELECT sync_id,parent,parent_sessions_json,record_fingerprint,source,source_id,message_count,updated_at,raw_size
                 FROM sync_revisions WHERE digest=?1 AND record_fingerprint IS NOT NULL
                 AND parent_sessions_json IS NOT NULL AND source IS NOT NULL AND source_id IS NOT NULL AND raw_size IS NOT NULL",
                [hash], |r| Ok(RevisionSummary {sync_id:r.get(0)?,parent:r.get(1)?,parent_sessions_json:r.get(2)?,record_fingerprint:r.get(3)?,source:r.get(4)?,source_id:r.get(5)?,message_count:r.get(6)?,updated_at:r.get(7)?,raw_size:r.get(8)?})
            ).optional()?;
            if projected.is_some() {
                return Ok(projected);
            }
        }
        let body: Option<Vec<u8>> = self
            .conn
            .query_row("SELECT body FROM sync_revisions WHERE digest=?1", [hash], |r| r.get(0))
            .optional()?;
        body.map(|body| {
            let raw = super::decode_revision_body(body)?;
            let revision: Revision = serde_json::from_slice(&raw)?;
            RevisionSummary::from_revision(&revision, raw.len())
        })
        .transpose()
    }

    pub(super) fn session_revision_summaries(
        &self,
        id: &str,
    ) -> Result<BTreeMap<String, RevisionSummary>> {
        let hashes = self.conn.prepare("SELECT r.digest FROM sync_revisions r JOIN sync_aliases a ON a.sync_id=r.sync_id WHERE a.session_id=?1 ORDER BY r.digest")?
            .query_map([id],|r|r.get::<_,String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
        hashes
            .into_iter()
            .map(|hash| {
                Ok((hash.clone(), self.revision_summary(&hash)?.context("missing revision")?))
            })
            .collect()
    }

    pub(super) fn metadata_selection(&self, hash: &str) -> Result<Metadata> {
        if !self.sync_projection_pending()? {
            let projected = self.conn.query_row(
                "SELECT kind,sync_id,left_digest,right_digest,metadata_format FROM sync_objects WHERE digest=?1",
                [hash], |r| Ok((r.get::<_,Option<String>>(0)?,r.get::<_,Option<String>>(1)?,r.get::<_,Option<String>>(2)?,r.get::<_,Option<String>>(3)?,r.get::<_,Option<u32>>(4)?))
            ).optional()?;
            match projected {
                Some((Some(kind), Some(sync_id), _, _, Some(version))) if kind == "locations" => {
                    return Ok(Metadata::Locations { version, sync_id, locations: Vec::new() });
                }
                Some((Some(kind), _, Some(left), Some(right), Some(version)))
                    if kind == "association" =>
                {
                    return Ok(Metadata::Association { version, left, right });
                }
                _ => {}
            }
        }
        self.metadata_body(hash)
    }

    pub(super) fn metadata_body(&self, hash: &str) -> Result<Metadata> {
        #[cfg(test)]
        super::BODY_READS.with(|reads| {
            let (metadata, revisions) = reads.get();
            reads.set((metadata + 1, revisions));
        });
        let body =
            self.conn.query_row("SELECT body FROM sync_objects WHERE digest=?1", [hash], |r| {
                r.get::<_, Vec<u8>>(0)
            })?;
        Ok(serde_json::from_slice(&decode_stored(body)?)?)
    }

    pub(crate) fn backfill_sync_projection_batch(&self) -> Result<bool> {
        ensure!(self.conn.is_autocommit(), "sync projection requires no active transaction");
        if !self.sync_projection_pending()? {
            return Ok(false);
        }
        enum Row {
            Revision(String, RevisionSummary),
            Metadata(String, Metadata),
        }
        let mut batch = Vec::new();
        let mut bytes = 0usize;
        for table in ["sync_objects", "sync_revisions"] {
            let missing =
                if table == "sync_objects" { "kind IS NULL" } else { "record_fingerprint IS NULL" };
            let mut stmt = self.conn.prepare(&format!(
                "SELECT digest,body,size FROM {table} WHERE {missing} ORDER BY digest LIMIT 256"
            ))?;
            let mut rows = stmt.query([])?;
            while let Some(row) = rows.next()? {
                if batch.len() >= 256 || bytes >= 4 * 1024 * 1024 {
                    break;
                }
                let hash: String = row.get(0)?;
                let expected: Option<usize> = row.get(2)?;
                if !batch.is_empty() && expected.is_none_or(|size| bytes + size > 4 * 1024 * 1024) {
                    break;
                }
                let body = decode_stored(row.get(1)?)?;
                ensure!(
                    expected.is_none_or(|size| size == body.len()),
                    "remote cached size mismatch"
                );
                ensure!(body.len() <= OBJECT_LIMIT, "remote object exceeds 512 MiB");
                if !batch.is_empty() && bytes + body.len() > 4 * 1024 * 1024 {
                    break;
                }
                bytes += body.len();
                ensure!(digest(&body) == hash, "remote object content hash mismatch");
                batch.push(if table == "sync_objects" {
                    Row::Metadata(hash, serde_json::from_slice(&body)?)
                } else {
                    Row::Revision(
                        hash,
                        RevisionSummary::from_revision(
                            &serde_json::from_slice(&body)?,
                            body.len(),
                        )?,
                    )
                });
            }
            if batch.len() >= 256 || bytes >= 4 * 1024 * 1024 {
                break;
            }
        }
        let tx = Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        for row in batch {
            match row {
                Row::Revision(hash, summary) => {
                    summary.write(&tx, &hash)?;
                }
                Row::Metadata(hash, metadata) => {
                    let exists: bool = tx.query_row(
                        "SELECT EXISTS(SELECT 1 FROM sync_objects WHERE digest=?1)",
                        [&hash],
                        |r| r.get(0),
                    )?;
                    if exists {
                        write_metadata(&tx, &hash, &metadata)?;
                    }
                }
            }
        }
        let pending: bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM sync_objects WHERE kind IS NULL) OR EXISTS(SELECT 1 FROM sync_revisions WHERE record_fingerprint IS NULL)",[],|r|r.get(0))?;
        tx.execute(
            "UPDATE background_job_state SET phase=?1,updated_at=unixepoch()*1000 WHERE job=?2",
            params![if pending { "backfill" } else { "done" }, JOB],
        )?;
        tx.commit()?;
        Ok(pending)
    }
}

#[cfg(test)]
mod tests;
