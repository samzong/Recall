use std::io::Read;

use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use sha2::{Digest, Sha256};

pub(crate) const JOB: &str = "event_payload_compression";

pub(crate) struct EncodedPayload {
    pub(crate) raw_bytes: i64,
    pub(crate) raw_digest: Vec<u8>,
    pub(crate) body: Vec<u8>,
}

pub(crate) fn encode(attrs: Option<&str>, summary: Option<&str>) -> Result<EncodedPayload> {
    Encoder::default().encode(attrs, summary)
}

#[derive(Default)]
pub(super) struct Encoder {
    compressor: Option<zstd::bulk::Compressor<'static>>,
    raw: Vec<u8>,
}

impl Encoder {
    pub(super) fn encode(
        &mut self,
        attrs: Option<&str>,
        summary: Option<&str>,
    ) -> Result<EncodedPayload> {
        let compressor = match &mut self.compressor {
            Some(compressor) => compressor,
            None => self.compressor.insert(zstd::bulk::Compressor::new(3)?),
        };
        self.raw.clear();
        serde_json::to_writer(&mut self.raw, &(attrs, summary))?;
        Ok(EncodedPayload {
            raw_bytes: i64::try_from(self.raw.len())?,
            raw_digest: Sha256::digest(&self.raw).to_vec(),
            body: compressor.compress(&self.raw)?,
        })
    }
}

pub(crate) fn insert(conn: &Connection, id: i64, payload: &EncodedPayload) -> Result<()> {
    conn.prepare_cached(
        "INSERT INTO session_event_payloads(event_id,codec_version,raw_bytes,raw_digest,body)
         VALUES (?1,1,?2,?3,?4)",
    )?
    .execute(params![id, payload.raw_bytes, payload.raw_digest, payload.body])?;
    Ok(())
}

pub(crate) fn read(
    conn: &Connection,
    id: i64,
) -> rusqlite::Result<(Option<String>, Option<String>)> {
    read_checked(conn, id).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(
            0,
            rusqlite::types::Type::Blob,
            format!("event {id} payload: {error:#}").into(),
        )
    })
}

fn read_checked(conn: &Connection, id: i64) -> Result<(Option<String>, Option<String>)> {
    let mut stmt = conn.prepare_cached(
        "SELECT e.payload_state,e.attrs_json,e.summary,p.codec_version,p.raw_bytes,p.raw_digest,p.body
         FROM session_events e LEFT JOIN session_event_payloads p ON p.event_id=e.id WHERE e.id=?1",
    )?;
    let mut rows = stmt.query([id])?;
    let row = rows.next()?.context("missing event")?;
    match row.get::<_, i64>(0)? {
        0 => Ok((row.get(1)?, row.get(2)?)),
        1 => {
            let codec: Option<i64> = row.get(3)?;
            ensure!(codec == Some(1), "missing payload or unsupported codec version {codec:?}");
            let raw_bytes: u64 = row.get(4)?;
            let digest: Vec<u8> = row.get(5)?;
            let body = row.get_ref(6)?.as_blob()?;
            let mut decoder = zstd::stream::read::Decoder::new(body)?;
            decoder.window_log_max(23)?;
            let mut raw = Vec::new();
            decoder.take(raw_bytes + 1).read_to_end(&mut raw)?;
            ensure!(raw.len() as u64 == raw_bytes, "payload length mismatch");
            ensure!(Sha256::digest(&raw).as_slice() == digest, "payload digest mismatch");
            Ok(serde_json::from_slice(&raw)?)
        }
        state => anyhow::bail!("unsupported payload state {state}"),
    }
}

impl super::Store {
    pub(crate) fn event_payload_compression_pending(&self) -> Result<bool> {
        Ok(self
            .conn
            .query_row(
                "SELECT phase != 'done' FROM background_job_state WHERE job=?1",
                [JOB],
                |row| row.get(0),
            )
            .optional()?
            .unwrap_or(false))
    }

    pub(crate) fn backfill_event_payload_compression_batch(&self) -> Result<bool> {
        ensure!(self.conn.is_autocommit(), "event compression requires no active transaction");
        let state: Option<(String, String)> = self
            .conn
            .query_row(
                "SELECT phase, COALESCE(detail,'{}') FROM background_job_state WHERE job=?1",
                [JOB],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let Some((phase, detail)) = state else { return Ok(false) };
        if phase == "done" {
            return Ok(false);
        }
        let parsed: serde_json::Value = serde_json::from_str(&detail)?;
        let cursor = parsed.get("cursor").and_then(serde_json::Value::as_i64).unwrap_or(0);
        let batch = {
            let mut stmt = self.conn.prepare(
                "SELECT id,attrs_json,summary FROM session_events
                 WHERE payload_state=0 AND id>?1 ORDER BY id LIMIT 128",
            )?;
            let mut rows = stmt.query([cursor])?;
            let mut batch = Vec::new();
            let mut bytes = 0i64;
            while let Some(row) = rows.next()? {
                let id: i64 = row.get(0)?;
                let attrs: Option<String> = row.get(1)?;
                let summary: Option<String> = row.get(2)?;
                let payload = encode(attrs.as_deref(), summary.as_deref())?;
                if !batch.is_empty() && bytes + payload.raw_bytes > 4 * 1024 * 1024 {
                    break;
                }
                bytes += payload.raw_bytes;
                batch.push((id, attrs, summary, payload));
                if bytes >= 4 * 1024 * 1024 {
                    break;
                }
            }
            batch
        };
        let tx = rusqlite::Transaction::new_unchecked(
            &self.conn,
            rusqlite::TransactionBehavior::Immediate,
        )?;
        let unchanged: bool = tx.query_row(
            "SELECT phase=?2 AND COALESCE(detail,'{}')=?3 FROM background_job_state WHERE job=?1",
            params![JOB, phase, detail],
            |row| row.get(0),
        )?;
        if !unchanged {
            return Ok(true);
        }
        let mut next_cursor = cursor;
        for (id, attrs, summary, payload) in &batch {
            let current: Option<(i64, Option<String>, Option<String>)> = tx
                .query_row(
                    "SELECT payload_state,attrs_json,summary FROM session_events WHERE id=?1",
                    [id],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .optional()?;
            if let Some((0, current_attrs, current_summary)) = current {
                if current_attrs != *attrs || current_summary != *summary {
                    break;
                }
                insert(&tx, *id, payload)?;
                tx.execute(
                    "UPDATE session_events SET attrs_json=NULL,summary=NULL,payload_state=1 WHERE id=?1",
                    [id],
                )?;
            }
            next_cursor = *id;
        }
        let done = batch.is_empty();
        tx.execute(
            "UPDATE background_job_state SET phase=?2,detail=?3,updated_at=unixepoch()*1000 WHERE job=?1",
            params![JOB, if done {"done"} else {"backfill"}, serde_json::json!({"cursor":next_cursor}).to_string()],
        )?;
        tx.commit()?;
        Ok(!done)
    }
}

#[cfg(test)]
mod tests;
