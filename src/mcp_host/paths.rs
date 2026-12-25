use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

use super::Host;

pub(super) fn host_config_path(host: Host) -> Result<PathBuf> {
    let home = crate::dirs::home_dir().context("cannot determine home directory")?;
    host_config_path_with(host, &home, |key| std::env::var(key).ok())
}

pub(super) fn host_config_path_with(
    host: Host,
    home: &Path,
    env: impl Fn(&str) -> Option<String>,
) -> Result<PathBuf> {
    let Some(spec) = host.config_spec() else {
        bail!("{} does not use an MCP configuration file", host.id());
    };
    let root = spec
        .env_var
        .and_then(|key| env_dir(env(key).as_deref(), home))
        .unwrap_or_else(|| home.join(spec.default_dir));
    Ok(root.join(spec.file))
}

pub(super) fn env_dir(value: Option<&str>, home: &Path) -> Option<PathBuf> {
    let trimmed = value?.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed == "~" {
        return Some(home.to_path_buf());
    }
    if let Some(relative) = trimmed.strip_prefix("~/").or_else(|| trimmed.strip_prefix("~\\")) {
        return Some(home.join(relative));
    }
    Some(PathBuf::from(trimmed))
}

pub(super) fn guard_opencode_jsonc(host: Host, path: &Path, action: &str) -> Result<()> {
    if host == Host::OpenCode {
        let jsonc = path.with_extension("jsonc");
        match fs::symlink_metadata(&jsonc) {
            Ok(_) => bail!(
                "cannot {action} opencode: {} exists; edit JSONC configuration manually",
                jsonc.display()
            ),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(error)
                    .with_context(|| format!("failed to inspect {}", jsonc.display()));
            }
        }
    }
    Ok(())
}
