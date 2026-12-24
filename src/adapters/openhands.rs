use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::BufReader;
use std::path::{Path, PathBuf};

use jiff::tz::TimeZone;
use serde::Deserialize;
use serde_json::Value;
use tracing::{debug, warn};

use crate::adapters::AdapterSyncContext;
use crate::adapters::events;
use crate::adapters::file_scan::{FileScanEntry, FileScanSnapshot};
use crate::adapters::json_util::{ValueExt, json_i64, rfc3339_ms};
use crate::adapters::spec::{self, ScanVersions};
use crate::adapters::{
    RawMessage, RawSession, ResumeCommand, ScanSettings, SourceAdapter, SyncScanOutput,
    TurnCollector, first_timestamp, last_timestamp,
};
use crate::types::{
    EvidenceVisibility, FileEvidence, FileEvidenceKind, FileOperation, RawSessionEvent, Role,
};

const SOURCE: &str = "openhands";
event_version!(2);

#[derive(Deserialize)]
struct EventIndexEntry {
    id: String,
    #[serde(default)]
    parent_id: Option<String>,
    #[serde(default)]
    kind: String,
    #[serde(default, rename = "type")]
    type_name: String,
    #[serde(default)]
    event_type: String,
}

const VERSIONS: ScanVersions =
    ScanVersions { event: Some(EVENT_PARSER_VERSION), ..ScanVersions::EMPTY };

adapter_spec!(OpenHandsAdapter {
    id: SOURCE,
    label: "OH",
    resume: |id| Some(ResumeCommand::new("openhands", &["--resume", id])),
    start: |prompt| Some(crate::adapters::prompt_start("openhands", prompt)),
    scan(context, settings) {
        let Some(root) = conversations_dir() else {
            return Ok(SyncScanOutput::default());
        };
        Ok(spec::scan_entries(
            context,
            settings,
            VERSIONS,
            collect_conversation_entries(&root),
            conversation_snapshot,
            |e, m, ev| Ok(parse_conversation_entry(&e, Some(m), ev)),
        )?
        .into())
    }
});

fn conversations_dir() -> Option<PathBuf> {
    conversations_dir_from(
        std::env::var("OPENHANDS_CONVERSATIONS_DIR").ok().as_deref(),
        std::env::var("OPENHANDS_PERSISTENCE_DIR").ok(),
        std::env::var("OH_PERSISTENCE_DIR").ok(),
        std::env::var("FILE_STORE_PATH").ok(),
        crate::dirs::home_dir(),
    )
}

fn nonempty_path(value: Option<&str>) -> Option<PathBuf> {
    value.map(str::trim).filter(|value| !value.is_empty()).map(PathBuf::from)
}

fn conversations_dir_from(
    conversations: Option<&str>,
    persistence: Option<String>,
    oh_persistence: Option<String>,
    file_store: Option<String>,
    home: Option<PathBuf>,
) -> Option<PathBuf> {
    if let Some(dir) = nonempty_path(conversations).filter(|dir| dir.is_dir()) {
        return Some(dir);
    }
    [persistence, oh_persistence, file_store]
        .into_iter()
        .find_map(|root| {
            nonempty_path(root.as_deref())
                .map(|path| path.join("conversations"))
                .filter(|dir| dir.is_dir())
        })
        .or_else(|| {
            home.map(|home| home.join(".openhands").join("conversations"))
                .filter(|path| path.is_dir())
        })
}

#[cfg(test)]
fn scan_conversations(root: &Path) -> Vec<RawSession> {
    spec::scan_entries(
        &AdapterSyncContext::empty_for_test(SOURCE),
        ScanSettings::FULL,
        VERSIONS,
        collect_conversation_entries(root),
        conversation_snapshot,
        |e, m, ev| Ok(parse_conversation_entry(&e, Some(m), ev)),
    )
    .unwrap()
    .sessions
}

fn collect_conversation_entries(root: &Path) -> Vec<FileScanEntry> {
    let read = match fs::read_dir(root) {
        Ok(read) => read,
        Err(err) => {
            debug!("cannot read OpenHands conversations {}: {err}", root.display());
            return Vec::new();
        }
    };
    let mut entries = Vec::new();
    for entry in read.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let Some(source_id) = path.file_name().and_then(|name| name.to_str()).map(str::to_string)
        else {
            continue;
        };
        let events_dir = path.join("events");
        let conversation_json = path.join("conversation.json");
        let stat_target = if events_dir.is_dir() {
            events_dir
        } else if conversation_json.is_file() {
            conversation_json
        } else {
            continue;
        };
        entries.push(FileScanEntry { session_id: source_id, stat_target, directory: None });
    }
    entries
}

fn conversation_snapshot(
    entry: &FileScanEntry,
) -> Option<FileScanSnapshot<spec::MultiFileFingerprint>> {
    let sidecar = entry
        .stat_target
        .is_dir()
        .then(|| entry.stat_target.parent().map(|dir| dir.join("base_state.json")))
        .flatten();
    spec::primary_and_sidecars_snapshot(&entry.stat_target, sidecar)
}

fn parse_conversation_entry(
    entry: &FileScanEntry,
    mtime_ms: Option<i64>,
    include_events: bool,
) -> Option<RawSession> {
    let dir = entry.stat_target.parent()?;
    match parse_conversation_dir(dir, &entry.session_id, mtime_ms, include_events) {
        Ok(raw) => raw,
        Err(err) => {
            warn!("failed to parse OpenHands conversation {}: {err}", dir.display());
            None
        }
    }
}

fn parse_conversation_dir(
    dir: &Path,
    source_id: &str,
    mtime_ms: Option<i64>,
    include_events: bool,
) -> anyhow::Result<Option<RawSession>> {
    let events_dir = dir.join("events");
    if events_dir.is_dir() {
        return parse_sdk_layout(dir, &events_dir, source_id, mtime_ms, include_events);
    }
    let conversation_json = dir.join("conversation.json");
    if conversation_json.is_file() {
        return Ok(parse_docs_layout(&conversation_json, source_id, mtime_ms).map(|raw| {
            if include_events { raw.with_events(Vec::new(), EVENT_PARSER_VERSION) } else { raw }
        }));
    }
    Ok(None)
}

fn parse_sdk_layout(
    dir: &Path,
    events_dir: &Path,
    source_id: &str,
    mtime_ms: Option<i64>,
    include_events: bool,
) -> anyhow::Result<Option<RawSession>> {
    let base = read_json(&dir.join("base_state.json")).unwrap_or(Value::Null);
    let directory = workspace_dir(&base);
    let title = json_string(&base, &["title", "name"]);
    let mut turns = TurnCollector::new(
        events_dir.to_str().map(str::to_string),
        include_events,
        ScanVersions { event: Some(EVENT_PARSER_VERSION), ..ScanVersions::EMPTY },
    );
    let stored_events = list_event_files(events_dir)
        .into_iter()
        .filter_map(|path| read_event_index(&path).map(|event| (path, event)))
        .collect::<Vec<_>>();
    let active_indices = active_event_indices(&base, &stored_events)?;
    let mut active_anchors = HashMap::new();
    for index in active_indices {
        let path = &stored_events[index].0;
        if let Some(value) = read_json(path)
            && event_kind(&value) == "MessageEvent"
            && let Some(role) = message_role(&value)
            && let Some(content) = message_text(&value)
        {
            turns.push_message(role, content, event_timestamp(&value));
        }
        active_anchors.insert(index, turns.last_message_seq());
    }
    if include_events {
        for (index, (path, _)) in stored_events.iter().enumerate() {
            let Some(value) = read_json(path) else { continue };
            let context = event_context(
                &value,
                event_timestamp(&value),
                u32::try_from(turns.events.len())?,
                path,
            );
            let event = match event_kind(&value) {
                "ActionEvent" => action_event(&value, context, directory.as_deref()),
                "ObservationEvent" | "UserRejectObservation" | "AgentErrorEvent" => {
                    Some(observation_event(&value, context, directory.as_deref()))
                }
                _ => None,
            };
            if let Some(mut event) = event {
                event.visibility = Some(if active_anchors.contains_key(&index) {
                    EvidenceVisibility::Visible
                } else {
                    EvidenceVisibility::Inactive
                });
                event.message_seq = active_anchors.get(&index).copied().flatten();
                turns.push_event(event);
            }
        }
    }
    let updated_at = last_timestamp(mtime_ms, &turns.messages, &[], &turns.events);
    let Some(mut raw) = turns.into_session(
        source_id,
        directory,
        event_timestamp(&base),
        mtime_ms.unwrap_or(0),
        updated_at,
        None,
    ) else {
        return Ok(None);
    };
    raw.custom_title = title;
    Ok(Some(raw))
}

fn parse_docs_layout(path: &Path, source_id: &str, mtime_ms: Option<i64>) -> Option<RawSession> {
    let value = read_json(path)?;
    let id =
        json_string(&value, &["id", "conversation_id"]).unwrap_or_else(|| source_id.to_string());
    let messages = parse_docs_messages(&value);
    if messages.is_empty() {
        return None;
    }
    let started_at = first_timestamp(event_timestamp(&value), &messages, &[], &[])
        .unwrap_or(mtime_ms.unwrap_or(0));
    let mut raw = RawSession::search_only(
        id,
        workspace_dir(&value),
        started_at,
        last_timestamp(mtime_ms, &messages, &[], &[]),
        None,
        messages,
    );
    raw.source_file_path = path.to_str().map(str::to_string);
    raw.custom_title = json_string(&value, &["title", "name"]);
    Some(raw)
}

fn parse_docs_messages(value: &Value) -> Vec<RawMessage> {
    value
        .slice_at("messages")
        .iter()
        .filter_map(|item| {
            let role = parse_role(item.str_at("role").unwrap_or(""))?;
            let content = extract_text(item.get("content"))?;
            Some(RawMessage::new(role, content, event_timestamp(item)))
        })
        .collect()
}

fn list_event_files(events_dir: &Path) -> Vec<PathBuf> {
    let read = match fs::read_dir(events_dir) {
        Ok(read) => read,
        Err(err) => {
            debug!("cannot read OpenHands events {}: {err}", events_dir.display());
            return Vec::new();
        }
    };
    let mut files: Vec<(u64, String, PathBuf)> = Vec::new();
    for entry in read.flatten() {
        let path = entry.path();
        if !path.is_file() || path.extension().and_then(|ext| ext.to_str()) != Some("json") {
            continue;
        }
        let name = path.file_name().and_then(|name| name.to_str()).unwrap_or_default().to_string();
        files.push((event_ordinal(&name).unwrap_or(u64::MAX), name, path));
    }
    files.sort_by(|left, right| left.0.cmp(&right.0).then_with(|| left.1.cmp(&right.1)));
    files.into_iter().map(|(_, _, path)| path).collect()
}

fn active_event_indices(
    base: &Value,
    events: &[(PathBuf, EventIndexEntry)],
) -> anyhow::Result<Vec<usize>> {
    let mut by_id = HashMap::new();
    for (index, (_, event)) in events.iter().enumerate() {
        let id = event.id.trim().to_string();
        if by_id.insert(id.clone(), index).is_some() {
            return Err(anyhow::anyhow!("OpenHands event id {id} is duplicated"));
        }
    }
    let leaf = if let Some(leaf) = json_string(base, &["leaf_event_id"]) {
        Some(leaf)
    } else if base.bool_at("head_is_empty") == Some(true) {
        None
    } else {
        events
            .iter()
            .rev()
            .find(|(_, event)| {
                !matches!(
                    indexed_event_kind(event),
                    "ConversationStateUpdateEvent" | "ConversationErrorEvent"
                )
            })
            .map(|(_, event)| event.id.trim().to_string())
    };
    let Some(mut current) = leaf else {
        return Ok(Vec::new());
    };
    let mut indices = Vec::new();
    let mut seen = HashSet::new();
    loop {
        if !seen.insert(current.clone()) {
            return Err(anyhow::anyhow!("cycle in OpenHands event tree at {current}"));
        }
        let index = *by_id.get(&current).ok_or_else(|| {
            anyhow::anyhow!("OpenHands event tree references missing id {current}")
        })?;
        indices.push(index);
        current = match events[index].1.parent_id.as_deref().map(str::trim) {
            Some("__root__") => break,
            Some(parent) => parent.to_string(),
            None if index == 0 => break,
            None => events[index - 1].1.id.trim().to_string(),
        };
    }
    indices.reverse();
    Ok(indices)
}

fn indexed_event_kind(event: &EventIndexEntry) -> &str {
    [&event.kind, &event.type_name, &event.event_type]
        .into_iter()
        .find(|kind| !kind.is_empty())
        .map_or("", String::as_str)
}

fn event_ordinal(name: &str) -> Option<u64> {
    let stem = name.strip_suffix(".json")?;
    let rest = stem.strip_prefix("event-").or_else(|| stem.strip_prefix("event_"))?;
    rest.split(['-', '_']).next()?.parse().ok()
}

fn event_kind(value: &Value) -> &str {
    value
        .str_at("kind")
        .or_else(|| value.str_at("type"))
        .or_else(|| value.str_at("event_type"))
        .unwrap_or("")
}

fn event_timestamp(value: &Value) -> Option<i64> {
    timestamp_field(value.get("timestamp")).or_else(|| timestamp_field(value.get("created_at")))
}

fn timestamp_field(value: Option<&Value>) -> Option<i64> {
    json_i64(value)
        .or_else(|| rfc3339_ms(value))
        .or_else(|| naive_iso8601_ms(value, &TimeZone::system()))
}

fn naive_iso8601_ms(value: Option<&Value>, timezone: &TimeZone) -> Option<i64> {
    let text = value?.as_str()?.trim();
    let dt = jiff::civil::DateTime::strptime(
        "%FT%T%.f",
        super::json_util::limit_fraction(text).as_ref(),
    )
    .ok()?;
    let local = timezone.to_ambiguous_timestamp(dt);
    if matches!(local.offset(), jiff::tz::AmbiguousOffset::Gap { .. }) {
        return None;
    }
    super::json_util::unix_millis(local.earlier().ok()?, text)
}

fn workspace_dir(value: &Value) -> Option<String> {
    if let Some(text) = json_string(value, &["workspace", "cwd", "working_directory"]) {
        return Some(text);
    }
    json_string(
        value.get("workspace").unwrap_or(&Value::Null),
        &["working_dir", "working_directory", "cwd", "path"],
    )
}

fn message_role(value: &Value) -> Option<Role> {
    match value.str_at("source").unwrap_or("") {
        "user" => Some(Role::User),
        "agent" => Some(Role::Assistant),
        _ => parse_role(
            value
                .str_at("/llm_message/role")
                .or_else(|| value.str_at("/message/role"))
                .unwrap_or(""),
        ),
    }
}

fn message_text(value: &Value) -> Option<String> {
    ["/llm_message/content", "/message/content", "content", "text"]
        .into_iter()
        .find_map(|path| extract_text(value.val(path)))
        .filter(|content| !content.is_empty())
}

fn parse_role(role: &str) -> Option<Role> {
    match role {
        "user" | "human" => Some(Role::User),
        "assistant" | "agent" => Some(Role::Assistant),
        _ => None,
    }
}

fn extract_text(value: Option<&Value>) -> Option<String> {
    match value {
        Some(Value::String(text)) => {
            let text = text.trim();
            if text.is_empty() { None } else { Some(text.to_string()) }
        }
        Some(Value::Array(blocks)) => {
            let text = blocks
                .iter()
                .filter_map(crate::adapters::json_util::block_text)
                .collect::<Vec<_>>()
                .join("\n");
            let text = text.trim();
            if text.is_empty() { None } else { Some(text.to_string()) }
        }
        _ => None,
    }
}

fn action_event(
    value: &Value,
    context: events::EventContext,
    directory: Option<&str>,
) -> Option<RawSessionEvent> {
    let name = json_string(value, &["tool_name", "name"]).or_else(|| {
        json_string(value.pointer("/action").unwrap_or(&Value::Null), &["kind", "name"])
    })?;
    let action = value.get("action").filter(|action| action.is_object());
    let mut event = events::tool_call_event(context, name.clone(), action);
    event.kind = "tool_call".to_string();
    event.target = None;
    if let Some(action) = action {
        if matches!(name.as_str(), "file_editor" | "planning_file_editor") {
            event.files = file_editor_evidence(action, FileEvidenceKind::Call, directory);
            if let Some(file) = event.files.first() {
                event.kind =
                    if file.operation == FileOperation::Read { "file_read" } else { "file_write" }
                        .to_string();
                event.target = Some(file.path.clone());
            }
        } else if name == "terminal" && action.bool_at("is_input") != Some(true) {
            event.kind = "command".to_string();
            event.target = action.str_at("command").map(str::to_string);
            if let Some(command) = event.target.as_deref() {
                let (files, status) = events::shell_file_evidence(command, None);
                event.files = files;
                event.command_evidence_status = Some(status);
            }
        }
    }
    event.tool_call_id = json_string(value, &["tool_call_id"]);
    event.attrs_json = Some(value.to_string());
    Some(event)
}

fn observation_event(
    value: &Value,
    context: events::EventContext,
    directory: Option<&str>,
) -> RawSessionEvent {
    let name = json_string(value, &["tool_name", "name"]);
    let summary = extract_text(value.get("content"))
        .or_else(|| extract_text(value.val("/observation/content")))
        .or_else(|| json_string(value, &["error", "rejection_reason"]));
    let mut event = events::tool_result_event(context, name.clone(), summary);
    event.status = match event_kind(value) {
        "UserRejectObservation" => Some("rejected".to_string()),
        "AgentErrorEvent" => Some("error".to_string()),
        _ => value
            .bool_at("/observation/is_error")
            .map(|error| if error { "error" } else { "success" }.to_string()),
    };
    if matches!(name.as_deref(), Some("file_editor" | "planning_file_editor"))
        && let Some(observation) = value.get("observation")
    {
        event.files = file_editor_evidence(observation, FileEvidenceKind::Observation, directory);
        event.target = event.files.first().map(|file| file.path.clone());
    }
    event.tool_call_id = json_string(value, &["tool_call_id"]);
    event.attrs_json = Some(value.to_string());
    event
}

fn file_editor_evidence(
    value: &Value,
    kind: FileEvidenceKind,
    directory: Option<&str>,
) -> Vec<FileEvidence> {
    let operation = match value.str_at("command") {
        Some("view") => FileOperation::Read,
        Some("create" | "str_replace" | "insert" | "undo_edit") => FileOperation::Write,
        _ => return Vec::new(),
    };
    let Some(path) = value.nonblank_at("path") else {
        return Vec::new();
    };
    vec![FileEvidence {
        path: path.to_string(),
        operation,
        kind,
        cwd: directory.map(str::to_string),
        target: None,
    }]
}

fn event_context(
    value: &Value,
    timestamp: Option<i64>,
    event_seq: u32,
    path: &Path,
) -> events::EventContext {
    events::EventContext {
        event_seq,
        timestamp,
        source_path: path.to_str().map(str::to_string),
        source_event_id: json_string(value, &["id"]),
        message_seq: None,
        parser_version: EVENT_PARSER_VERSION,
    }
}

fn json_string(value: &Value, keys: &[&str]) -> Option<String> {
    keys.iter().find_map(|key| value.trimmed_string_at(key))
}

fn read_json(path: &Path) -> Option<Value> {
    let Ok(raw) = fs::read_to_string(path) else { return None };
    match serde_json::from_str(&raw) {
        Ok(value) => Some(value),
        Err(err) => {
            warn!("failed to parse OpenHands JSON {}: {err}", path.display());
            None
        }
    }
}

fn read_event_index(path: &Path) -> Option<EventIndexEntry> {
    let Ok(file) = fs::File::open(path) else { return None };
    match serde_json::from_reader(BufReader::new(file)) {
        Ok(event) => Some(event),
        Err(err) => {
            warn!("failed to index OpenHands JSON {}: {err}", path.display());
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixtures_dir() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/openhands")
    }

    fn copy_tree(from: &Path, to: &Path) {
        for entry in walkdir::WalkDir::new(from).into_iter().filter_map(Result::ok) {
            let relative = entry.path().strip_prefix(from).unwrap();
            let dest = to.join(relative);
            if entry.file_type().is_dir() {
                fs::create_dir_all(&dest).unwrap();
            } else if entry.file_type().is_file() {
                if let Some(parent) = dest.parent() {
                    fs::create_dir_all(parent).unwrap();
                }
                fs::copy(entry.path(), dest).unwrap();
            }
        }
    }

    #[test]
    fn openhands_conversations_dir_wins() {
        let root = tempfile::tempdir().unwrap();
        let conversations = root.path().join("cli-conversations");
        fs::create_dir_all(&conversations).unwrap();
        fs::create_dir_all(root.path().join("persist/conversations")).unwrap();
        fs::create_dir_all(root.path().join("oh/conversations")).unwrap();
        fs::create_dir_all(root.path().join("legacy/conversations")).unwrap();
        fs::create_dir_all(root.path().join("home/.openhands/conversations")).unwrap();
        let resolved = conversations_dir_from(
            Some(&conversations.to_string_lossy()),
            Some(root.path().join("persist").to_string_lossy().into_owned()),
            Some(root.path().join("oh").to_string_lossy().into_owned()),
            Some(root.path().join("legacy").to_string_lossy().into_owned()),
            Some(root.path().join("home")),
        )
        .unwrap();
        assert_eq!(resolved, conversations);
    }

    #[test]
    fn naive_iso8601_timestamp_uses_source_local_timezone() {
        let naive = serde_json::json!({ "timestamp": "2026-01-01T00:00:01" });
        let zulu = serde_json::json!({ "timestamp": "2026-01-01T00:00:01Z" });
        let eastern = jiff::tz::offset(-5).to_time_zone();
        assert_eq!(naive_iso8601_ms(naive.get("timestamp"), &eastern), Some(1_767_243_601_000));
        assert_eq!(event_timestamp(&zulu), Some(1_767_225_601_000));
    }

    #[test]
    fn sdk_layout_sorts_by_numeric_ordinal_not_lex() {
        assert!(
            event_ordinal("event-100000-ddd.json").unwrap()
                > event_ordinal("event-99999-ccc.json").unwrap()
        );
        assert!(
            "event-100000-ddd.json" < "event-99999-ccc.json",
            "lex order would invert 100000 vs 99999"
        );
        let dir = fixtures_dir().join("sdk-layout");
        let session = parse_conversation_dir(&dir, "sdk-conv-1", Some(1), true).unwrap().unwrap();
        assert_eq!(session.source_id, "sdk-conv-1");
        assert_eq!(session.source_file_path.as_deref(), dir.join("events").to_str());
        assert_eq!(session.directory.as_deref(), Some("/tmp/oh-sdk"));
        assert_eq!(session.started_at, 1_767_225_601_000);
        assert_eq!(session.custom_title.as_deref(), Some("SDK conversation"));
        assert_eq!(session.messages.len(), 2);
        assert_eq!(session.messages[0].content, "first user turn");
        assert_eq!(session.messages[1].content, "ordinal 99999 assistant");
        assert_eq!(session.events.len(), 2);
        assert_eq!(session.events[0].name.as_deref(), Some("terminal"));
        assert_eq!(session.events[0].kind, "command");
        assert_eq!(session.events[1].kind, "tool_result");
    }

    #[test]
    fn sdk_layout_reads_only_the_active_branch() {
        let root = tempfile::tempdir().unwrap();
        let conversation = root.path().join("branching");
        let events = conversation.join("events");
        fs::create_dir_all(&events).unwrap();
        fs::write(
            conversation.join("base_state.json"),
            serde_json::to_vec(&serde_json::json!({
                "leaf_event_id": "active-result"
            }))
            .unwrap(),
        )
        .unwrap();
        for (ordinal, value) in [
            serde_json::json!({
                "kind": "MessageEvent",
                "id": "root",
                "parent_id": null,
                "source": "user",
                "llm_message": { "content": "root message" }
            }),
            serde_json::json!({
                "kind": "MessageEvent",
                "id": "abandoned",
                "parent_id": "root",
                "source": "agent",
                "llm_message": { "content": "abandoned branch" }
            }),
            serde_json::json!({"kind":"ActionEvent","id":"abandoned-action","parent_id":"abandoned","tool_name":"file_editor","tool_call_id":"old-call","action":{"command":"create","path":"/repo/old.rs","file_text":"old"}}),
            serde_json::json!({"kind":"ObservationEvent","id":"abandoned-result","parent_id":"abandoned-action","tool_name":"file_editor","tool_call_id":"old-call","action_id":"abandoned-action","observation":{"command":"create","path":"/repo/old.rs","is_error":false,"new_content":"old"}}),
            serde_json::json!({
                "kind": "MessageEvent",
                "id": "active",
                "parent_id": "root",
                "source": "agent",
                "llm_message": { "content": "active branch" }
            }),
            serde_json::json!({"kind":"ActionEvent","id":"active-action","parent_id":"active","tool_name":"file_editor","tool_call_id":"new-call","action":{"command":"str_replace","path":"/repo/new.rs","old_str":"old","new_str":"new"}}),
            serde_json::json!({"kind":"ObservationEvent","id":"active-result","parent_id":"active-action","tool_name":"file_editor","tool_call_id":"new-call","action_id":"active-action","observation":{"command":"str_replace","path":"/repo/new.rs","is_error":false,"old_content":"old","new_content":"new"}}),
        ]
        .into_iter()
        .enumerate()
        {
            fs::write(
                events.join(format!("event-{ordinal:05}-{ordinal}.json")),
                serde_json::to_vec(&value).unwrap(),
            )
            .unwrap();
        }
        let session =
            parse_conversation_dir(&conversation, "branching", Some(1), true).unwrap().unwrap();
        let messages =
            session.messages.iter().map(|message| message.content.clone()).collect::<Vec<_>>();
        assert_eq!(messages, vec!["root message", "active branch"]);
        assert_eq!(session.events.len(), 4);
        assert_eq!(session.events[0].visibility, Some(EvidenceVisibility::Inactive));
        assert_eq!(session.events[1].visibility, Some(EvidenceVisibility::Inactive));
        assert_eq!(session.events[0].message_seq, None);
        assert_eq!(session.events[2].visibility, Some(EvidenceVisibility::Visible));
        assert_eq!(session.events[2].message_seq, Some(1));
        assert_eq!(session.events[2].tool_call_id, session.events[3].tool_call_id);
        assert_eq!(session.events[2].files[0].kind, FileEvidenceKind::Call);
        assert_eq!(session.events[3].files[0].kind, FileEvidenceKind::Observation);
        assert_eq!(session.events[3].status.as_deref(), Some("success"));
        let native: Value =
            serde_json::from_str(session.events[3].attrs_json.as_deref().unwrap()).unwrap();
        assert_eq!(native["parent_id"], "active-action");
        assert_eq!(native["action_id"], "active-action");
    }

    #[test]
    fn native_non_executable_actions_and_results_preserve_status() {
        let action = serde_json::json!({"kind":"ActionEvent","id":"invalid-action","tool_name":"file_editor","tool_call_id":"call-1","action":null,"tool_call":{"name":"file_editor","arguments":"{invalid"}});
        let context = event_context(&action, None, 0, Path::new("event-1.json"));
        let event = action_event(&action, context, Some("/repo")).unwrap();
        assert_eq!(event.tool_call_id.as_deref(), Some("call-1"));
        assert!(event.files.is_empty());
        assert_eq!(event.status, None);
        assert_eq!(
            serde_json::from_str::<Value>(event.attrs_json.as_deref().unwrap()).unwrap(),
            action
        );
        for (value, status) in [
            (
                serde_json::json!({"kind":"AgentErrorEvent","id":"error-1","tool_call_id":"call-1","tool_name":"file_editor","error":"invalid arguments"}),
                Some("error"),
            ),
            (
                serde_json::json!({"kind":"UserRejectObservation","id":"reject-1","tool_call_id":"call-1","tool_name":"file_editor","action_id":"invalid-action","rejection_reason":"declined"}),
                Some("rejected"),
            ),
            (
                serde_json::json!({"kind":"ObservationEvent","id":"result-1","tool_call_id":"call-1","tool_name":"file_editor","observation":{"command":"str_replace","path":"/repo/a.rs","is_error":true,"content":[]}}),
                Some("error"),
            ),
            (
                serde_json::json!({"kind":"ObservationEvent","id":"result-2","tool_call_id":"call-1","tool_name":"file_editor","observation":{"command":"view","path":"/repo/a.rs","content":[]}}),
                None,
            ),
        ] {
            let context = event_context(&value, None, 1, Path::new("event-2.json"));
            let event = observation_event(&value, context, Some("/repo"));
            assert_eq!(event.status.as_deref(), status);
            assert_eq!(event.tool_call_id.as_deref(), Some("call-1"));
            assert!(event.files.iter().all(|file| file.kind == FileEvidenceKind::Observation));
            assert_eq!(
                serde_json::from_str::<Value>(event.attrs_json.as_deref().unwrap()).unwrap(),
                value
            );
        }
    }

    #[test]
    fn sdk_layout_respects_an_empty_head() {
        let root = tempfile::tempdir().unwrap();
        let conversation = root.path().join("empty-head");
        copy_tree(&fixtures_dir().join("sdk-layout"), &conversation);
        fs::write(
            conversation.join("base_state.json"),
            serde_json::to_vec(&serde_json::json!({
                "leaf_event_id": null,
                "head_is_empty": true
            }))
            .unwrap(),
        )
        .unwrap();
        let session =
            parse_conversation_dir(&conversation, "empty-head", Some(1), true).unwrap().unwrap();
        assert!(session.messages.is_empty());
        assert_eq!(session.events.len(), 2);
        assert!(
            session
                .events
                .iter()
                .all(|event| event.visibility == Some(EvidenceVisibility::Inactive))
        );
    }

    #[test]
    fn sdk_snapshot_tracks_base_state_changes() {
        let root = tempfile::tempdir().unwrap();
        let conversation = root.path().join("sdk-conv-1");
        copy_tree(&fixtures_dir().join("sdk-layout"), &conversation);
        let entry = collect_conversation_entries(root.path()).pop().unwrap();
        let before = conversation_snapshot(&entry).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(10));
        fs::write(
            conversation.join("base_state.json"),
            serde_json::to_vec(&serde_json::json!({
                "leaf_event_id": "msg-user-1",
                "head_is_empty": false
            }))
            .unwrap(),
        )
        .unwrap();
        let after = conversation_snapshot(&entry).unwrap();
        assert_ne!(before, after);
        assert!(after.effective_mtime_ms() > before.effective_mtime_ms());
    }

    #[test]
    fn docs_layout_conversation_json_is_used_only_without_events() {
        let session = parse_conversation_dir(
            &fixtures_dir().join("docs-layout"),
            "abc123def456",
            Some(9),
            true,
        )
        .unwrap()
        .unwrap();
        assert_eq!(session.source_id, "abc123def456");
        assert_eq!(session.directory.as_deref(), Some("/tmp/oh-docs"));
        assert_eq!(session.messages[0].content, "Fix the login bug in auth.py");
        assert_eq!(session.messages[1].content, "Looking at auth.py now");
        assert!(session.events.is_empty());
        assert_eq!(session.event_parser_version, Some(EVENT_PARSER_VERSION));
    }

    #[test]
    fn scan_uses_stat_target_mtime() {
        let sessions = scan_conversations(&fixtures_dir());
        let sdk =
            sessions.iter().find(|session| session.source_id == "sdk-layout").expect("sdk-layout");
        assert_ne!(sdk.updated_at, Some(0));
        assert!(sdk.updated_at.unwrap_or(0) > 0);
    }

    #[test]
    fn collect_identifies_events_or_conversation_json() {
        let root = tempfile::tempdir().unwrap();
        copy_tree(&fixtures_dir().join("sdk-layout"), &root.path().join("sdk-conv-1"));
        copy_tree(&fixtures_dir().join("docs-layout"), &root.path().join("abc123def456"));
        fs::create_dir_all(root.path().join("empty")).unwrap();
        let mut ids: Vec<_> = collect_conversation_entries(root.path())
            .into_iter()
            .map(|entry| entry.session_id)
            .collect();
        ids.sort();
        assert_eq!(ids, vec!["abc123def456", "sdk-conv-1"]);
    }
}
