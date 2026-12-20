use super::*;
use crate::types::{FileOperation, Role};

#[test]
fn real_session_preserves_messages_usage_and_tool_events() {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(
        root.path().join("session.jsonl"),
        include_str!("../../../tests/fixtures/senpi/session.jsonl"),
    )
    .unwrap();
    let sessions = pi_session::scan(&[root.path().to_path_buf()], Format::Senpi).unwrap();
    assert_eq!(sessions.len(), 1);
    let session = &sessions[0];
    assert_eq!(session.source_id, "01a22df3-ff32-7df9-bfb9-fdcd4d86aa69");
    assert_eq!(session.directory.as_deref(), Some("/tmp/senpi-project"));
    assert_eq!(session.started_at, 1796067295026);
    assert_eq!(session.messages.iter().filter(|m| m.role == Role::User).count(), 2);
    assert!(session.messages.iter().any(|m| m.content == "SENPI_RECALL_DONE"));
    assert!(session.messages.last().unwrap().content.contains("SENPI_RECALL_INPUT=42"));
    assert_eq!(session.usage_events.len(), 5);
    let totals = session.usage_events.iter().fold((0, 0), |acc, event| {
        assert_eq!(event.provider, "tokener");
        assert_eq!(event.model, "claude-sonnet-4-6");
        (acc.0 + event.input_tokens, acc.1 + event.output_tokens)
    });
    assert_eq!(totals, (53058, 431));
    assert_eq!(session.events.len(), 7);
    for (call, result) in [(0, 1), (2, 3), (5, 6)] {
        assert_eq!(session.events[call].tool_call_id, session.events[result].tool_call_id);
        assert_eq!(session.events[result].status.as_deref(), Some("success"));
    }
    assert_eq!(session.events[0].kind, "file_read");
    assert_eq!(session.events[0].files[0].path, "/tmp/senpi-project/input.txt");
    assert_eq!(session.events[0].files[0].operation, FileOperation::Read);
    assert_eq!(session.events[2].name.as_deref(), Some("eval"));
    assert!(session.events[3].attrs_json.as_deref().unwrap().contains("SENPI_RECALL_SHELL"));
    assert_eq!(session.events[4].kind, "command");
    assert_eq!(session.events[4].target.as_deref(), Some("printf SENPI_RECALL_SHELL"));
    assert_eq!(session.events[4].status.as_deref(), Some("success"));
    assert_eq!(session.events[5].kind, "file_write");
    assert_eq!(session.events[5].files[0].operation, FileOperation::Write);
    assert_eq!(
        session.event_parser_version,
        Some(crate::adapters::pi_session::EVENT_PARSER_VERSION + 1)
    );
}

#[test]
fn session_roots_keep_senpi_separate_and_follow_explicit_overrides() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("home");
    let cwd = root.path().join("project/nested");
    std::fs::create_dir_all(&cwd).unwrap();
    for name in [".omo/agent", ".omo", ".omp/agent", ".pi/agent"] {
        std::fs::create_dir_all(home.join(name).join("sessions")).unwrap();
    }
    assert_eq!(session_root(&home, &cwd, None, None), home.join(".senpi/agent/sessions"));
    let project_agent = root.path().join("project/.senpi/agent");
    std::fs::create_dir_all(&project_agent).unwrap();
    assert_eq!(session_root(&home, &cwd, None, None), project_agent.join("sessions"));
    assert_eq!(session_root(&home, &cwd, Some("~/profile"), None), home.join("profile/sessions"));
    assert_eq!(
        session_root(&home, &cwd, Some("~/profile"), Some("relative")),
        cwd.join("relative")
    );
    assert_eq!(session_root(&home, &cwd, None, Some("~/sessions")), home.join("sessions"));
}
