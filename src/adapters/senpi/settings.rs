use std::path::{Path, PathBuf};

use serde_json::Value;

pub(super) fn settings_session_dir(dir: &Path, home: &Path, cwd: &Path) -> Option<PathBuf> {
    let jsonc = dir.join("settings.jsonc");
    let path = if jsonc.exists() { jsonc } else { dir.join("settings.json") };
    let content = match std::fs::read_to_string(&path) {
        Ok(content) => content,
        Err(error) => {
            if error.kind() != std::io::ErrorKind::NotFound {
                tracing::warn!("failed to read Senpi settings {}: {error}", path.display());
            }
            return None;
        }
    };
    let settings = match parse_settings(&content) {
        Ok(settings) => settings,
        Err(error) => {
            tracing::warn!("failed to parse Senpi settings {}: {error}", path.display());
            return None;
        }
    };
    let path = settings.get("sessionDir")?.as_str()?.trim();
    (!path.is_empty()).then(|| super::expand_path(path, home, cwd))
}

fn parse_settings(text: &str) -> serde_json::Result<Value> {
    let mut bytes = text.trim_start_matches('\u{feff}').as_bytes().to_vec();
    let mut index = 0;
    let mut quoted = false;
    while index < bytes.len() {
        match bytes[index] {
            b'\\' if quoted => index += 1,
            b'"' => quoted = !quoted,
            b'/' if !quoted && bytes.get(index + 1) == Some(&b'/') => {
                while index < bytes.len() && !matches!(bytes[index], b'\n' | b'\r') {
                    bytes[index] = b' ';
                    index += 1;
                }
                continue;
            }
            b'/' if !quoted && bytes.get(index + 1) == Some(&b'*') => {
                bytes[index] = b' ';
                index += 1;
                bytes[index] = b' ';
                index += 1;
                while index + 1 < bytes.len() && !(bytes[index] == b'*' && bytes[index + 1] == b'/')
                {
                    bytes[index] = b' ';
                    index += 1;
                }
                if index + 1 >= bytes.len() {
                    return Err(<serde_json::Error as serde::de::Error>::custom(
                        "unterminated settings block",
                    ));
                }
                bytes[index] = b' ';
                bytes[index + 1] = b' ';
                index += 1;
            }
            _ => {}
        }
        index += 1;
    }
    quoted = false;
    index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'\\' if quoted => index += 1,
            b'"' => quoted = !quoted,
            b',' if !quoted => {
                let next = bytes[index + 1..].iter().find(|byte| !byte.is_ascii_whitespace());
                if matches!(next, Some(b'}' | b']')) {
                    bytes[index] = b' ';
                }
            }
            _ => {}
        }
        index += 1;
    }
    serde_json::from_slice(&bytes)
}
