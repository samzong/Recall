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
const EXPORT_IN_MEMORY_DB_LIMIT: usize = 8 * 1024 * 1024;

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
    repo_filter: Option<&str>,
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
        repo_filter,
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
    repo_filter: Option<&str>,
    thread_role: Option<ThreadRoleFilter>,
    limit: usize,
    include_filter: Option<&str>,
    messages: MessageMode,
    with_scope: bool,
    reject_secrets: bool,
) -> Result<()> {
    let time_range = parse_time_range(time_filter)?;
    let sources = adapters::source_labels();
    let scope = store.resolve_scope(project_filter, repo_filter)?.announce();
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
    let sessions = if options.session_ids.is_empty() {
        store.list_export_sessions(
            options.sources.as_deref(),
            options.time_range,
            &options.scope,
            options.thread_role,
            options.limit,
        )?
    } else {
        let mut sessions = Vec::with_capacity(options.session_ids.len());
        for session_id in &options.session_ids {
            let session = store
                .get_session_by_id(session_id)?
                .ok_or_else(|| anyhow!("session not found: {session_id}"))?;
            sessions.push(session);
        }
        sessions
    };

    let (records, mut spool) = collect_session_records(
        store,
        sessions,
        options.includes,
        !options.session_ids.is_empty(),
        reject_secrets,
    )?;
    if let Some(spool) = spool.as_mut() {
        spool.flush()?;
    }
    snapshot.commit()?;
    if with_scope {
        write_scope_record(options, &mut writer)?;
    }
    if let Some(spool) = spool {
        let mut file = spool.into_inner()?;
        file.rewind()?;
        std::io::copy(&mut file, &mut writer)?;
    } else {
        for record in records {
            write_session_record(&mut writer, &record)?;
        }
    }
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

fn collect_session_records(
    store: &Store,
    sessions: Vec<Session>,
    includes: ExportIncludes,
    force_spool: bool,
    reject_secrets: bool,
) -> Result<(Vec<ExportSessionRecord>, Option<BufWriter<std::fs::File>>)> {
    let page_count: usize = store.conn.query_row("PRAGMA page_count", [], |row| row.get(0))?;
    let page_size: usize = store.conn.query_row("PRAGMA page_size", [], |row| row.get(0))?;
    let mut records = Vec::new();
    let mut spool = (force_spool
        || page_count.saturating_mul(page_size) > EXPORT_IN_MEMORY_DB_LIMIT)
        .then(|| tempfile::tempfile().map(BufWriter::new))
        .transpose()?;
    let mut counted = if includes.usage_ownership && !sessions.is_empty() {
        store.counted_usage_event_keys(
            &sessions.iter().map(|session| session.id.as_str()).collect::<HashSet<_>>(),
        )?
    } else {
        HashMap::new()
    };
    for session in sessions {
        if reject_secrets {
            crate::share::secrets::refuse(
                &crate::share::secrets::scan_session(
                    &session,
                    &store.get_messages(&session.id)?,
                    &store.list_session_events_for_session(&session.id)?,
                    None,
                ),
                None,
            )?;
        }
        let topology = store.session_topology(&session.id)?;
        let messages =
            if includes.messages { store.get_messages(&session.id)? } else { Vec::new() };
        let usage_events = if includes.usage {
            store.list_usage_events_for_session(&session.id)?
        } else {
            Vec::new()
        };
        let events = if includes.events {
            store.list_session_events_for_session(&session.id)?
        } else {
            Vec::new()
        };
        let keys = counted.remove(&session.id).unwrap_or_default();
        let mut record = build_session_record(session, topology, messages, usage_events, events);
        if includes.usage_ownership {
            for usage in &mut record.usage_events {
                usage.is_counted = Some(keys.contains(&usage.event.event_key));
            }
        }
        if reject_secrets {
            crate::share::secrets::refuse(
                &crate::share::secrets::scan_json_output(
                    &record.session.id,
                    &serde_json::to_value(&record)?,
                ),
                None,
            )?;
        }
        if let Some(file) = spool.as_mut() {
            write_session_record(file, &record)?;
        } else {
            records.push(record);
        }
    }
    Ok((records, spool))
}

fn write_session_record<W: Write>(mut writer: W, record: &ExportSessionRecord) -> Result<()> {
    serde_json::to_writer(&mut writer, record)?;
    writer.write_all(b"\n")?;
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
