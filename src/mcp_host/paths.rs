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

pub(super) fn env_dir_os(value: Option<&OsStr>, home: &Path) -> Option<PathBuf> {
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

pub(super) fn guard_opencode_jsonc_os(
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

pub(super) fn has_desktop_state(host: Host, home: &Path) -> bool {
    has_desktop_state_os(host, cfg!(windows), home, &|key| std::env::var_os(key))
}

pub(super) fn has_desktop_state_os(
    host: Host,
    is_windows: bool,
    home: &Path,
    env: &impl Fn(&str) -> Option<OsString>,
) -> bool {
    match host {
        Host::Antigravity => [
            ".gemini/antigravity",
            ".gemini/antigravity-ide",
            ".gemini/config/config.json",
            ".gemini/config/mcp_config.json",
        ]
        .iter()
        .any(|rel| home.join(rel).exists()),
        Host::GeminiCli => env_dir_os(env("GEMINI_CLI_HOME").as_deref(), home)
            .is_some_and(|dir| dir.is_absolute() && dir.is_dir()),
        Host::OpenCode => host_config_path_os(host, is_windows, home, env).is_ok_and(|path| {
            path.parent().is_some_and(Path::is_dir)
                && guard_opencode_jsonc_os(host, &path, "install", env).is_ok()
        }),
        Host::Kiro | Host::Junie => host_config_path_os(host, is_windows, home, env)
            .ok()
            .and_then(|path| path.parent()?.parent().map(Path::is_dir))
            .unwrap_or(false),
        _ => host_config_path_os(host, is_windows, home, env)
            .ok()
            .and_then(|path| path.parent().map(Path::is_dir))
            .unwrap_or(false),
    }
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
        Host::Amp | Host::Junie => {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mcp_host::{SERVER_NAME, read_cursor_config, remove_mcp_config, write_mcp_config};

    #[test]
    fn tier2_hosts_resolve_paths_schemas_and_desktop_detection() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        fs::create_dir_all(home.join(".gemini/antigravity")).unwrap();
        fs::create_dir_all(home.join(".config/amp")).unwrap();
        fs::create_dir_all(home.join(".config/crush")).unwrap();
        fs::create_dir_all(home.join(".codebuddy")).unwrap();
        fs::create_dir_all(home.join(".junie")).unwrap();

        assert!(has_desktop_state_os(Host::Antigravity, false, &home, &|_| None));
        assert!(!has_desktop_state_os(Host::GeminiCli, false, &home, &|_| None));
        assert!(has_desktop_state_os(Host::Amp, false, &home, &|_| None));
        assert!(has_desktop_state_os(Host::Crush, false, &home, &|_| None));
        assert!(has_desktop_state_os(Host::CodeBuddy, false, &home, &|_| None));
        assert!(has_desktop_state_os(Host::Junie, false, &home, &|_| None));

        let gcli = tmp.path().join("gcli");
        fs::create_dir_all(&gcli).unwrap();
        assert!(has_desktop_state_os(Host::GeminiCli, false, &home, &|k| {
            (k == "GEMINI_CLI_HOME").then(|| gcli.clone().into_os_string())
        }));

        let cases = [
            (Host::Amp, home.join(".config/amp/settings.json"), "amp.mcpServers", false),
            (Host::Crush, home.join(".config/crush/crush.json"), "mcp", true),
            (Host::CodeBuddy, home.join(".codebuddy/.mcp.json"), "mcpServers", true),
            (Host::Junie, home.join(".junie/mcp/mcp.json"), "mcpServers", false),
            (Host::Antigravity, home.join(".gemini/config/mcp_config.json"), "mcpServers", true),
        ];
        for (host, path, key, has_type) in cases {
            assert_eq!(host_config_path_with(host, &home, |_| None).unwrap(), path);
            write_mcp_config(host, &path, "/usr/local/bin/recall").unwrap();
            let parsed = read_cursor_config(&path).unwrap();
            assert_eq!(parsed[key][SERVER_NAME]["command"], "/usr/local/bin/recall");
            assert_eq!(parsed[key][SERVER_NAME]["args"], serde_json::json!([SERVER_ARG]));
            if has_type {
                assert_eq!(parsed[key][SERVER_NAME]["type"], "stdio");
            } else {
                assert!(parsed[key][SERVER_NAME].get("type").is_none());
            }
            remove_mcp_config(host, &path).unwrap();
            assert!(read_cursor_config(&path).unwrap()[key].get(SERVER_NAME).is_none());
        }
    }
}
