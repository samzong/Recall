use crate::types::{Message, Role, Session};

fn format_session_date(started_at: i64) -> String {
    chrono::DateTime::from_timestamp_millis(started_at)
        .map(|dt| dt.format("%Y-%m-%d %H:%M").to_string())
        .unwrap_or_default()
}

fn normalized_title(session: &Session) -> String {
    let normalized = crate::utils::normalize_single_line_title(&session.title);
    let trimmed = normalized.trim();
    if trimmed.is_empty() { "(untitled)".to_string() } else { trimmed.to_string() }
}

fn markdown_table_cell(raw: &str) -> String {
    crate::utils::normalize_single_line_title(raw).replace('|', "\\|")
}

fn append_markdown_metadata(content: &mut String, session: &Session, message_count: usize) {
    content.push_str(&format!("- **ID**: `{}`\n", session.id));
    content.push_str(&format!("- **Source**: `{}` (`{}`)\n", session.source, session.source_id));
    if let Some(ref dir) = session.directory {
        content.push_str(&format!("- **Directory**: `{dir}`\n"));
    }
    content.push_str(&format!("- **Date**: {}\n", format_session_date(session.started_at)));
    content.push_str(&format!("- **Messages**: {message_count}\n"));
}

fn append_markdown_messages(content: &mut String, messages: &[Message], heading_prefix: &str) {
    for msg in messages {
        let role = match msg.role {
            Role::User => "User",
            Role::Assistant => "Assistant",
        };
        content.push_str(&format!("{heading_prefix} {role} [{}]\n\n{}\n\n", msg.seq, msg.content));
    }
}

pub(crate) fn render_plain(session: &Session, messages: &[Message]) -> String {
    let mut content = String::new();
    content.push_str(&format!("Session: {}\n", session.title));
    content.push_str(&format!("ID: {}\n", session.id));
    content.push_str(&format!("Source: {}\n", session.source));
    content.push_str(&format!("Source ID: {}\n", session.source_id));
    if let Some(ref dir) = session.directory {
        content.push_str(&format!("Directory: {dir}\n"));
    }
    content.push_str(&format!("Date: {}\n", format_session_date(session.started_at)));
    content.push_str(&format!("Messages: {}\n", messages.len()));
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
        content.push_str(&format!("# {}\n\n", normalized_title(session)));
        append_markdown_metadata(&mut content, session, messages.len());
        content.push_str("\n---\n\n");
        append_markdown_messages(&mut content, messages, "##");
        return content;
    }

    content.push_str(&format!("# Recall Session Bundle ({} sessions)\n\n", sessions.len()));
    content.push_str("| # | Source | Session ID | Title | Date | Messages |\n");
    content.push_str("| --- | --- | --- | --- | --- | --- |\n");
    for (idx, (session, messages)) in sessions.iter().enumerate() {
        let title = markdown_table_cell(&normalized_title(session));
        let source = markdown_table_cell(&session.source);
        let id = markdown_table_cell(&session.id);
        let date = format_session_date(session.started_at);
        content.push_str(&format!(
            "| {} | {} | `{}` | {} | {} | {} |\n",
            idx + 1,
            source,
            id,
            title,
            date,
            messages.len()
        ));
    }

    for (idx, (session, messages)) in sessions.iter().enumerate() {
        content.push_str("\n---\n\n");
        content.push_str(&format!(
            "## {}. [{}] {}\n\n",
            idx + 1,
            session.source,
            normalized_title(session)
        ));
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
            id: id.to_string(),
            source: source.to_string(),
            source_id: format!("src-{id}"),
            title: title.to_string(),
            directory: Some("/tmp/repo".to_string()),
            repo_remote: None,
            repo_slug: None,
            repo_name: None,
            started_at: 1_700_000_000_000,
            updated_at: None,
            message_count: 1,
            entrypoint: None,
            custom_title: None,
            summary: None,
            duration_minutes: None,
            source_file_path: None,
            is_import: false,
            locations: Vec::new(),
            alternative_versions: 0,
        }
    }

    fn test_message(session_id: &str, role: Role, seq: u32, content: &str) -> Message {
        Message {
            session_id: session_id.to_string(),
            role,
            content: content.to_string(),
            timestamp: Some(1_700_000_000_000),
            seq,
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
