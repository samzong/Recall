use super::*;
use crate::adapters::SourceAdapter;
use crate::types::{FileOperation, ParentLink, ParentRelation, Role, ThreadRole};
use std::io::Write;

#[test]
fn real_session_preserves_title_messages_usage_and_default_tool_events() {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(
        root.path().join("session.jsonl"),
        include_str!("../../../tests/fixtures/stepcode/session.jsonl"),
    )
    .unwrap();
    let sessions = pi_session::scan(&[root.path().to_path_buf()], Format::StepCode).unwrap();
    assert_eq!(sessions.len(), 1);
    let session = &sessions[0];
    assert_eq!(session.source_id, "01a29e9a-1a35-7b99-bf4e-c214c7ea1295");
    assert_eq!(session.custom_title.as_deref(), Some("StepCode acceptance"));
    assert_eq!(session.directory.as_deref(), Some("/tmp/stepcode-project"));
    assert_eq!(session.started_at, 1797957229109);
    assert_eq!(session.thread_role, Some(ThreadRole::Primary));
    assert_eq!(session.messages.iter().filter(|m| m.role == Role::User).count(), 2);
    assert!(!session.messages.iter().any(|m| m.content.contains("system-reminder")));
    assert!(session.messages.iter().any(|m| m.content == "STEPCODE_RECALL_DONE"));
    assert_eq!(session.messages.last().unwrap().content, "Recalled: STEPCODE_RECALL_INPUT=42");
    assert_eq!(session.usage_events.len(), 7);
    let totals = session.usage_events.iter().fold((0, 0), |acc, event| {
        assert_eq!(event.provider, "localstub");
        assert_eq!(event.model, "local-test-model");
        (acc.0 + event.input_tokens, acc.1 + event.output_tokens)
    });
    assert_eq!(totals, (1275, 130));
    assert_eq!(session.events.len(), 10);
    for pair in session.events.as_chunks::<2>().0 {
        assert_eq!(pair[0].tool_call_id, pair[1].tool_call_id);
        assert_eq!(pair[1].status.as_deref(), Some("success"));
    }
    assert_eq!(session.events[0].kind, "file_read");
    assert_eq!(session.events[0].files[0].path, "/tmp/stepcode-project/input.txt");
    assert_eq!(session.events[0].files[0].operation, FileOperation::Read);
    assert_eq!(session.events[2].kind, "command");
    assert_eq!(session.events[2].target.as_deref(), Some("printf STEPCODE_RECALL_SHELL"));
    assert_eq!(session.events[4].kind, "file_write");
    assert_eq!(session.events[4].files[0].path, "/tmp/stepcode-project/input.txt");
    assert_eq!(session.events[4].files[0].operation, FileOperation::Write);
    assert_eq!(session.events[6].kind, "file_write");
    assert_eq!(session.events[6].files[0].path, "note.txt");
    assert_eq!(session.events[6].files[0].cwd.as_deref(), Some("/tmp/stepcode-project"));
    assert_eq!(session.events[8].kind, "search");
    assert_eq!(session.events[8].target.as_deref(), Some("STEPCODE_RECALL_INPUT"));
}

#[test]
fn session_roots_follow_env_and_toml_precedence() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("home");
    let cwd = root.path().join("project");
    std::fs::create_dir_all(cwd.join(".stepcode")).unwrap();
    std::fs::create_dir_all(home.join(".stepcode/agent")).unwrap();
    std::fs::write(
        home.join(".stepcode/config.toml"),
        "#:schema ./config.schema.json\nsessionDir = \"~/global-sessions\" # override\n[mcp_servers]\n",
    )
    .unwrap();
    std::fs::write(
        cwd.join(".stepcode/config.toml"),
        "sessionDir = 'relative-sessions'\n[approval]\nsessionDir = \"ignored-in-section\"\n",
    )
    .unwrap();

    assert_eq!(
        session_roots(&home, &cwd, None, None, None),
        vec![
            cwd.join("relative-sessions"),
            home.join("global-sessions"),
            home.join(".stepcode/agent/sessions"),
        ]
    );
    assert_eq!(
        session_roots(&home, &cwd, Some("/.custom-step"), None, None),
        vec![home.join(".custom-step/agent/sessions")]
    );
    assert_eq!(
        session_roots(&home, &cwd, Some("../escape"), None, None),
        vec![
            cwd.join("relative-sessions"),
            home.join("global-sessions"),
            home.join(".stepcode/agent/sessions"),
        ]
    );
    assert_eq!(
        session_roots(&home, &cwd, None, Some("~/alt/agent"), None),
        vec![cwd.join("relative-sessions"), home.join("alt/agent/sessions")]
    );
    std::fs::create_dir_all(home.join("alt")).unwrap();
    std::fs::write(home.join("alt/config.toml"), "sessionDir = \"~/alt-sessions\"\n").unwrap();
    assert_eq!(
        session_roots(&home, &cwd, None, Some("~/alt/agent"), None),
        vec![
            cwd.join("relative-sessions"),
            home.join("alt-sessions"),
            home.join("alt/agent/sessions"),
        ]
    );
    assert_eq!(
        session_roots(&home, &cwd, None, Some("~/alt/agent"), Some("override-sessions")),
        vec![cwd.join("override-sessions")]
    );
}

#[test]
fn commands_use_step_binary_and_reject_unsafe_ids() {
    let resume = Format::StepCode.resume_command("01a22df3-ff32-7df9-bfb9-fdcd4d86aa69").unwrap();
    assert_eq!(resume.program, "step");
    assert_eq!(resume.args, vec!["--resume", "01a22df3-ff32-7df9-bfb9-fdcd4d86aa69"]);
    assert!(Format::StepCode.resume_command("").is_none());
    assert!(Format::StepCode.resume_command("-flag").is_none());
    assert!(Format::StepCode.resume_command("@file").is_none());

    let start = Format::StepCode.start_command("hello".to_string()).unwrap();
    assert_eq!(start.program, "step");
    assert_eq!(start.args, vec!["hello"]);
    assert_eq!(Format::StepCode.label(), "STP");
}

#[test]
fn parses_session_info_hidden_custom_message_and_child_metadata() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("child.jsonl");
    let lines = [
        serde_json::json!({
            "type": "session",
            "version": 3,
            "id": "subagent-1234",
            "origin": "subagent",
            "parentSessionId": "parent-uuid",
            "timestamp": "2026-12-22T01:00:00.000Z",
            "cwd": "/tmp/stepcode-project"
        }),
        serde_json::json!({
            "type": "session_info",
            "id": "info1",
            "parentId": null,
            "timestamp": "2026-12-22T01:00:01.000Z",
            "name": "Initial Title"
        }),
        serde_json::json!({
            "type": "session_info",
            "id": "info2",
            "parentId": "info1",
            "timestamp": "2026-12-22T01:00:02.000Z",
            "name": "Updated Title"
        }),
        serde_json::json!({
            "type": "custom_message",
            "customType": "env",
            "content": "hidden",
            "display": false,
            "id": "cm1",
            "parentId": "info2",
            "timestamp": "2026-12-22T01:00:03.000Z"
        }),
        serde_json::json!({
            "type": "custom_message",
            "customType": "note",
            "content": "visible note",
            "display": true,
            "id": "cm2",
            "parentId": "cm1",
            "timestamp": "2026-12-22T01:00:04.000Z"
        }),
        serde_json::json!({
            "type": "label",
            "targetId": "cm2",
            "label": "bookmark",
            "id": "lbl1",
            "parentId": "cm2",
            "timestamp": "2026-12-22T01:00:05.000Z"
        }),
    ];
    let mut file = std::fs::File::create(&path).unwrap();
    for line in &lines {
        writeln!(file, "{line}").unwrap();
    }
    let sessions = pi_session::scan(&[root.path().to_path_buf()], Format::StepCode).unwrap();
    assert_eq!(sessions.len(), 1);
    let session = &sessions[0];
    assert_eq!(session.custom_title.as_deref(), Some("Updated Title"));
    assert_eq!(session.thread_role, Some(ThreadRole::Subagent));
    assert_eq!(
        session.parent_links,
        vec![ParentLink {
            relation: ParentRelation::Spawn,
            source: "stepcode".to_string(),
            source_id: "parent-uuid".to_string(),
            parent_action_id: None
        }]
    );
    assert_eq!(session.messages.len(), 1);
    assert_eq!(session.messages[0].role, Role::User);
    assert_eq!(session.messages[0].content, "visible note");
}

#[test]
fn parses_empty_session_info_as_cleared_title_and_toml_escapes() {
    assert_eq!(
        config::parse_top_level_session_dir("sessionDir = \"a\\\\b\\n\" # note\n"),
        Some("a\\b\n".to_string())
    );
    assert_eq!(config::parse_top_level_session_dir("sessionDir = \"\"\"\nmulti\n\"\"\"\n"), None);
    assert_eq!(config::parse_top_level_session_dir("[tools]\nsessionDir = \"/no\"\n"), None);
    assert_eq!(
        config::parse_top_level_session_dir("\"sessionDir\" = '/opt/s'\n"),
        Some("/opt/s".to_string())
    );

    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("workflow-999.jsonl");
    let lines = [
        serde_json::json!({
            "type": "session",
            "version": 3,
            "id": "workflow-999",
            "timestamp": "2026-12-22T01:00:00.000Z",
            "cwd": "/tmp/stepcode-project"
        }),
        serde_json::json!({
            "type": "session_info",
            "id": "i1",
            "timestamp": "2026-12-22T01:00:01.000Z",
            "name": "Temp"
        }),
        serde_json::json!({
            "type": "session_info",
            "id": "i2",
            "timestamp": "2026-12-22T01:00:02.000Z",
            "name": "   "
        }),
        serde_json::json!({
            "type": "message",
            "id": "m1",
            "timestamp": "2026-12-22T01:00:03.000Z",
            "message": { "role": "user", "content": "hi", "timestamp": 1797901203000i64 }
        }),
    ];
    let mut file = std::fs::File::create(&path).unwrap();
    for line in &lines {
        writeln!(file, "{line}").unwrap();
    }
    let sessions = pi_session::scan(&[root.path().to_path_buf()], Format::StepCode).unwrap();
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].custom_title, None);
    assert_eq!(sessions[0].thread_role, Some(ThreadRole::Subagent));
}
