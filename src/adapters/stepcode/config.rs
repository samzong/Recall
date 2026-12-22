use std::path::{Path, PathBuf};

pub(super) fn toml_session_dir(path: &Path, home: &Path, cwd: &Path) -> Option<PathBuf> {
    let content = match std::fs::read_to_string(path) {
        Ok(content) => content,
        Err(error) => {
            if error.kind() != std::io::ErrorKind::NotFound {
                tracing::warn!("failed to read StepCode config {}: {error}", path.display());
            }
            return None;
        }
    };
    let value = parse_top_level_session_dir(&content)?;
    let trimmed = value.trim();
    (!trimmed.is_empty()).then(|| super::expand_path(trimmed, home, cwd))
}

pub(super) fn parse_top_level_session_dir(text: &str) -> Option<String> {
    let text = text.trim_start_matches('\u{feff}');
    for line in text.lines() {
        let trimmed = line.trim_start();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if trimmed.starts_with('[') {
            return None;
        }
        let Some((key, rest)) = trimmed.split_once('=') else {
            continue;
        };
        let key = key.trim();
        let key = key
            .strip_prefix('"')
            .and_then(|s| s.strip_suffix('"'))
            .or_else(|| key.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')))
            .unwrap_or(key);
        if key != "sessionDir" {
            continue;
        }
        return parse_toml_string(rest.trim_start());
    }
    None
}

fn parse_toml_string(raw: &str) -> Option<String> {
    if let Some(rest) = raw.strip_prefix('\'') {
        if rest.starts_with("''") {
            return None;
        }
        let end = rest.find('\'')?;
        let trailing = rest[end + 1..].trim_start();
        if !trailing.is_empty() && !trailing.starts_with('#') {
            return None;
        }
        return Some(rest[..end].to_string());
    }
    let rest = raw.strip_prefix('"')?;
    if rest.starts_with("\"\"") {
        return None;
    }
    let mut out = String::new();
    let mut chars = rest.chars();
    while let Some(ch) = chars.next() {
        match ch {
            '"' => {
                let trailing = chars.as_str().trim_start();
                if !trailing.is_empty() && !trailing.starts_with('#') {
                    return None;
                }
                return Some(out);
            }
            '\\' => match chars.next()? {
                'b' => out.push('\u{0008}'),
                't' => out.push('\t'),
                'n' => out.push('\n'),
                'f' => out.push('\u{000c}'),
                'r' => out.push('\r'),
                '"' => out.push('"'),
                '\\' => out.push('\\'),
                'u' => out.push(parse_unicode_escape(&mut chars, 4)?),
                'U' => out.push(parse_unicode_escape(&mut chars, 8)?),
                _ => return None,
            },
            _ => out.push(ch),
        }
    }
    None
}

fn parse_unicode_escape(chars: &mut std::str::Chars<'_>, digits: usize) -> Option<char> {
    let mut hex = String::with_capacity(digits);
    for _ in 0..digits {
        hex.push(chars.next()?);
    }
    let code = u32::from_str_radix(&hex, 16).ok()?;
    char::from_u32(code)
}
