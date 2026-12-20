use anyhow::{Context, Result, ensure};
use rmcp::schemars;
use rusqlite::{OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::adapters::cursor::read_content_evidence;
use crate::db::event_store::EventReference;
use crate::db::message_store::json_escaped_char_bytes;
use crate::db::store::Store;

const READ_BUDGET: usize = 64 * 1024 * 1024;

#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub(crate) enum EvidencePart {
    #[default]
    Payload,
    Before,
    After,
}

#[derive(Debug, Serialize, Deserialize)]
struct EvidenceCursor {
    version: u8,
    event_ref: EventReference,
    content_digest: String,
    part: EvidencePart,
    byte_offset: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    max_bytes: Option<usize>,
}

#[derive(Debug, Serialize)]
pub(crate) struct EvidencePage {
    event_ref: String,
    part: EvidencePart,
    encoding: &'static str,
    byte_offset: usize,
    total_bytes: usize,
    data: String,
    content_digest: String,
    native_source_status: &'static str,
    next_cursor: Option<String>,
}

pub(crate) fn read(
    store: &Store,
    session_id: &str,
    reference: &str,
    part: EvidencePart,
    cursor: Option<&str>,
    max_bytes: Option<usize>,
) -> Result<EvidencePage> {
    ensure!(cursor.is_none_or(|s| s.len() <= 2048), "invalid evidence cursor");
    let cursor = cursor.map(serde_json::from_str::<EvidenceCursor>).transpose()?;
    let max_bytes =
        max_bytes.or_else(|| cursor.as_ref().and_then(|cursor| cursor.max_bytes)).unwrap_or(8800);
    ensure!((1024..=65536).contains(&max_bytes), "max_bytes must be between 1024 and 65536");
    ensure!(reference.len() <= 4096, "invalid event_ref");
    let reference: EventReference = serde_json::from_str(reference)?;
    ensure!(reference.version == 1, "unsupported event_ref version");
    let tx = store.conn.unchecked_transaction()?;
    let remaining = remaining_budget(&tx, session_id, &reference)?;
    let id = reference.event_id;
    let payload = crate::db::event_store::payload::read(&tx, id)?;
    let (data, native_source_status) = match part {
        EvidencePart::Payload => {
            (document(&tx, session_id, &reference, payload, remaining)?, "unverified")
        }
        EvidencePart::Before | EvidencePart::After => {
            let before = part == EvidencePart::Before;
            let content = native_content(&tx, id, payload.0.as_deref(), before, remaining)?;
            (content, "content_verified")
        }
    };
    let content_digest = format!("{:x}", Sha256::digest(data.as_bytes()));
    let offset = cursor.as_ref().map_or(0, |c| c.byte_offset);
    if let Some(cursor) = cursor {
        ensure!(cursor.version == 1 && cursor.part == part, "invalid evidence cursor");
        ensure!(
            cursor.event_ref == reference && cursor.content_digest == content_digest,
            "evidence cursor is stale; read the event again"
        );
        ensure!(data.is_char_boundary(offset), "invalid evidence cursor offset");
    }
    let page = EvidencePage {
        event_ref: serde_json::to_string(&reference)?,
        part,
        encoding: "utf-8",
        byte_offset: offset,
        total_bytes: data.len(),
        data: String::new(),
        content_digest,
        native_source_status,
        next_cursor: None,
    };
    page.fit(&data, reference, max_bytes)
}

const FIELDS: &[&str] = &[
    "event_seq",
    "timestamp",
    "kind",
    "actor",
    "name",
    "status",
    "target",
    "message_seq",
    "summary",
    "source_path",
    "source_event_id",
    "tool_call_id",
    "is_meta",
    "visibility",
    "attrs_json",
    "parser_version",
    "command_evidence_status",
];

fn remaining_budget(
    tx: &Transaction<'_>,
    session_id: &str,
    reference: &EventReference,
) -> Result<usize> {
    let lengths = FIELDS
        .iter()
        .filter(|field| !matches!(**field, "attrs_json" | "summary"))
        .map(|field| format!("COALESCE(length(CAST({field} AS BLOB)), 0)"))
        .collect::<Vec<_>>()
        .join(" + ");
    let bytes: usize = tx.query_row(
        &format!("SELECT {lengths} + CASE payload_state
            WHEN 0 THEN COALESCE(length(CAST(attrs_json AS BLOB)),0) + COALESCE(length(CAST(summary AS BLOB)),0)
            WHEN 1 THEN COALESCE((SELECT raw_bytes FROM session_event_payloads WHERE event_id=?1),0)
            ELSE 0 END + COALESCE((SELECT SUM(length(CAST(evidence_json AS BLOB))) FROM event_files WHERE event_id=?1),0)
            FROM session_events WHERE id = ?1 AND session_id = ?2
              AND EXISTS(SELECT 1 FROM file_history_state WHERE id = 1 AND index_id = ?3)"),
        params![reference.event_id, session_id, reference.index_id],
        |row| row.get(0),
    ).optional()?.context("event_ref is stale; query file_history again")?;
    ensure!(bytes <= (READ_BUDGET - 4096) / 6, "evidence_budget_exceeded");
    Ok(READ_BUDGET - 4096 - bytes * 6)
}

fn document(
    tx: &Transaction<'_>,
    session_id: &str,
    reference: &EventReference,
    (attrs_json, summary): (Option<String>, Option<String>),
    mut remaining: usize,
) -> Result<String> {
    let event_id = reference.event_id;
    let (anchor, call_id): (Option<u32>, Option<String>) = tx.query_row(
        "SELECT message_seq, tool_call_id FROM session_events WHERE id = ?1",
        [event_id],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    let mut related = Vec::new();
    if let Some(call_id) = call_id.as_deref().filter(|id| !id.trim().is_empty()) {
        let mut stmt = tx.prepare("SELECT id FROM session_events WHERE session_id = ?1 AND tool_call_id = ?2 AND id != ?3 ORDER BY event_seq")?;
        let mut related_ref = reference.clone();
        for row in
            stmt.query_map(params![session_id, call_id, event_id], |row| row.get::<_, i64>(0))?
        {
            related_ref.event_id = row?;
            let value = serde_json::to_string(&related_ref)?;
            ensure!(value.len() * 6 <= remaining, "evidence_budget_exceeded");
            remaining -= value.len() * 6;
            related.push(value);
        }
    }
    let fields = FIELDS.iter().map(|&field| match field {
        "is_meta" => "'is_meta', json(CASE is_meta WHEN 0 THEN 'false' WHEN 1 THEN 'true' ELSE 'null' END)".into(),
        "attrs_json" => "'attrs_json', ?4".into(),
        "summary" => "'summary', ?5".into(),
        _ => format!("'{field}', {field}"),
    }).collect::<Vec<_>>().join(", ");
    let discussion = anchor.map(|around_seq| serde_json::json!({"session_id":session_id,"around_seq":around_seq,"max_chars":6000}));
    let sql = format!(
        "SELECT json_object('event', json_object({fields}),
            'files', json((SELECT json_group_array(json(evidence_json)) FROM
                (SELECT evidence_json FROM event_files WHERE event_id = ?1 ORDER BY position))),
            'related_event_refs', json(?2), 'discussion', json(?3)) FROM session_events WHERE id = ?1"
    );
    let related = serde_json::to_string(&related)?;
    let discussion = serde_json::to_string(&discussion)?;
    Ok(tx.query_row(&sql, params![event_id, related, discussion, attrs_json, summary], |r| {
        r.get(0)
    })?)
}

fn native_content(
    tx: &Transaction<'_>,
    event_id: i64,
    attrs: Option<&str>,
    before: bool,
    mut remaining: usize,
) -> Result<String> {
    const MISSING: &str = "content_reference_not_recorded; read payload.related_event_refs and select the native result event_ref";
    let (source_id, bubble_id, call_id): (String, Option<String>, Option<String>) = tx
        .query_row(
            "SELECT e.source_id, e.source_event_id, e.tool_call_id
             FROM session_events e JOIN sessions s ON s.id = e.session_id
             WHERE e.id = ?1 AND s.is_import = 0 AND e.source = 'cursor'
               AND e.source_path = 'composer:' || e.source_id",
            [event_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?
        .context("source_unverified")?;
    let attrs = attrs.context(MISSING)?;
    let native: serde_json::Value = serde_json::from_str(attrs)?;
    let key = if before { "beforeContentId" } else { "afterContentId" };
    ensure!(native[key].is_string(), MISSING);
    let bubble_id = bubble_id.context("source_unverified")?;
    let call = call_id.as_deref();
    read_content_evidence(&source_id, &bubble_id, call, attrs, before, &mut remaining)
}

impl EvidencePage {
    fn fit(mut self, data: &str, reference: EventReference, max_bytes: usize) -> Result<Self> {
        let offset = self.byte_offset;
        let rest = &data[offset..];
        if rest.len() <= max_bytes {
            self.data.push_str(rest);
            if serde_json::to_vec(&self)?.len() <= max_bytes {
                return Ok(self);
            }
            self.data.clear();
        }
        let mut cursor = EvidenceCursor {
            version: 1,
            event_ref: reference,
            content_digest: self.content_digest.clone(),
            part: self.part,
            byte_offset: 0,
            max_bytes: Some(max_bytes),
        };
        self.next_cursor = Some(serde_json::to_string(&cursor)?);
        let mut size = serde_json::to_vec(&self)?.len();
        let extra_digits = data.len().max(1).ilog10() as usize;
        ensure!(size + extra_digits + 24 <= max_bytes, "max_bytes is too small for this event_ref");
        for (rel, ch) in rest.char_indices() {
            let end = offset + rel + ch.len_utf8();
            size += json_escaped_char_bytes(ch);
            if end == data.len() || size + end.ilog10() as usize > max_bytes {
                break;
            }
            cursor.byte_offset = end;
        }
        ensure!(cursor.byte_offset > offset, "max_bytes is too small for a UTF-8 character");
        self.data.push_str(&data[offset..cursor.byte_offset]);
        self.next_cursor = Some(serde_json::to_string(&cursor)?);
        ensure!(serde_json::to_vec(&self)?.len() <= max_bytes, "evidence response budget exceeded");
        Ok(self)
    }
}
