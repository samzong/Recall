use crate::types::{Message, Role, Session};
use std::fmt::Write as _;

fn format_session_date(started_at: i64) -> String {
    chrono::DateTime::from_timestamp_millis(started_at)
        .map(|dt| dt.format("%Y-%m-%d %H:%M").to_string())
        .unwrap_or_default()
}

fn markdown_table_cell(raw: &str) -> String {
    crate::utils::normalize_single_line_title(raw).replace('|', "\\|")
}

fn append_markdown_metadata(content: &mut String, session: &Session, message_count: usize) {
    let _formatted = writeln!(content, "- **ID**: `{}`", session.id);
    let _formatted =
        writeln!(content, "- **Source**: `{}` (`{}`)", session.source, session.source_id);
    if let Some(ref dir) = session.directory {
        let _formatted = writeln!(content, "- **Directory**: `{dir}`");
    }
    let _formatted = writeln!(content, "- **Date**: {}", format_session_date(session.started_at));
    let _formatted = writeln!(content, "- **Messages**: {message_count}");
}

fn append_markdown_messages(content: &mut String, messages: &[Message], heading_prefix: &str) {
    for msg in messages {
        let role = match msg.role {
            Role::User => "User",
            Role::Assistant => "Assistant",
        };
        let _formatted =
            writeln!(content, "{heading_prefix} {role} [{}]\n\n{}\n", msg.seq, msg.content);
    }
}

pub(crate) fn render_plain(session: &Session, messages: &[Message]) -> String {
    let mut content = String::new();
    let _formatted = writeln!(content, "Session: {}", session.title);
    let _formatted = writeln!(content, "ID: {}", session.id);
    let _formatted = writeln!(content, "Source: {}", session.source);
    let _formatted = writeln!(content, "Source ID: {}", session.source_id);
    if let Some(ref dir) = session.directory {
        let _formatted = writeln!(content, "Directory: {dir}");
    }
    let _formatted = writeln!(content, "Date: {}", format_session_date(session.started_at));
    let _formatted = writeln!(content, "Messages: {}", messages.len());
    content.push_str("\n---\n\n");

    append_markdown_messages(&mut content, messages, "##");
    content
}

pub(crate) fn render_markdown_bundle(sessions: &[(Session, Vec<Message>)]) -> String {
    if sessions.is_empty() {
        return String::new();
    }
    let mut content = String::new();
    if sessions.len() == 1 {
        let (session, messages) = &sessions[0];
        let _formatted =
            writeln!(content, "# {}\n", crate::utils::display_session_title(&session.title));
        append_markdown_metadata(&mut content, session, messages.len());
        content.push_str("\n---\n\n");
        append_markdown_messages(&mut content, messages, "##");
        return content;
    }

    let _formatted = writeln!(content, "# Recall Session Bundle ({} sessions)\n", sessions.len());
    content.push_str("| # | Source | Session ID | Title | Date | Messages |\n");
    content.push_str("| --- | --- | --- | --- | --- | --- |\n");
    for (idx, (session, messages)) in sessions.iter().enumerate() {
        let title = markdown_table_cell(&crate::utils::display_session_title(&session.title));
        let source = markdown_table_cell(&session.source);
        let id = markdown_table_cell(&session.id);
        let date = format_session_date(session.started_at);
        let _formatted = writeln!(
            content,
            "| {} | {} | `{}` | {} | {} | {} |",
            idx + 1,
            source,
            id,
            title,
            date,
            messages.len()
        );
    }

    for (idx, (session, messages)) in sessions.iter().enumerate() {
        content.push_str("\n---\n\n");
        let _formatted = writeln!(
            content,
            "## {}. [{}] {}\n",
            idx + 1,
            session.source,
            crate::utils::display_session_title(&session.title)
        );
        append_markdown_metadata(&mut content, session, messages.len());
        content.push('\n');
        append_markdown_messages(&mut content, messages, "###");
    }
    content
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_session(id: &str, source: &str, title: &str) -> Session {
        Session {
            source: source.to_string(),
            source_id: format!("src-{id}"),
            title: title.to_string(),
            directory: Some("/tmp/repo".to_string()),
            started_at: 1_700_000_000_000,
            message_count: 1,
            ..crate::types::test_support::session(id)
        }
    }

    fn test_message(session_id: &str, role: Role, seq: u32, content: &str) -> Message {
        Message {
            timestamp: Some(1_700_000_000_000),
            ..crate::types::test_support::message(session_id, role, content, seq)
        }
    }

    #[test]
    fn renders_single_session_markdown() {
        let session = test_session("s1", "claude-code", "Design\nprotocol");
        let messages = vec![
            test_message("s1", Role::User, 0, "How should export work?"),
            test_message("s1", Role::Assistant, 1, "Use Markdown by default."),
        ];
        let rendered = render_markdown_bundle(&[(session, messages)]);

        assert!(rendered.starts_with("# Design protocol\n\n"));
        assert!(rendered.contains("- **ID**: `s1`\n"));
        assert!(rendered.contains("- **Source**: `claude-code` (`src-s1`)\n"));
        assert!(rendered.contains("- **Directory**: `/tmp/repo`\n"));
        assert!(rendered.contains("- **Messages**: 2\n"));
        assert!(rendered.contains("## User [0]\n\nHow should export work?\n\n"));
        assert!(rendered.contains("## Assistant [1]\n\nUse Markdown by default.\n\n"));
    }

    #[test]
    fn renders_multi_session_markdown_bundle_and_escapes_table_pipes() {
        let first = test_session("s1", "claude-code", "Compare A | B\nplan");
        let second = test_session("s2", "codex", "   ");
        let rendered = render_markdown_bundle(&[
            (first, vec![test_message("s1", Role::User, 0, "Plan")]),
            (second, vec![test_message("s2", Role::Assistant, 0, "Done")]),
        ]);

        assert!(rendered.starts_with("# Recall Session Bundle (2 sessions)\n\n"));
        assert!(rendered.contains("| 1 | claude-code | `s1` | Compare A \\| B plan |"));
        assert!(rendered.contains("| 2 | codex | `s2` | (untitled) |"));
        assert!(rendered.contains("## 1. [claude-code] Compare A | B plan\n\n"));
        assert!(rendered.contains("### User [0]\n\nPlan\n\n"));
        assert!(rendered.contains("## 2. [codex] (untitled)\n\n"));
        assert!(rendered.contains("### Assistant [0]\n\nDone\n\n"));
    }
}
