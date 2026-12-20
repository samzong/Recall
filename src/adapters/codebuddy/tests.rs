use std::fmt::Write;

use serde_json::json;

use super::*;

const SESSION: &str = "01a11229-2c02-7000-8659-d8ffe1b926bf";

fn write(path: &Path, records: &[Value]) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut body = String::new();
    for record in records {
        writeln!(body, "{record}").unwrap();
    }
    fs::write(path, body).unwrap();
}

fn main_transcript(config_dir: &Path) -> PathBuf {
    let path = config_dir.join("projects/private-tmp-repo").join(format!("{SESSION}.jsonl"));
    write(
        &path,
        &[
            json!({"type": "message", "role": "user", "timestamp": 1_791_306_050_600i64, "cwd": "/private/tmp/repo",
                "content": [{"type": "input_text", "text": "<system-reminder>plan mode</system-reminder>"}]}),
            json!({"type": "message", "role": "user", "timestamp": 1_791_306_050_601i64,
                "content": [{"type": "input_text", "text": "/review"}], "providerData": {"skipRun": true}}),
            json!({"id": "u1", "type": "message", "role": "user", "timestamp": 1_791_306_050_671i64,
                "content": [{"type": "input_text", "text": "rename the flag"}]}),
            json!({"type": "file-history-snapshot", "timestamp": 1_791_306_050_680i64}),
            json!({"id": "f1", "type": "function_call", "timestamp": 1_791_306_050_700i64, "callId": "c1", "name": "Edit",
                "arguments": "{\"file_path\":\"/private/tmp/repo/main.go\",\"old_string\":\"oldFlag\",\"new_string\":\"newFlag\"}",
                "providerData": {"model": "glm-5.2", "messageId": "m1", "usage": {"inputTokens": 10000, "outputTokens": 300, "totalTokens": 10300, "inputTokensDetails": [{"cached_tokens": 9000}], "outputTokensDetails": [{"reasoning_tokens": 50}]}, "rawUsage": {"prompt_tokens": 10000, "completion_tokens": 300, "prompt_tokens_details": {"cached_tokens": 9000}, "completion_tokens_details": {"reasoning_tokens": 50}}}}),
            json!({"id": "f2", "type": "function_call", "timestamp": 1_791_306_050_701i64, "callId": "c2", "name": "Bash",
                "arguments": {"command": "go test ./..."},
                "providerData": {"model": "glm-5.2", "messageId": "m1", "usage": {"inputTokens": 10000, "outputTokens": 300, "totalTokens": 10300, "inputTokensDetails": [{"cached_tokens": 9000}], "outputTokensDetails": [{"reasoning_tokens": 50}]}, "rawUsage": {"prompt_tokens": 10000, "completion_tokens": 300, "prompt_tokens_details": {"cached_tokens": 9000}, "completion_tokens_details": {"reasoning_tokens": 50}}}}),
            json!({"id": "r2", "type": "function_call_result", "timestamp": 1_791_306_050_800i64, "callId": "c2",
                "output": {"type": "text", "text": "FAIL ./flags"},
                "providerData": {"toolResult": {"rawResponse": {"exitCode": 1}}}}),
            json!({"id": "a1", "type": "message", "role": "assistant", "timestamp": 1_791_306_050_900i64, "status": "completed",
                "content": [{"type": "output_text", "text": "Renamed; one test still fails."}],
                "providerData": {"model": "glm-5.2", "messageId": "m2", "usage": {"inputTokens": 100, "outputTokens": 20, "cacheReadInputTokens": 200}}}),
            json!({"id": "mu1", "type": "model-usage", "timestamp": 1_791_306_050_910i64,
                "providerData": {"model": "glm-5.2", "messageId": "m3", "usage": {"inputTokens": 40, "outputTokens": 0}}}),
            json!({"type": "ai-title", "aiTitle": "Generated title", "timestamp": 1_791_306_050_950i64}),
            json!({"type": "custom-title", "customTitle": "Flag rename", "timestamp": 1_791_306_050_960i64}),
            json!({"type": "ai-title", "aiTitle": "(No content)", "timestamp": 1_791_306_050_970i64}),
        ],
    );
    path
}

#[test]
fn parses_conversation_tools_and_usage() {
    let root = tempfile::tempdir().unwrap();
    let path = main_transcript(root.path());

    let session = parse_transcript(&path, SESSION, 1_791_306_051_000, true).unwrap().unwrap();

    let messages: Vec<_> =
        session.messages.iter().map(|m| (m.role.as_str(), m.content.as_str())).collect();
    assert_eq!(
        messages,
        [("user", "rename the flag"), ("assistant", "Renamed; one test still fails.")]
    );
    assert_eq!(session.directory.as_deref(), Some("/private/tmp/repo"));
    assert_eq!(session.custom_title.as_deref(), Some("Flag rename"));
    assert_eq!(session.thread_role, Some(ThreadRole::Primary));

    let edit = session.events.iter().find(|e| e.name.as_deref() == Some("Edit")).unwrap();
    assert_eq!(edit.files[0].path, "/private/tmp/repo/main.go");
    assert_eq!(edit.files[0].operation, FileOperation::Write);
    let result = session.events.iter().find(|e| e.kind == "tool_result").unwrap();
    assert_eq!(result.name.as_deref(), Some("Bash"));
    assert_eq!(result.status.as_deref(), Some("error"));
    assert_eq!(result.summary.as_deref(), Some("FAIL ./flags"));

    let usage: Vec<_> = session
        .usage_events
        .iter()
        .map(|u| {
            (
                u.event_key.as_str(),
                u.input_tokens,
                u.cache_read_tokens,
                u.output_tokens,
                u.reasoning_tokens,
            )
        })
        .collect();
    assert_eq!(
        usage,
        [
            ("message:m1", 1000, 9000, 250, 50),
            ("message:m2", 100, 200, 20, 0),
            ("message:m3", 40, 0, 0, 0),
        ]
    );
    assert!(session.usage_events.iter().all(|u| u.model == "glm-5.2"));
}

#[test]
fn indexes_subagent_transcripts_with_parent_link() {
    let root = tempfile::tempdir().unwrap();
    main_transcript(root.path());
    let child = root
        .path()
        .join("projects/private-tmp-repo")
        .join(SESSION)
        .join("subagents/agent-a1b2.jsonl");
    write(
        &child,
        &[json!({"type": "message", "role": "user", "timestamp": 1_791_306_050_700i64,
            "content": [{"type": "input_text", "text": "find callers of oldFlag"}]})],
    );
    write(&root.path().join("projects/private-tmp-repo").join(format!("{SESSION}.meta.json")), &[]);

    let mut ids: Vec<_> =
        collect_entries(root.path()).into_iter().map(|entry| entry.session_id).collect();
    ids.sort();
    assert_eq!(ids, [SESSION, "agent-a1b2"]);

    let session = parse_transcript(&child, "agent-a1b2", 1, true).unwrap().unwrap();
    assert_eq!(session.thread_role, Some(ThreadRole::Subagent));
    assert_eq!(session.parent_links[0].source_id, SESSION);
    assert_eq!(session.parent_links[0].source, "codebuddy");

    let team_member =
        root.path().join("projects/private-tmp-repo/release-team/subagents/task-1.jsonl");
    fs::copy(&child, {
        fs::create_dir_all(team_member.parent().unwrap()).unwrap();
        &team_member
    })
    .unwrap();
    let session = parse_transcript(&team_member, "task-1", 1, true).unwrap().unwrap();
    assert_eq!(session.thread_role, Some(ThreadRole::Subagent));
    assert!(session.parent_links.is_empty());
}
