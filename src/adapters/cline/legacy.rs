use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;
use tracing::debug;

use crate::adapters::events::{self, EventContext};
use crate::adapters::file_scan::{self, FileScanEntry};
use crate::adapters::json_util;
use crate::adapters::{AdapterSyncContext, RawMessage, RawSession, SyncScanResult};
use crate::types::RawSessionEvent;

use super::{EVENT_PARSER_VERSION, cli_store};

pub(super) fn append_legacy_api_events(
    record: &Value,
    index: usize,
    path: &Path,
    events: &mut Vec<RawSessionEvent>,
) {
    const TOOLS: &[&str] = &[
        "ask_followup_question",
        "attempt_completion",
        "execute_command",
        "replace_in_file",
        "read_file",
        "write_to_file",
        "search_files",
        "list_files",
        "list_code_definition_names",
        "browser_action",
        "use_mcp_tool",
        "access_mcp_resource",
        "load_mcp_documentation",
        "new_task",
        "plan_mode_respond",
        "act_mode_respond",
        "focus_chain",
        "web_fetch",
        "web_search",
        "condense",
        "summarize_task",
        "report_bug",
        "new_rule",
        "apply_patch",
        "generate_explanation",
        "use_skill",
        "use_subagents",
        "apply_diff",
        "insert_content",
        "switch_mode",
        "fetch_instructions",
        "codebase_search",
        "update_todo_list",
        "run_slash_command",
        "generate_image",
    ];
    const PARAMS: &[&str] = &[
        "command",
        "requires_approval",
        "path",
        "absolutePath",
        "content",
        "diff",
        "regex",
        "file_pattern",
        "recursive",
        "action",
        "url",
        "coordinate",
        "text",
        "query",
        "allowed_domains",
        "blocked_domains",
        "prompt",
        "server_name",
        "tool_name",
        "arguments",
        "uri",
        "question",
        "options",
        "response",
        "result",
        "context",
        "title",
        "what_happened",
        "steps_to_reproduce",
        "api_request_output",
        "additional_context",
        "needs_more_exploration",
        "task_progress",
        "timeout",
        "input",
        "from_ref",
        "to_ref",
        "skill_name",
        "prompt_1",
        "prompt_2",
        "prompt_3",
        "prompt_4",
        "prompt_5",
        "line_count",
        "mode_slug",
        "reason",
        "line",
        "mode",
        "message",
        "cwd",
        "follow_up",
        "task",
        "size",
        "args",
        "start_line",
        "end_line",
        "todos",
        "image",
        "files",
    ];
    let content = record.get("content").unwrap_or(&Value::Null);
    let parts =
        content.as_array().map(Vec::as_slice).unwrap_or_else(|| std::slice::from_ref(content));
    for (part_index, part) in parts.iter().enumerate() {
        let text = part.as_str().or_else(|| {
            (part.get("type").and_then(Value::as_str) == Some("text"))
                .then(|| part.get("text").and_then(Value::as_str))
                .flatten()
        });
        let Some(text) = text else {
            continue;
        };
        if record.get("role").and_then(Value::as_str) == Some("user") {
            if let Some((header, _)) =
                text.strip_prefix('[').and_then(|text| text.split_once("] Result:"))
                && let Some(name) =
                    header.split_whitespace().next().filter(|name| TOOLS.contains(name))
            {
                let mut event = events::tool_result_event(
                    EventContext {
                        event_seq: events.len() as u32,
                        timestamp: json_util::json_i64(record.get("ts")),
                        source_path: path.to_str().map(str::to_string),
                        source_event_id: Some(format!(
                            "{}:{index}:text:{part_index}",
                            record.get("id").and_then(Value::as_str).unwrap_or("message")
                        )),
                        message_seq: None,
                        parser_version: EVENT_PARSER_VERSION,
                    },
                    Some(name.to_string()),
                    Some(text.to_string()),
                );
                event.attrs_json = Some(record.to_string());
                events.push(event);
            }
            continue;
        }
        let mut cursor = 0;
        while cursor < text.len() {
            let Some((start, name)) = TOOLS
                .iter()
                .filter_map(|name| {
                    text[cursor..].find(&format!("<{name}>")).map(|offset| (cursor + offset, *name))
                })
                .min_by_key(|(start, _)| *start)
            else {
                break;
            };
            cursor = start + name.len() + 2;
            let close = format!("</{name}>");
            let mut input = serde_json::Map::new();
            while cursor < text.len() {
                if text[cursor..].starts_with(&close) {
                    cursor += close.len();
                    break;
                }
                if let Some(param) =
                    PARAMS.iter().find(|param| text[cursor..].starts_with(&format!("<{param}>")))
                {
                    cursor += param.len() + 2;
                    let close_param = format!("</{param}>");
                    let Some(end) = text[cursor..].find(&close_param) else {
                        cursor = text.len();
                        break;
                    };
                    input.insert(
                        (*param).to_string(),
                        Value::String(text[cursor..cursor + end].trim().to_string()),
                    );
                    cursor += end + close_param.len();
                } else {
                    cursor += text[cursor..].chars().next().unwrap().len_utf8();
                }
            }
            if matches!(name, "read_file" | "apply_diff")
                && let Some(args) = input.get("args").and_then(Value::as_str)
            {
                let mut files = Vec::new();
                let mut remaining = args;
                while let Some((_, after_open)) = remaining.split_once("<file>") {
                    let Some((file, after_close)) = after_open.split_once("</file>") else {
                        break;
                    };
                    if let Some((_, after_path)) = file.split_once("<path>")
                        && let Some((path, _)) = after_path.split_once("</path>")
                    {
                        let mut decoded = String::new();
                        let mut rest = path.trim();
                        while let Some((prefix, entity)) = rest.split_once('&') {
                            decoded.push_str(prefix);
                            let Some((entity, after)) = entity.split_once(';') else {
                                decoded.push('&');
                                decoded.push_str(entity);
                                rest = "";
                                break;
                            };
                            let character = match entity {
                                "amp" => Some('&'),
                                "lt" => Some('<'),
                                "gt" => Some('>'),
                                "quot" => Some('"'),
                                "apos" => Some('\''),
                                entity if entity.starts_with("#x") => {
                                    u32::from_str_radix(&entity[2..], 16)
                                        .ok()
                                        .and_then(char::from_u32)
                                }
                                entity if entity.starts_with('#') => {
                                    entity[1..].parse::<u32>().ok().and_then(char::from_u32)
                                }
                                _ => None,
                            };
                            if let Some(character) = character {
                                decoded.push(character);
                            } else {
                                decoded.push('&');
                                decoded.push_str(entity);
                                decoded.push(';');
                            }
                            rest = after;
                        }
                        decoded.push_str(rest);
                        files.push(serde_json::json!({ "path": decoded }));
                    }
                    remaining = after_close;
                }
                input.insert("files".to_string(), Value::Array(files));
            }
            let message = serde_json::json!({
                "id": record.get("id"), "ts": record.get("ts"), "role": "assistant",
                "content": [{"type": "tool_use", "name": name, "input": input}]
            });
            let before = events.len();
            cli_store::append_tool_events(&message, index, path, None, events);
            for event in &mut events[before..] {
                event.source_event_id = Some(format!(
                    "{}:{index}:text:{part_index}:byte:{start}",
                    record.get("id").and_then(Value::as_str).unwrap_or("message")
                ));
                event.attrs_json = Some(record.to_string());
            }
        }
    }
}

pub(super) fn task_started_at(entry: &FileScanEntry, messages: &[RawMessage]) -> i64 {
    if let Ok(ts) = entry.session_id.parse::<i64>() {
        return ts;
    }
    let Some(task_dir) = entry.stat_target.parent() else {
        return messages.first().and_then(|message| message.timestamp).unwrap_or(0);
    };
    read_history_i64(&task_dir.join("history_item.json"), "ts")
        .or_else(|| read_history_i64(&task_dir.join("history.json"), "ts"))
        .or_else(|| messages.first().and_then(|message| message.timestamp))
        .unwrap_or(0)
}

fn read_history_i64(path: &Path, field: &str) -> Option<i64> {
    let content = fs::read_to_string(path).ok()?;
    let meta: Value = serde_json::from_str(&content).ok()?;
    json_util::json_i64(meta.get(field))
}

pub(super) fn extract_directory(messages_path: &Path) -> Option<String> {
    let task_dir = messages_path.parent()?;
    if let Some(workspace) = read_history_workspace(&task_dir.join("history_item.json"))
        .or_else(|| read_history_workspace(&task_dir.join("history.json")))
    {
        return Some(workspace);
    }
    extract_directory_from_metadata(&task_dir.join("task_metadata.json"))
}

pub(super) fn read_history_workspace(path: &Path) -> Option<String> {
    let content = fs::read_to_string(path).ok()?;
    let meta: Value = serde_json::from_str(&content).ok()?;
    meta.get("workspace")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

fn extract_directory_from_metadata(metadata_path: &Path) -> Option<String> {
    let content = fs::read_to_string(metadata_path).ok()?;
    let meta: Value = serde_json::from_str(&content).ok()?;
    let files = meta.get("files_in_context").and_then(|v| v.as_array())?;
    if let Some(first_file) = files.first()
        && let Some(path_str) = first_file.get("path").and_then(|v| v.as_str())
        && let Some(parent) = Path::new(path_str).parent()
    {
        return Some(parent.to_string_lossy().to_string());
    }
    None
}

pub(super) fn collect_all_entries(tasks_dirs: &[PathBuf]) -> Vec<FileScanEntry> {
    tasks_dirs.iter().flat_map(|dir| collect_cline_entries(dir)).collect()
}

pub(super) fn collect_cline_entries(tasks_dir: &Path) -> Vec<FileScanEntry> {
    let mut entries = Vec::new();
    let dir_entries = match fs::read_dir(tasks_dir) {
        Ok(e) => e,
        Err(e) => {
            debug!("cannot read Cline tasks dir: {e}");
            return vec![];
        }
    };
    for entry in dir_entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let Some(dir_name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let ui_path = path.join("ui_messages.json");
        let api_path = path.join("api_conversation_history.json");
        let messages_path = if ui_path.is_file() {
            ui_path
        } else if api_path.is_file() {
            api_path
        } else {
            continue;
        };
        entries.push(FileScanEntry {
            session_id: dir_name.to_string(),
            stat_target: messages_path,
            directory: None,
        });
    }
    entries
}

pub(super) fn task_snapshot(
    entry: &FileScanEntry,
) -> Option<file_scan::FileScanSnapshot<Vec<Option<file_scan::FileMetadataSnapshot>>>> {
    let dir = entry.stat_target.parent()?;
    let files = [
        "ui_messages.json",
        "api_conversation_history.json",
        "history_item.json",
        "history.json",
        "task_metadata.json",
    ]
    .into_iter()
    .map(|name| file_scan::file_metadata_snapshot(&dir.join(name)))
    .collect::<Vec<_>>();
    let mtime =
        files.iter().flatten().filter_map(file_scan::FileMetadataSnapshot::mtime_ms).max()?;
    Some(file_scan::FileScanSnapshot::new(mtime, files))
}

pub(super) fn ids_covered_by_plugin(
    context: &AdapterSyncContext,
    emitted: &[RawSession],
) -> HashSet<String> {
    let mut ids = emitted.iter().map(|session| session.source_id.clone()).collect::<HashSet<_>>();
    for path in context.session_paths() {
        if !is_cli_source_path(path.source_file_path.as_deref()) {
            ids.insert(path.source_id.clone());
        }
    }
    ids
}

pub(super) fn is_cli_source_path(path: Option<&str>) -> bool {
    path.is_some_and(|value| {
        value.ends_with(".messages.json") && !value.ends_with("ui_messages.json")
    })
}

pub(super) fn merge_scan_results(into: &mut SyncScanResult, extra: SyncScanResult) {
    into.sessions.extend(extra.sessions);
    into.observations.extend(extra.observations);
    into.stats.skipped_sessions += extra.stats.skipped_sessions;
    into.stats.filtered_sessions += extra.stats.filtered_sessions;
    into.stats.candidates += extra.stats.candidates;
    into.stats.rejected_before_parse += extra.stats.rejected_before_parse;
    into.stats.parsed += extra.stats.parsed;
}
