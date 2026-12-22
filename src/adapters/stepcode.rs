use std::collections::HashSet;
use std::path::{Component, Path, PathBuf};

use crate::adapters::pi_session::push_existing_unique_dir;
#[cfg(test)]
use crate::adapters::pi_session::{self, Format};

pub(super) fn resolve_session_dirs() -> anyhow::Result<Vec<PathBuf>> {
    let home = dirs::home_dir().ok_or_else(|| anyhow::anyhow!("no home dir"))?;
    let cwd = std::env::current_dir()?;
    let config_override = std::env::var("STEPCODE_CONFIG_DIR").ok();
    let agent_override = std::env::var("STEP_CODING_AGENT_DIR").ok();
    let session_override = std::env::var("STEP_CODING_AGENT_SESSION_DIR").ok();
    let mut dirs = Vec::new();
    let mut seen = HashSet::new();
    for dir in session_roots(
        &home,
        &cwd,
        config_override.as_deref(),
        agent_override.as_deref(),
        session_override.as_deref(),
    ) {
        push_existing_unique_dir(&mut dirs, &mut seen, dir);
    }
    Ok(dirs)
}

fn session_roots(
    home: &Path,
    cwd: &Path,
    config_dir: Option<&str>,
    agent: Option<&str>,
    sessions: Option<&str>,
) -> Vec<PathBuf> {
    if let Some(path) = sessions.map(str::trim).filter(|path| !path.is_empty()) {
        return vec![expand_path(path, home, cwd)];
    }
    let config_dir = config_dir
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .and_then(normalize_relative_config_dir)
        .unwrap_or_else(|| ".stepcode".to_string());
    let agent_dir = agent
        .map(str::trim)
        .filter(|path| !path.is_empty())
        .map_or_else(|| home.join(&config_dir).join("agent"), |path| expand_path(path, home, cwd));
    let global_root =
        agent_dir.parent().filter(|parent| !parent.as_os_str().is_empty()).unwrap_or(&agent_dir);
    let mut roots = Vec::new();
    if let Some(dir) =
        config::toml_session_dir(&cwd.join(&config_dir).join("config.toml"), home, cwd)
    {
        roots.push(dir);
    }
    if let Some(dir) = config::toml_session_dir(&global_root.join("config.toml"), home, cwd) {
        roots.push(dir);
    }
    roots.push(agent_dir.join("sessions"));
    roots
}

fn normalize_relative_config_dir(value: &str) -> Option<String> {
    let mut out = PathBuf::new();
    for component in Path::new(value).components() {
        match component {
            Component::CurDir | Component::RootDir | Component::Prefix(_) => {}
            Component::ParentDir => return None,
            Component::Normal(part) => out.push(part),
        }
    }
    let text = out.to_string_lossy().into_owned();
    (!text.is_empty()).then_some(text)
}

fn expand_path(path: &str, home: &Path, cwd: &Path) -> PathBuf {
    if path == "~" {
        return home.to_path_buf();
    }
    if let Some(rest) = path.strip_prefix("~/") {
        return home.join(rest);
    }
    #[cfg(windows)]
    if let Some(rest) = path.strip_prefix("~\\") {
        return home.join(rest);
    }
    cwd.join(path)
}

mod config;

#[cfg(test)]
mod tests;
