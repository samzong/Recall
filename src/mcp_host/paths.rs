use std::ffi::{OsStr, OsString};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde_json::{Map, Value};

use super::{Host, SERVER_ARG};

pub(super) fn host_config_path(host: Host) -> Result<PathBuf> {
    let home = crate::dirs::home_dir().context("cannot determine home directory")?;
    host_config_path_os(host, cfg!(windows), &home, |key| std::env::var_os(key))
}

#[cfg(test)]
pub(super) fn host_config_path_with(
    host: Host,
    home: &Path,
    env: impl Fn(&str) -> Option<String>,
) -> Result<PathBuf> {
    host_config_path_for_os(host, false, home, env)
}

#[cfg(test)]
pub(super) fn host_config_path_for_os(
    host: Host,
    is_windows: bool,
    home: &Path,
    env: impl Fn(&str) -> Option<String>,
) -> Result<PathBuf> {
    host_config_path_os(host, is_windows, home, |key| env(key).map(OsString::from))
}

pub(super) fn host_config_path_os(
    host: Host,
    is_windows: bool,
    home: &Path,
    env: impl Fn(&str) -> Option<OsString>,
) -> Result<PathBuf> {
    let Some(spec) = host.config_spec() else {
        bail!("{} does not use an MCP configuration file", host.id());
    };
    if host == Host::Devin {
        let key = if is_windows { "APPDATA" } else { "XDG_CONFIG_HOME" };
        let root = match env(key) {
            None => {
                if is_windows {
                    home.join("AppData").join("Roaming")
                } else {
                    home.join(".config")
                }
            }
            Some(raw) => require_absolute_env_dir(key, host, &raw)?,
        };
        return Ok(root.join(spec.file));
    }
    if host == Host::Copilot {
        let root = match env("COPILOT_HOME") {
            None => home.join(spec.default_dir),
            Some(raw) if raw.is_empty() => home.join(spec.default_dir),
            Some(raw) => require_absolute_env_dir("COPILOT_HOME", host, &raw)?,
        };
        return Ok(root.join(spec.file));
    }
    let root = match spec.env_var {
        Some(key) => match env_dir_os(env(key).as_deref(), home) {
            Some(dir) => {
                if !dir.is_absolute() {
                    bail!("{key} must be an absolute path: {}", dir.display());
                }
                dir
            }
            None => home.join(spec.default_dir),
        },
        None => home.join(spec.default_dir),
    };
    Ok(root.join(spec.file))
}

fn require_absolute_env_dir(key: &str, host: Host, raw: &OsStr) -> Result<PathBuf> {
    let path = PathBuf::from(raw);
    if !path.is_absolute() {
        bail!(
            "{key} must be an absolute path when set for {} (unset {key} to use the default config): {}",
            host.id(),
            path.display()
        );
    }
    Ok(path)
}

fn env_dir_os(value: Option<&OsStr>, home: &Path) -> Option<PathBuf> {
    let raw = value?;
    if raw.is_empty() {
        return None;
    }
    let Some(text) = raw.to_str() else {
        return Some(PathBuf::from(raw));
    };
    let trimmed = text.trim();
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
    guard_opencode_jsonc_os(host, path, action, |key| std::env::var_os(key))
}

#[cfg(test)]
pub(super) fn guard_opencode_jsonc_with(
    host: Host,
    path: &Path,
    action: &str,
    env: impl Fn(&str) -> Option<String>,
) -> Result<()> {
    guard_opencode_jsonc_os(host, path, action, |key| env(key).map(OsString::from))
}

fn guard_opencode_jsonc_os(
    host: Host,
    path: &Path,
    action: &str,
    env: impl Fn(&str) -> Option<OsString>,
) -> Result<()> {
    if host != Host::OpenCode {
        return Ok(());
    }
    for key in ["OPENCODE_CONFIG", "OPENCODE_CONFIG_DIR"] {
        if let Some(raw) = env(key)
            && raw.to_str().map_or(!raw.is_empty(), |text| !text.trim().is_empty())
        {
            bail!(
                "cannot {action} opencode: {key} is set ({}); edit layered OpenCode configuration manually",
                Path::new(&raw).display()
            );
        }
    }
    let jsonc = path.with_extension("jsonc");
    match fs::symlink_metadata(&jsonc) {
        Ok(_) => bail!(
            "cannot {action} opencode: {} exists; edit JSONC configuration manually",
            jsonc.display()
        ),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error).with_context(|| format!("failed to inspect {}", jsonc.display())),
    }
}

pub(super) fn uses_non_stdio_transport(host: Host, entry: &Map<String, Value>) -> bool {
    ["url", "httpUrl", "serverUrl", "qoder_url"].iter().any(|key| entry.contains_key(*key))
        || entry.get("transport").is_some_and(|transport| transport != "stdio")
        || entry.get("type").is_some_and(|transport| match host {
            Host::OpenCode => transport != "local",
            Host::Copilot => transport != "local" && transport != "stdio",
            _ => transport != "stdio",
        })
}

pub(super) fn insert_server_fields(host: Host, entry: &mut Map<String, Value>, bin: &str) {
    match host {
        Host::OpenCode => {
            entry.insert("type".to_string(), Value::String("local".to_string()));
            entry.insert("command".to_string(), serde_json::json!([bin, SERVER_ARG]));
            entry.insert("enabled".to_string(), Value::Bool(true));
        }
        Host::Copilot => {
            entry.entry("tools").or_insert_with(|| serde_json::json!(["*"]));
            entry.insert("type".to_string(), Value::String("local".to_string()));
            entry.insert("command".to_string(), Value::String(bin.to_string()));
            entry.insert("args".to_string(), serde_json::json!([SERVER_ARG]));
        }
        Host::Devin => {
            entry.insert("transport".to_string(), Value::String("stdio".to_string()));
            entry.insert("command".to_string(), Value::String(bin.to_string()));
            entry.insert("args".to_string(), serde_json::json!([SERVER_ARG]));
        }
        _ => {
            entry.insert("type".to_string(), Value::String("stdio".to_string()));
            entry.insert("command".to_string(), Value::String(bin.to_string()));
            entry.insert("args".to_string(), serde_json::json!([SERVER_ARG]));
        }
    }
}
