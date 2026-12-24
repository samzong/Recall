use std::collections::HashSet;
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};

use serde_json::Value;
use tracing::warn;
use walkdir::WalkDir;

use crate::adapters::AdapterSyncContext;
use crate::adapters::events::{self, EventContext};
use crate::adapters::file_scan::{self, FileScanEntry};
use crate::adapters::json_util::{ValueExt, jsonl_indexed};
use crate::adapters::paths;
use crate::adapters::spec::{self, ScanVersions};
use crate::adapters::usage::usage_count;
use crate::adapters::{
    RawSession, ResumeCommand, ScanSettings, SourceAdapter, SyncScanOutput, TurnCollector,
};
use crate::types::{FileEvidence, FileOperation, RawSessionEvent, RawUsageEvent, Role};

const USAGE_PARSER_VERSION: u32 = 2;
event_version!(1);
const SESSION_LOG: &str = "session.jsonl";
const SUBAGENT_DIR: &str = "subagent";
const VERSIONS: ScanVersions = ScanVersions {
    usage: Some(USAGE_PARSER_VERSION),
    event: Some(EVENT_PARSER_VERSION),
    ..ScanVersions::EMPTY
};

adapter_spec!(MuseCodeAdapter {
    id: "muse-code",
    label: "MU",
    usage_version: USAGE_PARSER_VERSION,
    resume: |id| Some(ResumeCommand::new("muse", &["resume", id])),
    start: |prompt| Some(crate::adapters::prompt_start("muse", prompt)),
    scan(context, settings) {
        let Some(root) = sessions_root() else {
            return Ok(SyncScanOutput::default());
        };
        Ok(spec::scan_entries(
            context,
            settings,
            VERSIONS,
            collect_entries(&root),
            session_snapshot,
            |e, m, ev| Ok(parse_entry(&e, m, ev)),
        )?
        .into())
    }
});

fn sessions_root() -> Option<PathBuf> {
    paths::xdg_data_subdir("muse/sessions")
}

fn collect_entries(root: &Path) -> Vec<FileScanEntry> {
    WalkDir::new(root)
        .min_depth(5)
        .max_depth(5)
        .into_iter()
        .filter_entry(|entry| !entry.file_name().to_string_lossy().starts_with('.'))
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_file() && entry.file_name() == SESSION_LOG)
        .filter_map(|entry| {
            let session_id = entry.path().parent()?.file_name()?.to_str()?.to_string();
            Some(FileScanEntry {
                session_id,
                stat_target: entry.path().to_path_buf(),
                directory: None,
            })
        })
        .collect()
}

fn subagent_logs(session_log: &Path) -> Vec<PathBuf> {
    let Some(session_dir) = session_log.parent() else {
        return Vec::new();
    };
    let subagents = session_dir.join(SUBAGENT_DIR);
    if !subagents.is_dir() {
        return Vec::new();
    }
    let mut logs: Vec<PathBuf> = WalkDir::new(subagents)
        .into_iter()
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_file() && entry.file_name() == SESSION_LOG)
        .map(walkdir::DirEntry::into_path)
        .collect();
    logs.sort();
    logs
}

fn session_snapshot(
    entry: &FileScanEntry,
) -> Option<file_scan::FileScanSnapshot<spec::MultiFileFingerprint>> {
    spec::primary_and_sidecars_snapshot(&entry.stat_target, subagent_logs(&entry.stat_target))
}

fn parse_entry(entry: &FileScanEntry, mtime_ms: i64, include_events: bool) -> Option<RawSession> {
    match parse_session(&entry.stat_target, &entry.session_id, mtime_ms, include_events) {
        Ok(raw) => raw,
        Err(error) => {
            warn!("failed to parse {}: {error}", entry.stat_target.display());
            None
        }
    }
}

struct Record {
    line_index: usize,
    child_index: Option<usize>,
    value: Value,
}

impl Record {
    fn source_event_id(&self) -> String {
        self.value.str_at("id").map_or_else(
            || match self.child_index {
                Some(child) => format!("line:{}:{child}", self.line_index),
                None => format!("line:{}", self.line_index),
            },
            str::to_string,
        )
    }

    fn timestamp(&self) -> Option<i64> {
        self.value.ts_at("recorded_at").map(|micros| micros / 1000)
    }

    fn belongs_to(&self, stream_id: &str) -> bool {
        self.value.str_at("/stream/id").is_none_or(|id| id == stream_id)
    }

    fn run_event(&self) -> Option<&Value> {
        if self.value.str_at("payload_type") != Some("runtime.session")
            || self.value.str_at("/payload/kind") != Some("run")
        {
            return None;
        }
        self.value.val("/payload/event")
    }
}

fn read_records(path: &Path, stream_id: &str) -> anyhow::Result<Vec<Record>> {
    let reader = BufReader::new(fs::File::open(path)?);
    let mut records = Vec::new();
    for item in jsonl_indexed(reader.lines()) {
        let (line_index, value) = item?;
        if let Some(children) = value.val("children").and_then(Value::as_array) {
            for (child_index, child) in children.iter().enumerate() {
                let Some(value) =
                    child.str_at("record_json").and_then(|json| serde_json::from_str(json).ok())
                else {
                    continue;
                };
                records.push(Record { line_index, child_index: Some(child_index), value });
            }
        } else {
            records.push(Record { line_index, child_index: None, value });
        }
    }
    records.retain(|record| record.belongs_to(stream_id));
    Ok(records)
}

#[derive(Default)]
struct SessionFacts {
    workspace_root: Option<String>,
    route_cwd: Option<String>,
    provider: Option<String>,
    model: Option<String>,
    custom_title: Option<String>,
}

impl SessionFacts {
    fn observe(&mut self, record: &Value) {
        let inner = record.val("/payload/record");
        let text = |key: &str| inner.and_then(|inner| inner.trimmed_string_at(key));
        match record.str_at("payload_type") {
            Some("runtime.session.metadata") => {
                self.workspace_root = self.workspace_root.take().or_else(|| text("workspace_root"));
                self.provider = self.provider.take().or_else(|| text("provider_id"));
                self.model = self.model.take().or_else(|| text("model_id"));
            }
            Some("runtime.session.route_facts") => {
                self.route_cwd = self.route_cwd.take().or_else(|| text("cwd"));
            }
            Some("session.name.changed") => {
                if record.str_at("/payload/source") != Some("automatic")
                    && let Some(name) = record.trimmed_string_at("/payload/new_name")
                {
                    self.custom_title = Some(name);
                }
            }
            _ => {}
        }
    }

    fn directory(&self) -> Option<String> {
        self.workspace_root.clone().or_else(|| self.route_cwd.clone())
    }

    fn provider(&self) -> &str {
        self.provider.as_deref().unwrap_or("meta")
    }
}

fn parse_session(
    path: &Path,
    session_id: &str,
    mtime_ms: i64,
    include_events: bool,
) -> anyhow::Result<Option<RawSession>> {
    let source_path = path.to_str().map(str::to_string);
    let records = read_records(path, session_id)?;
    let mut facts = SessionFacts::default();
    for record in &records {
        facts.observe(&record.value);
    }
    let directory = facts.directory();

    let intents = UserIntents::collect(&records);
    let mut turns = TurnCollector::new(source_path, include_events, VERSIONS);
    for record in &records {
        if let Some(prompt) = intents.prompt(record) {
            turns.push_message(Role::User, prompt, record.timestamp());
            continue;
        }
        let Some(event) = record.run_event() else {
            continue;
        };
        let timestamp = record.timestamp();
        match event.str_at("kind") {
            Some("started") => {
                if let Some(prompt) = event.nonblank_string_at("prompt")
                    && !intents.covers_run(record)
                {
                    turns.push_message(Role::User, prompt, timestamp);
                }
            }
            Some("assistant_message_committed") => {
                if let Some(reply) = event.nonblank_string_at("text") {
                    turns.push_message(Role::Assistant, reply, timestamp);
                }
            }
            Some("model_completed") => {
                if let Some(usage) = usage_event(
                    record,
                    event,
                    &facts,
                    turns.next_usage_seq(),
                    mtime_ms,
                    turns.source_path.as_deref(),
                ) {
                    turns.push_turn_usage(usage);
                }
            }
            Some("assistant_tool_calls_committed") if include_events => {
                for (index, call) in event.slice_at("tool_calls").iter().enumerate() {
                    let ctx = turns.event_context(
                        timestamp,
                        Some(format!("{}:{index}", record.source_event_id())),
                    );
                    turns.extend_events(tool_call_event(call, ctx, directory.as_deref()));
                }
            }
            Some("tool_result_batch_committed") if include_events => {
                for (index, result) in event.slice_at("results").iter().enumerate() {
                    let ctx = turns.event_context(
                        timestamp,
                        Some(format!("{}:{index}", record.source_event_id())),
                    );
                    turns.push_event(tool_result_event(result, ctx));
                }
            }
            _ => {}
        }
    }

    for log in subagent_logs(path) {
        let Some(child_id) = log.parent().and_then(Path::file_name).and_then(|name| name.to_str())
        else {
            continue;
        };
        let records = match read_records(&log, child_id) {
            Ok(records) => records,
            Err(error) => {
                warn!("failed to read Muse subagent log {}: {error}", log.display());
                continue;
            }
        };
        let log_path = log.to_str().map(str::to_string);
        for record in &records {
            if let Some(event) = record.run_event()
                && event.str_at("kind") == Some("model_completed")
                && let Some(mut usage) = usage_event(
                    record,
                    event,
                    &facts,
                    turns.next_usage_seq(),
                    mtime_ms,
                    log_path.as_deref(),
                )
            {
                usage.event_key = format!("{child_id}:{}", usage.event_key);
                turns.push_usage(usage);
            }
        }
    }

    let Some(mut session) =
        turns.into_session(session_id, directory, None, mtime_ms, Some(mtime_ms), None)
    else {
        return Ok(None);
    };
    session.custom_title = facts.custom_title;
    Ok(Some(session))
}

struct UserIntents {
    accepted: HashSet<String>,
    dropped: HashSet<String>,
    runs: HashSet<String>,
}

impl UserIntents {
    fn collect(records: &[Record]) -> Self {
        let mut intents =
            Self { accepted: HashSet::new(), dropped: HashSet::new(), runs: HashSet::new() };
        for record in records {
            let intent_id = record.value.str_at("/payload/intent_id").map(str::to_string);
            match (record.value.str_at("payload_type"), intent_id) {
                (Some("runtime.user_intent.accepted"), Some(id))
                    if record.value.str_at("/payload/surface") == Some("main") =>
                {
                    intents.accepted.insert(id);
                }
                (Some("runtime.user_intent.materialized"), Some(id))
                    if intents.accepted.contains(&id) =>
                {
                    if let Some(run_id) = record.value.str_at("/payload/outcome/run_id") {
                        intents.runs.insert(run_id.to_string());
                    }
                    if record.value.str_at("/payload/outcome/kind") == Some("terminal_no_effect") {
                        intents.dropped.insert(id);
                    }
                }
                _ => {}
            }
        }
        intents
    }

    fn prompt(&self, record: &Record) -> Option<String> {
        if record.value.str_at("payload_type") != Some("runtime.user_intent.accepted") {
            return None;
        }
        let id = record.value.str_at("/payload/intent_id")?;
        if !self.accepted.contains(id) || self.dropped.contains(id) {
            return None;
        }
        let text = record
            .value
            .slice_at("/payload/refill_blocks")
            .iter()
            .filter(|block| block.str_at("kind") == Some("text"))
            .filter_map(|block| block.str_at("text"))
            .collect::<Vec<_>>()
            .join("\n");
        (!text.trim().is_empty()).then_some(text)
    }

    fn covers_run(&self, record: &Record) -> bool {
        record
            .value
            .str_at("/payload/run_id")
            .is_some_and(|run_id| self.accepted.contains(run_id) || self.runs.contains(run_id))
    }
}

fn usage_event(
    record: &Record,
    event: &Value,
    facts: &SessionFacts,
    event_seq: u32,
    fallback_timestamp: i64,
    source_path: Option<&str>,
) -> Option<RawUsageEvent> {
    let usage = event.get("usage")?;
    let input = usage_count(usage, &["input_tokens"]);
    let cache_read_tokens = usage_count(usage, &["cache_read_tokens", "cached_tokens"]).min(input);
    let cache_write_tokens = usage_count(usage, &["cache_write_tokens"]);
    let output = usage_count(usage, &["output_tokens"]);
    let reasoning_tokens = usage_count(usage, &["reasoning_tokens"]).min(output);
    let input_tokens = input - cache_read_tokens;
    let output_tokens = output - reasoning_tokens;
    if input_tokens == 0
        && output_tokens == 0
        && cache_read_tokens == 0
        && cache_write_tokens == 0
        && reasoning_tokens == 0
    {
        return None;
    }
    let model =
        event.nonblank_at("model").or(facts.model.as_deref()).unwrap_or("unknown").to_string();
    Some(RawUsageEvent {
        model,
        provider: facts.provider().to_string(),
        input_tokens,
        output_tokens,
        cache_read_tokens,
        cache_write_tokens,
        reasoning_tokens,
        source_path: source_path.map(str::to_string),
        raw_usage_json: Some(usage.to_string()),
        ..RawUsageEvent::observed(
            record.source_event_id(),
            event_seq,
            record.timestamp().unwrap_or(fallback_timestamp),
            USAGE_PARSER_VERSION,
        )
    })
}

fn tool_call_event(
    call: &Value,
    context: EventContext,
    cwd: Option<&str>,
) -> Option<RawSessionEvent> {
    let name = call.nonempty_at("name")?;
    let args = call.parsed_json_at("args");
    let mut event = events::tool_call_event(context, name.to_string(), args.as_ref());
    let arg = |key: &str| args.as_ref().and_then(|args| args.nonblank_at(key));
    let operation = match name {
        "read_file" => Some(FileOperation::Read),
        "write_file" | "edit_file" => Some(FileOperation::Write),
        _ => None,
    };
    if let Some(operation) = operation
        && let Some(path) = arg("path")
    {
        event.kind =
            if operation == FileOperation::Read { "file_read" } else { "file_write" }.into();
        event.target = Some(path.to_string());
        event.files.push(FileEvidence::call(path.to_string(), operation, cwd.map(str::to_string)));
    } else if name == "bash"
        && let Some(command) = arg("command")
    {
        let cwd = match args.as_ref().and_then(|args| args.get("workdir")) {
            Some(workdir) => workdir.as_str().filter(|path| crate::utils::recorded_absolute(path)),
            None => cwd,
        };
        let (files, status) = events::shell_file_evidence(command, cwd);
        event.kind = "command".into();
        event.target = Some(command.to_string());
        event.files = files;
        event.command_evidence_status = Some(status);
    }
    event.tool_call_id = call.nonempty_string_at("call_id");
    Some(event)
}

fn tool_result_event(result: &Value, context: EventContext) -> RawSessionEvent {
    let text = result.str_at("text").unwrap_or_default();
    let report = text
        .trim_start()
        .starts_with('{')
        .then(|| serde_json::from_str::<Value>(text).ok())
        .flatten()
        .filter(|report| report.get("output").is_some_and(Value::is_string));
    let summary = report.as_ref().and_then(|report| report.str_at("output")).unwrap_or(text);
    let mut event = events::tool_result_event(context, None, Some(summary.to_string()));
    event.status = report
        .as_ref()
        .and_then(|report| report.ts_at("exit_code"))
        .map(|code| if code == 0 { "success" } else { "error" }.to_string());
    event.tool_call_id = result.nonempty_string_at("tool_call_id");
    event.attrs_json = Some(result.to_string());
    event
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    const SESSION: &str = "01a11229-4e55-75d0-b7c7-79be450adef7";
    const CHILD: &str = "ea396c61-f788-4cbb-92bf-e531b6c1c098";

    fn record(stream: &str, id: &str, micros: i64, payload_type: &str, payload: &Value) -> Value {
        json!({
            "schema_version": 1,
            "id": id,
            "stream": {"kind": "session", "id": stream},
            "recorded_at": micros,
            "record_type": "event",
            "payload_type": payload_type,
            "payload": payload,
        })
    }

    fn run(stream: &str, id: &str, micros: i64, event: &Value) -> Value {
        record(stream, id, micros, "runtime.session", &json!({"kind": "run", "event": event}))
    }

    fn intent(id: &str, micros: i64, text: &str) -> Value {
        record(
            SESSION,
            &format!("accepted-{id}"),
            micros,
            "runtime.user_intent.accepted",
            &json!({"intent_id": id, "surface": "main", "refill_blocks": [{"kind": "text", "text": text}]}),
        )
    }

    fn materialized(id: &str, micros: i64, outcome: &str) -> Value {
        record(
            SESSION,
            &format!("materialized-{id}"),
            micros,
            "runtime.user_intent.materialized",
            &json!({"intent_id": id, "outcome": {"kind": outcome, "run_id": format!("run-of-{id}")}}),
        )
    }

    fn write_log(path: &Path, records: &[Value]) {
        use std::io::Write;
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut file = fs::File::create(path).unwrap();
        for record in records {
            writeln!(file, "{record}").unwrap();
        }
    }

    fn session_log(root: &Path) -> PathBuf {
        root.join("2026/10/06").join(SESSION).join(SESSION_LOG)
    }

    fn write_session(root: &Path) -> PathBuf {
        let path = session_log(root);
        let frame_child = record(
            SESSION,
            "r-frame",
            1_791_306_059_000_000,
            "runtime.session.permission_format_declared",
            &json!({"format": "profile_v1"}),
        );
        write_log(
            &path,
            &[
                json!({
                    "retained_frame": "session_permission_transaction",
                    "children": [{"child_index": 0, "record_json": frame_child.to_string()}],
                }),
                record(
                    SESSION,
                    "r-meta",
                    1_791_306_059_489_558,
                    "runtime.session.metadata",
                    &json!({"kind": "metadata", "record": {"workspace_root": "/w/pool", "provider_id": "meta"}}),
                ),
                intent("intent-1", 1_791_306_059_682_263, "find the pool leak"),
                record(
                    SESSION,
                    "r-start",
                    1_791_306_059_689_712,
                    "runtime.session",
                    &json!({"kind": "run", "run_id": "run-of-intent-1", "event": {"kind": "started", "prompt": "find the pool leak"}}),
                ),
                materialized("intent-1", 1_791_306_059_701_800, "top_level_turn_started"),
                run(
                    SESSION,
                    "r-task",
                    1_791_306_059_700_000,
                    &json!({"kind": "started", "task_id": "t-1"}),
                ),
                run(
                    "task-stream",
                    "r-foreign",
                    1_791_306_059_710_000,
                    &json!({"kind": "started", "prompt": "delegated objective"}),
                ),
                run(
                    SESSION,
                    "r-calls",
                    1_791_306_060_000_000,
                    &json!({"kind": "assistant_tool_calls_committed", "tool_calls": [
                        {"call_id": "call-1", "name": "bash", "args": "{\"command\":\"go test ./pool\",\"workdir\":\"/w/pool\"}"},
                        {"call_id": "call-2", "name": "read_file", "args": "{\"path\":\"/w/pool/acquire.go\"}"},
                    ]}),
                ),
                run(
                    SESSION,
                    "r-results",
                    1_791_306_061_000_000,
                    &json!({"kind": "tool_result_batch_committed", "results": [
                        {"tool_call_id": "call-1", "text": "{\"command\":\"go test ./pool\",\"exit_code\":1,\"output\":\"leaked 4 connections\"}"},
                        {"tool_call_id": "call-2", "text": "package pool"},
                    ]}),
                ),
                intent("steer-1", 1_791_306_061_500_000, "also check the timeout path"),
                materialized("steer-1", 1_791_306_061_500_100, "active_run_delivery"),
                intent("noop-1", 1_791_306_061_600_000, "never delivered"),
                materialized("noop-1", 1_791_306_061_600_100, "terminal_no_effect"),
                run(
                    SESSION,
                    "r-model",
                    1_791_306_062_000_000,
                    &json!({"kind": "model_completed", "model": "muse-spark-1.3", "usage": {
                        "input_tokens": 1000, "output_tokens": 300, "cached_tokens": 800,
                        "cache_read_tokens": 800, "cache_write_tokens": 50, "reasoning_tokens": 120,
                    }}),
                ),
                run(
                    SESSION,
                    "r-attribution",
                    1_791_306_062_100_000,
                    &json!({"kind": "goal_usage_attribution", "record": {"quantity": {"input_tokens": 1000}}}),
                ),
                run(
                    SESSION,
                    "r-reply",
                    1_791_306_063_000_000,
                    &json!({"kind": "assistant_message_committed", "text": "The defer closes instead of returning."}),
                ),
                record(
                    SESSION,
                    "r-name",
                    1_791_306_063_100_000,
                    "session.name.changed",
                    &json!({"new_name": "smooth-coma", "source": "automatic"}),
                ),
            ],
        );
        write_log(
            &path.parent().unwrap().join(SUBAGENT_DIR).join(CHILD).join(SESSION_LOG),
            &[
                run(
                    CHILD,
                    "c-start",
                    1_791_306_059_998_046,
                    &json!({"kind": "started", "prompt": "You are a reminder observer."}),
                ),
                run(
                    CHILD,
                    "c-model",
                    1_791_306_060_500_000,
                    &json!({"kind": "model_completed", "model": "muse-spark-1.3", "usage": {"input_tokens": 400, "output_tokens": 10, "cached_tokens": 0}}),
                ),
            ],
        );
        path
    }

    #[test]
    fn parses_main_conversation_with_tools_and_subagent_usage() {
        let root = tempfile::tempdir().unwrap();
        let path = write_session(root.path());

        let session = parse_session(&path, SESSION, 1_791_306_070_000, true).unwrap().unwrap();

        let messages: Vec<_> =
            session.messages.iter().map(|m| (m.role.as_str(), m.content.as_str())).collect();
        assert_eq!(
            messages,
            [
                ("user", "find the pool leak"),
                ("user", "also check the timeout path"),
                ("assistant", "The defer closes instead of returning."),
            ]
        );
        assert_eq!(session.messages[0].timestamp, Some(1_791_306_059_682));
        assert_eq!(session.directory.as_deref(), Some("/w/pool"));
        assert_eq!(session.custom_title, None);

        let usage: Vec<_> = session
            .usage_events
            .iter()
            .map(|u| {
                (
                    u.event_key.as_str(),
                    u.input_tokens,
                    u.cache_read_tokens,
                    u.cache_write_tokens,
                    u.output_tokens,
                    u.reasoning_tokens,
                )
            })
            .collect();
        assert_eq!(
            usage,
            [("r-model", 200, 800, 50, 180, 120), (&*format!("{CHILD}:c-model"), 400, 0, 0, 10, 0)]
        );
        assert!(
            session
                .usage_events
                .iter()
                .all(|u| u.model == "muse-spark-1.3" && u.provider == "meta")
        );

        let command = session.events.iter().find(|e| e.kind == "command").unwrap();
        assert_eq!(command.target.as_deref(), Some("go test ./pool"));
        assert_eq!(command.tool_call_id.as_deref(), Some("call-1"));
        let read = session.events.iter().find(|e| e.kind == "file_read").unwrap();
        assert_eq!(read.files[0].path, "/w/pool/acquire.go");
        let failed = session
            .events
            .iter()
            .find(|e| e.kind == "tool_result" && e.tool_call_id.as_deref() == Some("call-1"))
            .unwrap();
        assert_eq!(failed.status.as_deref(), Some("error"));
        assert_eq!(failed.summary.as_deref(), Some("leaked 4 connections"));
    }

    #[test]
    fn collects_only_dated_main_session_logs() {
        let root = tempfile::tempdir().unwrap();
        let path = write_session(root.path());
        write_log(
            &root.path().join(".msp-view-v1/2026/10/06").join(SESSION).join(SESSION_LOG),
            &[],
        );

        let entries = collect_entries(root.path());

        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].session_id, SESSION);
        assert_eq!(entries[0].stat_target, path);
    }
}
