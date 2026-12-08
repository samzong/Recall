use super::*;
use serde::{Deserialize, Serialize};

pub(crate) const JOURNAL_LIMIT: usize = 1024 * 1024;
pub(crate) const JOURNAL_ENTRIES: usize = 256;

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct JournalEntry {
    pub(crate) key: String,
    pub(crate) digest: String,
    pub(crate) kind: String,
    pub(crate) raw_size: u64,
    pub(crate) wire_size: u64,
    pub(crate) base: Option<String>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct JournalChunk {
    pub(crate) version: u32,
    pub(crate) writer_epoch: String,
    pub(crate) seq: u64,
    pub(crate) prev_digest: Option<String>,
    pub(crate) entries: Vec<JournalEntry>,
}

pub(crate) struct JournalObject {
    pub(crate) raw_path: std::path::PathBuf,
    pub(crate) stored_path: std::path::PathBuf,
}

pub(crate) struct PendingJournal {
    pub(crate) writer: String,
    pub(crate) seq: u64,
    pub(crate) body: Vec<u8>,
    pub(crate) writer_registered: bool,
}

impl Store {
    pub(crate) fn journal_retries(&self, epoch: &str) -> Result<Vec<String>> {
        let mut stmt = self.conn.prepare("SELECT canonical_key FROM remote_journal_outbox WHERE remote_epoch=?1 AND entry_json IS NULL ORDER BY canonical_key")?;
        Ok(stmt.query_map([epoch], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?)
    }

    pub(crate) fn freeze_journal(&self, epoch: &str) -> Result<Option<PendingJournal>> {
        let tx = self.conn.unchecked_transaction()?;
        tx.execute("INSERT INTO remote_writer_state(remote_epoch,writer_epoch,next_seq) VALUES (?1,?2,1) ON CONFLICT DO NOTHING",params![epoch,uuid::Uuid::new_v4().to_string()])?;
        let (writer,seq,prev,pending,registered): (String,u64,Option<String>,Option<Vec<u8>>,i64) = tx.query_row("SELECT writer_epoch,next_seq,prev_digest,pending_journal_json,writer_registered FROM remote_writer_state WHERE remote_epoch=?1",[epoch],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?)))?;
        let writer_registered = registered != 0;
        if let Some(body) = pending {
            tx.commit()?;
            return Ok(Some(PendingJournal { writer, seq, body, writer_registered }));
        }
        let mut chunk = JournalChunk {
            version: 1,
            writer_epoch: writer.clone(),
            seq,
            prev_digest: prev,
            entries: Vec::new(),
        };
        let entries: Vec<String> = {
            let mut stmt=tx.prepare("SELECT entry_json FROM remote_journal_outbox WHERE remote_epoch=?1 AND entry_json IS NOT NULL ORDER BY canonical_key LIMIT ?2")?;
            stmt.query_map(params![epoch, JOURNAL_ENTRIES], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?
        };
        if entries.is_empty() {
            tx.commit()?;
            return Ok(None);
        }
        for entry in entries {
            chunk.entries.push(serde_json::from_str(&entry)?);
            if serde_json::to_vec(&chunk)?.len() > JOURNAL_LIMIT {
                chunk.entries.pop();
                break;
            }
        }
        ensure!(!chunk.entries.is_empty(), "remote journal entry exceeds chunk limit");
        let body = serde_json::to_vec(&chunk)?;
        tx.execute("UPDATE remote_writer_state SET pending_seq=?2,pending_journal_json=?3 WHERE remote_epoch=?1",params![epoch,seq,body])?;
        tx.commit()?;
        Ok(Some(PendingJournal { writer, seq, body, writer_registered }))
    }

    pub(crate) fn confirm_journal(&self, epoch: &str, pending: &PendingJournal) -> Result<()> {
        let chunk: JournalChunk = serde_json::from_slice(&pending.body)?;
        let chunk_digest = digest(&pending.body);
        let tx = self.conn.unchecked_transaction()?;
        let mut all_cached = true;
        for entry in &chunk.entries {
            let (table, canonical) = if entry.kind == "revision" {
                ("sync_revisions", format!("v1/revisions/{}.json", entry.digest))
            } else {
                ("sync_objects", format!("v1/metadata/{}.json", entry.digest))
            };
            if all_cached {
                let exists: bool = tx.query_row(
                    &format!("SELECT EXISTS(SELECT 1 FROM {table} WHERE digest=?1)"),
                    [&entry.digest],
                    |r| r.get(0),
                )?;
                if !exists {
                    all_cached = false;
                }
            }
            tx.execute(
                "DELETE FROM remote_journal_outbox WHERE remote_epoch=?1 AND canonical_key=?2",
                params![epoch, canonical],
            )?;
        }
        ensure!(tx.execute("UPDATE remote_writer_state SET next_seq=next_seq+1,prev_digest=?4,writer_registered=1,pending_seq=NULL,pending_journal_json=NULL WHERE remote_epoch=?1 AND writer_epoch=?2 AND next_seq=?3",params![epoch,pending.writer,pending.seq,&chunk_digest])?==1,"remote writer state changed");
        if all_cached
            && chunk.writer_epoch == pending.writer
            && chunk.seq == pending.seq
            && self.journal_cursor(epoch, &pending.writer)?
                == (pending.seq, chunk.prev_digest.clone())
        {
            tx.execute(
                "INSERT INTO remote_reader_state VALUES (?1,?2,?3,?4,unixepoch()*1000) ON CONFLICT(remote_epoch,writer_epoch) DO UPDATE SET next_seq=excluded.next_seq,last_digest=excluded.last_digest,updated_at=excluded.updated_at",
                params![epoch, pending.writer, pending.seq + 1, &chunk_digest],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn rotate_journal_writer(&self, epoch: &str) -> Result<()> {
        self.conn.execute("UPDATE remote_writer_state SET writer_epoch=?2,next_seq=1,prev_digest=NULL,writer_registered=0,pending_seq=NULL,pending_journal_json=NULL WHERE remote_epoch=?1",params![epoch,uuid::Uuid::new_v4().to_string()])?;
        Ok(())
    }

    pub(crate) fn journal_cursor(
        &self,
        epoch: &str,
        writer: &str,
    ) -> Result<(u64, Option<String>)> {
        Ok(self.conn.query_row("SELECT next_seq,last_digest FROM remote_reader_state WHERE remote_epoch=?1 AND writer_epoch=?2",params![epoch,writer],|r|Ok((r.get(0)?,r.get(1)?))).optional()?.unwrap_or((1,None)))
    }

    pub(crate) fn commit_journal_read(
        &self,
        epoch: &str,
        chunk: &JournalChunk,
        hash: &str,
        objects: &[(String, JournalObject)],
    ) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        let cursor = self.journal_cursor(epoch, &chunk.writer_epoch)?;
        ensure!(cursor == (chunk.seq, chunk.prev_digest.clone()), "remote reader state changed");
        let generation: i64 = tx.query_row(
            "SELECT COALESCE(MAX(confirmed_generation),1) FROM remote_presence WHERE remote_epoch=?1",
            [epoch],
            |r| r.get(0),
        )?;
        let entries_by_canonical: HashMap<String, &JournalEntry> = chunk
            .entries
            .iter()
            .map(|entry| {
                let canonical = if entry.kind == "revision" {
                    format!("v1/revisions/{}.json", entry.digest)
                } else {
                    format!("v1/metadata/{}.json", entry.digest)
                };
                (canonical, entry)
            })
            .collect();
        for (key, object) in objects {
            self.cache_encoded(
                key,
                &std::fs::read(&object.raw_path)?,
                Some(&std::fs::read(&object.stored_path)?),
            )?;
            if let Some(entry) = entries_by_canonical.get(key) {
                tx.execute(
                    "INSERT INTO remote_presence VALUES (?1,?2,?3,?4,?5,?6) ON CONFLICT(remote_epoch,canonical_key) DO UPDATE SET physical_key=excluded.physical_key,size=excluded.size,base_digest=excluded.base_digest,confirmed_generation=excluded.confirmed_generation",
                    params![epoch, key, &entry.key, entry.wire_size, entry.base.as_deref(), generation],
                )?;
                if entry.kind == "revision" {
                    tx.execute(
                        "UPDATE sync_revisions SET payload_state='FULL_ACKED' WHERE digest=?1 AND payload_state!='FULL_ACKED'",
                        [&entry.digest],
                    )?;
                }
                tx.execute(
                    "DELETE FROM remote_outbox WHERE remote_epoch=?1 AND canonical_key=?2",
                    params![epoch, key],
                )?;
            }
        }
        tx.execute("INSERT INTO remote_reader_state VALUES (?1,?2,?3,?4,unixepoch()*1000) ON CONFLICT(remote_epoch,writer_epoch) DO UPDATE SET next_seq=excluded.next_seq,last_digest=excluded.last_digest,updated_at=excluded.updated_at",params![epoch,chunk.writer_epoch,chunk.seq+1,hash])?;
        tx.commit()?;
        Ok(())
    }
}
