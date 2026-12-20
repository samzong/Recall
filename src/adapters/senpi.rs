use std::path::PathBuf;

#[cfg(test)]
use crate::adapters::pi_session::{self, Format};

pub(super) fn resolve_session_dirs() -> anyhow::Result<Vec<PathBuf>> {
    let home = dirs::home_dir().ok_or_else(|| anyhow::anyhow!("no home dir"))?;
    let cwd = std::env::current_dir()?;
    let agent_override = std::env::var("SENPI_CODING_AGENT_DIR").ok();
    let session_override = std::env::var("SENPI_CODING_AGENT_SESSION_DIR").ok();
    let session_dir =
        session_root(&home, &cwd, agent_override.as_deref(), session_override.as_deref());
    Ok(if session_dir.is_dir() { vec![session_dir] } else { Vec::new() })
}

fn session_root(
    home: &std::path::Path,
    cwd: &std::path::Path,
    agent: Option<&str>,
    sessions: Option<&str>,
) -> PathBuf {
    if let Some(path) = sessions.filter(|path| !path.is_empty()) {
        return expand_path(path, home, cwd);
    }
    let agent = agent
        .filter(|path| !path.is_empty())
        .map(|path| expand_path(path, home, cwd))
        .or_else(|| {
            cwd.ancestors()
                .take_while(|path| *path != home)
                .map(|path| path.join(".senpi/agent"))
                .find(|path| path.is_dir())
        })
        .unwrap_or_else(|| home.join(".senpi/agent"));
    let project = cwd
        .ancestors()
        .take_while(|path| *path != home)
        .map(|path| path.join(".senpi"))
        .find(|path| path.is_dir());
    project
        .as_deref()
        .and_then(|path| settings_session_dir(path, home, cwd))
        .or_else(|| settings_session_dir(&agent, home, cwd))
        .unwrap_or_else(|| agent.join("sessions"))
}

fn expand_path(path: &str, home: &std::path::Path, cwd: &std::path::Path) -> PathBuf {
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

mod settings;
use settings::settings_session_dir;

#[cfg(test)]
mod tests;
