use std::borrow::Cow;

const OPEN_PREFIX: &str = "<recall-team-ephemeral";
const CLOSE_TAG: &str = "</recall-team-ephemeral>";
const ESCAPED_CLOSE_TAG: &str = "<\\/recall-team-ephemeral>";
const NO_INGEST_ATTRIBUTE: &str = "no-ingest=\"true\"";

pub(crate) fn wrap_ephemeral(session_id: &str, text: &str) -> String {
    let session_id: String =
        session_id.chars().map(|c| if matches!(c, '"' | '<' | '>') { '_' } else { c }).collect();
    let body = text
        .replace(CLOSE_TAG, "<\u{200b}/recall-team-ephemeral>")
        .replace(ESCAPED_CLOSE_TAG, "<\u{200b}\\/recall-team-ephemeral>")
        .replace(OPEN_PREFIX, "<\u{200b}recall-team-ephemeral");
    format!("{OPEN_PREFIX} session_id=\"{session_id}\" {NO_INGEST_ATTRIBUTE}>{body}{CLOSE_TAG}")
}

fn has_no_ingest(tag: &str) -> bool {
    tag.contains(NO_INGEST_ATTRIBUTE) || tag.replace('\\', "").contains(NO_INGEST_ATTRIBUTE)
}

fn find_close_tag(text: &str) -> Option<(usize, usize)> {
    let plain = text.find(CLOSE_TAG).map(|pos| (pos, CLOSE_TAG.len()));
    let escaped = text.find(ESCAPED_CLOSE_TAG).map(|pos| (pos, ESCAPED_CLOSE_TAG.len()));
    match (plain, escaped) {
        (Some(a), Some(b)) => Some(if a.0 <= b.0 { a } else { b }),
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    }
}

pub(crate) fn strip_ephemeral_no_ingest(text: &str) -> Cow<'_, str> {
    if !text.contains(OPEN_PREFIX) {
        return Cow::Borrowed(text);
    }
    let mut output = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find(OPEN_PREFIX) {
        output.push_str(&rest[..start]);
        let tag_and_after = &rest[start..];
        let Some(tag_end) = tag_and_after.find('>') else {
            if has_no_ingest(tag_and_after) {
                return Cow::Owned(output);
            }
            output.push_str(tag_and_after);
            return Cow::Owned(output);
        };
        let tag = &tag_and_after[..=tag_end];
        let after_tag = &tag_and_after[tag_end + 1..];
        if !has_no_ingest(tag) {
            output.push_str(tag);
            rest = after_tag;
            continue;
        }
        match find_close_tag(after_tag) {
            Some((close, len)) => rest = &after_tag[close + len..],
            None => return Cow::Owned(output),
        }
    }
    output.push_str(rest);
    Cow::Owned(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_text_is_returned_unchanged() {
        assert!(matches!(strip_ephemeral_no_ingest("hello"), Cow::Borrowed("hello")));
    }

    #[test]
    fn wrapped_block_is_removed_and_surrounding_text_is_kept() {
        let wrapped = wrap_ephemeral("s1", "teammate secret decision");
        let text = format!("before {wrapped} after");
        assert_eq!(strip_ephemeral_no_ingest(&text), "before  after");
    }

    #[test]
    fn multiple_blocks_and_unclosed_block_are_removed() {
        let a = wrap_ephemeral("a", "one");
        let b = wrap_ephemeral("b", "two");
        assert_eq!(strip_ephemeral_no_ingest(&format!("x{a}y{b}z")), "xyz");
        let unclosed = "keep <recall-team-ephemeral session_id=\"a\" no-ingest=\"true\">leaked";
        assert_eq!(strip_ephemeral_no_ingest(unclosed), "keep ");
    }

    #[test]
    fn closing_tag_inside_wrapped_text_cannot_escape_the_block() {
        let wrapped = wrap_ephemeral("s", "inner </recall-team-ephemeral> escaped text");
        assert_eq!(strip_ephemeral_no_ingest(&format!("a{wrapped}b")), "ab");
    }

    #[test]
    fn tags_without_the_no_ingest_attribute_are_preserved() {
        let text = "a <recall-team-ephemeral session_id=\"x\">kept</recall-team-ephemeral> b";
        assert_eq!(strip_ephemeral_no_ingest(text), text);
    }

    #[test]
    fn json_escaped_blocks_are_stripped() {
        let wrapped = wrap_ephemeral("s1", "teammate secret");
        let serialized = serde_json::to_string(&wrapped).unwrap();
        assert_eq!(strip_ephemeral_no_ingest(&serialized), "\"\"");
        let escaped_close = "a <recall-team-ephemeral session_id=\\\"s1\\\" no-ingest=\\\"true\\\">secret<\\/recall-team-ephemeral> b";
        assert_eq!(strip_ephemeral_no_ingest(escaped_close), "a  b");
    }
}
