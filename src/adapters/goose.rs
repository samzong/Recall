use std::collections::HashSet;
use std::path::{Path, PathBuf};

use rusqlite::types::Value as SqlValue;
use rusqlite::{Connection, Row};
use serde_json::Value;
use tracing::{debug, warn};

use crate::adapters::AdapterSyncContext;
use crate::adapters::events;
use crate::adapters::opencode::{self, atif_meta as am};
use crate::adapters::{
    InventoryIssue, RawMessage, RawSession, ReconcilePlan, ResumeCommand, ScanSettings,
    SourceAdapter, SyncScanOutput, SyncScanResult, SyncScanStats, first_timestamp, last_timestamp,
};
use crate::types::{
    FileEvidence, FileOperation, ParentLink, ParentRelation, RawSessionEvent, RawUsageEvent, Role,
    ThreadRole,
};

const SOURCE: &str = "goose";
const USAGE_PARSER_VERSION: u32 = 1;
event_version!(3);
const METADATA_PARSER_VERSION: u32 = 3;
const MS_THRESHOLD: i64 = 10_000_000_000;

pub(crate) struct GooseAdapter;

struct SessionRow {
    id: String,
    working_dir: String,
    name: String,
    session_type: String,
    parent_session_id: Option<String>,
    extension_data: Option<String>,
    provider_name: Option<String>,
    model_config_json: Option<String>,
    created_at: Option<i64>,
    updated_at: Option<i64>,
    message_updated_at: Option<i64>,
}

impl SessionRow {
    fn freshness(&self) -> Option<i64> {
        match (self.updated_at, self.message_updated_at) {
            (Some(session), Some(message)) => Some(session.max(message)),
            (Some(session), None) => Some(session),
            (None, Some(message)) => Some(message),
            (None, None) => None,
        }
    }
}

struct MessageRow {
    record_id: i64,
    message_id: Option<String>,
    role: String,
    content_json: String,
    created_timestamp: Option<i64>,
    metadata_json: Option<String>,
}

struct UsageRow {
    id: i64,
    created_timestamp: Option<i64>,
    model: Option<String>,
    input_tokens: i64,
    output_tokens: i64,
    cache_read_tokens: i64,
    cache_write_tokens: i64,
}

impl SourceAdapter for GooseAdapter {
    fn id(&self) -> &str {
        SOURCE
    }

    fn label(&self) -> &str {
        "GS"
    }

    fn usage_parser_version(&self) -> Option<u32> {
        Some(USAGE_PARSER_VERSION)
    }

    fn resume_command(&self, source_id: &str) -> Option<ResumeCommand> {
        Some(ResumeCommand::new("goose", &["session", "--resume", "--session-id", source_id]))
    }

    fn scan(
        &self,
        context: &AdapterSyncContext,
        ScanSettings { since_ts, include_events, force }: ScanSettings,
    ) -> anyhow::Result<SyncScanOutput> {
        scan_db(open_goose_db()?, Some(context), since_ts, include_events, force)
    }
}

fn open_goose_db() -> anyhow::Result<Option<(Connection, PathBuf)>> {
    let Some(db_path) = resolve_db_path() else {
        return Ok(None);
    };
    let Some(conn) = opencode::open_readonly(&db_path)? else {
        return Ok(None);
    };
    Ok(Some((conn, db_path)))
}

fn resolve_db_path() -> Option<PathBuf> {
    resolve_db_path_from(
        std::env::var("GOOSE_PATH_ROOT").ok().as_deref(),
        std::env::var("XDG_DATA_HOME").ok().as_deref(),
        crate::dirs::home_dir(),
        std::env::var("APPDATA").ok().as_deref(),
    )
}

fn resolve_db_path_from(
    goose_path_root: Option<&str>,
    xdg_data_home: Option<&str>,
    home: Option<PathBuf>,
    appdata: Option<&str>,
) -> Option<PathBuf> {
    if let Some(root) = goose_path_root.map(str::trim).filter(|value| !value.is_empty()) {
        let root = PathBuf::from(root);
        if root.is_absolute() {
            let path = root.join("data/sessions/sessions.db");
            return path.exists().then_some(path);
        }
    }
    let mut candidates = Vec::new();
    if let Some(home) = home {
        let xdg = xdg_data_home
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map_or_else(|| home.join(".local/share"), PathBuf::from);
        candidates.push(xdg.join("goose/sessions/sessions.db"));
        candidates.push(home.join("Library/Application Support/Block/goose/sessions/sessions.db"));
    }
    if let Some(appdata) = appdata.map(str::trim).filter(|value| !value.is_empty()) {
        candidates.push(PathBuf::from(appdata).join("Block/goose/data/sessions/sessions.db"));
    }
    candidates.into_iter().find(|path| path.exists())
}

fn scan_db(
    opened: Option<(Connection, PathBuf)>,
    context: Option<&AdapterSyncContext>,
    since_ts: Option<i64>,
    include_events: bool,
    force: bool,
) -> anyhow::Result<SyncScanOutput> {
    let Some((conn, db_path)) = opened else {
        return Ok(unavailable_scan_result(context));
    };
    let snapshot = conn.unchecked_transaction()?;
    if !crate::adapters::sqlite_has_table(&snapshot, "sessions").unwrap_or(false)
        || !crate::adapters::sqlite_has_table(&snapshot, "messages").unwrap_or(false)
    {
        debug!("Goose sessions.db missing required tables, skipping");
        return Ok(unavailable_scan_result(context));
    }

    let incremental_context = if force { None } else { context };
    let since_ts = if force { None } else { since_ts };
    let existing = incremental_context.map(AdapterSyncContext::session_meta);
    let usage_state = incremental_context.map(AdapterSyncContext::usage_state);
    let event_state = incremental_context.map(AdapterSyncContext::event_state);
    let metadata_state = incremental_context.map(AdapterSyncContext::metadata_state);

    let (live, inventory_issues) = load_all_session_ids(&snapshot, &db_path)?;
    let rows =
        load_session_rows(&snapshot, context.and_then(AdapterSyncContext::target_source_id))?;
    let mut sessions = Vec::new();
    let mut stats = SyncScanStats::default();

    for row in rows {
        stats.candidates += 1;
        if !include_session_type(&row.session_type) {
            stats.rejected_before_parse += 1;
            continue;
        }
        let freshness = row.freshness();
        if since_ts.is_some_and(|cutoff| freshness.is_some_and(|updated_at| updated_at < cutoff)) {
            stats.filtered_sessions += 1;
            continue;
        }
        if existing.is_some_and(|existing| {
            existing.get(&row.id).is_some_and(|old| {
                old.updated_at == freshness
                    && crate::adapters::sync_state::session_state_is_current(
                        USAGE_PARSER_VERSION,
                        EVENT_PARSER_VERSION,
                        usage_state.and_then(|state| state.get(&row.id).copied()),
                        event_state.and_then(|state| state.get(&row.id).copied()),
                        freshness,
                        include_events,
                    )
                    && crate::adapters::sync_state::parser_state_is_current(
                        METADATA_PARSER_VERSION,
                        metadata_state.and_then(|state| state.get(&row.id).copied()),
                        freshness,
                    )
            })
        }) {
            stats.skipped_sessions += 1;
            continue;
        }
        match scan_session(&snapshot, &row, &db_path, include_events) {
            Ok(Some(raw)) => {
                stats.parsed += 1;
                sessions.push(raw);
            }
            Ok(None) => {}
            Err(err) => warn!("failed to parse Goose session {}: {err}", row.id),
        }
    }

    snapshot.commit()?;
    let reconcile = if inventory_issues.is_empty() {
        ReconcilePlan::CompleteLiveSet(live)
    } else {
        ReconcilePlan::PartialInventory(inventory_issues)
    };
    Ok(SyncScanOutput {
        scan: SyncScanResult { sessions, stats, observations: Vec::new() },
        reconcile: Some(reconcile),
    })
}

fn unavailable_scan_result(context: Option<&AdapterSyncContext>) -> SyncScanOutput {
    let result = SyncScanResult {
        sessions: Vec::new(),
        stats: SyncScanStats::default(),
        observations: Vec::new(),
    };
    if context.is_some_and(AdapterSyncContext::has_existing_sessions) {
        return SyncScanOutput {
            scan: result,
            reconcile: Some(ReconcilePlan::UnavailableInventory(Vec::new())),
        };
    }
    SyncScanOutput { scan: result, reconcile: None }
}

fn include_session_type(session_type: &str) -> bool {
    matches!(session_type, "user" | "scheduled" | "acp" | "sub_agent")
}

fn load_session_rows(conn: &Connection, target: Option<&str>) -> anyhow::Result<Vec<SessionRow>> {
    let columns = table_columns(conn, "sessions")?;
    let sql = format!(
        "SELECT id, working_dir, created_at, updated_at, {}, {}, {}, {}, {}, {},
                (SELECT MAX(created_timestamp) FROM messages WHERE session_id = sessions.id)
         FROM sessions WHERE (?1 IS NULL OR id = ?1)",
        col_or_lit(&columns, "name", "''"),
        col_or_lit(&columns, "session_type", "'user'"),
        col_or_null(&columns, "parent_session_id"),
        col_or_null(&columns, "extension_data"),
        col_or_null(&columns, "provider_name"),
        col_or_null(&columns, "model_config_json"),
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map([target], |row| {
        Ok(SessionRow {
            id: row.get(0)?,
            working_dir: row.get::<_, Option<String>>(1)?.unwrap_or_default(),
            created_at: sql_timestamp(row, 2),
            updated_at: sql_timestamp(row, 3),
            name: row.get::<_, Option<String>>(4)?.unwrap_or_default(),
            session_type: row.get::<_, Option<String>>(5)?.unwrap_or_else(|| "user".to_string()),
            parent_session_id: row.get(6)?,
            extension_data: row.get(7)?,
            provider_name: row.get(8)?,
            model_config_json: row.get(9)?,
            message_updated_at: sql_timestamp(row, 10),
        })
    })?;
    let mut sessions = Vec::new();
    for row in rows {
        match row {
            Ok(session) => sessions.push(session),
            Err(err) => warn!("skipping malformed Goose session row: {err}"),
        }
    }
    Ok(sessions)
}

fn load_all_session_ids(
    conn: &Connection,
    db_path: &Path,
) -> anyhow::Result<(HashSet<String>, Vec<InventoryIssue>)> {
    let mut stmt = conn.prepare("SELECT id FROM sessions")?;
    let rows = stmt.query_map([], |row| row.get(0))?;
    let mut ids = HashSet::new();
    let mut issues = Vec::new();
    for row in rows {
        match row {
            Ok(id) => {
                ids.insert(id);
            }
            Err(_) => issues.push(InventoryIssue {
                path: db_path.to_path_buf(),
                category: std::io::ErrorKind::InvalidData,
            }),
        }
    }
    Ok((ids, issues))
}

fn scan_session(
    conn: &Connection,
    session: &SessionRow,
    db_path: &Path,
    include_events: bool,
) -> anyhow::Result<Option<RawSession>> {
    let message_rows = load_message_rows(conn, &session.id)?;
    let usage_events = load_usage_events(conn, session, db_path)?;
    let fallback_model = model_from_config(session.model_config_json.as_deref())
        .or_else(|| usage_events.iter().find(|u| u.model != "unknown").map(|u| u.model.clone()));
    let mut messages = Vec::new();
    let mut events = Vec::new();

    for row in &message_rows {
        let meta = row.metadata_json.as_deref().and_then(|s| serde_json::from_str::<Value>(s).ok());
        let visible = meta.as_ref().and_then(|v| v["userVisible"].as_bool()).unwrap_or(true);
        let parts = match serde_json::from_str::<Vec<Value>>(&row.content_json) {
            Ok(parts) => parts,
            Err(err) => {
                warn!("skipping Goose message in {} with invalid content_json: {err}", session.id);
                continue;
            }
        };
        let timestamp = row.created_timestamp;
        let is_cmp = meta.as_ref().is_some_and(|m| {
            m["compactionSummary"] == true
                || m["isCompaction"] == true
                || m["compaction"] == true
                || matches!(m["kind"].as_str(), Some("compaction" | "summarization"))
        });
        if visible
            && let Some(role) = parse_role(&row.role)
            && let Some(content) = extract_text(&parts)
        {
            let (mut raw, mv) = (RawMessage::new(role, content, timestamp), [meta.as_ref()]);
            let resp_id = am::first_str(&mv, &["/response_id", "/responseId"])
                .or_else(|| non_empty_str(row.message_id.as_deref()));
            let u_model = timestamp.and_then(|ts| {
                usage_events.iter().find(|u| u.timestamp == ts && u.model != "unknown")
            });
            let mp = [
                "/inference/resolvedModel",
                "/inference/requestedModel",
                "/model",
                "/model_name",
                "/modelName",
            ];
            let model = am::first_str(&mv, &mp)
                .or_else(|| u_model.map(|u| u.model.clone()))
                .or_else(|| fallback_model.clone());
            am::apply_msg_meta(&mut raw, &mv, resp_id, model, is_cmp);
            messages.push(raw);
        }
        if include_events {
            for (part_index, part) in parts.iter().enumerate() {
                let context = events::EventContext {
                    event_seq: crate::adapters::sequence(events.len()),
                    timestamp,
                    source_path: db_path.to_str().map(str::to_string),
                    source_event_id: Some(format!(
                        "messages:{}:content:{part_index}",
                        row.record_id
                    )),
                    message_seq: visible
                        .then(|| messages.len().checked_sub(1))
                        .flatten()
                        .map(crate::adapters::sequence),
                    parser_version: EVENT_PARSER_VERSION,
                };
                if let Some(mut event) = parse_tool_event(part, context, &session.working_dir) {
                    if !visible {
                        event.visibility = Some(crate::types::EvidenceVisibility::Hidden);
                    }
                    event.attrs_json = Some(
                        serde_json::json!({
                            "message_id": row.message_id.as_deref(),
                            "content": part,
                            "metadata_json": row.metadata_json,
                        })
                        .to_string(),
                    );
                    events.push(event);
                }
            }
            if is_cmp && !visible {
                let ctx = events::EventContext {
                    event_seq: crate::adapters::sequence(events.len()),
                    timestamp,
                    source_path: db_path.to_str().map(str::to_string),
                    source_event_id: Some(format!("messages:{}:compaction", row.record_id)),
                    message_seq: None,
                    parser_version: EVENT_PARSER_VERSION,
                };
                let v = meta.as_ref().unwrap_or(&Value::Null);
                let mut ev = am::build_compaction(v, ctx, extract_text(&parts), goose_json_ts);
                ev.visibility = Some(crate::types::EvidenceVisibility::Hidden);
                events.push(ev);
            }
        }
    }

    if messages.is_empty() && usage_events.is_empty() && events.is_empty() {
        return Ok(None);
    }

    let started_at =
        first_timestamp(session.created_at, &messages, &usage_events, &events).unwrap_or(0);
    let updated_at =
        session.freshness().or_else(|| last_timestamp(None, &messages, &usage_events, &events));
    let directory = Some(session.working_dir.trim().to_string()).filter(|value| !value.is_empty());

    let mut raw = RawSession::search_only(
        session.id.clone(),
        directory,
        started_at,
        updated_at,
        None,
        messages,
    )
    .with_usage(usage_events, USAGE_PARSER_VERSION);
    raw.custom_title = Some(session.name.trim().to_string()).filter(|title| !title.is_empty());
    raw.metadata_parser_version = Some(METADATA_PARSER_VERSION);
    raw.refresh_session_on_metadata_backfill = true;
    raw.source_file_path = db_path.to_str().map(str::to_string);
    if let Some(p) =
        non_empty_str(session.parent_session_id.as_deref()).filter(|v| v != &session.id)
    {
        let aid = goose_parent_action_id(conn, session, &p);
        raw.thread_role = Some(ThreadRole::Subagent);
        raw.parent_links =
            vec![ParentLink::new(ParentRelation::Spawn, SOURCE, p).with_parent_action_id(aid)];
    }
    Ok(Some(if include_events { raw.with_events(events, EVENT_PARSER_VERSION) } else { raw }))
}

fn load_message_rows(conn: &Connection, session_id: &str) -> anyhow::Result<Vec<MessageRow>> {
    let columns = table_columns(conn, "messages")?;
    let order =
        if columns.contains("id") { "created_timestamp, id" } else { "created_timestamp, rowid" };
    let sql = format!(
        "SELECT {}, role, content_json, created_timestamp, {}, rowid
         FROM messages
         WHERE session_id = ?1
         ORDER BY {order}",
        col_or_null(&columns, "message_id"),
        col_or_null(&columns, "metadata_json"),
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(rusqlite::params![session_id], |row| {
        Ok(MessageRow {
            record_id: row.get(5)?,
            message_id: row.get(0)?,
            role: row.get(1)?,
            content_json: row.get(2)?,
            created_timestamp: sql_timestamp(row, 3),
            metadata_json: row.get(4)?,
        })
    })?;
    let mut messages = Vec::new();
    for row in rows {
        match row {
            Ok(message) => messages.push(message),
            Err(err) => warn!("skipping malformed Goose message row: {err}"),
        }
    }
    Ok(messages)
}

fn load_usage_events(
    conn: &Connection,
    session: &SessionRow,
    db_path: &Path,
) -> anyhow::Result<Vec<RawUsageEvent>> {
    if !crate::adapters::sqlite_has_table(conn, "usage_ledger").unwrap_or(false) {
        return Ok(Vec::new());
    }
    let columns = table_columns(conn, "usage_ledger")?;
    let sql = format!(
        "SELECT {}, created_timestamp, {}, {}, {}, {}, {}
         FROM usage_ledger
         WHERE session_id = ?1
         ORDER BY created_timestamp, {}",
        col_or_null(&columns, "id"),
        col_or_null(&columns, "model"),
        col_or_zero(&columns, "input_tokens"),
        col_or_zero(&columns, "output_tokens"),
        col_or_zero(&columns, "cache_read_tokens"),
        col_or_zero(&columns, "cache_write_tokens"),
        if columns.contains("id") { "id" } else { "rowid" },
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(rusqlite::params![session.id], |row| {
        Ok(UsageRow {
            id: row.get::<_, Option<i64>>(0)?.unwrap_or(0),
            created_timestamp: sql_timestamp(row, 1),
            model: row.get(2)?,
            input_tokens: row.get::<_, Option<i64>>(3)?.unwrap_or(0),
            output_tokens: row.get::<_, Option<i64>>(4)?.unwrap_or(0),
            cache_read_tokens: row.get::<_, Option<i64>>(5)?.unwrap_or(0),
            cache_write_tokens: row.get::<_, Option<i64>>(6)?.unwrap_or(0),
        })
    })?;
    let fallback_model = model_from_config(session.model_config_json.as_deref());
    let provider = session
        .provider_name
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("unknown");
    let source_path = db_path.to_str().map(str::to_string);
    let mut events = Vec::new();
    for row in rows {
        let row = match row {
            Ok(row) => row,
            Err(err) => {
                warn!("skipping malformed Goose usage row in {}: {err}", session.id);
                continue;
            }
        };
        if row.input_tokens <= 0
            && row.output_tokens <= 0
            && row.cache_read_tokens <= 0
            && row.cache_write_tokens <= 0
        {
            continue;
        }
        let model = row
            .model
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .or(fallback_model.as_deref())
            .unwrap_or("unknown");
        let timestamp =
            row.created_timestamp.or(session.updated_at).or(session.created_at).unwrap_or(0);
        let mut event = RawUsageEvent::observed(
            format!("ledger:{}", row.id),
            crate::adapters::sequence(events.len()),
            timestamp,
            USAGE_PARSER_VERSION,
        );
        event.model = model.to_string();
        event.provider = provider.to_string();
        event.input_tokens = row.input_tokens.max(0);
        event.output_tokens = row.output_tokens.max(0);
        event.cache_read_tokens = row.cache_read_tokens.max(0);
        event.cache_write_tokens = row.cache_write_tokens.max(0);
        event.source_path.clone_from(&source_path);
        event.raw_usage_json = Some(
            serde_json::json!({
                "id": row.id,
                "input_tokens": row.input_tokens,
                "output_tokens": row.output_tokens,
                "cache_read_tokens": row.cache_read_tokens,
                "cache_write_tokens": row.cache_write_tokens,
            })
            .to_string(),
        );
        events.push(event);
    }
    Ok(events)
}

fn parse_role(role: &str) -> Option<Role> {
    match role {
        "user" => Some(Role::User),
        "assistant" => Some(Role::Assistant),
        _ => None,
    }
}

fn extract_text(parts: &[Value]) -> Option<String> {
    let texts: Vec<&str> = parts.iter().filter_map(part_text).collect();
    if texts.is_empty() { None } else { Some(texts.join("\n")) }
}

fn part_text(part: &Value) -> Option<&str> {
    if part.get("type").and_then(Value::as_str) != Some("text") {
        return None;
    }
    let text = part.get("text").and_then(Value::as_str)?;
    if text.trim().is_empty() { None } else { Some(text) }
}

fn parse_tool_event(
    part: &Value,
    context: events::EventContext,
    directory: &str,
) -> Option<RawSessionEvent> {
    let mut event = match part.get("type").and_then(Value::as_str)? {
        "toolRequest" => {
            let call = part.get("toolCall")?;
            let value = call.get("value");
            let name = value.and_then(|value| value.get("name")).and_then(Value::as_str);
            let args = value.and_then(|value| value.get("arguments"));
            let mut event =
                events::tool_call_event(context, name.unwrap_or("tool").to_string(), args);
            event.name = name.map(str::to_string);
            event.status = (call.get("status").and_then(Value::as_str) == Some("error"))
                .then(|| "error".to_string());
            let sp = ["/startedAt", "/started_at", "/startTime"];
            event.started_at =
                am::first_ts(&[Some(part), Some(call)], &sp, goose_json_ts).or(event.timestamp);
            if event.status.as_deref() == Some("error") {
                am::apply_error(&mut event, &[Some(call), Some(part)], true, None);
            }
            am::apply_truncation(&mut event, &[Some(part), Some(call), value], None);
            event.kind = "tool_call".to_string();
            event.target = None;
            if let Some(args) = args {
                let operation = match name {
                    Some("developer__write" | "developer__edit") => Some(FileOperation::Write),
                    Some("developer__text_editor") => {
                        match args.get("command").and_then(Value::as_str) {
                            Some("view") => Some(FileOperation::Read),
                            Some("write" | "insert" | "undo_edit") => Some(FileOperation::Write),
                            Some("str_replace") if args.get("diff").is_none_or(Value::is_null) => {
                                Some(FileOperation::Write)
                            }
                            _ => None,
                        }
                    }
                    _ => None,
                };
                if let Some(operation) = operation
                    && let Some(path) = args.get("path").and_then(Value::as_str)
                    && !path.trim().is_empty()
                {
                    event.kind =
                        if operation == FileOperation::Read { "file_read" } else { "file_write" }
                            .to_string();
                    event.target = Some(path.to_string());
                    event.files.push(FileEvidence::call(
                        path.to_string(),
                        operation,
                        Some(directory.to_string()).filter(|cwd| !cwd.trim().is_empty()),
                    ));
                } else if name == Some("developer__shell") {
                    event.kind = "command".to_string();
                    event.target = args.get("command").and_then(Value::as_str).map(str::to_string);
                    if let Some(command) = event.target.as_deref() {
                        let (files, status) = events::shell_file_evidence(
                            command,
                            Some(directory).filter(|cwd| !cwd.trim().is_empty()),
                        );
                        event.files = files;
                        event.command_evidence_status = Some(status);
                    }
                }
            }
            event
        }
        "toolResponse" => {
            let result = part.get("toolResult");
            let value = result.and_then(|result| result.get("value"));
            let content = value.and_then(|value| {
                value.as_array().or_else(|| value.get("content").and_then(Value::as_array))
            });
            let summary = content.and_then(|content| extract_text(content)).or_else(|| {
                result
                    .and_then(|result| result.get("error"))
                    .and_then(Value::as_str)
                    .map(str::to_string)
            });
            let raw_len = summary.as_ref().map(String::len);
            let mut event = events::tool_result_event(context, None, summary.clone());
            event.status =
                match result.and_then(|result| result.get("status")).and_then(Value::as_str) {
                    Some("error") => Some("error"),
                    Some("success") => match value {
                        Some(Value::Array(_)) => Some("success"),
                        Some(Value::Object(value)) => match value.get("isError") {
                            Some(Value::Bool(true)) => Some("error"),
                            Some(Value::Bool(false)) | None => Some("success"),
                            _ => None,
                        },
                        _ => None,
                    },
                    _ => None,
                }
                .map(str::to_string);
            let vals = [Some(part), result, value];
            event.exit_code =
                am::extract_exit_code(&[value, result, Some(part)], summary.as_deref());
            let ep = ["/endedAt", "/ended_at", "/endTime", "/completedAt"];
            event.ended_at = am::first_ts(&vals, &ep, goose_json_ts).or(event.timestamp);
            event.started_at =
                am::first_ts(&vals, &["/startedAt", "/started_at", "/startTime"], goose_json_ts);
            if event.status.as_deref() == Some("error") {
                am::apply_error(&mut event, &[result, value, Some(part)], true, summary.as_deref());
            }
            am::apply_truncation(&mut event, &vals, raw_len);
            event
        }
        _ => return None,
    };
    event.tool_call_id = part.get("id").and_then(Value::as_str).map(str::to_string);
    event.attrs_json = Some(part.to_string());
    Some(event)
}

fn non_empty_str(raw: Option<&str>) -> Option<String> {
    raw.map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned)
}

fn goose_json_ts(value: &Value) -> Option<i64> {
    super::json_util::json_i64(Some(value))
        .map(normalize_ts)
        .or_else(|| value.as_str().and_then(parse_session_timestamp))
}

fn json_matches_id(v: &Value, id: &str) -> bool {
    let id_b = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-');
    match v {
        Value::String(s) => {
            s == id
                || (!id.is_empty()
                    && s.match_indices(id).any(|(i, _)| {
                        !s.as_bytes().get(i.wrapping_sub(1)).is_some_and(|&b| id_b(b))
                            && !s.as_bytes().get(i + id.len()).is_some_and(|&b| id_b(b))
                    }))
        }
        Value::Array(a) => a.iter().any(|x| json_matches_id(x, id)),
        Value::Object(m) => m.values().any(|x| json_matches_id(x, id)),
        _ => false,
    }
}

fn goose_parent_action_id(conn: &Connection, session: &SessionRow, parent: &str) -> Option<String> {
    let ext = session.extension_data.as_deref().and_then(|s| serde_json::from_str::<Value>(s).ok());
    let ptrs = ["/parent_tool_call_id", "/parentToolCallId", "/subagent/tool_call_id"];
    am::first_str(&[ext.as_ref()], &ptrs).or_else(|| {
        let q = "SELECT content_json FROM messages WHERE session_id = ?1 AND instr(content_json, ?2) > 0 ORDER BY created_timestamp, rowid";
        let mut stmt = conn.prepare(q).ok()?;
        let rows = stmt
            .query_map(rusqlite::params![parent, &session.id], |r| r.get::<_, String>(0))
            .ok()?;
        rows.flatten()
            .flat_map(|r| serde_json::from_str::<Vec<Value>>(&r).unwrap_or_default())
            .find_map(|p| {
                let ok = matches!(p["type"].as_str(), Some("toolRequest" | "toolResponse"))
                    && p.as_object().is_some_and(|m| {
                        m.iter().any(|(k, x)| {
                            k != "id" && k != "type" && json_matches_id(x, &session.id)
                        })
                    });
                ok.then(|| am::non_empty(p.get("id"))).flatten()
            })
    })
}

fn model_from_config(model_config_json: Option<&str>) -> Option<String> {
    let raw = model_config_json.map(str::trim).filter(|value| !value.is_empty())?;
    let value = serde_json::from_str::<Value>(raw).ok()?;
    am::first_str(&[Some(&value)], &["/model_name", "/modelName", "/model"])
}

fn sql_timestamp(row: &Row<'_>, idx: usize) -> Option<i64> {
    match row.get::<_, SqlValue>(idx) {
        Ok(SqlValue::Integer(value)) => Some(normalize_ts(value)),
        Ok(SqlValue::Real(value)) => super::json_util::timestamp_integer(value).map(normalize_ts),
        Ok(SqlValue::Text(value)) => parse_session_timestamp(&value),
        _ => None,
    }
}

fn normalize_ts(timestamp: i64) -> i64 {
    if timestamp.saturating_abs() > MS_THRESHOLD {
        timestamp
    } else {
        timestamp.saturating_mul(1000)
    }
}

fn parse_session_timestamp(raw: &str) -> Option<i64> {
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    if let Ok(value) = raw.parse::<i64>() {
        return Some(normalize_ts(value));
    }
    super::json_util::parse_rfc3339_ms(raw).or_else(|| super::json_util::naive_utc_ms(raw)).or_else(
        || {
            super::json_util::unix_millis(
                jiff::Timestamp::strptime(
                    "%F %T%.f%z",
                    super::json_util::limit_fraction(raw).as_ref(),
                )
                .ok()?,
                raw,
            )
        },
    )
}

fn table_columns(conn: &Connection, table: &str) -> anyhow::Result<HashSet<String>> {
    let mut stmt = conn.prepare(&format!("PRAGMA table_info({table})"))?;
    let rows = stmt.query_map([], |row| row.get::<_, String>(1))?;
    let mut columns = HashSet::new();
    for row in rows {
        columns.insert(row?);
    }
    Ok(columns)
}

fn col_or_null(columns: &HashSet<String>, name: &str) -> String {
    if columns.contains(name) { name.to_string() } else { format!("NULL AS {name}") }
}

fn col_or_zero(columns: &HashSet<String>, name: &str) -> String {
    if columns.contains(name) { name.to_string() } else { format!("0 AS {name}") }
}

fn col_or_lit(columns: &HashSet<String>, name: &str, lit: &str) -> String {
    if columns.contains(name) { name.to_string() } else { format!("{lit} AS {name}") }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adapters::test_support::{
        seed_empty_event_state, seed_empty_metadata_state, seed_empty_usage_state,
        store as setup_store,
    };
    use crate::types::FileEvidenceKind;
    use crate::types::Session;

    fn make_session(source_id: &str, updated_at: Option<i64>, message_count: u32) -> Session {
        Session {
            source: SOURCE.to_string(),
            source_id: source_id.to_string(),
            title: "existing".to_string(),
            directory: Some("/repo".to_string()),
            started_at: 100,
            updated_at,
            message_count,
            ..crate::types::test_support::session(&format!("local-{source_id}"))
        }
    }

    fn write_empty(path: &Path) {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(path, []).unwrap();
    }

    struct SessionSpec<'a> {
        id: &'a str,
        name: &'a str,
        session_type: &'a str,
        working_dir: &'a str,
        created_at: &'a str,
        updated_at: &'a str,
        parent: Option<&'a str>,
        provider: Option<&'a str>,
        model_config: Option<&'a str>,
    }

    impl Default for SessionSpec<'static> {
        fn default() -> Self {
            Self {
                id: "s1",
                name: "",
                session_type: "user",
                working_dir: "/repo",
                created_at: "100",
                updated_at: "200",
                parent: None,
                provider: None,
                model_config: None,
            }
        }
    }

    fn setup_goose_db(path: &Path) -> Connection {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        let conn = Connection::open(path).unwrap();
        conn.execute_batch(
            "
            CREATE TABLE sessions (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL DEFAULT '',
                session_type TEXT NOT NULL DEFAULT 'user',
                working_dir TEXT NOT NULL,
                created_at TIMESTAMP,
                updated_at TIMESTAMP,
                provider_name TEXT,
                model_config_json TEXT,
                parent_session_id TEXT
            );
            CREATE TABLE messages (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                message_id TEXT,
                session_id TEXT NOT NULL,
                role TEXT NOT NULL,
                content_json TEXT NOT NULL,
                created_timestamp INTEGER NOT NULL,
                metadata_json TEXT
            );
            CREATE TABLE usage_ledger (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                session_id TEXT NOT NULL,
                created_timestamp INTEGER NOT NULL,
                model TEXT,
                input_tokens INTEGER,
                output_tokens INTEGER,
                cache_read_tokens INTEGER,
                cache_write_tokens INTEGER
            );
            ",
        )
        .unwrap();
        conn
    }

    fn insert_session(conn: &Connection, spec: &SessionSpec<'_>) {
        conn.execute(
            "INSERT INTO sessions (
                id, name, session_type, working_dir, created_at, updated_at,
                parent_session_id, provider_name, model_config_json
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            rusqlite::params![
                spec.id,
                spec.name,
                spec.session_type,
                spec.working_dir,
                spec.created_at,
                spec.updated_at,
                spec.parent,
                spec.provider,
                spec.model_config
            ],
        )
        .unwrap();
    }

    fn insert_message(
        conn: &Connection,
        session_id: &str,
        role: &str,
        content_json: &str,
        created_timestamp: i64,
        metadata_json: Option<&str>,
    ) {
        conn.execute(
            "INSERT INTO messages (session_id, role, content_json, created_timestamp, metadata_json)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            rusqlite::params![session_id, role, content_json, created_timestamp, metadata_json],
        )
        .unwrap();
    }

    #[test]
    fn single_session_scan_filters_before_reading_messages() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("sessions.db");
        let conn = setup_goose_db(&path);
        for id in ["target", "other"] {
            insert_session(&conn, &SessionSpec { id, ..SessionSpec::default() });
            insert_message(&conn, id, "user", r#"[{"type":"text","text":"hello"}]"#, 100, None);
        }
        drop(conn);
        for (target, count) in [(None, 2), (Some("target"), 1), (Some("missing"), 0)] {
            let context = AdapterSyncContext::empty_for_test(SOURCE);
            let context = target.map(|id| context.restricted_to(id));
            let opened = opencode::open_readonly(&path).unwrap().map(|conn| (conn, path.clone()));
            let result = scan_db(opened, context.as_ref(), None, true, false).unwrap().scan;
            assert_eq!(result.sessions.len(), count);
            assert_eq!(result.stats.candidates as usize, count);
            assert!(result.sessions.iter().all(|s| target.is_none_or(|id| s.source_id == id)));
        }
    }

    #[test]
    fn goose_path_root_wins_when_absolute_and_present() {
        let root = tempfile::tempdir().unwrap();
        let db = root.path().join("data/sessions/sessions.db");
        write_empty(&db);
        let unused = root.path().join("unused-home");
        write_empty(&unused.join("Library/Application Support/Block/goose/sessions/sessions.db"));
        let resolved =
            resolve_db_path_from(Some(&root.path().to_string_lossy()), None, Some(unused), None)
                .unwrap();
        assert_eq!(resolved, db);
    }

    #[test]
    fn absolute_goose_path_root_does_not_fall_back() {
        let root = tempfile::tempdir().unwrap();
        let home = tempfile::tempdir().unwrap();
        write_empty(&home.path().join(".local/share/goose/sessions/sessions.db"));
        write_empty(
            &home.path().join("Library/Application Support/Block/goose/sessions/sessions.db"),
        );
        assert!(
            resolve_db_path_from(
                Some(&root.path().to_string_lossy()),
                None,
                Some(home.path().to_path_buf()),
                None,
            )
            .is_none()
        );
    }

    #[test]
    fn relative_goose_path_root_is_ignored() {
        let home = tempfile::tempdir().unwrap();
        let db = home.path().join(".local/share/goose/sessions/sessions.db");
        write_empty(&db);
        let resolved = resolve_db_path_from(
            Some("relative/root"),
            None,
            Some(home.path().to_path_buf()),
            None,
        )
        .unwrap();
        assert_eq!(resolved, db);
    }

    #[test]
    fn xdg_share_is_preferred_over_app_support() {
        let home = tempfile::tempdir().unwrap();
        let app_support =
            home.path().join("Library/Application Support/Block/goose/sessions/sessions.db");
        let xdg = home.path().join(".local/share/goose/sessions/sessions.db");
        write_empty(&app_support);
        write_empty(&xdg);
        let resolved =
            resolve_db_path_from(None, None, Some(home.path().to_path_buf()), None).unwrap();
        assert_eq!(resolved, xdg);
    }

    #[test]
    fn app_support_is_used_when_xdg_is_missing() {
        let home = tempfile::tempdir().unwrap();
        let app_support =
            home.path().join("Library/Application Support/Block/goose/sessions/sessions.db");
        write_empty(&app_support);
        let resolved =
            resolve_db_path_from(None, None, Some(home.path().to_path_buf()), None).unwrap();
        assert_eq!(resolved, app_support);
    }

    #[test]
    fn xdg_data_home_overrides_default_share() {
        let root = tempfile::tempdir().unwrap();
        let xdg = root.path().join("xdg-data");
        let db = xdg.join("goose/sessions/sessions.db");
        write_empty(&db);
        let resolved = resolve_db_path_from(
            None,
            Some(&xdg.to_string_lossy()),
            Some(PathBuf::from("/unused")),
            None,
        )
        .unwrap();
        assert_eq!(resolved, db);
    }

    #[test]
    fn appdata_block_goose_is_used_when_present() {
        let appdata = tempfile::tempdir().unwrap();
        let db = appdata.path().join("Block/goose/data/sessions/sessions.db");
        write_empty(&db);
        let resolved = resolve_db_path_from(
            None,
            None,
            Some(PathBuf::from("/no/such/home")),
            Some(&appdata.path().to_string_lossy()),
        )
        .unwrap();
        assert_eq!(resolved, db);
    }

    #[test]
    fn scan_extracts_text_usage_events_and_skips_hidden() {
        let root = tempfile::tempdir().unwrap();
        let db_path = root.path().join("sessions.db");
        let conn = setup_goose_db(&db_path);
        insert_session(
            &conn,
            &SessionSpec {
                id: "20250310_2",
                name: "seed title",
                created_at: "1741615822",
                updated_at: "1741615900",
                provider: Some("openrouter"),
                model_config: Some(r#"{"model_name":"gpt-4o"}"#),
                ..SessionSpec::default()
            },
        );
        insert_message(
            &conn,
            "20250310_2",
            "user",
            r#"[{"type":"text","text":"write hello"}]"#,
            1_741_615_822,
            None,
        );
        insert_message(
            &conn,
            "20250310_2",
            "assistant",
            r#"[{"type":"text","text":"done"},{"type":"toolRequest","id":"tool123","toolCall":{"status":"success","value":{"name":"developer__text_editor","arguments":{"path":"/repo/hello.txt","command":"write","file_text":"hello"}}}}]"#,
            1_741_615_823,
            None,
        );
        insert_message(
            &conn,
            "20250310_2",
            "user",
            r#"[{"type":"toolResponse","id":"tool123","toolResult":{"status":"success","value":{"content":[{"type":"text","text":"written"}],"isError":false}}}]"#,
            1_741_615_823,
            None,
        );
        insert_message(
            &conn,
            "20250310_2",
            "assistant",
            r#"[{"type":"text","text":"hidden"},{"type":"toolRequest","id":"hidden-shell","toolCall":{"status":"success","value":{"name":"developer__shell","arguments":{"command":"git restore -- hello.txt"}}}}]"#,
            1_741_615_824,
            Some(r#"{"userVisible":false}"#),
        );
        conn.execute(
            "INSERT INTO usage_ledger (
                session_id, created_timestamp, model, input_tokens, output_tokens,
                cache_read_tokens, cache_write_tokens
             ) VALUES ('20250310_2', 1741615823, 'gpt-4o', 12, 4, 2, 1)",
            [],
        )
        .unwrap();
        drop(conn);

        let opened = opencode::open_readonly(&db_path).unwrap().map(|conn| (conn, db_path.clone()));
        let result = scan_db(opened, None, None, true, false).unwrap();
        assert_eq!(result.scan.sessions.len(), 1);
        let raw = &result.scan.sessions[0];
        assert_eq!(raw.source_id, "20250310_2");
        assert_eq!(raw.directory.as_deref(), Some("/repo"));
        assert_eq!(raw.custom_title.as_deref(), Some("seed title"));
        assert_eq!(raw.started_at, 1_741_615_822_000);
        assert_eq!(raw.updated_at, Some(1_741_615_900_000));
        assert_eq!(raw.messages.len(), 2);
        assert_eq!(raw.messages[0].content, "write hello");
        assert_eq!(raw.messages[1].content, "done");
        assert_eq!(raw.messages[0].timestamp, Some(1_741_615_822_000));
        assert_eq!(raw.usage_events.len(), 1);
        assert_eq!(raw.usage_events[0].model, "gpt-4o");
        assert_eq!(raw.usage_events[0].provider, "openrouter");
        assert_eq!(raw.usage_events[0].input_tokens, 12);
        assert_eq!(raw.usage_events[0].output_tokens, 4);
        assert_eq!(raw.usage_events[0].cache_read_tokens, 2);
        assert_eq!(raw.usage_events[0].cache_write_tokens, 1);
        assert_eq!(raw.events.len(), 3);
        assert_eq!(raw.events[0].name.as_deref(), Some("developer__text_editor"));
        assert_eq!(raw.events[0].target.as_deref(), Some("/repo/hello.txt"));
        assert_eq!(raw.events[0].tool_call_id.as_deref(), Some("tool123"));
        assert_eq!(raw.events[1].tool_call_id, raw.events[0].tool_call_id);
        assert_eq!(raw.events[0].source_event_id.as_deref(), Some("messages:2:content:1"));
        assert_eq!(raw.events[1].source_event_id.as_deref(), Some("messages:3:content:0"));
        assert_eq!(raw.events[0].source_path.as_deref(), db_path.to_str());
        assert_eq!(raw.events[0].files[0].cwd.as_deref(), Some("/repo"));
        assert_eq!(raw.events[0].status, None);
        assert_eq!(raw.events[0].message_seq, Some(1));
        assert_eq!(raw.events[2].visibility, Some(crate::types::EvidenceVisibility::Hidden));
        assert_eq!(raw.events[2].message_seq, None);
        assert_eq!(raw.events[2].kind, "command");
        assert_eq!(raw.events[2].files[0].path, "hello.txt");
        assert_eq!(raw.events[2].files[0].cwd.as_deref(), Some("/repo"));
        assert_eq!(raw.events[2].files[0].kind, FileEvidenceKind::Command);
        assert_eq!(
            raw.events[2].command_evidence_status,
            Some(crate::types::CommandEvidenceStatus::Complete)
        );
        assert_eq!(raw.events[1].status.as_deref(), Some("success"));
        assert!(raw.events[1].files.is_empty());
        let native: Value =
            serde_json::from_str(raw.events[0].attrs_json.as_deref().unwrap()).unwrap();
        assert_eq!(
            native.pointer("/content/toolCall/status").and_then(Value::as_str),
            Some("success")
        );
        assert!(raw.thread_role.is_none());
    }

    #[test]
    fn scan_converts_millisecond_message_timestamps() {
        let root = tempfile::tempdir().unwrap();
        let db_path = root.path().join("sessions.db");
        let conn = setup_goose_db(&db_path);
        insert_session(
            &conn,
            &SessionSpec {
                created_at: "1741615822000",
                updated_at: "1741615823000",
                ..SessionSpec::default()
            },
        );
        insert_message(
            &conn,
            "s1",
            "user",
            r#"[{"type":"text","text":"hi"}]"#,
            1_741_615_822_000,
            None,
        );
        drop(conn);

        let opened = opencode::open_readonly(&db_path).unwrap().map(|conn| (conn, db_path.clone()));
        let raw = &scan_db(opened, None, None, false, false).unwrap().scan.sessions[0];
        assert_eq!(raw.started_at, 1_741_615_822_000);
        assert_eq!(raw.updated_at, Some(1_741_615_823_000));
        assert_eq!(raw.messages[0].timestamp, Some(1_741_615_822_000));
    }

    #[test]
    fn scan_skips_internal_session_types() {
        let root = tempfile::tempdir().unwrap();
        let db_path = root.path().join("sessions.db");
        let conn = setup_goose_db(&db_path);
        for (id, session_type) in [("h1", "hidden"), ("t1", "terminal"), ("g1", "gateway")] {
            insert_session(
                &conn,
                &SessionSpec { id, name: id, session_type, ..SessionSpec::default() },
            );
            insert_message(&conn, id, "user", r#"[{"type":"text","text":"nope"}]"#, 100, None);
        }
        insert_session(
            &conn,
            &SessionSpec { id: "u1", name: "keep", session_type: "acp", ..SessionSpec::default() },
        );
        insert_message(&conn, "u1", "user", r#"[{"type":"text","text":"keep"}]"#, 100, None);
        drop(conn);

        let opened = opencode::open_readonly(&db_path).unwrap().map(|conn| (conn, db_path.clone()));
        let result = scan_db(opened, None, None, false, false).unwrap();
        assert_eq!(result.scan.stats.rejected_before_parse, 3);
        assert_eq!(result.scan.sessions.len(), 1);
        assert_eq!(result.scan.sessions[0].source_id, "u1");
    }

    #[test]
    fn scan_links_subagent_parent() {
        let root = tempfile::tempdir().unwrap();
        let db_path = root.path().join("sessions.db");
        let conn = setup_goose_db(&db_path);
        insert_session(
            &conn,
            &SessionSpec {
                id: "child",
                name: "   ",
                session_type: "sub_agent",
                parent: Some("parent"),
                ..SessionSpec::default()
            },
        );
        insert_message(&conn, "child", "user", r#"[{"type":"text","text":"hello"}]"#, 100, None);
        drop(conn);

        let opened = opencode::open_readonly(&db_path).unwrap().map(|conn| (conn, db_path.clone()));
        let raw = &scan_db(opened, None, None, false, false).unwrap().scan.sessions[0];
        assert_eq!(raw.custom_title, None);
        assert_eq!(raw.thread_role, Some(ThreadRole::Subagent));
        assert_eq!(raw.parent_links[0].source, SOURCE);
        assert_eq!(raw.parent_links[0].source_id, "parent");
        assert_eq!(raw.parent_links[0].relation, ParentRelation::Spawn);
    }

    #[test]
    fn scan_without_usage_ledger_has_no_usage() {
        let root = tempfile::tempdir().unwrap();
        let db_path = root.path().join("sessions.db");
        let conn = Connection::open(&db_path).unwrap();
        conn.execute_batch(
            "
            CREATE TABLE sessions (
                id TEXT PRIMARY KEY,
                working_dir TEXT NOT NULL,
                created_at TIMESTAMP,
                updated_at TIMESTAMP
            );
            CREATE TABLE messages (
                session_id TEXT NOT NULL,
                role TEXT NOT NULL,
                content_json TEXT NOT NULL,
                created_timestamp INTEGER NOT NULL
            );
            INSERT INTO sessions (id, working_dir, created_at, updated_at)
            VALUES ('s1', '/repo', 100, 200);
            INSERT INTO messages (session_id, role, content_json, created_timestamp)
            VALUES ('s1', 'user', '[{\"type\":\"text\",\"text\":\"hi\"}]', 100);
            ",
        )
        .unwrap();
        drop(conn);

        let opened = opencode::open_readonly(&db_path).unwrap().map(|conn| (conn, db_path.clone()));
        let raw = &scan_db(opened, None, None, true, false).unwrap().scan.sessions[0];
        assert!(raw.usage_events.is_empty());
        assert_eq!(raw.messages[0].content, "hi");
    }

    #[test]
    fn incremental_scan_skips_current_metadata() {
        let root = tempfile::tempdir().unwrap();
        let db_path = root.path().join("sessions.db");
        let conn = setup_goose_db(&db_path);
        insert_session(&conn, &SessionSpec { name: "seed", ..SessionSpec::default() });
        insert_message(&conn, "s1", "user", r#"[{"type":"text","text":"hello"}]"#, 100, None);
        drop(conn);

        let store = setup_store();
        store.insert_session(&make_session("s1", Some(200_000), 1)).unwrap();
        seed_empty_usage_state(&store, SOURCE, "s1", USAGE_PARSER_VERSION, Some(200_000));
        seed_empty_event_state(&store, SOURCE, "s1", EVENT_PARSER_VERSION, Some(200_000));
        seed_empty_metadata_state(&store, SOURCE, "s1", METADATA_PARSER_VERSION);

        let opened = opencode::open_readonly(&db_path).unwrap().map(|conn| (conn, db_path.clone()));
        let result = scan_db(
            opened,
            Some(&AdapterSyncContext::from_store_for_test(&store, SOURCE).unwrap()),
            None,
            true,
            false,
        )
        .unwrap();
        assert_eq!(result.scan.stats.skipped_sessions, 1);
        seed_empty_event_state(&store, SOURCE, "s1", EVENT_PARSER_VERSION - 1, Some(200_000));
        let opened = opencode::open_readonly(&db_path).unwrap().map(|conn| (conn, db_path.clone()));
        let stale = scan_db(
            opened,
            Some(&AdapterSyncContext::from_store_for_test(&store, SOURCE).unwrap()),
            None,
            true,
            false,
        )
        .unwrap();
        assert_eq!(stale.scan.sessions.len(), 1);
        assert_eq!(stale.scan.sessions[0].event_parser_version, Some(EVENT_PARSER_VERSION));
        assert!(result.scan.sessions.is_empty());

        let opened = opencode::open_readonly(&db_path).unwrap().map(|conn| (conn, db_path));
        let forced = scan_db(
            opened,
            Some(&AdapterSyncContext::from_store_for_test(&store, SOURCE).unwrap()),
            None,
            true,
            true,
        )
        .unwrap();
        assert_eq!(forced.scan.sessions.len(), 1);
        assert!(matches!(
            forced.reconcile,
            Some(ReconcilePlan::CompleteLiveSet(ids)) if ids == HashSet::from(["s1".to_string()])
        ));
    }

    #[test]
    fn incremental_scan_reprocesses_when_messages_change_without_session_updated_at() {
        let root = tempfile::tempdir().unwrap();
        let db_path = root.path().join("sessions.db");
        let conn = setup_goose_db(&db_path);
        insert_session(&conn, &SessionSpec { name: "seed", ..SessionSpec::default() });
        insert_message(&conn, "s1", "user", r#"[{"type":"text","text":"hello"}]"#, 100, None);
        insert_message(&conn, "s1", "user", r#"[{"type":"text","text":"edited"}]"#, 400, None);
        drop(conn);

        let store = setup_store();
        store.insert_session(&make_session("s1", Some(200_000), 1)).unwrap();
        seed_empty_usage_state(&store, SOURCE, "s1", USAGE_PARSER_VERSION, Some(200_000));
        seed_empty_event_state(&store, SOURCE, "s1", EVENT_PARSER_VERSION, Some(200_000));
        seed_empty_metadata_state(&store, SOURCE, "s1", METADATA_PARSER_VERSION);

        let opened = opencode::open_readonly(&db_path).unwrap().map(|conn| (conn, db_path.clone()));
        let result = scan_db(
            opened,
            Some(&AdapterSyncContext::from_store_for_test(&store, SOURCE).unwrap()),
            None,
            true,
            false,
        )
        .unwrap();
        assert_eq!(result.scan.stats.skipped_sessions, 0);
        assert_eq!(result.scan.sessions.len(), 1);
        assert_eq!(result.scan.sessions[0].updated_at, Some(400_000));
        assert_eq!(result.scan.sessions[0].messages.len(), 2);
    }

    #[test]
    fn since_ts_uses_message_freshness() {
        let root = tempfile::tempdir().unwrap();
        let db_path = root.path().join("sessions.db");
        let conn = setup_goose_db(&db_path);
        insert_session(&conn, &SessionSpec { name: "seed", ..SessionSpec::default() });
        insert_message(&conn, "s1", "user", r#"[{"type":"text","text":"edited"}]"#, 400, None);
        drop(conn);

        let opened = opencode::open_readonly(&db_path).unwrap().map(|conn| (conn, db_path.clone()));
        let result = scan_db(opened, None, Some(300_000), false, false).unwrap();
        assert_eq!(result.scan.stats.filtered_sessions, 0);
        assert_eq!(result.scan.sessions.len(), 1);
        assert_eq!(result.scan.sessions[0].updated_at, Some(400_000));
    }

    #[test]
    fn native_tool_status_and_file_operations_are_independent() {
        let parse = |part: &Value| {
            parse_tool_event(
                part,
                events::EventContext {
                    event_seq: 0,
                    timestamp: Some(1000),
                    source_path: Some("sessions.db".into()),
                    source_event_id: Some("messages:7:content:0".into()),
                    message_seq: None,
                    parser_version: EVENT_PARSER_VERSION,
                },
                "/repo",
            )
            .unwrap()
        };
        for (result, status) in [
            (serde_json::json!({"status":"error","error":"transport failed"}), Some("error")),
            (
                serde_json::json!({"status":"success","value":{"content":[],"isError":true}}),
                Some("error"),
            ),
            (
                serde_json::json!({"status":"success","value":{"content":[],"isError":false}}),
                Some("success"),
            ),
            (serde_json::json!({"status":"success","value":{"content":[]}}), Some("success")),
            (
                serde_json::json!({"status":"success","value":[{"type":"text","text":"legacy result"}]}),
                Some("success"),
            ),
            (serde_json::json!({"value":{"content":[]}}), None),
        ] {
            let part = serde_json::json!({"type":"toolResponse","id":"call-1","toolResult":result});
            let event = parse(&part);
            assert_eq!(event.status.as_deref(), status);
            assert_eq!(event.tool_call_id.as_deref(), Some("call-1"));
            assert!(event.files.is_empty());
            assert_eq!(
                serde_json::from_str::<Value>(event.attrs_json.as_deref().unwrap()).unwrap(),
                part
            );
        }
        for (name, args, operation) in [
            (
                "developer__text_editor",
                serde_json::json!({"path":"a.rs","command":"view"}),
                FileOperation::Read,
            ),
            (
                "developer__text_editor",
                serde_json::json!({"path":"a.rs","command":"str_replace","old_str":"old","new_str":"new"}),
                FileOperation::Write,
            ),
            (
                "developer__text_editor",
                serde_json::json!({"path":"a.rs","command":"undo_edit"}),
                FileOperation::Write,
            ),
            (
                "developer__write",
                serde_json::json!({"path":"a.rs","content":"new"}),
                FileOperation::Write,
            ),
            (
                "developer__edit",
                serde_json::json!({"path":"a.rs","before":"old","after":"new"}),
                FileOperation::Write,
            ),
        ] {
            let part = serde_json::json!({"type":"toolRequest","id":"call-1","toolCall":{"status":"success","value":{"name":name,"arguments":args}}});
            let event = parse(&part);
            assert_eq!(event.status, None);
            assert_eq!(event.files.len(), 1);
            assert_eq!(event.files[0].operation, operation);
            assert_eq!(event.files[0].kind, FileEvidenceKind::Call);
            assert_eq!(event.files[0].path, "a.rs");
            assert_eq!(event.files[0].cwd.as_deref(), Some("/repo"));
        }
        let diff = serde_json::json!({"type":"toolRequest","id":"diff-1","toolCall":{"status":"success","value":{"name":"developer__text_editor","arguments":{"path":"/repo","command":"str_replace","diff":"--- a/a.rs\n+++ b/a.rs\n@@ -1 +1 @@\n-old\n+new\n"}}}});
        let event = parse(&diff);
        assert!(event.files.iter().all(|file| file.path != "/repo"));
        assert_ne!(event.target.as_deref(), Some("/repo"));
        assert_eq!(
            serde_json::from_str::<Value>(event.attrs_json.as_deref().unwrap()).unwrap(),
            diff
        );
        let error = serde_json::json!({"type":"toolRequest","id":"invalid-1","toolCall":{"status":"error","error":"invalid arguments"}});
        let event = parse(&error);
        assert_eq!(event.status.as_deref(), Some("error"));
        assert_eq!(event.tool_call_id.as_deref(), Some("invalid-1"));
        assert!(event.files.is_empty());
    }

    #[test]
    fn complete_scan_returns_live_set_without_mutating_store() {
        let root = tempfile::tempdir().unwrap();
        let db_path = root.path().join("sessions.db");
        let conn = setup_goose_db(&db_path);
        insert_session(&conn, &SessionSpec { id: "keep", name: "keep", ..SessionSpec::default() });
        drop(conn);

        let store = setup_store();
        store.insert_session(&make_session("keep", Some(200_000), 1)).unwrap();
        store.insert_session(&make_session("gone", Some(200_000), 1)).unwrap();

        let opened = opencode::open_readonly(&db_path).unwrap().map(|conn| (conn, db_path));
        let result = scan_db(
            opened,
            Some(&AdapterSyncContext::from_store_for_test(&store, SOURCE).unwrap()),
            None,
            true,
            false,
        )
        .unwrap();
        let remaining = store.session_meta_map(SOURCE).unwrap();
        assert!(remaining.contains_key("keep"));
        assert!(remaining.contains_key("gone"));
        assert!(matches!(
            result.reconcile,
            Some(ReconcilePlan::CompleteLiveSet(ids)) if ids == HashSet::from(["keep".to_string()])
        ));
    }

    #[test]
    fn external_database_query_failure_preserves_existing_sessions() {
        let root = tempfile::tempdir().unwrap();
        let db_path = root.path().join("sessions.db");
        let conn = setup_goose_db(&db_path);
        conn.execute(
            "ALTER TABLE sessions RENAME COLUMN working_dir TO unexpected_working_dir",
            [],
        )
        .unwrap();
        drop(conn);

        let store = setup_store();
        store.insert_session(&make_session("existing", Some(200_000), 1)).unwrap();
        let opened = opencode::open_readonly(&db_path).unwrap().map(|conn| (conn, db_path));

        assert!(
            scan_db(
                opened,
                Some(&AdapterSyncContext::from_store_for_test(&store, SOURCE).unwrap()),
                None,
                true,
                false
            )
            .is_err()
        );
        assert!(store.session_meta(SOURCE, "existing").unwrap().is_some());
    }

    #[test]
    fn malformed_live_id_marks_inventory_partial_and_keeps_valid_sessions() {
        let root = tempfile::tempdir().unwrap();
        let db_path = root.path().join("sessions.db");
        let conn = setup_goose_db(&db_path);
        insert_session(&conn, &SessionSpec { id: "keep", ..SessionSpec::default() });
        insert_message(&conn, "keep", "user", r#"[{"type":"text","text":"hello"}]"#, 100, None);
        conn.execute(
            "INSERT INTO sessions (id, working_dir) VALUES (?1, '/broken')",
            rusqlite::params![vec![0xff_u8]],
        )
        .unwrap();
        drop(conn);

        let store = setup_store();
        store.insert_session(&make_session("keep", Some(200_000), 1)).unwrap();
        store.insert_session(&make_session("stale", Some(200_000), 1)).unwrap();
        let opened = opencode::open_readonly(&db_path).unwrap().map(|conn| (conn, db_path));

        let result = scan_db(
            opened,
            Some(&AdapterSyncContext::from_store_for_test(&store, SOURCE).unwrap()),
            None,
            true,
            false,
        )
        .unwrap();

        assert!(matches!(result.reconcile, Some(ReconcilePlan::PartialInventory(_))));
        assert!(result.scan.sessions.iter().any(|session| session.source_id == "keep"));
        assert!(store.session_meta(SOURCE, "stale").unwrap().is_some());
    }

    #[test]
    fn missing_database_with_history_is_unavailable() {
        let store = setup_store();
        store.insert_session(&make_session("existing", Some(200_000), 1)).unwrap();

        let result = scan_db(
            None,
            Some(&AdapterSyncContext::from_store_for_test(&store, SOURCE).unwrap()),
            None,
            true,
            false,
        )
        .unwrap();

        assert!(matches!(result.reconcile, Some(ReconcilePlan::UnavailableInventory(_))));
        assert!(store.session_meta(SOURCE, "existing").unwrap().is_some());
    }

    #[test]
    fn rfc3339_and_sqlite_timestamps_parse() {
        for text in [
            "2025-03-10T14:30:22Z",
            "2025-03-10 14:30:22",
            "2025-03-10 09:30:22-0500",
            "2025-03-10T15:30:22+01:00",
        ] {
            assert_eq!(parse_session_timestamp(text), Some(1_741_617_022_000));
        }
        assert_eq!(parse_session_timestamp("1969-12-31T23:59:59.999999Z"), Some(-1));
        assert_eq!(
            parse_session_timestamp("2024-02-29 23:59:59.9999999999"),
            Some(1_709_251_199_999)
        );
        assert_eq!(parse_session_timestamp("2023-02-29 00:00:00"), None);
        assert_eq!(parse_session_timestamp("1741615822"), Some(1_741_615_822_000));
    }

    #[test]
    fn goose_v44_atif_v2_conformance() {
        use crate::export::{ExportFormat, ExportTransform, MessageMode, run_cli_with_format};
        use crate::sync::persist_raw_session_for_conformance as persist;

        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("sessions.db");
        let conn = setup_goose_db(&db);
        conn.execute_batch(
            "ALTER TABLE sessions ADD COLUMN extension_data TEXT;
             INSERT INTO sessions VALUES ('gs-p','Parent','user','/repo',1760400000,1760400010,'anthropic','{\"model_name\":\"claude-sonnet-4\"}',NULL,NULL);
             INSERT INTO sessions VALUES ('gs-c','Child','sub_agent','/repo',1760400002,1760400020,'anthropic','{\"model_name\":\"claude-sonnet-4\"}','gs-p',NULL);",
        )
        .unwrap();
        let p_msg = r#"[{"type":"text","text":"delegating"},{"type":"toolRequest","id":"gs-spawn-2","toolCall":{"status":"success","value":{"name":"subagent","arguments":{"prompt":"decoy"}}}},{"type":"toolResponse","id":"gs-spawn-2","toolResult":{"status":"success","value":{"content":[{"type":"text","text":"done"}],"_meta":{"subagent_session_id":"gs-c-2"}}}},{"type":"toolRequest","id":"gs-spawn-1","toolCall":{"status":"success","value":{"name":"subagent","arguments":{"prompt":"run"}}}},{"type":"toolResponse","id":"gs-spawn-1","toolResult":{"status":"success","value":{"content":[{"type":"text","text":"done"}],"_meta":{"subagent_session_id":"gs-c"}}}}]"#;
        insert_message(&conn, "gs-p", "assistant", p_msg, 1_760_400_001, None);
        let um = Some(r#"{"truncated":true,"originalBytes":9000}"#);
        insert_message(
            &conn,
            "gs-c",
            "user",
            r#"[{"type":"text","text":"check"}]"#,
            1_760_400_003,
            um,
        );
        let c_msg = format!(
            r#"[{{"type":"text","text":"running"}},{{"type":"toolRequest","id":"gs-sh-1","startedAt":1760400004000,"toolCall":{{"status":"success","value":{{"name":"developer__shell","arguments":{{"command":"cargo test"}}}}}}}},{{"type":"toolResponse","id":"gs-sh-1","endedAt":1760400006000,"toolResult":{{"status":"error","error":"shell failed","exitCode":7,"value":{{"content":[{{"type":"text","text":"{}"}}]}}}}}},{{"type":"toolRequest","id":"gs-rd-1","startedAt":1760400007000,"toolCall":{{"status":"success","value":{{"name":"developer__text_editor","arguments":{{"path":"/repo/a.rs","command":"view"}}}}}}}},{{"type":"toolResponse","id":"gs-rd-1","endedAt":1760400008000,"toolResult":{{"status":"error","error":"{}"}}}}]"#,
            "G".repeat(5000),
            "E".repeat(600),
        );
        let am_json = r#"{"inference":{"provider":"openai","requestedModel":"gpt-5","resolvedModel":"gpt-5-2026-08-07"}}"#;
        conn.execute(
            "INSERT INTO messages (session_id,role,content_json,created_timestamp,message_id,metadata_json) VALUES ('gs-c','assistant',?1,1760400004,'gr-1',?2)",
            rusqlite::params![c_msg, am_json],
        )
        .unwrap();
        let cm = Some(r#"{"userVisible":false,"agentVisible":true,"compactionSummary":true}"#);
        insert_message(
            &conn,
            "gs-c",
            "assistant",
            r#"[{"type":"text","text":"Goose compacted"}]"#,
            1_760_400_009,
            cm,
        );
        let raw = scan_db(Some((conn, db)), None, None, true, true).unwrap().scan.sessions;
        assert!(raw.iter().all(|s| s.refresh_session_on_metadata_backfill));
        let mut s = crate::db::store::Store::open_in_memory().unwrap();
        for r in raw {
            s = persist(s, SOURCE, r).unwrap();
        }
        let (mut buf, f, m) = (Vec::new(), ExportFormat::AtifV2, MessageMode::All);
        let (src, a, b, d, g) = (Some(SOURCE), None, None, None, ExportTransform::default());
        run_cli_with_format(&s, &mut buf, f, src, a, Some("all"), b, 0, d, m, false, false, g)
            .unwrap();
        let (ndjson, out_f) = (String::from_utf8(buf).unwrap(), dir.path().join("out.jsonl"));
        std::fs::write(&out_f, &ndjson).unwrap();
        let py =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/contract_atif_v2.py");
        let bins = if cfg!(windows) { ["python", "python3"] } else { ["python3", "python"] };
        let run =
            |b| std::process::Command::new(b).args([py.as_os_str(), out_f.as_os_str()]).output();
        assert!(bins.into_iter().find_map(|b| run(b).ok()).unwrap().status.success());
        let recs: Vec<Value> = ndjson.lines().map(|l| serde_json::from_str(l).unwrap()).collect();
        let ext = "/trajectory/extensions/io.github.recall-org.recall/source_id";
        let t = recs.iter().find(|r| r.pointer(ext) == Some(&Value::from("gs-c"))).unwrap();
        let steps: Vec<_> =
            recs.iter().filter(|r| r["trajectory_id"] == t["trajectory_id"]).collect();
        let u0 = steps.iter().find(|s| s["step"]["source"] == "user").unwrap();
        let ag = steps.iter().find(|s| s["step"]["metrics"]["response_id"] == "gr-1").unwrap();
        let (sh, rd) = (&ag["step"]["actions"][0], &ag["step"]["actions"][1]);
        assert_eq!(t["trajectory"]["parent_reason"], "subagent");
        assert_eq!(t["trajectory"]["parent_action_id"], "gs-spawn-1");
        assert_eq!(t["trajectory"]["agent"]["model"]["name"], "gpt-5-2026-08-07");
        assert_eq!(
            u0.pointer("/step/content/0/modified_fields/text/truncation/original_bytes"),
            Some(&Value::from(9000))
        );
        assert_eq!(ag["step"]["model"]["name"], "gpt-5-2026-08-07");
        assert_eq!(sh["canonical"]["shell_command"]["exit_code"], 7);
        assert_eq!(
            (&sh["errored"], &sh["error"]["message"]),
            (&Value::Bool(true), &Value::from("shell failed"))
        );
        assert!(sh["start_time"].is_string() && sh["end_time"].is_string());
        assert!(
            sh.pointer("/modified_fields/output/truncation/original_bytes")
                .and_then(Value::as_u64)
                .unwrap()
                > 4096
        );
        assert_eq!(rd["errored"], true);
        assert!(rd["error"]["message"].as_str().unwrap().ends_with('…'));
        assert!(rd.pointer("/modified_fields/output/truncation").is_none());
        assert!(steps.iter().any(|s| s["step"]["source"] == "system"
            && s["step"]["compaction"]["summary"] == "Goose compacted"));
    }
}
