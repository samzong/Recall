use std::collections::HashMap;

use rusqlite::{Connection, params_from_iter, types::ValueRef};
use serde_json::{Value, json};
use tracing::warn;

use super::EVENT_PARSER_VERSION;
use super::schema::{HermesSchema, MAX_SQL_VARS_PER_BATCH, non_empty, sqlite_ts_ms};
use crate::adapters::RawMessage;
use crate::adapters::events::{self, EventContext};
use crate::types::{FileEvidence, FileEvidenceKind, FileOperation, RawSessionEvent, Role};

struct MessageRow {
    id: i64,
    session_id: String,
    role: String,
    content: Option<String>,
    tool_call_id: Option<String>,
    tool_calls: Option<String>,
    tool_name: Option<String>,
    tool_call_uids: Option<String>,
    timestamp: Option<i64>,
    display_kind: Option<String>,
    compressed_summary: bool,
    model_only: bool,
}

pub(super) struct ChunkMessages {
    pub(super) messages: HashMap<String, Vec<RawMessage>>,
    pub(super) events: HashMap<String, Vec<RawSessionEvent>>,
}

pub(super) fn load_messages_and_events_chunk(
    conn: &Connection,
    schema: &HermesSchema,
    session_ids: &[String],
    source_path: Option<&str>,
    session_cwds: &HashMap<&str, Option<&str>>,
    include_events: bool,
    output: &mut ChunkMessages,
) -> anyhow::Result<()> {
    let placeholders = std::iter::repeat_n("?", session_ids.len()).collect::<Vec<_>>().join(", ");
    let event_vis = schema.event_visibility_sql("m");
    let model_only_expr = if schema.message_cols.contains("display_metadata") {
        "COALESCE(CASE WHEN json_valid(m.display_metadata) THEN json_extract(m.display_metadata, '$.model_only') END, 0)"
    } else {
        "0"
    };
    let sql = format!(
        "SELECT
            m.id,
            m.session_id,
            m.role,
            m.content,
            {tool_call_id},
            {tool_calls},
            {tool_name},
            {tool_call_uids},
            {timestamp},
            {display_kind},
            {compressed_summary},
            {model_only_expr}
         FROM messages m
         WHERE m.session_id IN ({placeholders})
           AND {event_vis}
         ORDER BY m.session_id, m.timestamp, m.id",
        tool_call_id = schema.message_expr("tool_call_id", "m", "NULL"),
        tool_calls = schema.message_expr("tool_calls", "m", "NULL"),
        tool_name = schema.message_expr("tool_name", "m", "NULL"),
        tool_call_uids = schema.message_expr("tool_call_uids", "m", "NULL"),
        timestamp = schema.message_expr("timestamp", "m", "NULL"),
        display_kind = schema.message_expr("display_kind", "m", "NULL"),
        compressed_summary = schema.message_expr("_compressed_summary", "m", "0"),
    );

    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(params_from_iter(session_ids.iter()), |row| {
        let model_only = matches!(row.get_ref(11)?, ValueRef::Integer(1) | ValueRef::Text(b"true"));
        Ok(MessageRow {
            id: row.get(0)?,
            session_id: row.get(1)?,
            role: row.get(2)?,
            content: row.get(3)?,
            tool_call_id: row.get(4)?,
            tool_calls: row.get(5)?,
            tool_name: row.get(6)?,
            tool_call_uids: row.get(7)?,
            timestamp: sqlite_ts_ms(row, 8)?,
            display_kind: row.get(9)?,
            compressed_summary: row.get::<_, Option<i64>>(10)?.unwrap_or(0) != 0,
            model_only,
        })
    })?;
    let rows = rows.collect::<rusqlite::Result<Vec<_>>>()?;

    let attempts = if include_events && schema.has_attempts_table {
        let request_ids: Vec<i64> = rows
            .iter()
            .filter(|row| row.role == "assistant" && non_empty(row.tool_calls.as_deref()).is_some())
            .map(|row| row.id)
            .collect();
        load_tool_attempt_counts(conn, &request_ids)?
    } else {
        HashMap::new()
    };

    let mut call_message_seq: HashMap<(String, String), u32> = HashMap::new();
    for row in rows {
        let cwd = session_cwds.get(row.session_id.as_str()).copied().flatten();
        match row.role.as_str() {
            "user" | "assistant" => {
                let visible =
                    !matches!(row.display_kind.as_deref(), Some("hidden" | "failed_turn"))
                        && !row.compressed_summary
                        && !row.model_only;
                let text = row.content.as_deref().map_or("", str::trim);
                let mut current_msg_seq = None;
                if visible && !text.is_empty() {
                    let list = output.messages.entry(row.session_id.clone()).or_default();
                    current_msg_seq = u32::try_from(list.len()).ok();
                    let role = if row.role == "user" { Role::User } else { Role::Assistant };
                    list.push(RawMessage {
                        role,
                        content: text.to_string(),
                        timestamp: row.timestamp,
                        ..Default::default()
                    });
                }
                if include_events
                    && row.role == "assistant"
                    && let Some(raw_calls) = non_empty(row.tool_calls.as_deref())
                {
                    let evs = output.events.entry(row.session_id.clone()).or_default();
                    let parsed = parse_tool_calls(
                        &row,
                        raw_calls,
                        current_msg_seq,
                        source_path,
                        cwd,
                        &attempts,
                        u32::try_from(evs.len()).unwrap_or(u32::MAX),
                    );
                    for event in &parsed {
                        if let (Some(call_id), Some(seq)) =
                            (event.tool_call_id.as_ref(), current_msg_seq)
                        {
                            call_message_seq.insert((row.session_id.clone(), call_id.clone()), seq);
                        }
                    }
                    evs.extend(parsed);
                }
            }
            "tool" if include_events => {
                let evs = output.events.entry(row.session_id.clone()).or_default();
                let seq = u32::try_from(evs.len()).unwrap_or(u32::MAX);
                let message_seq = row.tool_call_id.as_deref().and_then(|cid| {
                    call_message_seq.get(&(row.session_id.clone(), cid.to_string())).copied()
                });
                evs.push(parse_tool_result(&row, seq, message_seq, source_path));
            }
            _ => {}
        }
    }

    Ok(())
}

fn load_tool_attempt_counts(
    conn: &Connection,
    request_rows: &[i64],
) -> anyhow::Result<HashMap<(i64, String), u64>> {
    let mut out = HashMap::new();
    for chunk in request_rows.chunks(MAX_SQL_VARS_PER_BATCH) {
        let placeholders = std::iter::repeat_n("?", chunk.len()).collect::<Vec<_>>().join(", ");
        let sql = format!(
            "SELECT request_row, call_uid, COUNT(*)
             FROM tool_attempts
             WHERE request_row IN ({placeholders})
             GROUP BY request_row, call_uid"
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(chunk.iter()), |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?, row.get::<_, i64>(2)?))
        })?;
        for row in rows {
            let (request_row, call_uid, count) = row?;
            if count > 0 {
                out.insert((request_row, call_uid), u64::try_from(count).unwrap_or(u64::MAX));
            }
        }
    }
    Ok(out)
}

fn parse_tool_calls(
    row: &MessageRow,
    raw_calls: &str,
    message_seq: Option<u32>,
    source_path: Option<&str>,
    cwd: Option<&str>,
    attempts: &HashMap<(i64, String), u64>,
    start_seq: u32,
) -> Vec<RawSessionEvent> {
    let Ok(Value::Array(items)) = serde_json::from_str::<Value>(raw_calls) else {
        warn!(message_id = row.id, "skipping malformed Hermes tool_calls JSON");
        return Vec::new();
    };
    let uid_map: Option<HashMap<String, String>> =
        row.tool_call_uids.as_deref().and_then(|text| serde_json::from_str(text).ok());
    let mut out = Vec::new();
    for (idx, item) in items.iter().enumerate() {
        let Some(function) = item.get("function") else {
            continue;
        };
        let Some(name) =
            function.get("name").and_then(Value::as_str).filter(|n| !n.trim().is_empty())
        else {
            continue;
        };
        let call_id = item
            .get("id")
            .or_else(|| item.get("call_id"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|id| !id.is_empty());
        let args_value = match function.get("arguments") {
            Some(Value::String(text)) => serde_json::from_str::<Value>(text).ok(),
            Some(other) => Some(other.clone()),
            None => None,
        };
        let args_text = match function.get("arguments") {
            Some(Value::String(text)) => Some(text.as_str()),
            _ => None,
        };
        let context = EventContext {
            event_seq: start_seq.saturating_add(u32::try_from(out.len()).unwrap_or(u32::MAX)),
            timestamp: row.timestamp,
            source_path: source_path.map(str::to_string),
            source_event_id: Some(format!("msg:{}:call:{idx}", row.id)),
            message_seq,
            parser_version: EVENT_PARSER_VERSION,
        };
        let mut event = if let Some(value) = args_value.as_ref() {
            events::tool_call_event(context, name.to_string(), Some(value))
        } else {
            events::tool_call_event_from_text(context, name.to_string(), args_text)
        };
        event.tool_call_id = call_id.map(str::to_string);
        apply_hermes_tool_evidence(&mut event, args_value.as_ref(), cwd);
        if let Some(cid) = call_id
            && let Some(call_uid) = uid_map.as_ref().and_then(|map| map.get(cid))
            && let Some(count) = attempts.get(&(row.id, call_uid.clone())).copied()
        {
            event.attrs_json = Some(merge_attempt_count(event.attrs_json.as_deref(), count));
        }
        out.push(event);
    }
    out
}

fn merge_attempt_count(existing: Option<&str>, count: u64) -> String {
    match existing.and_then(|text| serde_json::from_str::<Value>(text).ok()) {
        Some(Value::Object(mut map)) => {
            map.insert("attempt_count".to_string(), json!(count));
            Value::Object(map).to_string()
        }
        Some(other) => json!({ "args": other, "attempt_count": count }).to_string(),
        None => json!({ "attempt_count": count }).to_string(),
    }
}

pub(super) fn apply_hermes_tool_evidence(
    event: &mut RawSessionEvent,
    args: Option<&Value>,
    cwd: Option<&str>,
) {
    let Some(args) = args else {
        return;
    };
    match event.name.as_deref() {
        Some("terminal") => {
            event.kind = "command".to_string();
            let command = non_empty(args.get("command").and_then(Value::as_str));
            event.target = command.map(str::to_string);
            if let Some(command) = command {
                let dir = match args.get("workdir").and_then(Value::as_str) {
                    Some(workdir) => events::command_directory(cwd, workdir),
                    None => cwd.map(str::to_string),
                };
                let (files, status) = events::shell_file_evidence(command, dir.as_deref());
                event.files = files;
                event.command_evidence_status = Some(status);
            }
        }
        Some("read_file") => {
            if let Some(path) = non_empty(args.get("path").and_then(Value::as_str)) {
                event.kind = "file_read".to_string();
                event.target = Some(path.to_string());
                event.files.push(FileEvidence::call(
                    path.to_string(),
                    FileOperation::Read,
                    cwd.map(str::to_string),
                ));
            }
        }
        Some("write_file") => {
            if let Some(path) = non_empty(args.get("path").and_then(Value::as_str)) {
                event.kind = "file_write".to_string();
                event.target = Some(path.to_string());
                event.files.push(FileEvidence::call(
                    path.to_string(),
                    FileOperation::Write,
                    cwd.map(str::to_string),
                ));
            }
        }
        Some("patch") => {
            event.kind = "file_write".to_string();
            if let Some(patch_text) = args.get("patch").and_then(Value::as_str) {
                let mut files = events::patch_file_evidence(patch_text);
                for file in &mut files {
                    file.cwd = cwd.map(str::to_string);
                }
                event.target = files.first().map(|file| file.path.clone());
                event.files = files;
            } else if let Some(path) = non_empty(args.get("path").and_then(Value::as_str)) {
                event.target = Some(path.to_string());
                event.files.push(FileEvidence::call(
                    path.to_string(),
                    FileOperation::Write,
                    cwd.map(str::to_string),
                ));
            }
        }
        Some("search_files") => {
            event.kind = "search".to_string();
            if let Some(target) = non_empty(args.get("pattern").and_then(Value::as_str))
                .or_else(|| non_empty(args.get("path").and_then(Value::as_str)))
            {
                event.target = Some(target.to_string());
            }
        }
        _ => {}
    }
}

fn parse_tool_result(
    row: &MessageRow,
    event_seq: u32,
    message_seq: Option<u32>,
    source_path: Option<&str>,
) -> RawSessionEvent {
    let context = EventContext {
        event_seq,
        timestamp: row.timestamp,
        source_path: source_path.map(str::to_string),
        source_event_id: Some(format!("msg:{}:result", row.id)),
        message_seq,
        parser_version: EVENT_PARSER_VERSION,
    };
    let name = non_empty(row.tool_name.as_deref()).map(str::to_string);
    let mut event = events::tool_result_event(context, name, row.content.clone());
    event.tool_call_id = non_empty(row.tool_call_id.as_deref()).map(str::to_string);
    if let Some(parsed) =
        row.content.as_deref().and_then(|text| serde_json::from_str::<Value>(text).ok())
    {
        event.status = tool_result_status(&parsed).map(str::to_string);
        if event.status.as_deref() == Some("success")
            && matches!(event.name.as_deref(), Some("patch" | "write_file"))
        {
            event.files = observed_modified_files(&parsed);
            if event.target.is_none() {
                event.target = event.files.first().map(|file| file.path.clone());
            }
        }
    }
    event
}

pub(super) fn tool_result_status(value: &Value) -> Option<&'static str> {
    let obj = value.as_object()?;
    if obj.get("error").and_then(Value::as_str).is_some_and(|text| !text.trim().is_empty()) {
        return Some("error");
    }
    if obj.get("success").and_then(Value::as_bool) == Some(false)
        || obj.get("not_found").and_then(Value::as_bool) == Some(true)
        || obj.get("exit_code").and_then(Value::as_i64).is_some_and(|code| code != 0)
        || obj.get("status").and_then(Value::as_str) == Some("error")
    {
        return Some("error");
    }
    if obj.get("success").and_then(Value::as_bool) == Some(true)
        || obj.get("exit_code").and_then(Value::as_i64) == Some(0)
    {
        return Some("success");
    }
    None
}

fn observed_modified_files(value: &Value) -> Vec<FileEvidence> {
    let mut paths = Vec::new();
    if let Some(items) = value.get("files_modified").and_then(Value::as_array) {
        for item in items {
            if let Some(path) = item.as_str().filter(|path| !path.trim().is_empty()) {
                paths.push(path.to_string());
            }
        }
    }
    if paths.is_empty()
        && let Some(path) = non_empty(value.get("resolved_path").and_then(Value::as_str))
    {
        paths.push(path.to_string());
    }
    paths
        .into_iter()
        .map(|path| FileEvidence {
            path,
            operation: FileOperation::Write,
            kind: FileEvidenceKind::Observation,
            cwd: None,
            target: None,
        })
        .collect()
}
