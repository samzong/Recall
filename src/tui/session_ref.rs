use crate::types::Session;
use std::fmt::Write as _;

pub(crate) fn format_session_refs(sessions: &[Session]) -> String {
    let mut out = String::from("Recall sessions:");
    for session in sessions {
        let title = crate::utils::display_session_title(&session.title);
        let _formatted = write!(out, "\n- {} [{}] {}", session.id, session.source, title);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_session(id: &str, source: &str, title: &str) -> Session {
        Session {
            source: source.to_string(),
            source_id: format!("src-{id}"),
            title: title.to_string(),
            message_count: 1,
            ..crate::types::test_support::session(id)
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
