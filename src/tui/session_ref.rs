use crate::types::Session;

pub(crate) fn format_session_refs(sessions: &[Session]) -> String {
    let mut out = String::from("Recall sessions:");
    for session in sessions {
        let normalized = crate::utils::normalize_single_line_title(&session.title);
        let title = normalized.trim();
        let title = if title.is_empty() { "(untitled)" } else { title };
        out.push_str(&format!("\n- {} [{}] {}", session.id, session.source, title));
    }
    out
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
            directory: None,
            repo_remote: None,
            repo_slug: None,
            repo_name: None,
            started_at: 0,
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

    #[test]
    fn formats_single_and_multiple_session_refs_in_order() {
        let first = test_session("id-1", "claude-code", "Design remote sync protocol");
        let second = test_session("id-2", "codex", "Implement\nremote\tsync\x07  ");
        let third = test_session("id-3", "gemini-cli", "  \n\t ");

        assert_eq!(
            format_session_refs(std::slice::from_ref(&first)),
            "Recall sessions:\n- id-1 [claude-code] Design remote sync protocol"
        );
        assert_eq!(
            format_session_refs(&[first, second, third]),
            "Recall sessions:\n\
             - id-1 [claude-code] Design remote sync protocol\n\
             - id-2 [codex] Implement remote sync\n\
             - id-3 [gemini-cli] (untitled)"
        );
    }
}
