use super::*;

pub(super) struct PathSanitizer {
    session_dir: Option<PathPrefix>,
    home_dir: Option<PathPrefix>,
}

struct PathPrefix {
    value: String,
    windows: bool,
    case_insensitive: bool,
}

impl PathSanitizer {
    pub(super) fn for_session(session: &Session) -> Self {
        let home_dir = if cfg!(test) {
            std::env::var_os("HOME").map(|h| h.to_string_lossy().into_owned())
        } else {
            crate::dirs::home_dir().map(|h| h.to_string_lossy().into_owned())
        };
        Self::new(session.directory.as_deref(), home_dir.as_deref())
    }

    pub(super) fn new(session_dir: Option<&str>, home_dir: Option<&str>) -> Self {
        Self {
            session_dir: PathPrefix::new(session_dir, None),
            home_dir: PathPrefix::new(home_dir, None),
        }
    }

    #[cfg(test)]
    pub(super) fn with_case_sensitivity(
        session_dir: Option<&str>,
        home_dir: Option<&str>,
        case_insensitive: bool,
    ) -> Self {
        Self {
            session_dir: PathPrefix::new(session_dir, Some(case_insensitive)),
            home_dir: PathPrefix::new(home_dir, Some(case_insensitive)),
        }
    }

    pub(super) fn sanitize(&self, text: &str) -> String {
        let mut out = text.to_string();
        if let Some(dir) = &self.session_dir {
            out = dir.replace(&out, "");
        }
        if let Some(home) = &self.home_dir {
            out = home.replace(&out, "~");
        }
        out
    }
}

impl PathPrefix {
    fn new(dir: Option<&str>, case_insensitive: Option<bool>) -> Option<Self> {
        let dir = dir?.trim();
        let bytes = dir.as_bytes();
        let drive = bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':';
        let windows = cfg!(windows) || drive || dir.starts_with(r"\\");
        let value = dir.trim_end_matches(|ch| ch == '/' || (windows && ch == '\\'));
        if value.is_empty() || (drive && value.len() == 2) {
            return None;
        }
        Some(Self {
            value: value.to_string(),
            windows,
            case_insensitive: case_insensitive
                .unwrap_or_else(|| windows || filesystem_is_case_insensitive(dir)),
        })
    }

    fn is_separator(&self, byte: u8) -> bool {
        byte == b'/' || (self.windows && byte == b'\\')
    }

    fn match_end(&self, text: &str, start: usize) -> Option<usize> {
        let input = text.as_bytes();
        let prefix = self.value.as_bytes();
        let (mut index, mut part) = (start, 0);
        while part < prefix.len() {
            if self.is_separator(prefix[part]) {
                if !input.get(index).is_some_and(|byte| self.is_separator(*byte)) {
                    return None;
                }
                while prefix.get(part).is_some_and(|byte| self.is_separator(*byte)) {
                    part += 1;
                }
                while input.get(index).is_some_and(|byte| self.is_separator(*byte)) {
                    index += 1;
                }
            } else {
                let byte = input.get(index)?;
                if *byte != prefix[part]
                    && !(self.case_insensitive && byte.eq_ignore_ascii_case(&prefix[part]))
                {
                    return None;
                }
                index += 1;
                part += 1;
            }
        }
        Some(index)
    }

    fn replace(&self, text: &str, replacement: &str) -> String {
        let mut out = String::with_capacity(text.len());
        let mut cursor = 0;
        for (start, _) in text.char_indices() {
            if start < cursor || !is_path_prefix_start_boundary(&text[..start]) {
                continue;
            }
            if text[start..].starts_with("//")
                && (ends_ascii_case_insensitive(&text[..start], b"file:")
                    || is_file_url_prefix(&text[..start]))
            {
                continue;
            }
            let Some(end) = self.match_end(text, start) else { continue };
            let next = text[end..].chars().next();
            let separator = text.as_bytes().get(end).is_some_and(|byte| self.is_separator(*byte));
            if !separator && !is_path_end_boundary(next) {
                continue;
            }
            out.push_str(&text[cursor..start]);
            cursor = end;
            if replacement.is_empty() {
                while text.as_bytes().get(cursor).is_some_and(|byte| self.is_separator(*byte)) {
                    cursor += 1;
                }
                if is_path_end_boundary(text[cursor..].chars().next()) {
                    out.push('.');
                }
            } else {
                out.push_str(replacement);
            }
        }
        out.push_str(&text[cursor..]);
        out
    }
}

fn filesystem_is_case_insensitive(prefix: &str) -> bool {
    #[cfg(not(unix))]
    let _ = prefix;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        for path in std::path::Path::new(prefix).ancestors() {
            let Some(name) = path.file_name().and_then(|name| name.to_str()) else { continue };
            if !name.bytes().any(|byte| byte.is_ascii_alphabetic()) {
                continue;
            }
            let Ok(original) = std::fs::metadata(path) else { continue };
            let flipped: String = name
                .chars()
                .map(|ch| {
                    if ch.is_ascii_lowercase() {
                        ch.to_ascii_uppercase()
                    } else {
                        ch.to_ascii_lowercase()
                    }
                })
                .collect();
            return std::fs::metadata(path.with_file_name(flipped))
                .is_ok_and(|other| original.dev() == other.dev() && original.ino() == other.ino());
        }
    }
    false
}

fn ends_ascii_case_insensitive(text: &str, suffix: &[u8]) -> bool {
    text.as_bytes()
        .get(text.len().saturating_sub(suffix.len())..)
        .is_some_and(|tail| tail.eq_ignore_ascii_case(suffix))
}

fn is_file_url_prefix(prefix: &str) -> bool {
    let trimmed = prefix.trim_end_matches('/');
    let suffix =
        if prefix.len() - trimmed.len() >= 2 && ends_ascii_case_insensitive(trimmed, b"file:") {
            "file:"
        } else if ends_ascii_case_insensitive(trimmed, b"file://localhost") {
            "file://localhost"
        } else {
            return false;
        };
    is_plain_path_start_boundary(&trimmed[..trimmed.len() - suffix.len()])
}

pub(super) fn is_path_prefix_start_boundary(prefix: &str) -> bool {
    prefix.ends_with("://") || is_file_url_prefix(prefix) || is_plain_path_start_boundary(prefix)
}

fn is_plain_path_start_boundary(prefix: &str) -> bool {
    match prefix.chars().next_back() {
        None => true,
        Some(ch) => {
            ch.is_whitespace()
                || matches!(
                    ch,
                    '"' | '\''
                        | '`'
                        | '='
                        | '('
                        | '['
                        | '{'
                        | ':'
                        | ','
                        | ';'
                        | '<'
                        | '>'
                        | '*'
                        | '|'
                        | '@'
                        | '!'
                )
        }
    }
}

pub(super) fn is_path_end_boundary(next: Option<char>) -> bool {
    match next {
        None => true,
        Some(ch) => {
            ch.is_whitespace()
                || matches!(
                    ch,
                    '"' | '\'' | '`' | ')' | ']' | '}' | ',' | ';' | '>' | ':' | '*' | '|'
                )
        }
    }
}
