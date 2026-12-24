use super::*;
use crate::share::meta::SessionDisplayMeta;
use crate::share::test_session as session;
use crate::types::{Message, Role, Session};

fn render_html(session: &Session, messages: &[Message]) -> String {
    render_session_html(session, messages, &[], &SessionDisplayMeta::default())
}

fn render_html_with_events(
    session: &Session,
    messages: &[Message],
    events: &[SessionEventRecord],
) -> String {
    render_session_html(session, messages, events, &SessionDisplayMeta::default())
}

fn message(role: Role, content: &str, seq: u32) -> Message {
    Message {
        session_id: "local-id".to_string(),
        role,
        content: content.to_string(),
        timestamp: None,
        seq,
        ..Default::default()
    }
}

fn event(
    event_seq: u32,
    kind: &str,
    message_seq: Option<u32>,
    tool_call_id: Option<&str>,
) -> SessionEventRecord {
    SessionEventRecord {
        command_evidence_status: None,
        files: Vec::new(),
        event_seq,
        timestamp: None,
        kind: kind.to_string(),
        actor: if kind == "tool_result" { "tool" } else { "assistant" }.to_string(),
        name: None,
        status: None,
        target: None,
        message_seq,
        summary: None,
        source_path: Some("/private/transcript.jsonl".to_string()),
        source_event_id: Some(format!("source-{event_seq}")),
        tool_call_id: tool_call_id.map(String::from),
        is_meta: None,
        visibility: None,
        attrs_json: Some("{\"secret\":true}".to_string()),
        parser_version: 1,
        ..Default::default()
    }
}

mod part0;
mod part1;

mod privacy;
