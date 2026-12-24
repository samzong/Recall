use std::collections::HashSet;
use std::ffi::OsString;
use std::fs;
use std::path::PathBuf;

use tracing::debug;

pub(crate) fn chats_dir_candidates() -> anyhow::Result<Vec<PathBuf>> {
    resolve_chats_dir_candidates_from(
        cursor_env_dir("CURSOR_CONFIG_DIR"),
        cursor_env_dir("XDG_CONFIG_HOME"),
        crate::dirs::home_dir(),
    )
}

fn cursor_env_dir(name: &str) -> Option<PathBuf> {
    cursor_env_dir_from(std::env::var_os(name))
}

fn is_js_whitespace(ch: char) -> bool {
    ch == '\u{feff}' || (ch != '\u{0085}' && ch.is_whitespace())
}

pub(super) fn cursor_env_dir_from(raw: Option<OsString>) -> Option<PathBuf> {
    let raw = raw?;
    if raw.to_string_lossy().trim_matches(is_js_whitespace).is_empty() {
        return None;
    }
    Some(PathBuf::from(raw))
}

pub(super) fn resolve_chats_dir_candidates_from(
    cursor_config_dir: Option<PathBuf>,
    xdg_config_home: Option<PathBuf>,
    home_dir: Option<PathBuf>,
) -> anyhow::Result<Vec<PathBuf>> {
    if let Some(dir) = cursor_config_dir {
        return Ok(vec![dir.join("chats")]);
    }
    let home = home_dir.ok_or_else(|| anyhow::anyhow!("no home dir"))?;
    let mut dirs = Vec::new();
    if let Some(xdg) = xdg_config_home {
        dirs.push(xdg.join("cursor").join("chats"));
    }
    let default = home.join(".cursor").join("chats");
    if !dirs.contains(&default) {
        dirs.push(default);
    }
    Ok(dirs)
}

pub(super) fn existing_chats_dirs_from(candidates: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    let mut seen = HashSet::new();
    for dir in candidates {
        if !dir.is_dir() {
            continue;
        }
        let key = fs::canonicalize(&dir).unwrap_or_else(|_| dir.clone());
        if seen.insert(key) {
            dirs.push(dir);
        }
    }
    if dirs.is_empty() {
        debug!("Cursor CLI chats directory not found, skipping Cursor CLI store");
    }
    dirs
}
