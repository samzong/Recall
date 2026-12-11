use super::literal_spans;

pub(crate) fn redact_text(text: &str) -> String {
    let mut spans = literal_spans(text);
    if spans.is_empty() {
        return text.to_string();
    }
    spans.sort_by_key(|span| (span.start, std::cmp::Reverse(span.end)));
    let mut output = String::with_capacity(text.len());
    let mut cursor = 0;
    for span in spans {
        if span.start < cursor {
            continue;
        }
        output.push_str(&text[cursor..span.start]);
        output.push_str("[REDACTED:");
        output.push_str(span.rule);
        output.push(']');
        cursor = span.end;
    }
    output.push_str(&text[cursor..]);
    output
}

pub(super) fn truncated_pem_end(text: &str, header_end: usize) -> usize {
    let mut end = header_end;
    let rest = &text[header_end..];
    let mut offset = 0;
    while offset < rest.len() {
        let next = rest[offset..].find('\n').map_or(rest.len(), |pos| offset + pos + 1);
        let line = rest[offset..next].trim();
        let is_pem_line = !line.is_empty()
            && (line.starts_with("Proc-Type:")
                || line.starts_with("DEK-Info:")
                || line.bytes().all(|byte| {
                    byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'/' | b'=')
                }));
        if line.is_empty() && end == header_end {
            offset = next;
            continue;
        }
        if !is_pem_line {
            break;
        }
        end = header_end + next;
        offset = next;
    }
    end
}
