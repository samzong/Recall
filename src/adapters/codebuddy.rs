use std::collections::HashMap;
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::adapters::AdapterSyncContext;
use crate::adapters::events::{self, EventContext};
use crate::adapters::file_scan::FileScanEntry;
use crate::adapters::json_util::{ValueExt, jsonl_indexed, usage_json_count, usage_json_i64};
use crate::adapters::paths;
use crate::adapters::spec::{self, ScanVersions};
use crate::adapters::{
    RawSession, ResumeCommand, ScanSettings, SourceAdapter, SyncScanOutput, TurnCollector, sequence,
};
use crate::types::{
    FileEvidence, FileOperation, ParentLink, ParentRelation, RawSessionEvent, RawUsageEvent, Role,
    ThreadRole,
};

const SOURCE: &str = "codebuddy";
const USAGE_PARSER_VERSION: u32 = 2;
event_version!(1);
const METADATA_PARSER_VERSION: u32 = 1;

const ENVELOPE_PREFIXES: &[&str] = &[
    "<command-name>",
    "<command-message>",
    "<command-args>",
    "<system-reminder",
    "<local-command-",
    "<teammate-message",
    "<task-notification",
    "<agent-notification",
];

const VERSIONS: ScanVersions = ScanVersions {
    usage: Some(USAGE_PARSER_VERSION),
    event: Some(EVENT_PARSER_VERSION),
    metadata: Some(METADATA_PARSER_VERSION),
    ..ScanVersions::EMPTY
};

adapter_spec!(CodeBuddyAdapter {
    id: SOURCE,
    label: "CB",
    usage_version: USAGE_PARSER_VERSION,
    resume: |id| Some(ResumeCommand::new("codebuddy", &["--resume", id])),
    start: |prompt| Some(crate::adapters::prompt_start("codebuddy", prompt)),
    scan(context, settings) {
        let Some(config_dir) = resolve_config_dir()? else {
            return Ok(SyncScanOutput::default());
        };
        Ok(spec::scan_entries(
            context,
            settings,
            VERSIONS,
            collect_entries(&config_dir),
            spec::single_file_snapshot,
            |e, m, ev| parse_entry(&e, m, ev),
        )?
        .into())
    }
});

fn resolve_config_dir() -> anyhow::Result<Option<PathBuf>> {
    paths::resolve_env_or_home_dir(
        &[("CODEBUDDY_CONFIG_DIR", "")],
        ".codebuddy",
        "skipping CodeBuddy",
    )
}

fn collect_entries(config_dir: &Path) -> Vec<FileScanEntry> {
    let mut entries = Vec::new();
    let Ok(projects) = fs::read_dir(config_dir.join("projects")) else {
        return entries;
    };
    for project in projects.flatten() {
        let Ok(children) = fs::read_dir(project.path()) else {
            continue;
        };
        for child in children.flatten() {
            let path = child.path();
            if path.is_dir() {
                let Ok(subagents) = fs::read_dir(path.join("subagents")) else {
                    continue;
                };
                entries
                    .extend(subagents.flatten().filter_map(|file| transcript_entry(file.path())));
            } else {
                entries.extend(transcript_entry(path));
            }
        }
    }
    entries
}

fn transcript_entry(path: PathBuf) -> Option<FileScanEntry> {
    let name = path.file_name()?.to_str()?;
    let stem = name.strip_suffix(".jsonl")?;
    if stem.is_empty() || !path.is_file() {
        return None;
    }
    Some(FileScanEntry { session_id: stem.to_string(), stat_target: path, directory: None })
}

fn parent_session_id(path: &Path) -> Option<String> {
    let subagents = path.parent()?;
    if subagents.file_name()? != "subagents" {
        return None;
    }
    let session_dir = subagents.parent()?;
    let parent = session_dir.file_name()?.to_str()?;
    session_dir.with_file_name(format!("{parent}.jsonl")).is_file().then(|| parent.to_string())
}

fn parse_entry(
    entry: &FileScanEntry,
    mtime_ms: i64,
    include_events: bool,
) -> anyhow::Result<Option<RawSession>> {
    Ok(entry
        .parsed(parse_transcript(&entry.stat_target, &entry.session_id, mtime_ms, include_events))?
        .flatten())
}

#[derive(Default)]
struct Titles {
    custom: Option<String>,
    generated: Option<String>,
    topic: Option<String>,
}

impl Titles {
    fn observe(&mut self, record_type: &str, record: &Value) {
        let (slot, key) = match record_type {
            "custom-title" => (&mut self.custom, "customTitle"),
            "ai-title" => (&mut self.generated, "aiTitle"),
            "topic" => (&mut self.topic, "topic"),
            _ => return,
        };
        if let Some(title) = record.trimmed_at(key).filter(|title| !is_placeholder_title(title)) {
            *slot = Some(title.to_string());
        }
    }

    fn best(self) -> Option<String> {
        self.custom.or(self.generated).or(self.topic)
    }
}

fn is_placeholder_title(title: &str) -> bool {
    title.is_empty() || title == "(No content)" || title == "/compact"
}

fn parse_transcript(
    path: &Path,
    session_id: &str,
    mtime_ms: i64,
    include_events: bool,
) -> anyhow::Result<Option<RawSession>> {
    let reader = BufReader::new(fs::File::open(path)?);
    let source_path = path.to_str().map(str::to_string);
    let mut directory = None;
    let mut titles = Titles::default();
    let mut turns = TurnCollector::new(source_path, include_events, VERSIONS);
    let mut usage = UsageCollector::default();
    let mut call_names = HashMap::new();

    for item in jsonl_indexed(reader.lines()) {
        let (line_index, record) = item?;
        if directory.is_none() {
            directory = record.trimmed_string_at("cwd");
        }
        let record_type = record.str_at("type").unwrap_or("");
        titles.observe(record_type, &record);
        if !matches!(
            record_type,
            "message" | "function_call" | "function_call_result" | "model-usage"
        ) {
            continue;
        }
        let timestamp = record.ts_at("timestamp");
        usage.observe(
            &record,
            line_index,
            timestamp.unwrap_or(mtime_ms),
            turns.source_path.as_deref(),
        );
        if record_type == "model-usage" || is_client_plumbing(&record) {
            continue;
        }
        let event_id =
            record.str_at("id").map_or_else(|| format!("line:{line_index}"), str::to_string);
        match record_type {
            "message" => {
                let role = match record.str_at("role") {
                    Some("user") => Role::User,
                    Some("assistant") => Role::Assistant,
                    _ => continue,
                };
                turns.push_message(role, message_text(record.get("content")), timestamp);
            }
            "function_call" if include_events => {
                let context = turns.event_context(timestamp, Some(event_id));
                if let Some(event) = tool_call_event(&record, context, directory.as_deref()) {
                    if let (Some(id), Some(name)) = (&event.tool_call_id, &event.name) {
                        call_names.insert(id.clone(), name.clone());
                    }
                    turns.push_event(event);
                }
            }
            "function_call_result" if include_events => {
                let context = turns.event_context(timestamp, Some(event_id));
                turns.push_event(tool_result_event(&record, context, &call_names));
            }
            _ => {}
        }
    }

    turns.usage_events = usage.finish();
    let Some(mut session) =
        turns.into_session(session_id, directory, None, mtime_ms, Some(mtime_ms), None)
    else {
        return Ok(None);
    };
    let parent = parent_session_id(path);
    session.custom_title = titles.best();
    let is_subagent = path.parent().and_then(Path::file_name).is_some_and(|dir| dir == "subagents");
    session.thread_role =
        Some(if is_subagent { ThreadRole::Subagent } else { ThreadRole::Primary });
    session.parent_links = parent
        .into_iter()
        .map(|parent| ParentLink {
            relation: ParentRelation::Spawn,
            source: SOURCE.to_string(),
            source_id: parent,
            parent_action_id: None,
        })
        .collect();
    session.metadata_parser_version = Some(METADATA_PARSER_VERSION);
    Ok(Some(session))
}

fn is_client_plumbing(record: &Value) -> bool {
    let Some(provider_data) = record.get("providerData") else {
        return false;
    };
    ["skipRun", "isMeta", "isCompactInternal", "isCompacted", "isSummary"]
        .into_iter()
        .any(|key| provider_data.bool_at(key) == Some(true))
        || provider_data.get("compactType").is_some_and(Value::is_string)
        || provider_data.str_at("agent") == Some("compact")
        || provider_data.nonempty_at("/teammateMessage/from").is_some()
}

fn message_text(content: Option<&Value>) -> String {
    let parts: Vec<&str> = match content {
        Some(Value::String(text)) => vec![text.as_str()],
        Some(Value::Array(items)) => items
            .iter()
            .filter(|item| {
                matches!(item.str_at("type"), Some("input_text" | "output_text" | "text"))
            })
            .filter_map(|item| item.str_at("text"))
            .collect(),
        _ => Vec::new(),
    };
    parts
        .into_iter()
        .map(str::trim)
        .filter(|text| !text.is_empty() && !is_envelope(text))
        .collect::<Vec<_>>()
        .join("\n")
}

fn is_envelope(text: &str) -> bool {
    ENVELOPE_PREFIXES.iter().any(|prefix| text.starts_with(prefix))
}

fn tool_call_event(
    record: &Value,
    context: EventContext,
    cwd: Option<&str>,
) -> Option<RawSessionEvent> {
    let name = record.nonempty_at("name")?;
    let args = record.parsed_json_at("arguments");
    let arg = |key: &str| args.as_ref().and_then(|args| args.nonblank_at(key));
    let mut event = events::tool_call_event(context, name.to_string(), args.as_ref());
    let operation = match name {
        "Read" => Some(FileOperation::Read),
        "Edit" | "MultiEdit" | "Write" => Some(FileOperation::Write),
        _ => None,
    };
    if let Some(operation) = operation
        && let Some(path) = arg("file_path")
    {
        event.files.push(FileEvidence::call(path.to_string(), operation, cwd.map(str::to_string)));
    } else if name == "Bash"
        && let Some(command) = arg("command")
    {
        let (files, status) = events::shell_file_evidence(command, cwd);
        event.files = files;
        event.command_evidence_status = Some(status);
    }
    event.tool_call_id = record.nonempty_string_at("callId");
    Some(event)
}

fn tool_result_event(
    record: &Value,
    context: EventContext,
    call_names: &HashMap<String, String>,
) -> RawSessionEvent {
    let call_id = record.nonempty_string_at("callId");
    let name = call_id.as_ref().and_then(|id| call_names.get(id)).cloned();
    let mut event = events::tool_result_event(context, name, output_text(record.get("output")));
    event.status = record
        .ts_at("/providerData/toolResult/rawResponse/exitCode")
        .map(|code| if code == 0 { "success" } else { "error" }.to_string());
    event.tool_call_id = call_id;
    event.attrs_json = Some(record.to_string());
    event
}

fn output_text(output: Option<&Value>) -> Option<String> {
    let text = match output? {
        Value::String(text) => text.clone(),
        Value::Object(item) => item.get("text").and_then(Value::as_str)?.to_string(),
        Value::Array(items) => {
            items.iter().filter_map(|item| item.str_at("text")).collect::<Vec<_>>().join("\n")
        }
        other => other.to_string(),
    };
    (!text.trim().is_empty()).then_some(text)
}

#[derive(Default)]
struct UsageCollector {
    events: Vec<RawUsageEvent>,
    by_key: HashMap<String, usize>,
}

impl UsageCollector {
    fn observe(
        &mut self,
        record: &Value,
        line_index: usize,
        timestamp: i64,
        source_path: Option<&str>,
    ) {
        let Some(event) = usage_event(record, line_index, timestamp, source_path) else {
            return;
        };
        let key = event.event_key.clone();
        match self.by_key.get(&key) {
            Some(&index) if total(&self.events[index]) >= total(&event) => {}
            Some(&index) => {
                self.events[index] =
                    RawUsageEvent { event_seq: self.events[index].event_seq, ..event }
            }
            None => {
                self.by_key.insert(key, self.events.len());
                self.events.push(RawUsageEvent { event_seq: sequence(self.events.len()), ..event });
            }
        }
    }

    fn finish(self) -> Vec<RawUsageEvent> {
        self.events
    }
}

fn total(event: &RawUsageEvent) -> i64 {
    event
        .input_tokens
        .saturating_add(event.output_tokens)
        .saturating_add(event.cache_read_tokens)
        .saturating_add(event.cache_write_tokens)
        .saturating_add(event.reasoning_tokens)
}

fn usage_event(
    record: &Value,
    line_index: usize,
    timestamp: i64,
    source_path: Option<&str>,
) -> Option<RawUsageEvent> {
    let provider_data = record.get("providerData")?;
    let usage = provider_data.get("usage").filter(|usage| usage.is_object());
    let raw_usage = provider_data.get("rawUsage").filter(|usage| usage.is_object());
    let detail = raw_usage.or(usage)?;
    let counts = usage.or(raw_usage)?;
    let reported_input =
        usage_json_count(counts, &["inputTokens", "input_tokens", "prompt_tokens"]);
    let reported_output =
        usage_json_count(counts, &["outputTokens", "output_tokens", "completion_tokens"]);
    let cache_read_tokens = first_positive(&[
        usage_json_i64(detail.get("cache_read_input_tokens")),
        usage_json_i64(detail.get("cacheReadInputTokens")),
        detail_sum(detail.get("inputTokensDetails"), "cached_tokens"),
        usage_json_i64(detail.pointer("/prompt_tokens_details/cached_tokens")),
        usage_json_i64(detail.get("prompt_cache_hit_tokens")),
    ]);
    let cache_write_tokens = first_positive(&[
        usage_json_i64(detail.get("cache_creation_input_tokens")),
        usage_json_i64(detail.get("cacheCreationInputTokens")),
        usage_json_i64(detail.get("prompt_cache_write_tokens")),
        usage_json_i64(detail.get("prompt_cache_miss_tokens")),
    ]);
    let input_includes_cache = [
        "prompt_tokens",
        "prompt_tokens_details",
        "prompt_cache_hit_tokens",
        "prompt_cache_miss_tokens",
        "inputTokensDetails",
    ]
    .iter()
    .any(|key| detail.get(*key).is_some());
    let input_tokens = if input_includes_cache {
        reported_input.saturating_sub(cache_read_tokens).saturating_sub(cache_write_tokens).max(0)
    } else {
        reported_input
    };
    let reasoning_tokens = first_positive(&[
        detail_sum(detail.get("outputTokensDetails"), "reasoning_tokens"),
        detail_sum(counts.get("outputTokensDetails"), "reasoning_tokens"),
        usage_json_i64(detail.pointer("/completion_tokens_details/reasoning_tokens")),
    ])
    .min(reported_output);
    let output_tokens = reported_output.saturating_sub(reasoning_tokens);
    if input_tokens == 0
        && output_tokens == 0
        && cache_read_tokens == 0
        && cache_write_tokens == 0
        && reasoning_tokens == 0
    {
        return None;
    }
    let model = provider_data
        .nonblank_string_at("model")
        .or_else(|| provider_data.nonblank_string_at("requestModelId"))
        .unwrap_or_else(|| "unknown".into());
    let event_key = provider_data
        .nonblank_string_at("messageId")
        .or_else(|| record.str_at("id").map(str::to_string))
        .map_or_else(|| format!("line:{line_index}"), |id| format!("message:{id}"));
    Some(RawUsageEvent {
        model,
        provider: SOURCE.to_string(),
        input_tokens,
        output_tokens,
        cache_read_tokens,
        cache_write_tokens,
        reasoning_tokens,
        source_path: source_path.map(str::to_string),
        raw_usage_json: Some(detail.to_string()),
        ..RawUsageEvent::observed(event_key, 0, timestamp, USAGE_PARSER_VERSION)
    })
}

fn first_positive(counts: &[Option<i64>]) -> i64 {
    counts.iter().flatten().copied().find(|count| *count > 0).unwrap_or(0)
}

fn detail_sum(details: Option<&Value>, key: &str) -> Option<i64> {
    match details? {
        Value::Array(items) => Some(
            items
                .iter()
                .filter_map(|item| usage_json_i64(item.get(key)))
                .fold(0, i64::saturating_add),
        ),
        item => usage_json_i64(item.get(key)),
    }
}

#[cfg(test)]
mod tests;
