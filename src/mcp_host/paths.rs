use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde_json::Value;

use super::{Host, SERVER_NAME};

pub(super) fn host_config_path(host: Host) -> Result<PathBuf> {
    let home = crate::dirs::home_dir().context("cannot determine home directory")?;
    host_config_path_with(host, &home, |key| std::env::var(key).ok())
}

pub(super) fn host_config_path_with(
    host: Host,
    home: &Path,
    env: impl Fn(&str) -> Option<String>,
) -> Result<PathBuf> {
    if host == Host::OpenCode {
        if let Some(explicit_file) = env_dir(env("OPENCODE_CONFIG").as_deref(), home) {
            return Ok(explicit_file);
        }
        if let Some(explicit_dir) = env_dir(env("OPENCODE_CONFIG_DIR").as_deref(), home) {
            return Ok(explicit_dir.join("opencode.json"));
        }
    }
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
    guard_opencode_jsonc_with(host, path, action, |key| std::env::var(key).ok())
}

pub(super) fn guard_opencode_jsonc_with(
    host: Host,
    path: &Path,
    action: &str,
    env: impl Fn(&str) -> Option<String>,
) -> Result<()> {
    if host != Host::OpenCode {
        return Ok(());
    }
    if path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("jsonc")) {
        bail!(
            "cannot {action} opencode: {} is a JSONC file; edit JSONC configuration manually",
            path.display()
        );
    }
    if env("OPENCODE_CONFIG").is_none_or(|value| value.trim().is_empty()) {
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

pub(super) fn cli_host_config_paths_with(
    host: Host,
    is_windows: bool,
    home: &Path,
    env: impl Fn(&str) -> Option<String>,
) -> Result<Vec<PathBuf>> {
    match host {
        Host::Copilot => {
            let root = env_dir(env("COPILOT_HOME").as_deref(), home)
                .unwrap_or_else(|| home.join(".copilot"));
            Ok(vec![root.join("mcp-config.json")])
        }
        Host::Devin => {
            let mut paths = Vec::new();
            if is_windows {
                if let Some(raw) = env("APPDATA")
                    && !raw.trim().is_empty()
                {
                    let appdata = env_dir(Some(&raw), home).context("invalid APPDATA")?;
                    if !appdata.is_absolute() {
                        bail!("APPDATA must be an absolute path: {}", appdata.display());
                    }
                    paths.push(appdata.join("devin/mcp_config.json"));
                }
                let roaming = home.join("AppData").join("Roaming").join("devin/mcp_config.json");
                if !paths.contains(&roaming) {
                    paths.push(roaming);
                }
            }
            let xdg_root = env_dir(env("XDG_CONFIG_HOME").as_deref(), home)
                .unwrap_or_else(|| home.join(".config"));
            let xdg_path = xdg_root.join("devin/mcp_config.json");
            if !paths.contains(&xdg_path) {
                paths.push(xdg_path);
            }
            Ok(paths)
        }
        _ => Ok(Vec::new()),
    }
}

pub(super) fn guard_cli_host_non_stdio(host: Host, action: &str) -> Result<()> {
    let Some(home) = crate::dirs::home_dir() else {
        if matches!(host, Host::Copilot | Host::Devin) {
            bail!("cannot determine home directory");
        }
        return Ok(());
    };
    guard_cli_host_non_stdio_with(host, action, cfg!(windows), &home, |key| std::env::var(key).ok())
}

#[cfg(test)]
pub(super) fn guard_cli_host_non_stdio_in(
    host: Host,
    action: &str,
    home: &Path,
    env: impl Fn(&str) -> Option<String>,
) -> Result<()> {
    guard_cli_host_non_stdio_with(host, action, false, home, env)
}

pub(super) fn guard_cli_host_non_stdio_with(
    host: Host,
    action: &str,
    is_windows: bool,
    home: &Path,
    env: impl Fn(&str) -> Option<String>,
) -> Result<()> {
    for path in cli_host_config_paths_with(host, is_windows, home, env)? {
        check_cli_host_config_file(host, action, &path)?;
    }
    Ok(())
}

fn check_cli_host_config_file(host: Host, action: &str, path: &Path) -> Result<()> {
    let raw = match fs::read_to_string(path) {
        Ok(raw) if raw.trim().is_empty() => return Ok(()),
        Ok(raw) => raw,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => {
            return Err(error).with_context(|| format!("failed to read {}", path.display()));
        }
    };
    let value: Value = serde_json::from_str(&raw)
        .with_context(|| format!("failed to parse {}", path.display()))?;
    let root = value
        .as_object()
        .with_context(|| format!("invalid {}: root must be an object", path.display()))?;
    let Some(servers_val) = root.get("mcpServers") else {
        return Ok(());
    };
    let servers = servers_val
        .as_object()
        .with_context(|| format!("invalid {}: mcpServers must be an object", path.display()))?;
    let Some(entry_val) = servers.get(SERVER_NAME) else {
        return Ok(());
    };
    let entry = entry_val.as_object().with_context(|| {
        format!("invalid {}: mcpServers.{SERVER_NAME} must be an object", path.display())
    })?;
    let is_non_stdio = ["url", "httpUrl", "serverUrl"].iter().any(|k| entry.contains_key(*k))
        || entry.get("transport").is_some_and(|v| v != "stdio")
        || entry.get("type").is_some_and(|v| {
            if host == Host::Copilot { v != "local" && v != "stdio" } else { v != "stdio" }
        });
    if is_non_stdio {
        bail!(
            "cannot {action} {}: {} mcpServers.{SERVER_NAME} uses a non-stdio transport",
            host.id(),
            path.display()
        );
    }
    Ok(())
}
