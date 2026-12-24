use std::collections::HashSet;
use std::io::Write;

use anyhow::Result;
use serde::Serialize;

use super::{
    ExportIncludes, ExportMessage, ExportTransform, ExportUsageEvent, Shaper, export_session,
};
use crate::db::store::Store;
use crate::types::{Message, Session, SessionEventRecord};

fn write_fields(writer: &mut impl Write, value: &impl Serialize, change_page: bool) -> Result<()> {
    fn redact(value: &mut serde_json::Value) {
        use serde_json::Value;
        match value {
            Value::String(s) => *s = crate::share::secrets::redact_text(s),
            Value::Object(map) => map.values_mut().for_each(redact),
            Value::Array(items) => items.iter_mut().for_each(redact),
            _ => {}
        }
    }
    if change_page {
        let mut value = serde_json::to_value(value)?;
        redact(&mut value);
        serde_json::to_writer(writer, &value)?;
    } else {
        serde_json::to_writer(writer, value)?;
    }
    Ok(())
}

fn scan_export_value(session_id: &str, value: &impl Serialize, reject_secrets: bool) -> Result<()> {
    if reject_secrets {
        crate::share::secrets::refuse(
            &crate::share::secrets::scan_json_output(session_id, &serde_json::to_value(value)?),
            None,
        )?;
    }
    Ok(())
}

pub(super) fn visit_export_messages(
    store: &Store,
    session_id: &str,
    mut visit: impl FnMut(Message) -> Result<()>,
) -> Result<()> {
    let mut stmt = store.conn.prepare(
        "SELECT role,content,timestamp,seq,response_id,model,truncated,original_bytes,is_compaction
         FROM messages WHERE session_id = ?1 ORDER BY seq",
    )?;
    let rows = stmt.query_map([session_id], |row| {
        Ok(Message {
            session_id: session_id.to_string(),
            role: row.get::<_, String>(0)?.parse().unwrap_or(crate::types::Role::User),
            content: row.get(1)?,
            timestamp: row.get(2)?,
            seq: row.get(3)?,
            response_id: row.get(4)?,
            model: row.get(5)?,
            truncated: row.get(6)?,
            original_bytes: row.get(7)?,
            is_compaction: row.get(8)?,
        })
    })?;
    for row in rows {
        visit(row?)?;
    }
    Ok(())
}

fn visit_export_events(
    store: &Store,
    session_id: &str,
    hot: bool,
    mut visit: impl FnMut(SessionEventRecord) -> Result<()>,
) -> Result<()> {
    let mut stmt = store.conn.prepare(
        "SELECT event_seq,timestamp,kind,actor,name,status,target,message_seq,summary,
                source_path,source_event_id,tool_call_id,is_meta,visibility,attrs_json,parser_version,
                (SELECT json_group_array(json(evidence_json)) FROM
                    (SELECT evidence_json FROM event_files WHERE event_id = session_events.id ORDER BY position)),
                command_evidence_status, id, exit_code, started_at, ended_at, error_message,
                truncated, original_bytes
         FROM session_events WHERE session_id = ?1 ORDER BY event_seq ASC",
    )?;
    let rows = stmt.query_map([session_id], |row| {
        let (attrs_json, summary) = if hot {
            (None, row.get(8)?)
        } else {
            crate::db::event_store::payload::read(&store.conn, row.get(18)?)?
        };
        Ok(SessionEventRecord {
            command_evidence_status: row
                .get::<_, Option<String>>(17)?
                .as_deref()
                .and_then(crate::types::CommandEvidenceStatus::parse),
            files: serde_json::from_str(&row.get::<_, String>(16)?).map_err(|error| {
                rusqlite::Error::FromSqlConversionFailure(
                    16,
                    rusqlite::types::Type::Text,
                    Box::new(error),
                )
            })?,
            event_seq: row.get(0)?,
            timestamp: row.get(1)?,
            kind: row.get(2)?,
            actor: row.get(3)?,
            name: row.get(4)?,
            status: row.get(5)?,
            target: row.get(6)?,
            message_seq: row.get(7)?,
            summary,
            source_path: row.get(9)?,
            source_event_id: row.get(10)?,
            tool_call_id: row.get(11)?,
            is_meta: row.get(12)?,
            visibility: row
                .get::<_, Option<String>>(13)?
                .as_deref()
                .and_then(crate::types::EvidenceVisibility::parse),
            attrs_json,
            parser_version: row.get(15)?,
            exit_code: row.get(19)?,
            started_at: row.get(20)?,
            ended_at: row.get(21)?,
            error_message: row.get(22)?,
            truncated: row.get(23)?,
            original_bytes: row.get(24)?,
        })
    })?;
    for row in rows {
        visit(row?)?;
    }
    Ok(())
}

pub(super) fn write_array_item(
    writer: &mut impl Write,
    value: &impl Serialize,
    first: &mut bool,
) -> Result<()> {
    if !*first {
        writer.write_all(b",")?;
    }
    *first = false;
    serde_json::to_writer(writer, value)?;
    Ok(())
}

#[derive(Serialize)]
struct EventFile {
    path: String,
    source: String,
    timestamp: Option<i64>,
}

#[derive(Serialize)]
struct Skill {
    raw_skill: String,
    signal: String,
    max_timestamp: Option<i64>,
}

#[derive(Serialize)]
struct MessagePreview {
    seq: u32,
    role: String,
    timestamp: Option<i64>,
    content: String,
    content_chars: usize,
    origin: Option<String>,
    source_kind: Option<String>,
}

fn preview_sql(store: &Store) -> Result<String> {
    let stmt = store.conn.prepare_cached("SELECT * FROM messages LIMIT 0")?;
    let origin = if stmt.column_index("origin").is_ok() { "origin" } else { "NULL" };
    let kind = if stmt.column_index("source_kind").is_ok() { "source_kind" } else { "NULL" };
    Ok(format!(
        "SELECT seq,role,timestamp,content,{origin},{kind} FROM messages WHERE session_id = ?1 ORDER BY seq"
    ))
}

pub(super) fn write_streamed_session(
    store: &Store,
    writer: &mut impl Write,
    session: &Session,
    includes: ExportIncludes,
    counted: &HashSet<String>,
    reject_secrets: bool,
    transform: ExportTransform,
) -> Result<()> {
    let id = session.id.clone();
    let shaper = Shaper::new(transform, session.directory.as_deref());
    if reject_secrets {
        crate::share::secrets::refuse(
            &crate::share::secrets::scan_session(session, &[], &[], None),
            None,
        )?;
        if !includes.messages {
            visit_export_messages(store, &id, |message| {
                crate::share::secrets::refuse(
                    &crate::share::secrets::scan_session(session, &[message], &[], None),
                    None,
                )
            })?;
        }
        if !includes.events {
            visit_export_events(store, &id, false, |event| {
                crate::share::secrets::refuse(
                    &crate::share::secrets::scan_session(session, &[], &[event], None),
                    None,
                )
            })?;
        }
    }
    let topology = store.session_topology(&id)?;
    let mut metadata = export_session(session.clone(), topology);
    let meta = store.team_meta(&id)?;
    metadata.git_branch = meta.git_branch;
    metadata.head_commit = meta.head_commit;
    metadata.local_only = meta.team_retracted;
    if includes.events || transform.since_cursor.is_some() {
        metadata.git_observations = store.git_observations(&id)?;
    }
    if transform.shapes_records() {
        metadata.directory =
            shaper.metadata_directory(metadata.directory.take(), metadata.repo_name.as_deref());
        if transform.strip_host_paths {
            metadata.source_file_path = None;
        }
        shaper.text(&mut metadata.title);
        shaper.opt_text(&mut metadata.custom_title);
        shaper.opt_text(&mut metadata.summary);
        shaper.opt_text(&mut metadata.git_branch);
        for observation in &mut metadata.git_observations {
            shaper.opt_text(&mut observation.branch);
        }
    }
    scan_export_value(&id, &metadata, reject_secrets)?;
    writer.write_all(b",\"session\":")?;
    write_fields(writer, &metadata, transform.change_page)?;
    writer.write_all(b",\"messages\":[")?;
    let mut first = true;
    if transform.message_previews {
        writer.write_all(b"],\"message_previews\":[")?;
        let mut stmt = store.conn.prepare_cached(&preview_sql(store)?)?;
        let mut rows = stmt.query([&id])?;
        while let Some(row) = rows.next()? {
            let mut message = MessagePreview {
                seq: row.get(0)?,
                role: row.get(1)?,
                timestamp: row.get(2)?,
                content: row.get(3)?,
                content_chars: 0,
                origin: row.get(4)?,
                source_kind: row.get(5)?,
            };
            shaper.text(&mut message.content);
            let text = message.content.split('\0').next().unwrap_or_default();
            message.content_chars = text.chars().count();
            let text = if message.role == "assistant" {
                text.trim_start_matches([' ', '\t', '\r', '\n'])
            } else {
                text
            };
            message.content =
                text[..text.char_indices().nth(512).map_or(text.len(), |(i, _)| i)].to_owned();
            shaper.text(&mut message.role);
            shaper.opt_text(&mut message.origin);
            shaper.opt_text(&mut message.source_kind);
            scan_export_value(&id, &message, reject_secrets)?;
            write_array_item(writer, &message, &mut first)?;
        }
    } else if includes.messages {
        visit_export_messages(store, &id, |message| {
            if reject_secrets {
                crate::share::secrets::refuse(
                    &crate::share::secrets::scan_session(
                        session,
                        std::slice::from_ref(&message),
                        &[],
                        None,
                    ),
                    None,
                )?;
            }
            let mut message = ExportMessage::from(message);
            shaper.text(&mut message.content);
            scan_export_value(&id, &message, reject_secrets)?;
            write_array_item(writer, &message, &mut first)
        })?;
    }
    writer.write_all(b"],\"usage_events\":[")?;
    first = true;
    if includes.usage {
        store.visit_usage_events_for_session(&id, |event| {
            let is_counted = includes.usage_ownership.then(|| counted.contains(&event.event_key));
            let mut usage = ExportUsageEvent { event, is_counted };
            if transform.events_hot {
                usage.event.raw_usage_json = None;
            }
            shaper.usage(&mut usage.event);
            scan_export_value(&id, &usage, reject_secrets)?;
            write_array_item(writer, &usage, &mut first)
        })?;
    }
    writer.write_all(b"],\"events\":[")?;
    first = true;
    if includes.events {
        visit_export_events(store, &id, transform.events_hot, |mut event| {
            if reject_secrets {
                crate::share::secrets::refuse(
                    &crate::share::secrets::scan_session(
                        session,
                        &[],
                        std::slice::from_ref(&event),
                        None,
                    ),
                    None,
                )?;
            }
            shaper.event(&mut event);
            scan_export_value(&id, &event, reject_secrets)?;
            if !first {
                writer.write_all(b",")?;
            }
            first = false;
            write_fields(writer, &event, transform.change_page)
        })?;
    }
    if transform.event_files {
        writer.write_all(b"],\"event_files\":[")?;
        first = true;
        let mut stmt = store.conn.prepare_cached(
            "SELECT f.path, e.source, e.timestamp, CASE WHEN ?2 THEN json_extract(f.evidence_json, '$.target.absolute_path') END,
                    CASE WHEN ?2 THEN json_extract(f.evidence_json, '$.cwd') END
             FROM session_events e JOIN event_files f ON f.event_id = e.id
             WHERE e.session_id = ?1 ORDER BY e.event_seq, f.position")?;
        let mut rows =
            stmt.query(rusqlite::params![id, transform.filter_event_files_to_project])?;
        while let Some(row) = rows.next()? {
            let Some(path) = shaper.event_file_path(
                row.get(0)?,
                row.get::<_, Option<String>>(3)?.as_deref(),
                row.get::<_, Option<String>>(4)?.as_deref(),
            ) else {
                continue;
            };
            let file = EventFile { path, source: row.get(1)?, timestamp: row.get(2)? };
            scan_export_value(&id, &file, reject_secrets)?;
            write_array_item(writer, &file, &mut first)?;
        }
    }
    if transform.skills {
        writer.write_all(b"],\"skills\":[")?;
        first = true;
        let mut stmt = store.conn.prepare_cached(
            "SELECT raw_skill, signal, max_timestamp FROM session_skill_usage
             WHERE session_id = ?1 ORDER BY raw_skill, signal",
        )?;
        let mut rows = stmt.query([&id])?;
        while let Some(row) = rows.next()? {
            let mut skill =
                Skill { raw_skill: row.get(0)?, signal: row.get(1)?, max_timestamp: row.get(2)? };
            shaper.text(&mut skill.raw_skill);
            scan_export_value(&id, &skill, reject_secrets)?;
            write_array_item(writer, &skill, &mut first)?;
        }
    }
    writer.write_all(b"]}\n")?;
    Ok(())
}
