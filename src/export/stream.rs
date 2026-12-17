use std::collections::HashSet;
use std::io::Write;

use anyhow::Result;
use serde::Serialize;

use super::{
    ExportIncludes, ExportMessage, ExportTransform, ExportUsageEvent, RECORD_SCHEMA_VERSION,
    RECORD_TYPE, Shaper, export_session,
};
use crate::db::store::Store;
use crate::types::{Message, Session, SessionEventRecord};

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
        "SELECT role,content,timestamp,seq FROM messages WHERE session_id = ?1 ORDER BY seq",
    )?;
    let rows = stmt.query_map([session_id], |row| {
        Ok(Message {
            session_id: session_id.to_string(),
            role: row.get::<_, String>(0)?.parse().unwrap_or(crate::types::Role::User),
            content: row.get(1)?,
            timestamp: row.get(2)?,
            seq: row.get(3)?,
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
                command_evidence_status, id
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

pub(super) fn write_streamed_session(
    store: &Store,
    writer: &mut impl Write,
    session: Session,
    includes: ExportIncludes,
    counted: &HashSet<String>,
    reject_secrets: bool,
    transform: ExportTransform,
) -> Result<()> {
    let id = session.id.clone();
    let shaper = Shaper::new(transform, session.directory.as_deref());
    if reject_secrets {
        crate::share::secrets::refuse(
            &crate::share::secrets::scan_session(&session, &[], &[], None),
            None,
        )?;
        if !includes.messages {
            visit_export_messages(store, &id, |message| {
                crate::share::secrets::refuse(
                    &crate::share::secrets::scan_session(&session, &[message], &[], None),
                    None,
                )
            })?;
        }
        if !includes.events {
            visit_export_events(store, &id, false, |event| {
                crate::share::secrets::refuse(
                    &crate::share::secrets::scan_session(&session, &[], &[event], None),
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
    write!(
        writer,
        "{{\"schema_version\":{},\"record_type\":\"{}\",\"session\":",
        RECORD_SCHEMA_VERSION, RECORD_TYPE
    )?;
    serde_json::to_writer(&mut *writer, &metadata)?;
    writer.write_all(b",\"messages\":[")?;
    let mut first = true;
    if includes.messages {
        visit_export_messages(store, &id, |message| {
            if reject_secrets {
                crate::share::secrets::refuse(
                    &crate::share::secrets::scan_session(
                        &session,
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
                        &session,
                        &[],
                        std::slice::from_ref(&event),
                        None,
                    ),
                    None,
                )?;
            }
            shaper.event(&mut event);
            scan_export_value(&id, &event, reject_secrets)?;
            write_array_item(writer, &event, &mut first)
        })?;
    }
    writer.write_all(b"]}\n")?;
    Ok(())
}
