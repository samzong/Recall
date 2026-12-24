use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};

use serde_json::Value;
use tracing::warn;

use crate::adapters::AdapterSyncContext;
use crate::adapters::events::{tool_call_event, tool_result_event};
use crate::adapters::file_scan::FileScanEntry;
use crate::adapters::json_util::{ValueExt, jsonl_indexed};
use crate::adapters::paths;
use crate::adapters::spec::{self, ScanVersions};
use crate::adapters::usage::usage_count;
use crate::adapters::{
    RawSession, ResumeCommand, ScanSettings, SourceAdapter, SyncScanOutput, TurnCollector, sequence,
};
use crate::types::{EvidenceVisibility, FileEvidence, FileOperation, RawUsageEvent, Role};

const USAGE_PARSER_VERSION: u32 = 3;
event_version!(1);

const VERSIONS: ScanVersions = ScanVersions {
    usage: Some(USAGE_PARSER_VERSION),
    event: Some(EVENT_PARSER_VERSION),
    ..ScanVersions::EMPTY
};

adapter_spec!(QwenAdapter {
    id: "qwen-code",
    label: "QW",
    usage_version: USAGE_PARSER_VERSION,
    resume: |id| Some(ResumeCommand::new("qwen", &["--resume", id])),
    start: |prompt| Some(crate::adapters::prompt_start("qwen", prompt)),
    scan(context, settings) {
        let Some(runtime_dir) = resolve_qwen_runtime_dir()? else {
            return Ok(SyncScanOutput::default());
        };
        Ok(spec::scan_entries(
            context,
            settings,
            VERSIONS,
            collect_session_entries(&runtime_dir),
            spec::single_file_snapshot,
            |e, m, ev| Ok(parse_qwen_session_file(&e, m, ev)),
        )?
        .into())
    }
});

fn resolve_qwen_runtime_dir() -> anyhow::Result<Option<PathBuf>> {
    paths::resolve_env_or_home_dir(
        &[("QWEN_RUNTIME_DIR", ""), ("QWEN_HOME", "")],
        ".qwen",
        "skipping Qwen Code",
    )
}

#[cfg(test)]
fn scan_qwen_sessions(runtime_dir: &Path) -> Vec<RawSession> {
    spec::scan_entries(
        &AdapterSyncContext::empty_for_test("qwen-code"),
        ScanSettings::FULL,
        VERSIONS,
        collect_session_entries(runtime_dir),
        spec::single_file_snapshot,
        |e, m, ev| Ok(parse_qwen_session_file(&e, m, ev)),
    )
    .unwrap()
    .sessions
}

fn collect_session_entries(runtime_dir: &Path) -> Vec<FileScanEntry> {
    let mut entries = Vec::new();
    let Ok(projects) = fs::read_dir(runtime_dir.join("projects")) else {
        return entries;
    };

    for project in projects.flatten() {
        let chats_dir = project.path().join("chats");
        let Ok(files) = fs::read_dir(chats_dir) else {
            continue;
        };
        for file in files.flatten() {
            let path = file.path();
            if !path.is_file() {
                continue;
            }
            let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
                continue;
            };
            if !is_qwen_session_file(name) {
                continue;
            }
            let Some(session_id) = path.file_stem().and_then(|stem| stem.to_str()) else {
                continue;
            };
            entries.push(FileScanEntry {
                session_id: session_id.to_string(),
                stat_target: path,
                directory: None,
            });
        }
    }

    entries
}

fn is_qwen_session_file(name: &str) -> bool {
    let Some(stem) = name.strip_suffix(".jsonl") else {
        return false;
    };
    (32..=36).contains(&stem.len())
        && stem.bytes().all(|byte| byte.is_ascii_hexdigit() || byte == b'-')
}

fn parse_qwen_session_file(
    entry: &FileScanEntry,
    mtime_ms: i64,
    include_events: bool,
) -> Option<RawSession> {
    match parse_qwen_session_file_impl(entry, mtime_ms, include_events) {
        Ok(raw) => raw,
        Err(error) => {
            warn!("failed to parse {}: {error}", entry.stat_target.display());
            None
        }
    }
}

fn parse_qwen_session_file_impl(
    entry: &FileScanEntry,
    mtime_ms: i64,
    include_events: bool,
) -> anyhow::Result<Option<RawSession>> {
    let file = fs::File::open(&entry.stat_target)?;
    let reader = BufReader::new(file);
    let source_path = entry.stat_target.to_str().map(str::to_string);
    parse_qwen_jsonl(
        reader.lines(),
        entry.session_id.clone(),
        mtime_ms,
        source_path,
        include_events,
    )
}

fn parse_qwen_jsonl(
    lines: impl Iterator<Item = std::io::Result<String>>,
    session_id: String,
    mtime_ms: i64,
    source_path: Option<String>,
    include_events: bool,
) -> anyhow::Result<Option<RawSession>> {
    let mut turns = TurnCollector::new(source_path, include_events, VERSIONS);
    let mut parents = HashMap::new();
    let mut leaf = None;
    let mut has_rewind = false;
    let mut event_records = Vec::new();
    let mut directory = None;
    let mut custom_title = None;
    let mut summary = None;

    for item in jsonl_indexed(lines) {
        let (line_index, record) = item?;
        let record_type = record.str_at("type").unwrap_or("");
        let subtype = record.str_at("subtype");
        let artifact = record_type == "system"
            && matches!(subtype, Some("session_artifact_event" | "session_artifact_snapshot"));
        if include_events
            && !artifact
            && let Some(uuid) = record.nonempty_at("uuid")
            && let Some(parent) =
                record.get("parentUuid").filter(|parent| parent.is_string() || parent.is_null())
        {
            parents.entry(uuid.to_string()).or_insert_with(|| parent.as_str().map(str::to_string));
            leaf = Some(uuid.to_string());
            has_rewind |= record_type == "system" && subtype == Some("rewind");
        }
        if directory.is_none() {
            directory = record.trimmed_string_at("cwd");
        }

        if let Some((title, source)) = custom_title_from(&record) {
            if source == Some("auto") {
                summary = Some(title);
                custom_title = None;
            } else {
                custom_title = Some(title);
                summary = None;
            }
            continue;
        }

        let timestamp = record.rfc3339_at("timestamp");
        if include_events && matches!(record_type, "assistant" | "tool_result" | "user") {
            let first_event = turns.events.len();
            extract_qwen_events(
                &record,
                line_index,
                timestamp,
                record.str_at("cwd").or(directory.as_deref()),
                &mut turns,
            );
            if let Some(uuid) = record.str_at("uuid") {
                event_records.extend(
                    (first_event..turns.events.len()).map(|index| (index, uuid.to_string())),
                );
            }
        }
        let role = match record_type {
            "user" if record.get("subtype").is_none() => Role::User,
            "assistant" => Role::Assistant,
            _ => continue,
        };

        let content = extract_text_parts(record.slice_at("/message/parts"));
        let message_seq = (!content.is_empty()).then(|| sequence(turns.messages.len()));
        turns.push_message(role, content, timestamp);

        if record_type == "assistant"
            && let Some(event) = extract_usage_event(
                &record,
                line_index,
                message_seq,
                timestamp.unwrap_or(mtime_ms),
                turns.source_path.as_deref(),
            )
        {
            turns.push_usage(event);
        }
    }

    if has_rewind {
        let mut active = HashSet::new();
        let mut complete = true;
        while let Some(uuid) = leaf.take() {
            if !active.insert(uuid.clone()) {
                complete = false;
                break;
            }
            let Some(parent) = parents.get(&uuid) else {
                complete = false;
                break;
            };
            leaf.clone_from(parent);
        }
        if complete {
            for (index, uuid) in event_records {
                if !active.contains(&uuid) {
                    turns.events[index].visibility = Some(EvidenceVisibility::Inactive);
                }
            }
        }
    }

    let Some(mut session) =
        turns.into_session(session_id, directory, None, mtime_ms, Some(mtime_ms), None)
    else {
        return Ok(None);
    };
    session.custom_title = custom_title;
    session.summary = summary;
    Ok(Some(session))
}

fn extract_qwen_events(
    record: &Value,
    line_index: usize,
    timestamp: Option<i64>,
    cwd: Option<&str>,
    turns: &mut TurnCollector,
) {
    let uuid = record.str_at("uuid").unwrap_or("record");
    for (index, part) in record.slice_at("/message/parts").iter().enumerate() {
        let context =
            turns.event_context(timestamp, Some(format!("{uuid}:line:{line_index}:part:{index}")));
        let mut event = if let Some(call) = part.get("functionCall")
            && record.str_at("type") == Some("assistant")
        {
            let Some(name) = call.str_at("name") else {
                continue;
            };
            let args = call.get("args");
            let mut event = tool_call_event(context, name.to_string(), args);
            event.kind = "tool_call".to_string();
            event.target = None;
            let operation = match name {
                "read_file" => Some(FileOperation::Read),
                "edit" | "write_file" => Some(FileOperation::Write),
                _ => None,
            };
            if let Some(operation) = operation
                && let Some(path) = args.and_then(|args| args.nonblank_at("file_path"))
            {
                event.kind =
                    if operation == FileOperation::Read { "file_read" } else { "file_write" }
                        .to_string();
                event.target = Some(path.to_string());
                event.files.push(FileEvidence::call(
                    path.to_string(),
                    operation,
                    cwd.map(str::to_string),
                ));
            } else if name == "run_shell_command" {
                event.kind = "command".to_string();
                event.target = args.and_then(|args| args.str_at("command")).map(str::to_string);
                if let Some(command) = event.target.as_deref() {
                    let cwd = match args.and_then(|args| args.get("directory")) {
                        Some(directory) => {
                            directory.as_str().filter(|path| crate::utils::recorded_absolute(path))
                        }
                        None => cwd,
                    };
                    let (files, status) =
                        crate::adapters::events::shell_file_evidence(command, cwd);
                    event.files = files;
                    event.command_evidence_status = Some(status);
                }
            }
            event.tool_call_id = call.nonempty_string_at("id");
            event
        } else if let Some(response) = part.get("functionResponse") {
            let mut event = tool_result_event(
                context,
                response.str_at("name").map(str::to_string),
                response.get("response").map(Value::to_string),
            );
            event.tool_call_id = response.nonempty_string_at("id");
            let metadata = record.get("toolCallResult").filter(|metadata| {
                event
                    .tool_call_id
                    .as_deref()
                    .is_some_and(|id| metadata.str_at("callId") == Some(id))
            });
            event.status = metadata
                .and_then(|metadata| {
                    metadata.str_at("executionStatus").or_else(|| metadata.str_at("status"))
                })
                .filter(|status| {
                    matches!(*status, "not_started" | "success" | "error" | "cancelled")
                })
                .map(str::to_string)
                .or_else(|| response.nonempty_at("/response/error").map(|_| "error".to_string()));
            event
        } else {
            continue;
        };
        if part.bool_at("thought") == Some(true) || record.get("subtype").is_some() {
            event.visibility = Some(EvidenceVisibility::Hidden);
            event.message_seq = None;
        }
        event.attrs_json = Some(record.to_string());
        turns.push_event(event);
    }
}

fn custom_title_from(record: &Value) -> Option<(String, Option<&str>)> {
    if record.str_at("type") != Some("system") || record.str_at("subtype") != Some("custom_title") {
        return None;
    }
    let title = record
        .trimmed_string_at("/systemPayload/customTitle")
        .or_else(|| record.trimmed_string_at("customTitle"))?;
    let source =
        record.str_at("/systemPayload/titleSource").or_else(|| record.str_at("titleSource"));
    Some((title, source))
}

fn extract_text_parts(parts: &[Value]) -> String {
    parts
        .iter()
        .filter(|part| part.bool_at("thought") != Some(true))
        .filter(|part| part.get("functionCall").is_none() && part.get("functionResponse").is_none())
        .filter_map(|part| part.str_at("text"))
        .collect::<Vec<_>>()
        .join("")
        .trim()
        .to_string()
}

fn extract_usage_event(
    record: &Value,
    event_seq: usize,
    message_seq: Option<u32>,
    timestamp: i64,
    source_path: Option<&str>,
) -> Option<RawUsageEvent> {
    let usage = record.get("usageMetadata").or_else(|| record.get("tokens"))?;
    let output_tokens = usage_count(usage, &["candidatesTokenCount", "output"]);
    let cache_read_tokens = usage_count(usage, &["cachedContentTokenCount", "cached"]);
    let reasoning_tokens = usage_count(usage, &["thoughtsTokenCount", "thoughts"]);
    let input_tokens =
        usage_count(usage, &["promptTokenCount", "input"]).saturating_sub(cache_read_tokens);
    if input_tokens == 0 && output_tokens == 0 && cache_read_tokens == 0 && reasoning_tokens == 0 {
        return None;
    }

    let model = record.nonblank_at("model").unwrap_or("unknown").to_string();
    let event_key = record
        .nonempty_at("uuid")
        .map_or_else(|| format!("line:{event_seq}"), |uuid| format!("message:{uuid}"));

    Some(RawUsageEvent {
        message_seq,
        model,
        provider: "qwen".to_string(),
        input_tokens,
        output_tokens,
        cache_read_tokens,
        reasoning_tokens,
        source_path: source_path.map(str::to_string),
        raw_usage_json: Some(usage.to_string()),
        ..RawUsageEvent::observed(
            event_key,
            u32::try_from(event_seq).ok()?,
            timestamp,
            USAGE_PARSER_VERSION,
        )
    })
}

#[cfg(test)]
fn parse_qwen_session(jsonl: &str, session_id: &str) -> Option<RawSession> {
    let lines = jsonl.lines().map(|line| Ok(line.to_string()));
    parse_qwen_jsonl(lines, session_id.to_string(), 1_700_000_000_000, None, true).unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adapters::file_scan::{self, FileScanOptions};
    use crate::adapters::test_support::{seed_empty_event_state, seed_empty_usage_state};
    use crate::db::store::Store;

    const SESSION_ID: &str = "550e8400-e29b-41d4-a716-446655440000";

    fn fixture_jsonl() -> String {
        format!(
            "{}\n{}\n{}\n{}\n{}",
            r#"{"uuid":"a1","parentUuid":null,"sessionId":"550e8400-e29b-41d4-a716-446655440000","timestamp":"2024-01-01T00:00:00.000Z","type":"user","message":{"role":"user","parts":[{"text":"hello session a"}]},"cwd":"/test/project/root","version":"1.0.0"}"#,
            r#"{"uuid":"a2","parentUuid":"a1","sessionId":"550e8400-e29b-41d4-a716-446655440000","timestamp":"2024-01-01T00:00:05.000Z","type":"assistant","message":{"role":"model","parts":[{"thought":true,"text":"hidden"},{"text":"hey back"},{"functionCall":{"id":"edit-1","name":"edit","args":{"file_path":"/repo/ spaced.rs ","old_string":"old","new_string":"new"}}}]},"cwd":"/test/project/root","version":"1.0.0","model":"qwen3-coder-plus","usageMetadata":{"promptTokenCount":100,"candidatesTokenCount":20,"cachedContentTokenCount":30,"thoughtsTokenCount":5}}"#,
            r#"{"uuid":"a3","parentUuid":"a2","sessionId":"550e8400-e29b-41d4-a716-446655440000","timestamp":"2024-01-01T00:00:06.000Z","type":"tool_result","message":{"role":"user","parts":[{"functionResponse":{"id":"edit-1","name":"edit","response":{"output":"saved"}}}]},"toolCallResult":{"callId":"edit-1","status":"error","executionStatus":"success","error":{}},"cwd":"/test/project/root","version":"1.0.0"}"#,
            r#"{"uuid":"a4","parentUuid":"a3","sessionId":"550e8400-e29b-41d4-a716-446655440000","timestamp":"2024-01-01T00:00:07.000Z","type":"user","subtype":"notification","message":{"role":"user","parts":[{"text":"cron noise"}]},"cwd":"/test/project/root","version":"1.0.0"}"#,
            r#"{"uuid":"a5","parentUuid":"a4","sessionId":"550e8400-e29b-41d4-a716-446655440000","timestamp":"2024-01-01T00:00:08.000Z","type":"system","subtype":"custom_title","systemPayload":{"customTitle":"hello session a","titleSource":"manual"},"cwd":"/test/project/root","version":"1.0.0"}"#,
        )
    }

    #[test]
    fn parse_qwen_session_extracts_messages_usage_and_title() {
        let session = parse_qwen_session(&fixture_jsonl(), SESSION_ID).unwrap();

        assert_eq!(session.messages.len(), 2);
        assert_eq!(session.messages[0].role, Role::User);
        assert_eq!(session.messages[0].content, "hello session a");
        assert_eq!(session.messages[1].role, Role::Assistant);
        assert_eq!(session.messages[1].content, "hey back");
        assert_eq!(session.directory.as_deref(), Some("/test/project/root"));
        assert_eq!(session.started_at, 1_704_067_200_000);
        assert_eq!(session.custom_title.as_deref(), Some("hello session a"));
        assert_eq!(session.summary, None);

        assert_eq!(session.usage_events.len(), 1);
        let event = &session.usage_events[0];
        assert_eq!(event.model, "qwen3-coder-plus");
        assert_eq!(event.provider, "qwen");
        assert_eq!(event.input_tokens, 70);
        assert_eq!(event.output_tokens, 20);
        assert_eq!(event.cache_read_tokens, 30);
        assert_eq!(event.reasoning_tokens, 5);
        assert_eq!(event.token_source, crate::types::TokenSource::Observed);
        assert_eq!(session.usage_parser_version, Some(USAGE_PARSER_VERSION));
        assert_eq!(session.events.len(), 2);
        let call = &session.events[0];
        assert_eq!(call.tool_call_id.as_deref(), Some("edit-1"));
        assert_eq!(call.message_seq, Some(0));
        assert_eq!(call.files[0].path, "/repo/ spaced.rs ");
        assert_eq!(call.files[0].operation, FileOperation::Write);
        assert_eq!(call.files[0].cwd.as_deref(), Some("/test/project/root"));
        let attrs: Value = serde_json::from_str(call.attrs_json.as_deref().unwrap()).unwrap();
        assert_eq!(
            attrs.pointer("/message/parts/2/functionCall/args/old_string"),
            Some(&Value::from("old"))
        );
        let result = &session.events[1];
        assert_eq!(result.tool_call_id, call.tool_call_id);
        assert_eq!(result.message_seq, Some(1));
        assert_eq!(result.status.as_deref(), Some("success"));
        assert!(result.files.is_empty());
        assert_eq!(session.event_parser_version, Some(EVENT_PARSER_VERSION));
        for (parent, expected) in [("a1", Some(EvidenceVisibility::Inactive)), ("missing", None)] {
            let wire = format!(
                "{}\n{}",
                fixture_jsonl(),
                serde_json::json!({
                    "uuid":"rewind", "parentUuid":parent, "sessionId":SESSION_ID,
                    "type":"system", "subtype":"rewind", "systemPayload":{"truncatedCount":2}
                })
            );
            let rewound = parse_qwen_session(&wire, SESSION_ID).unwrap();
            assert_eq!(rewound.events[0].visibility, expected);
            assert_eq!(rewound.events[1].visibility, expected);
            assert_eq!(rewound.messages.len(), 2);
            assert_eq!(rewound.usage_events.len(), 1);
        }
        for (metadata, expected) in [
            (
                serde_json::json!({"callId":"edit-1","executionStatus":"not_started","status":"error"}),
                Some("not_started"),
            ),
            (serde_json::json!({"callId":"other","executionStatus":"success"}), None),
            (serde_json::json!({"callId":"edit-1","error":{}}), None),
        ] {
            let original = fixture_jsonl();
            let mut records: Vec<Value> =
                original.lines().map(|line| serde_json::from_str(line).unwrap()).collect();
            records[2]["toolCallResult"] = metadata;
            let wire = records.iter().map(Value::to_string).collect::<Vec<_>>().join("\n");
            let parsed = parse_qwen_session(&wire, SESSION_ID).unwrap();
            assert_eq!(parsed.events[1].status.as_deref(), expected);
        }
    }

    #[test]
    fn parse_qwen_session_keeps_usage_without_visible_text() {
        let jsonl = r#"{"uuid":"a2","sessionId":"550e8400-e29b-41d4-a716-446655440000","timestamp":"2024-01-01T00:00:05.000Z","type":"assistant","message":{"role":"model","parts":[{"thought":true,"text":"hidden"}]},"cwd":"/repo","version":"1.0.0","model":"qwen3-coder-plus","usageMetadata":{"promptTokenCount":12,"candidatesTokenCount":3}}"#;
        let session = parse_qwen_session(jsonl, SESSION_ID).unwrap();
        assert!(session.messages.is_empty());
        assert_eq!(session.usage_events.len(), 1);
        assert_eq!(session.usage_events[0].input_tokens, 12);
        assert_eq!(session.usage_events[0].message_seq, None);
        let record = serde_json::json!({
            "uuid":"tool-only", "type":"assistant", "cwd":"/repo", "timestamp":"2024-01-01T00:00:05.000Z",
            "message":{"role":"model","parts":[{"thought":true,"functionCall":{"id":"read-1","name":"read_file","args":{"file_path":"/repo/a.rs"}}}]}
        }).to_string();
        let parsed = parse_qwen_session(&record, SESSION_ID).unwrap();
        assert!(parsed.messages.is_empty());
        assert!(parsed.usage_events.is_empty());
        assert_eq!(parsed.events[0].files[0].operation, FileOperation::Read);
        assert_eq!(parsed.events[0].visibility, Some(EvidenceVisibility::Hidden));
        assert_eq!(parsed.events[0].message_seq, None);
    }

    #[test]
    fn is_qwen_session_file_matches_official_pattern() {
        assert!(is_qwen_session_file("550e8400-e29b-41d4-a716-446655440000.jsonl"));
        assert!(is_qwen_session_file("550e8400e29b41d4a716446655440000.jsonl"));
        assert!(!is_qwen_session_file("550e8400-e29b-41d4-a716-446655440000.runtime.json"));
        assert!(!is_qwen_session_file("session-abc.json"));
        assert!(!is_qwen_session_file("notes.jsonl"));
    }

    #[test]
    fn scan_discovers_project_chat_jsonl() {
        let root = tempfile::tempdir().unwrap();
        let chats = root.path().join("projects").join("Users-x-repo").join("chats");
        fs::create_dir_all(&chats).unwrap();
        fs::write(chats.join(format!("{SESSION_ID}.jsonl")), fixture_jsonl()).unwrap();
        fs::write(chats.join(format!("{SESSION_ID}.runtime.json")), "{}").unwrap();
        fs::write(chats.join("notes.jsonl"), r#"{"type":"user"}"#).unwrap();

        let sessions = scan_qwen_sessions(root.path());
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].source_id, SESSION_ID);
        assert_eq!(
            sessions[0].source_file_path.as_deref(),
            chats.join(format!("{SESSION_ID}.jsonl")).to_str()
        );
    }

    #[test]
    fn incremental_scan_skips_unchanged_mtime() {
        let root = tempfile::tempdir().unwrap();
        let chats = root.path().join("projects").join("repo").join("chats");
        fs::create_dir_all(&chats).unwrap();
        let path = chats.join(format!("{SESSION_ID}.jsonl"));
        fs::write(&path, fixture_jsonl()).unwrap();

        let store = Store::open_in_memory().unwrap();
        let first = file_scan::run_file_scan_with_options(
            &AdapterSyncContext::from_store_for_test(&store, "qwen-code").unwrap(),
            None,
            FileScanOptions {
                stream_sessions: false,
                usage_parser_version: Some(USAGE_PARSER_VERSION),
                event_parser_version: Some(EVENT_PARSER_VERSION),
                metadata_parser_version: None,
            },
            collect_session_entries(root.path()),
            |entry, mtime_ms| Ok(parse_qwen_session_file(&entry, mtime_ms, true)),
        )
        .unwrap();
        assert_eq!(first.stats.parsed, 1);
        assert_eq!(first.sessions.len(), 1);

        store
            .conn
            .execute(
                "INSERT INTO sessions (id, source, source_id, title, started_at, updated_at, message_count) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                rusqlite::params![
                    "stored-id",
                    "qwen-code",
                    SESSION_ID,
                    "hello session a",
                    1_704_067_200_000_i64,
                    first.sessions[0].updated_at.unwrap(),
                    2,
                ],
            )
            .unwrap();
        store.conn.execute_batch("INSERT INTO native_bindings SELECT source, source_id, id, NOT is_import FROM sessions;").unwrap();
        seed_empty_usage_state(
            &store,
            "qwen-code",
            SESSION_ID,
            USAGE_PARSER_VERSION,
            first.sessions[0].updated_at,
        );

        for previous_version in [None, Some(EVENT_PARSER_VERSION - 1)] {
            if let Some(version) = previous_version {
                seed_empty_event_state(
                    &store,
                    "qwen-code",
                    SESSION_ID,
                    version,
                    first.sessions[0].updated_at,
                );
            }
            let backfill = file_scan::run_file_scan_with_options(
                &AdapterSyncContext::from_store_for_test(&store, "qwen-code").unwrap(),
                None,
                FileScanOptions {
                    event_parser_version: Some(EVENT_PARSER_VERSION),
                    ..Default::default()
                },
                collect_session_entries(root.path()),
                |entry, mtime_ms| Ok(parse_qwen_session_file(&entry, mtime_ms, true)),
            )
            .unwrap();
            assert_eq!(backfill.sessions.len(), 1);
            assert_eq!(backfill.sessions[0].events.len(), 2);
        }
        seed_empty_event_state(
            &store,
            "qwen-code",
            SESSION_ID,
            EVENT_PARSER_VERSION,
            first.sessions[0].updated_at,
        );
        let second = file_scan::run_file_scan_with_options(
            &AdapterSyncContext::from_store_for_test(&store, "qwen-code").unwrap(),
            None,
            FileScanOptions {
                stream_sessions: false,
                usage_parser_version: Some(USAGE_PARSER_VERSION),
                event_parser_version: Some(EVENT_PARSER_VERSION),
                metadata_parser_version: None,
            },
            collect_session_entries(root.path()),
            |entry, mtime_ms| Ok(parse_qwen_session_file(&entry, mtime_ms, true)),
        )
        .unwrap();
        assert_eq!(second.stats.parsed, 0);
        assert!(second.sessions.is_empty());
    }
}
