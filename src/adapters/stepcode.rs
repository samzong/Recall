use std::collections::HashSet;
use std::path::{Component, Path, PathBuf};

use crate::adapters::paths::expand_path;
use crate::adapters::pi_session::push_existing_unique_dir;
#[cfg(test)]
use crate::adapters::pi_session::{self, Format};

pub(super) fn resolve_session_dirs() -> anyhow::Result<Vec<PathBuf>> {
    let home = crate::dirs::home_dir().ok_or_else(|| anyhow::anyhow!("no home dir"))?;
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

fn trimmed_opt(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|s| !s.is_empty())
}

fn session_roots(
    home: &Path,
    cwd: &Path,
    config_dir: Option<&str>,
    agent: Option<&str>,
    sessions: Option<&str>,
) -> Vec<PathBuf> {
    if let Some(path) = trimmed_opt(sessions) {
        return vec![expand_path(path, home, cwd)];
    }
    let config_dir = trimmed_opt(config_dir)
        .and_then(normalize_relative_config_dir)
        .unwrap_or_else(|| ".stepcode".to_string());
    let agent_dir = trimmed_opt(agent)
        .map_or_else(|| home.join(&config_dir).join("agent"), |path| expand_path(path, home, cwd));
    let global_root =
        agent_dir.parent().filter(|parent| !parent.as_os_str().is_empty()).unwrap_or(&agent_dir);
    [cwd.join(&config_dir), global_root.to_path_buf()]
        .into_iter()
        .filter_map(|dir| config::toml_session_dir(&dir.join("config.toml"), home, cwd))
        .chain(std::iter::once(agent_dir.join("sessions")))
        .collect()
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

mod config;

#[cfg(test)]
mod tests;
