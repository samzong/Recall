pub(super) fn clean_excerpt(raw: &str, max_chars: usize, prefer_tail: bool) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let extracted = if trimmed.starts_with('[') {
        if let Ok(serde_json::Value::Array(items)) =
            serde_json::from_str::<serde_json::Value>(trimmed)
        {
            extract_complete_text_array(&items).unwrap_or_else(|| trimmed.to_string())
        } else {
            extract_truncated_text_array(trimmed).unwrap_or_else(|| trimmed.to_string())
        }
    } else {
        trimmed.to_string()
    };
    let clean = strip_leading_timestamp_headers(extracted.trim());
    if clean.is_empty() {
        None
    } else if prefer_tail {
        Some(truncate_chars_head_tail(clean, max_chars))
    } else {
        Some(truncate_chars_plain(clean, max_chars))
    }
}

pub(super) fn truncate_chars_plain(text: &str, max_chars: usize) -> String {
    let mut chars = text.chars();
    let mut kept: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        kept.push('…');
    }
    kept
}

fn truncate_chars_head_tail(text: &str, max_chars: usize) -> String {
    let text = text.trim();
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    if max_chars < 16 {
        return truncate_chars_plain(text, max_chars);
    }
    let head_cap = (max_chars / 3).max(1);
    let (head, sep) = if let Some((first_line, _)) = text.split_once('\n') {
        let trimmed_line = first_line.trim_end();
        let kept_head: String = trimmed_line.chars().take(head_cap).collect();
        (kept_head.trim_end_matches('…').to_string(), "\n…\n")
    } else {
        let kept_head: String = text.chars().take(head_cap).collect();
        (kept_head.trim_end_matches('…').to_string(), "…")
    };
    let tail_budget = max_chars.saturating_sub(head.chars().count() + sep.chars().count());
    if tail_budget == 0 {
        return truncate_chars_plain(text, max_chars);
    }
    let tail_start =
        text.char_indices().rev().nth(tail_budget.saturating_sub(1)).map_or(0, |(idx, _)| idx);
    let tail = text[tail_start..].trim_start_matches(['\r', '\n', '…']);
    format!("{head}{sep}{tail}")
}

fn is_text_block_type(kind: &str) -> bool {
    matches!(kind, "text" | "input_text" | "output_text")
}

fn finalize_text_parts(mut parts: Vec<String>) -> Option<String> {
    if parts.is_empty() {
        return None;
    }
    if parts.len() > 1
        && (parts[0].starts_with("Script failed") || parts[0].starts_with("Script completed"))
    {
        parts.remove(0);
    }
    Some(parts.join("\n"))
}

fn extract_complete_text_array(items: &[serde_json::Value]) -> Option<String> {
    let mut parts = Vec::new();
    for item in items {
        if let Some(text) = item.as_str() {
            let trimmed = text.trim();
            if !trimmed.is_empty() {
                parts.push(trimmed.to_string());
            }
            continue;
        }
        let obj = item.as_object()?;
        if let Some(kind) = obj.get("type").and_then(serde_json::Value::as_str)
            && !is_text_block_type(kind)
        {
            continue;
        }
        let Some(text) =
            obj.get("text").or_else(|| obj.get("Text")).and_then(serde_json::Value::as_str)
        else {
            if obj.contains_key("type") {
                continue;
            }
            return None;
        };
        let trimmed = text.trim();
        if !trimmed.is_empty() {
            parts.push(trimmed.to_string());
        }
    }
    finalize_text_parts(parts)
}

struct TruncatedJsonCursor<'a> {
    src: &'a str,
    pos: usize,
}

impl<'a> TruncatedJsonCursor<'a> {
    fn new(src: &'a str) -> Self {
        Self { src, pos: 0 }
    }

    fn peek(&self) -> Option<u8> {
        self.src.as_bytes().get(self.pos).copied()
    }

    fn bump_ascii(&mut self) -> Option<u8> {
        let byte = self.peek()?;
        if byte.is_ascii() {
            self.pos += 1;
            Some(byte)
        } else {
            None
        }
    }

    fn skip_ws(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.pos += 1;
        }
    }

    fn read_hex_u16(&mut self) -> Option<u16> {
        let end = self.pos.checked_add(4)?;
        let hex = self.src.get(self.pos..end)?;
        let value = u16::from_str_radix(hex, 16).ok()?;
        self.pos = end;
        Some(value)
    }

    fn read_json_string(&mut self, allow_unterminated: bool) -> Option<(String, bool)> {
        if self.peek() != Some(b'"') {
            return None;
        }
        self.pos += 1;
        let mut out = String::new();
        while let Some(ch) = self.src[self.pos..].chars().next() {
            self.pos += ch.len_utf8();
            match ch {
                '"' => return Some((out, true)),
                '\\' => {
                    let Some(esc) = self.src[self.pos..].chars().next() else {
                        return allow_unterminated.then_some((out, false));
                    };
                    self.pos += esc.len_utf8();
                    match esc {
                        '"' => out.push('"'),
                        '\\' => out.push('\\'),
                        '/' => out.push('/'),
                        'n' => out.push('\n'),
                        'r' => out.push('\r'),
                        't' => out.push('\t'),
                        'b' => out.push('\u{0008}'),
                        'f' => out.push('\u{000c}'),
                        'u' => {
                            let Some(code) = self.read_hex_u16() else {
                                return allow_unterminated.then_some((out, false));
                            };
                            if (0xD800..=0xDBFF).contains(&code) {
                                if !self.src[self.pos..].starts_with("\\u") {
                                    return allow_unterminated.then_some((out, false)).filter(
                                        |_| {
                                            matches!(&self.src[self.pos..], "" | "\\" | "…" | "\\…")
                                        },
                                    );
                                }
                                self.pos += 2;
                                let Some(low) = self.read_hex_u16() else {
                                    return allow_unterminated.then_some((out, false));
                                };
                                if !(0xDC00..=0xDFFF).contains(&low) {
                                    return None;
                                }
                                let combined = 0x10000
                                    + ((u32::from(code) - 0xD800) << 10)
                                    + (u32::from(low) - 0xDC00);
                                out.push(char::from_u32(combined)?);
                            } else {
                                out.push(char::from_u32(u32::from(code))?);
                            }
                        }
                        '…' if allow_unterminated && self.pos == self.src.len() => {
                            return Some((out, false));
                        }
                        _ => return None,
                    }
                }
                other => out.push(other),
            }
        }
        allow_unterminated.then_some((out, false))
    }

    fn skip_json_value(&mut self) -> bool {
        self.skip_ws();
        match self.peek() {
            Some(b'"') => self.read_json_string(false).is_some(),
            Some(b'{' | b'[') => {
                let mut depth: usize = 0;
                while let Some(byte) = self.peek() {
                    match byte {
                        b'"' => {
                            if self.read_json_string(false).is_none() {
                                return false;
                            }
                        }
                        b'{' | b'[' => {
                            self.pos += 1;
                            depth += 1;
                        }
                        b'}' | b']' => {
                            self.pos += 1;
                            depth = depth.saturating_sub(1);
                            if depth == 0 {
                                return true;
                            }
                        }
                        _ => {
                            let Some(ch) = self.src[self.pos..].chars().next() else {
                                return false;
                            };
                            self.pos += ch.len_utf8();
                        }
                    }
                }
                false
            }
            Some(b'-' | b'0'..=b'9' | b't' | b'f' | b'n') => {
                let start = self.pos;
                while let Some(byte) = self.peek() {
                    if matches!(byte, b',' | b'}' | b']' | b' ' | b'\t' | b'\n' | b'\r') {
                        break;
                    }
                    let Some(ch) = self.src[self.pos..].chars().next() else {
                        break;
                    };
                    self.pos += ch.len_utf8();
                }
                self.pos > start && self.pos < self.src.len()
            }
            _ => false,
        }
    }
}

fn extract_truncated_text_array(raw: &str) -> Option<String> {
    let mut cursor = TruncatedJsonCursor::new(raw);
    cursor.skip_ws();
    if cursor.bump_ascii() != Some(b'[') {
        return None;
    }
    let mut parts = Vec::new();
    let mut saw_object = false;
    loop {
        cursor.skip_ws();
        match cursor.peek() {
            None | Some(b']') => break,
            Some(b',') if saw_object => {
                cursor.bump_ascii();
                cursor.skip_ws();
            }
            _ if saw_object => break,
            _ => {}
        }
        if cursor.peek() != Some(b'{') {
            if saw_object {
                break;
            }
            return None;
        }
        cursor.bump_ascii();
        saw_object = true;

        let mut kind: Option<String> = None;
        let mut text: Option<String> = None;
        let mut saw_key = false;
        let mut object_truncated = false;

        loop {
            cursor.skip_ws();
            if cursor.peek() == Some(b'}') {
                cursor.bump_ascii();
                break;
            }
            if saw_key {
                if cursor.peek() != Some(b',') {
                    object_truncated = true;
                    break;
                }
                cursor.bump_ascii();
                cursor.skip_ws();
            }
            let Some((key, true)) = cursor.read_json_string(false) else {
                object_truncated = true;
                break;
            };
            saw_key = true;
            cursor.skip_ws();
            if cursor.peek() != Some(b':') {
                object_truncated = true;
                break;
            }
            cursor.bump_ascii();
            cursor.skip_ws();

            match key.as_str() {
                "type" if cursor.peek() == Some(b'"') => {
                    if let Some((value, true)) = cursor.read_json_string(false) {
                        kind = Some(value);
                    } else {
                        object_truncated = true;
                        break;
                    }
                }
                "text" | "Text" if cursor.peek() == Some(b'"') => {
                    if let Some((value, terminated)) = cursor.read_json_string(true) {
                        text = Some(value);
                        if !terminated {
                            object_truncated = true;
                            break;
                        }
                    } else {
                        object_truncated = true;
                        break;
                    }
                }
                _ => {
                    if !cursor.skip_json_value() {
                        object_truncated = true;
                        break;
                    }
                }
            }
        }

        if !object_truncated && kind.is_none() && text.is_none() {
            return None;
        }
        if kind.as_deref().is_none_or(is_text_block_type)
            && let Some(value) = text
        {
            let trimmed = value.trim();
            if !trimmed.is_empty() {
                parts.push(trimmed.to_string());
            }
        }
        if object_truncated {
            break;
        }
    }
    finalize_text_parts(parts)
}

fn strip_leading_timestamp_headers(mut text: &str) -> &str {
    loop {
        if let Some(rest) =
            text.strip_prefix("Created At:").or_else(|| text.strip_prefix("Completed At:"))
            && let Some((_, after)) = rest.split_once('\n')
        {
            text = after.trim_start();
            continue;
        }
        return text;
    }
}
