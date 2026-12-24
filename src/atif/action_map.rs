use serde_json::Value;

use super::actions::{
    CanonicalAction, CanonicalActionPayload, CanonicalFileDelete, CanonicalFileList,
    CanonicalFileMove, CanonicalFileRead, CanonicalFileSearch, CanonicalFileWrite,
    CanonicalMcpProvenance, CanonicalMultiAction, CanonicalSearch, CanonicalShellCommand,
    CanonicalSkillActivate, CanonicalSubagent, CanonicalWebFetch, FileWriteOperation,
};
use super::types::JsonObject;
use crate::types::{FileEvidence, FileOperation, RawSessionEvent};

pub(crate) fn parse_mcp_tool_name(name: &str) -> Option<CanonicalMcpProvenance> {
    if let Some(rest) = name.strip_prefix("mcp__")
        && let Some((server, tool)) = rest.split_once("__")
        && !server.is_empty()
        && !tool.is_empty()
    {
        return Some(CanonicalMcpProvenance {
            server_name: server.to_owned(),
            server_identifier: None,
            tool_name: tool.to_owned(),
        });
    }
    if let Some(rest) = name.strip_prefix("mcp:")
        && let Some((server, tool)) = rest.split_once(':')
        && !server.is_empty()
        && !tool.is_empty()
    {
        return Some(CanonicalMcpProvenance {
            server_name: server.to_owned(),
            server_identifier: None,
            tool_name: tool.to_owned(),
        });
    }
    None
}

pub(crate) fn canonical_action_from_event(event: &RawSessionEvent) -> Option<CanonicalAction> {
    let args = event
        .attrs_json
        .as_deref()
        .and_then(|raw| serde_json::from_str::<Value>(raw).ok())
        .and_then(|val| val.as_object().cloned());
    let name = event.name.as_deref().unwrap_or("");
    let lower_name = name.to_ascii_lowercase();
    let mcp = parse_mcp_tool_name(name);

    let specialized = if event.kind == "command" || is_shell_tool(&lower_name) {
        str_arg(args.as_ref(), &["command", "cmd", "CommandLine"])
            .or_else(|| non_empty(event.target.as_deref()))
            .map(|command| {
                CanonicalAction::new(CanonicalActionPayload::ShellCommand {
                    shell_command: CanonicalShellCommand {
                        task_id: str_arg(args.as_ref(), &["task_id"]),
                        cwd: str_arg(args.as_ref(), &["cwd", "workdir", "Cwd"]),
                        command,
                        exit_code: event
                            .exit_code
                            .filter(|&v| i32::try_from(v).is_ok())
                            .or_else(|| int_arg(args.as_ref(), &["exit_code", "exitCode"])),
                        timeout_sec: None,
                    },
                })
            })
    } else if is_subagent_tool(&event.kind, &lower_name) {
        let agent_name = str_arg(args.as_ref(), &["subagent_type", "agent_name", "role", "Role"])
            .or_else(|| non_empty(event.name.as_deref()));
        let prompt = str_arg(args.as_ref(), &["prompt", "Prompt", "description"]);
        let trajectory_id = str_arg(args.as_ref(), &["trajectory_id", "session_id"]);
        Some(CanonicalAction::new(CanonicalActionPayload::Subagent {
            subagent: CanonicalSubagent {
                trajectory_id,
                uri: None,
                agent_name,
                agent_identifier: None,
                prompt,
                usage: None,
            },
        }))
    } else if is_skill_tool(&lower_name) {
        str_arg(args.as_ref(), &["skill", "skill_name", "name"])
            .or_else(|| non_empty(event.target.as_deref()))
            .map(|skill_name| {
                CanonicalAction::new(CanonicalActionPayload::SkillActivate {
                    skill_activate: CanonicalSkillActivate {
                        skill_name,
                        skill_identifier: None,
                        prompt: str_arg(args.as_ref(), &["args", "prompt"]),
                    },
                })
            })
    } else if is_web_fetch_tool(&lower_name) {
        str_arg(args.as_ref(), &["url", "Url", "uri"])
            .or_else(|| non_empty(event.target.as_deref()))
            .map(|url| {
                CanonicalAction::new(CanonicalActionPayload::WebFetch {
                    web_fetch: CanonicalWebFetch {
                        method: str_arg(args.as_ref(), &["method"]),
                        url,
                        headers: None,
                        request_body: None,
                        response_status: None,
                    },
                })
            })
    } else if is_web_search_tool(&lower_name) {
        str_arg(args.as_ref(), &["query", "q"]).or_else(|| non_empty(event.target.as_deref())).map(
            |query| {
                CanonicalAction::new(CanonicalActionPayload::Search {
                    search: CanonicalSearch { query, source: Some("web".to_owned()) },
                })
            },
        )
    } else if event.kind == "file_write" || is_file_write_tool(&lower_name) {
        canonical_from_file_mutation(event, &lower_name, args.as_ref())
    } else if event.kind == "file_read" || is_file_read_tool(&lower_name) {
        str_arg(args.as_ref(), &["path", "file_path", "filePath", "Path"])
            .or_else(|| event.files.first().map(|file| file.path.clone()))
            .or_else(|| non_empty(event.target.as_deref()))
            .map(|path| {
                CanonicalAction::new(CanonicalActionPayload::FileRead {
                    file_read: CanonicalFileRead {
                        scope: None,
                        path,
                        line_start: positive_u64_arg(
                            args.as_ref(),
                            &["line_start", "offset", "StartLine"],
                        ),
                        line_end: positive_u64_arg(args.as_ref(), &["line_end", "EndLine"]),
                        digest: None,
                    },
                })
            })
    } else if event.kind == "search" || is_file_search_or_list_tool(&lower_name) {
        canonical_from_search(event, &lower_name, args.as_ref())
    } else {
        None
    };

    if let Some(mut action) = specialized {
        if action.mcp.is_none() {
            action.mcp = mcp;
        }
        return Some(action);
    }
    if let Some(provenance) = mcp {
        return Some(CanonicalAction::mcp_tool(provenance));
    }
    if !event.files.is_empty() {
        return canonical_from_file_evidence(&event.files);
    }
    None
}

fn canonical_from_file_mutation(
    event: &RawSessionEvent,
    lower_name: &str,
    args: Option<&JsonObject>,
) -> Option<CanonicalAction> {
    if !event.files.is_empty()
        && let Some(action) = canonical_from_file_evidence(&event.files)
    {
        return Some(action);
    }
    if lower_name.contains("move") || lower_name.contains("rename") {
        let source = str_arg(args, &["source", "old_path", "from"])?;
        let destination = str_arg(args, &["destination", "new_path", "to"])?;
        return Some(CanonicalAction::new(CanonicalActionPayload::FileMove {
            file_move: CanonicalFileMove { scope: None, source, destination },
        }));
    }
    let path = str_arg(args, &["path", "file_path", "filePath", "Path"])
        .or_else(|| non_empty(event.target.as_deref()))?;
    if lower_name.contains("delete") || lower_name.contains("remove") {
        return Some(CanonicalAction::new(CanonicalActionPayload::FileDelete {
            file_delete: CanonicalFileDelete {
                scope: None,
                path,
                recurse: bool_arg(args, &["recurse", "recursive"]),
                before_digest: None,
            },
        }));
    }
    let operation = if lower_name.contains("edit") || lower_name.contains("patch") {
        Some(FileWriteOperation::Edit)
    } else if bool_arg(args, &["append", "Append"]) == Some(true) {
        Some(FileWriteOperation::Append)
    } else if lower_name.contains("write") || lower_name.contains("create") {
        Some(FileWriteOperation::Create)
    } else {
        None
    };
    Some(CanonicalAction::new(CanonicalActionPayload::FileWrite {
        file_write: CanonicalFileWrite {
            scope: None,
            path,
            operation,
            diff: str_arg(args, &["diff", "patch"]),
            lines_added: None,
            lines_deleted: None,
            before_digest: None,
            after_digest: None,
        },
    }))
}

fn canonical_from_file_evidence(files: &[FileEvidence]) -> Option<CanonicalAction> {
    let mut actions = Vec::new();
    let mut idx = 0;
    while idx < files.len() {
        let file = &files[idx];
        match file.operation {
            FileOperation::Read => {
                actions.push(CanonicalAction::new(CanonicalActionPayload::FileRead {
                    file_read: CanonicalFileRead {
                        scope: None,
                        path: file.path.clone(),
                        line_start: None,
                        line_end: None,
                        digest: None,
                    },
                }));
            }
            FileOperation::Write => {
                actions.push(CanonicalAction::new(CanonicalActionPayload::FileWrite {
                    file_write: CanonicalFileWrite {
                        scope: None,
                        path: file.path.clone(),
                        operation: Some(FileWriteOperation::Edit),
                        diff: None,
                        lines_added: None,
                        lines_deleted: None,
                        before_digest: None,
                        after_digest: None,
                    },
                }));
            }
            FileOperation::Delete => {
                actions.push(CanonicalAction::new(CanonicalActionPayload::FileDelete {
                    file_delete: CanonicalFileDelete {
                        scope: None,
                        path: file.path.clone(),
                        recurse: None,
                        before_digest: None,
                    },
                }));
            }
            FileOperation::MoveFrom => {
                if let Some(next) = files.get(idx + 1)
                    && next.operation == FileOperation::MoveTo
                {
                    actions.push(CanonicalAction::new(CanonicalActionPayload::FileMove {
                        file_move: CanonicalFileMove {
                            scope: None,
                            source: file.path.clone(),
                            destination: next.path.clone(),
                        },
                    }));
                    idx += 1;
                }
            }
            FileOperation::MoveTo => {
                actions.push(CanonicalAction::new(CanonicalActionPayload::FileWrite {
                    file_write: CanonicalFileWrite {
                        scope: None,
                        path: file.path.clone(),
                        operation: Some(FileWriteOperation::Create),
                        diff: None,
                        lines_added: None,
                        lines_deleted: None,
                        before_digest: None,
                        after_digest: None,
                    },
                }));
            }
        }
        idx += 1;
    }
    match actions.len() {
        0 => None,
        1 => actions.pop(),
        _ => Some(CanonicalAction::new(CanonicalActionPayload::Multi {
            multi: CanonicalMultiAction { actions },
        })),
    }
}

fn canonical_from_search(
    event: &RawSessionEvent,
    lower_name: &str,
    args: Option<&JsonObject>,
) -> Option<CanonicalAction> {
    if lower_name.contains("glob")
        || lower_name.contains("list_dir")
        || lower_name == "ls"
        || lower_name.contains("file_list")
    {
        let directory = str_arg(args, &["directory", "path", "dir"])
            .or_else(|| non_empty(event.target.as_deref()))
            .unwrap_or_else(|| ".".to_owned());
        let glob_pattern = str_arg(args, &["glob_pattern", "pattern", "glob"]);
        return Some(CanonicalAction::new(CanonicalActionPayload::FileList {
            file_list: CanonicalFileList {
                scope: None,
                directory,
                glob_pattern,
                recurse: bool_arg(args, &["recurse", "recursive"]),
            },
        }));
    }
    let query = str_arg(args, &["query", "pattern", "regex"])
        .or_else(|| non_empty(event.target.as_deref()))?;
    let directory = str_arg(args, &["directory", "path", "dir"]);
    if directory.is_some()
        || lower_name.contains("grep")
        || lower_name.contains("ripgrep")
        || lower_name == "rg"
        || lower_name.contains("file_search")
    {
        return Some(CanonicalAction::new(CanonicalActionPayload::FileSearch {
            file_search: CanonicalFileSearch {
                scope: None,
                query,
                directory,
                file_extensions: Vec::new(),
            },
        }));
    }
    Some(CanonicalAction::new(CanonicalActionPayload::Search {
        search: CanonicalSearch { query, source: None },
    }))
}

fn is_shell_tool(lower: &str) -> bool {
    lower.contains("bash")
        || lower.contains("shell")
        || lower.contains("exec_command")
        || lower.contains("run_command")
        || lower == "terminal"
}

fn is_subagent_tool(kind: &str, lower: &str) -> bool {
    kind == "subagent"
        || lower == "task"
        || lower == "agent"
        || lower.contains("subagent")
        || lower.contains("spawn_agent")
}

fn is_skill_tool(lower: &str) -> bool {
    lower == "skill" || lower == "skill_activate"
}

fn is_web_fetch_tool(lower: &str) -> bool {
    lower.contains("webfetch") || lower.contains("web_fetch") || lower.contains("fetch_url")
}

fn is_web_search_tool(lower: &str) -> bool {
    lower.contains("websearch") || lower.contains("web_search") || lower.contains("search_web")
}

fn is_file_write_tool(lower: &str) -> bool {
    lower == "write"
        || lower == "edit"
        || lower.contains("write_file")
        || lower.contains("edit_file")
        || lower.contains("patch")
        || lower.contains("delete_file")
        || lower.contains("move_file")
}

fn is_file_read_tool(lower: &str) -> bool {
    lower == "read" || lower.contains("read_file") || lower.contains("view_file")
}

fn is_file_search_or_list_tool(lower: &str) -> bool {
    lower.contains("grep")
        || lower.contains("glob")
        || lower.contains("search")
        || lower.contains("list_dir")
        || lower == "ls"
}

fn str_arg(args: Option<&JsonObject>, keys: &[&str]) -> Option<String> {
    let args = args?;
    for key in keys {
        if let Some(text) = args.get(*key).and_then(Value::as_str).and_then(|s| non_empty(Some(s)))
        {
            return Some(text);
        }
    }
    None
}

fn int_arg(args: Option<&JsonObject>, keys: &[&str]) -> Option<i64> {
    let args = args?;
    for key in keys {
        if let Some(value) = args.get(*key).and_then(Value::as_i64) {
            return Some(value);
        }
    }
    None
}

fn positive_u64_arg(args: Option<&JsonObject>, keys: &[&str]) -> Option<u64> {
    let args = args?;
    for key in keys {
        if let Some(value) = args.get(*key).and_then(Value::as_u64).filter(|&v| v >= 1) {
            return Some(value);
        }
    }
    None
}

fn bool_arg(args: Option<&JsonObject>, keys: &[&str]) -> Option<bool> {
    let args = args?;
    for key in keys {
        if let Some(value) = args.get(*key).and_then(Value::as_bool) {
            return Some(value);
        }
    }
    None
}

fn non_empty(value: Option<&str>) -> Option<String> {
    let trimmed = value?.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}
