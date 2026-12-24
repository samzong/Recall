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

mod atif;
mod changes;
mod stream;
mod transform;
pub(crate) mod wait;

pub(crate) use atif::write_atif_v2;
pub(crate) use changes::{ChangeFields, write_changes};
use stream::write_streamed_session;
pub(crate) use transform::{ExportTransform, Shaper, parse_since_cursor};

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

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, clap::ValueEnum)]
pub(crate) enum ExportFormat {
    #[default]
    #[value(name = "recall-v7")]
    RecallV7,
    #[value(name = "atif-v2")]
    AtifV2,
}

#[derive(Clone, Copy, Debug, Default, clap::ValueEnum)]
pub(crate) enum MessageMode {
    #[default]
    All,
    None,
    Preview,
}

pub(crate) fn validate_format_flags(
    format: ExportFormat,
    changes: bool,
    since_cursor: Option<i64>,
    messages: MessageMode,
    with_scope: bool,
    include: Option<&str>,
) -> Result<()> {
    if format != ExportFormat::AtifV2 {
        return Ok(());
    }
    if changes {
        return Err(anyhow!("--format atif-v2 does not support --changes"));
    }
    if since_cursor.is_some() {
        return Err(anyhow!("--format atif-v2 does not support --since-cursor"));
    }
    match messages {
        MessageMode::All => {}
        MessageMode::None => {
            return Err(anyhow!("--format atif-v2 does not support --messages none"));
        }
        MessageMode::Preview => {
            return Err(anyhow!("--format atif-v2 does not support --messages preview"));
        }
    }
    if with_scope {
        return Err(anyhow!("--format atif-v2 does not support --with-scope"));
    }
    if include.is_some() {
        return Err(anyhow!("--format atif-v2 does not support --include"));
    }
    Ok(())
}

#[derive(Clone)]
pub(crate) struct ExportOptions {
    pub(crate) session_ids: Vec<String>,
    pub(crate) sources: Option<Vec<String>>,
    pub(crate) time_range: TimeRange,
    pub(crate) scope: ProjectScope,
    pub(crate) thread_role: Option<ThreadRoleFilter>,
    pub(crate) limit: Option<usize>,
    pub(crate) includes: ExportIncludes,
}

impl ExportOptions {
    fn without_limit(&self) -> Self {
        Self { limit: None, ..self.clone() }
    }
}

#[cfg(test)]
#[expect(clippy::too_many_arguments, reason = "Keep the existing command arguments together")]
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
    reject_secrets: bool,
    transform: ExportTransform,
) -> Result<()> {
    run_cli_with_format(
        store,
        writer,
        ExportFormat::RecallV7,
        source_filter,
        time_filter,
        project_filter,
        thread_role,
        limit,
        include_filter,
        messages,
        with_scope,
        reject_secrets,
        transform,
    )
}

#[expect(clippy::too_many_arguments, reason = "Keep the existing command arguments together")]
pub(crate) fn run_cli_with_format(
    store: &Store,
    mut writer: impl Write,
    format: ExportFormat,
    source_filter: Option<&str>,
    time_filter: Option<&str>,
    project_filter: Option<&str>,
    thread_role: Option<ThreadRoleFilter>,
    limit: usize,
    include_filter: Option<&str>,
    messages: MessageMode,
    with_scope: bool,
    reject_secrets: bool,
    mut transform: ExportTransform,
) -> Result<()> {
    validate_format_flags(
        format,
        false,
        transform.since_cursor,
        messages,
        with_scope,
        include_filter,
    )?;
    if format == ExportFormat::AtifV2 {
        let time_range = parse_time_range(time_filter)?;
        let sources = adapters::source_labels();
        let scope = store.resolve_exact_scope(project_filter)?.announce();
        let options = ExportOptions {
            session_ids: Vec::new(),
            sources: resolve_source_filter(source_filter, &sources)?,
            time_range,
            scope,
            thread_role,
            limit: if limit == 0 { None } else { Some(limit) },
            includes: ExportIncludes::full(),
        };
        return write_atif_v2(store, &options, &mut writer, reject_secrets, transform);
    }
    transform.message_previews = matches!(messages, MessageMode::Preview);
    let include_owned = include_filter.map(|include| {
        let mut kept = Vec::new();
        for part in include.split(',') {
            match part.trim().to_ascii_lowercase().as_str() {
                "events-hot" => transform.events_hot = true,
                "event-files" => transform.event_files = true,
                "skills" => transform.skills = true,
                _ => kept.push(part),
            }
        }
        if kept.iter().any(|part| matches!(part.trim().to_lowercase().as_str(), "events" | "all")) {
            transform.events_hot = false;
        }
        kept.join(",")
    });
    let include_filter = include_owned.as_deref();
    let time_range = parse_time_range(time_filter)?;
    let sources = adapters::source_labels();
    let scope = store.resolve_exact_scope(project_filter)?.announce();
    let options = ExportOptions {
        session_ids: Vec::new(),
        sources: resolve_source_filter(source_filter, &sources)?,
        time_range,
        scope,
        thread_role,
        limit: if limit == 0 { None } else { Some(limit) },
        includes: {
            let mut includes = if matches!(messages, MessageMode::All) {
                parse_export_includes(include_filter)?
            } else {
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
            };
            if !matches!(messages, MessageMode::All) {
                includes.messages = false;
            }
            if transform.events_hot {
                includes.events = true;
            }
            includes
        },
    };
    write_jsonl_with_transform(store, &options, &mut writer, reject_secrets, with_scope, transform)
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
    scope["thread_role"] =
        serde_json::json!(options.thread_role.map(super::db::search::ThreadRoleFilter::as_str));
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
    #[serde(skip_serializing_if = "Option::is_none")]
    git_branch: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    head_commit: Option<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    local_only: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    git_observations: Vec<crate::git_observations::GitCommandObservation>,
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
    writer: W,
    reject_secrets: bool,
    with_scope: bool,
) -> Result<()> {
    write_jsonl_with_transform(
        store,
        options,
        writer,
        reject_secrets,
        with_scope,
        ExportTransform::default(),
    )
}

pub(crate) fn write_jsonl_with_transform<W: Write>(
    store: &Store,
    options: &ExportOptions,
    mut writer: W,
    reject_secrets: bool,
    with_scope: bool,
    transform: ExportTransform,
) -> Result<()> {
    let snapshot = store.conn.unchecked_transaction()?;
    if transform.skills {
        anyhow::ensure!(
            store.conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM background_job_state WHERE job = ?1 AND phase = 'done')
                 AND NOT EXISTS(SELECT 1 FROM skill_dirty_sessions)",
                [crate::db::schema::SKILL_USAGE_JOB], |row| row.get::<_, bool>(0))?,
            "The skill index is incomplete. Run recall sync and retry after indexing finishes."
        );
    }
    let mut spool = BufWriter::new(tempfile::tempfile()?);
    let cursor_sessions = match transform.since_cursor {
        Some(cursor) => Some(collect_cursor_sessions(store, options, cursor)?),
        None => None,
    };
    let prefetched = cursor_sessions.as_ref().map(|(sessions, _)| sessions.as_slice());
    let mut counted = if options.includes.usage_ownership {
        let mut ids = HashSet::new();
        visit_sessions(store, options, prefetched, |session| {
            ids.insert(session.id);
            Ok(())
        })?;
        store.counted_usage_event_keys(&ids.iter().map(String::as_str).collect())?
    } else {
        HashMap::new()
    };
    visit_sessions(store, options, prefetched, |session| {
        let keys = counted.remove(&session.id).unwrap_or_default();
        write!(
            spool,
            "{{\"schema_version\":{RECORD_SCHEMA_VERSION},\"record_type\":\"{RECORD_TYPE}\""
        )?;
        write_streamed_session(
            store,
            &mut spool,
            &session,
            options.includes,
            &keys,
            reject_secrets,
            transform,
        )
    })?;
    spool.flush()?;
    snapshot.commit()?;
    if with_scope {
        write_scope_record(options, &mut writer)?;
    }
    let mut file = spool.into_inner()?;
    file.rewind()?;
    std::io::copy(&mut file, &mut writer)?;
    if let Some((_, cursor)) = cursor_sessions {
        serde_json::to_writer(
            &mut writer,
            &serde_json::json!({
                "record_type": "cursor",
                "protocol_version": crate::PROTOCOL_VERSION,
                "cursor": cursor.to_string(),
            }),
        )?;
        writer.write_all(b"\n")?;
    }
    Ok(())
}

fn visit_sessions(
    store: &Store,
    options: &ExportOptions,
    prefetched: Option<&[Session]>,
    mut visit: impl FnMut(Session) -> Result<()>,
) -> Result<()> {
    match prefetched {
        Some(sessions) => {
            for session in sessions {
                visit(session.clone())?;
            }
            Ok(())
        }
        None => visit_export_sessions(store, options, visit),
    }
}

fn collect_cursor_sessions(
    store: &Store,
    options: &ExportOptions,
    cursor: i64,
) -> Result<(Vec<Session>, i64)> {
    let mut candidates = Vec::new();
    visit_export_sessions(store, &options.without_limit(), |session| {
        let meta = store.team_meta(&session.id)?;
        if !meta.team_retracted && meta.mutation_seq > cursor {
            candidates.push((meta.mutation_seq, session));
        }
        Ok(())
    })?;
    candidates.sort_by(|a, b| (a.0, &a.1.id).cmp(&(b.0, &b.1.id)));
    if let Some(limit) = options.limit {
        candidates.truncate(limit);
    }
    let next = candidates.last().map_or(cursor, |(seq, _)| *seq);
    Ok((candidates.into_iter().map(|(_, session)| session).collect(), next))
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
        git_branch: None,
        head_commit: None,
        local_only: false,
        git_observations: Vec::new(),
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
