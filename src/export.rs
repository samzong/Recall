use std::collections::{HashMap, HashSet};
use std::io::{BufWriter, Seek, Write};

use anyhow::{Result, anyhow};
use serde::Serialize;

use crate::adapters;
use crate::db::search::{ThreadRoleFilter, TimeRange};
use crate::db::store::Store;
use crate::project_scope::ProjectScope;
use crate::query::{parse_time_range, resolve_source_filter};
use crate::types::{
    Message, Session, SessionEventRecord, SessionTopology, SessionUsageEventRecord,
};

pub(crate) const RECORD_SCHEMA_VERSION: u32 = 7;
const RECORD_TYPE: &str = "session";

#[derive(Clone, Copy)]
pub(crate) struct ExportIncludes {
    pub(crate) messages: bool,
    pub(crate) usage: bool,
    pub(crate) usage_ownership: bool,
    pub(crate) events: bool,
}

impl ExportIncludes {
    pub(crate) fn full() -> Self {
        Self { messages: true, usage: true, events: true, usage_ownership: false }
    }
}

#[derive(Clone, Copy, Debug, Default, clap::ValueEnum)]
pub(crate) enum MessageMode {
    #[default]
    All,
    None,
}

pub(crate) struct ExportOptions {
    pub(crate) session_ids: Vec<String>,
    pub(crate) sources: Option<Vec<String>>,
    pub(crate) time_range: TimeRange,
    pub(crate) scope: ProjectScope,
    pub(crate) thread_role: Option<ThreadRoleFilter>,
    pub(crate) limit: Option<usize>,
    pub(crate) includes: ExportIncludes,
}

#[allow(clippy::too_many_arguments)]
#[cfg(test)]
pub(crate) fn run_cli(
    store: &Store,
    writer: impl Write,
    source_filter: Option<&str>,
    time_filter: Option<&str>,
    project_filter: Option<&str>,
    thread_role: Option<ThreadRoleFilter>,
    limit: usize,
    include_filter: Option<&str>,
    messages: MessageMode,
    with_scope: bool,
) -> Result<()> {
    run_cli_with_policy(
        store,
        writer,
        source_filter,
        time_filter,
        project_filter,
        thread_role,
        limit,
        include_filter,
        messages,
        with_scope,
        false,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn run_cli_with_policy(
    store: &Store,
    mut writer: impl Write,
    source_filter: Option<&str>,
    time_filter: Option<&str>,
    project_filter: Option<&str>,
    thread_role: Option<ThreadRoleFilter>,
    limit: usize,
    include_filter: Option<&str>,
    messages: MessageMode,
    with_scope: bool,
    reject_secrets: bool,
) -> Result<()> {
    let time_range = parse_time_range(time_filter)?;
    let sources = adapters::source_labels();
    let scope = store.resolve_scope(project_filter)?.announce();
    let options = ExportOptions {
        session_ids: Vec::new(),
        sources: resolve_source_filter(source_filter, &sources)?,
        time_range,
        scope,
        thread_role,
        limit: if limit == 0 { None } else { Some(limit) },
        includes: {
            let mut includes = if matches!(messages, MessageMode::None) {
                match include_filter {
                    Some(include) => apply_include_filter(
                        ExportIncludes {
                            messages: false,
                            usage: false,
                            events: false,
                            usage_ownership: false,
                        },
                        include,
                    )?,
                    None => ExportIncludes::full(),
                }
            } else {
                parse_export_includes(include_filter)?
            };
            if matches!(messages, MessageMode::None) {
                includes.messages = false;
            }
            includes
        },
    };
    write_jsonl_with_policy(store, &options, &mut writer, reject_secrets, with_scope)
}

pub(crate) fn scope_envelope(options: &ExportOptions) -> serde_json::Value {
    let mut scope = options.scope.envelope();
    scope["sources"] = serde_json::json!(options.sources);
    scope["time"] = serde_json::json!(match options.time_range {
        TimeRange::Today => "today",
        TimeRange::Week => "7d",
        TimeRange::Month => "30d",
        TimeRange::All => "all",
    });
    scope["thread_role"] = serde_json::json!(options.thread_role.map(|role| role.as_str()));
    scope["limit"] = serde_json::json!(options.limit);
    scope
}

pub(crate) fn write_scope_record<W: Write>(options: &ExportOptions, mut writer: W) -> Result<()> {
    serde_json::to_writer(
        &mut writer,
        &serde_json::json!({
            "record_type": "scope",
            "protocol_version": crate::PROTOCOL_VERSION,
            "scope": scope_envelope(options),
        }),
    )?;
    writer.write_all(b"\n")?;
    Ok(())
}

pub(crate) fn parse_export_includes(include: Option<&str>) -> Result<ExportIncludes> {
    let Some(include) = include else {
        return Ok(ExportIncludes::full());
    };
    let includes = apply_include_filter(
        ExportIncludes { messages: false, usage: false, events: false, usage_ownership: false },
        include,
    )?;
    if !includes.messages {
        return Err(anyhow!("--include must include messages"));
    }
    Ok(includes)
}

pub(crate) fn apply_include_filter(
    mut includes: ExportIncludes,
    include: &str,
) -> Result<ExportIncludes> {
    for part in include.split(',').map(|part| part.trim().to_lowercase()) {
        match part.as_str() {
            "all" => {
                includes = ExportIncludes {
                    usage_ownership: includes.usage_ownership,
                    ..ExportIncludes::full()
                }
            }
            "metadata" | "" => {}
            "messages" => includes.messages = true,
            "usage" => includes.usage = true,
            "usage-ownership" => {
                includes.usage = true;
                includes.usage_ownership = true;
            }
            "events" => includes.events = true,
            _ => return Err(anyhow!("unknown include field: {part}")),
        }
    }
    Ok(includes)
}

#[derive(Serialize)]
struct ExportSessionRecord {
    schema_version: u32,
    record_type: &'static str,
    session: ExportSession,
    messages: Vec<ExportMessage>,
    usage_events: Vec<ExportUsageEvent>,
    events: Vec<SessionEventRecord>,
}

#[derive(Serialize)]
struct ExportUsageEvent {
    #[serde(flatten)]
    event: SessionUsageEventRecord,
    #[serde(skip_serializing_if = "Option::is_none")]
    is_counted: Option<bool>,
}

#[derive(Serialize)]
struct ExportSession {
    id: String,
    source: String,
    source_id: String,
    title: String,
    directory: Option<String>,
    repo_remote: Option<String>,
    repo_slug: Option<String>,
    repo_name: Option<String>,
    started_at: i64,
    updated_at: Option<i64>,
    message_count: u32,
    entrypoint: Option<String>,
    custom_title: Option<String>,
    summary: Option<String>,
    duration_minutes: Option<u32>,
    source_file_path: Option<String>,
    topology: SessionTopology,
}

#[derive(Serialize)]
struct ExportMessage {
    seq: u32,
    role: &'static str,
    timestamp: Option<i64>,
    content: String,
}

#[cfg(any(test, feature = "bench"))]
pub(crate) fn write_jsonl<W: Write>(
    store: &Store,
    options: &ExportOptions,
    writer: W,
) -> Result<()> {
    write_jsonl_with_policy(store, options, writer, false, false)
}

pub(crate) fn write_jsonl_with_policy<W: Write>(
    store: &Store,
    options: &ExportOptions,
    mut writer: W,
    reject_secrets: bool,
    with_scope: bool,
) -> Result<()> {
    let snapshot = store.conn.unchecked_transaction()?;
    let mut spool = BufWriter::new(tempfile::tempfile()?);
    let mut counted = if options.includes.usage_ownership {
        let mut ids = HashSet::new();
        visit_export_sessions(store, options, |session| {
            ids.insert(session.id);
            Ok(())
        })?;
        store.counted_usage_event_keys(&ids.iter().map(String::as_str).collect())?
    } else {
        HashMap::new()
    };
    visit_export_sessions(store, options, |session| {
        let keys = counted.remove(&session.id).unwrap_or_default();
        write_streamed_session(store, &mut spool, session, options.includes, &keys, reject_secrets)
    })?;
    spool.flush()?;
    snapshot.commit()?;
    if with_scope {
        write_scope_record(options, &mut writer)?;
    }
    let mut file = spool.into_inner()?;
    file.rewind()?;
    std::io::copy(&mut file, &mut writer)?;
    Ok(())
}

pub(crate) fn session_record_value(
    session: Session,
    topology: SessionTopology,
    messages: Vec<Message>,
    usage_events: Vec<SessionUsageEventRecord>,
    events: Vec<SessionEventRecord>,
) -> Result<serde_json::Value> {
    Ok(serde_json::to_value(build_session_record(
        session,
        topology,
        messages,
        usage_events,
        events,
    ))?)
}

fn visit_export_sessions(
    store: &Store,
    options: &ExportOptions,
    mut visit: impl FnMut(Session) -> Result<()>,
) -> Result<()> {
    if options.session_ids.is_empty() {
        store.visit_indexed_sessions(
            options.sources.as_deref(),
            options.time_range,
            &options.scope,
            options.thread_role,
            options.limit,
            0,
            crate::db::store::SessionListSort::Newest,
            visit,
        )
    } else {
        for id in &options.session_ids {
            let session =
                store.get_session_by_id(id)?.ok_or_else(|| anyhow!("session not found: {id}"))?;
            visit(session)?;
        }
        Ok(())
    }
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

fn visit_export_messages(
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
    mut visit: impl FnMut(SessionEventRecord) -> Result<()>,
) -> Result<()> {
    let mut stmt = store.conn.prepare(
        "SELECT event_seq,timestamp,kind,actor,name,status,target,message_seq,summary,
                source_path,source_event_id,tool_call_id,is_meta,visibility,attrs_json,parser_version,
                (SELECT json_group_array(json(evidence_json)) FROM
                    (SELECT evidence_json FROM event_files WHERE event_id = session_events.id ORDER BY position)),
                command_evidence_status, id
         FROM session_events WHERE session_id = ?1 ORDER BY event_seq ASC"
    )?;
    let rows = stmt.query_map([session_id], |row| {
        let (attrs_json, summary) =
            crate::db::event_store::payload::read(&store.conn, row.get(18)?)?;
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

fn write_array_item(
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

fn write_streamed_session(
    store: &Store,
    writer: &mut impl Write,
    session: Session,
    includes: ExportIncludes,
    counted: &HashSet<String>,
    reject_secrets: bool,
) -> Result<()> {
    let id = session.id.clone();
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
            visit_export_events(store, &id, |event| {
                crate::share::secrets::refuse(
                    &crate::share::secrets::scan_session(&session, &[], &[event], None),
                    None,
                )
            })?;
        }
    }
    let topology = store.session_topology(&id)?;
    let metadata = export_session(session.clone(), topology);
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
            let message = ExportMessage::from(message);
            scan_export_value(&id, &message, reject_secrets)?;
            write_array_item(writer, &message, &mut first)
        })?;
    }
    writer.write_all(b"],\"usage_events\":[")?;
    first = true;
    if includes.usage {
        store.visit_usage_events_for_session(&id, |event| {
            let is_counted = includes.usage_ownership.then(|| counted.contains(&event.event_key));
            let usage = ExportUsageEvent { event, is_counted };
            scan_export_value(&id, &usage, reject_secrets)?;
            write_array_item(writer, &usage, &mut first)
        })?;
    }
    writer.write_all(b"],\"events\":[")?;
    first = true;
    if includes.events {
        visit_export_events(store, &id, |event| {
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
            scan_export_value(&id, &event, reject_secrets)?;
            write_array_item(writer, &event, &mut first)
        })?;
    }
    writer.write_all(b"]}\n")?;
    Ok(())
}

fn build_session_record(
    session: Session,
    topology: SessionTopology,
    messages: Vec<Message>,
    usage_events: Vec<SessionUsageEventRecord>,
    events: Vec<SessionEventRecord>,
) -> ExportSessionRecord {
    ExportSessionRecord {
        schema_version: RECORD_SCHEMA_VERSION,
        record_type: RECORD_TYPE,
        session: export_session(session, topology),
        messages: messages.into_iter().map(Into::into).collect(),
        usage_events: usage_events
            .into_iter()
            .map(|event| ExportUsageEvent { event, is_counted: None })
            .collect(),
        events,
    }
}

fn export_session(session: Session, topology: SessionTopology) -> ExportSession {
    ExportSession {
        id: session.id,
        source: session.source,
        source_id: session.source_id,
        title: session.title,
        directory: session.directory,
        repo_remote: session.repo_remote,
        repo_slug: session.repo_slug,
        repo_name: session.repo_name,
        started_at: session.started_at,
        updated_at: session.updated_at,
        message_count: session.message_count,
        entrypoint: session.entrypoint,
        custom_title: session.custom_title,
        summary: session.summary,
        duration_minutes: session.duration_minutes,
        source_file_path: session.source_file_path,
        topology,
    }
}

impl From<Message> for ExportMessage {
    fn from(message: Message) -> Self {
        let role = message.role.as_str();
        Self { seq: message.seq, role, timestamp: message.timestamp, content: message.content }
    }
}

#[cfg(test)]
mod secret_tests;
