use super::*;

pub(super) struct PathSanitizer {
    session_dir: Option<String>,
    home_dir: Option<String>,
}

impl PathSanitizer {
    pub(super) fn for_session(session: &Session) -> Self {
        let home_dir = if cfg!(test) {
            std::env::var_os("HOME").map(|h| h.to_string_lossy().into_owned())
        } else {
            dirs::home_dir().map(|h| h.to_string_lossy().into_owned())
        };
        Self::new(session.directory.as_deref(), home_dir.as_deref())
    }

    pub(super) fn new(session_dir: Option<&str>, home_dir: Option<&str>) -> Self {
        Self {
            session_dir: normalize_prefix_dir(session_dir),
            home_dir: normalize_prefix_dir(home_dir),
        }
    }

    pub(super) fn sanitize(&self, text: &str) -> String {
        let mut out = text.to_string();
        if let Some(dir) = self.session_dir.as_deref() {
            out = strip_dir_prefix(&out, dir);
        }
        if let Some(home) = self.home_dir.as_deref() {
            out = replace_home_prefix(&out, home);
        }
        out
    }
}

pub(super) fn normalize_prefix_dir(dir: Option<&str>) -> Option<String> {
    let trimmed = dir?.trim();
    if trimmed.is_empty() || trimmed == "/" {
        return None;
    }
    let cleaned = trimmed.trim_end_matches('/');
    if cleaned.is_empty() { None } else { Some(cleaned.to_string()) }
}

pub(super) fn is_path_prefix_start_boundary(prefix: &str) -> bool {
    if prefix.ends_with("://") {
        return true;
    }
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

pub(super) fn strip_dir_prefix(text: &str, dir: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0usize;
    while let Some(rel) = text[cursor..].find(dir) {
        let idx = cursor + rel;
        let end = idx + dir.len();
        let rest = &text[end..];
        let next = rest.chars().next();
        if is_path_prefix_start_boundary(&text[..idx]) {
            if next == Some('/') {
                let after_slash = rest[1..].chars().next();
                out.push_str(&text[cursor..idx]);
                if is_path_end_boundary(after_slash) {
                    out.push('.');
                }
                cursor = end + 1;
                continue;
            }
            if is_path_end_boundary(next) {
                out.push_str(&text[cursor..idx]);
                out.push('.');
                cursor = end;
                continue;
            }
        }
        out.push_str(&text[cursor..end]);
        cursor = end;
    }
    out.push_str(&text[cursor..]);
    out
}

pub(super) fn replace_home_prefix(text: &str, home: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0usize;
    while let Some(rel) = text[cursor..].find(home) {
        let idx = cursor + rel;
        let end = idx + home.len();
        let next = text[end..].chars().next();
        if is_path_prefix_start_boundary(&text[..idx])
            && (next == Some('/') || is_path_end_boundary(next))
        {
            out.push_str(&text[cursor..idx]);
            out.push('~');
            cursor = end;
            continue;
        }
        out.push_str(&text[cursor..end]);
        cursor = end;
    }
    out.push_str(&text[cursor..]);
    out
}
