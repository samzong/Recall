use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;

use super::paths::{
    env_dir_os, guard_opencode_jsonc_os, has_desktop_state_os, host_config_path_os,
};
use super::{Host, SERVER_NAME, add_args};

pub(crate) fn detect_unregistered_hosts_status() -> (Vec<String>, bool) {
    let Some(home) = crate::dirs::home_dir() else {
        return (Vec::new(), false);
    };
    detect_unregistered_hosts_in(
        &home,
        cfg!(windows),
        &|key| std::env::var_os(key),
        &crate::utils::binary_on_path,
    )
}

fn detect_unregistered_hosts_in(
    home: &Path,
    is_windows: bool,
    env: &impl Fn(&str) -> Option<OsString>,
    has_binary: &impl Fn(&str) -> bool,
) -> (Vec<String>, bool) {
    let mut missing = Vec::new();
    let mut any_detected = false;
    for host in Host::ALL {
        let has_prog = host.find_program_with(has_binary).is_some();
        if !has_prog && !has_desktop_state_os(host, is_windows, home, env) {
            continue;
        }
        any_detected = true;
        if !has_prog || add_args(host, "recall").is_none() {
            let Ok(path) = host_config_path_os(host, is_windows, home, env) else {
                continue;
            };
            if guard_opencode_jsonc_os(host, &path, "install", env).is_err() {
                continue;
            }
        }
        if host_has_recall_mcp(host, is_windows, home, env) == Some(false) {
            missing.push(host.id().to_string());
        }
    }
    (missing, any_detected)
}

pub(super) fn host_has_recall_mcp(
    host: Host,
    is_windows: bool,
    home: &Path,
    env: &impl Fn(&str) -> Option<OsString>,
) -> Option<bool> {
    Some(match host {
        Host::Claude => {
            let paths = match env_dir_os(env("CLAUDE_CONFIG_DIR").as_deref(), home) {
                Some(dir) => vec![dir.join(".claude.json"), dir.join("mcp.json")],
                None => vec![home.join(".claude.json")],
            };
            any_json_mcp_entry(&paths, "mcpServers", false)
        }
        Host::Codex => {
            let path = host_root(env, home, "CODEX_HOME", ".codex").join("config.toml");
            toml_file_has_recall(&path)?
        }
        Host::Antigravity => any_json_mcp_entry(
            &[
                home.join(".gemini/config/mcp_config.json"),
                home.join(".gemini/antigravity/mcp_config.json"),
            ],
            "mcpServers",
            false,
        ),
        Host::Grok => {
            let root = host_root(env, home, "GROK_HOME", ".grok");
            any_json_mcp_entry(
                &[root.join("settings.json"), root.join("mcp.json")],
                "mcpServers",
                false,
            ) || toml_file_has_recall(&root.join("config.toml"))?
        }
        Host::Hermes => yaml_file_has_hermes_recall(
            &host_root(env, home, "HERMES_HOME", ".hermes").join("config.yaml"),
        ),
        Host::OpenCode => opencode_has_recall_mcp(is_windows, home, env),
        _ => {
            let path = host_config_path_os(host, is_windows, home, env).ok()?;
            let mut paths = vec![path];
            if host == Host::Kimi && env_dir_os(env("KIMI_CODE_HOME").as_deref(), home).is_none() {
                paths.push(home.join(".kimi/mcp.json"));
            }
            any_json_mcp_entry(&paths, host.server_key(), false)
        }
    })
}

fn any_json_mcp_entry(paths: &[PathBuf], key: &str, check_nested_servers: bool) -> bool {
    paths.iter().any(|path| json_file_has_mcp_entry(path, key, check_nested_servers))
}

fn host_root(
    env: &impl Fn(&str) -> Option<OsString>,
    home: &Path,
    env_key: &str,
    default_dir: &str,
) -> PathBuf {
    env_dir_os(env(env_key).as_deref(), home).unwrap_or_else(|| home.join(default_dir))
}

fn non_empty_env_path(raw: Option<OsString>) -> Option<PathBuf> {
    raw.filter(|val| val.to_str().map_or(!val.is_empty(), |text| !text.trim().is_empty()))
        .map(PathBuf::from)
}

fn opencode_has_recall_mcp(
    is_windows: bool,
    home: &Path,
    env: &impl Fn(&str) -> Option<OsString>,
) -> bool {
    let mut paths = Vec::new();
    if let Some(path) = non_empty_env_path(env("OPENCODE_CONFIG")) {
        paths.push(path);
    }
    if let Some(dir) = non_empty_env_path(env("OPENCODE_CONFIG_DIR")) {
        paths.push(dir.join("opencode.json"));
        paths.push(dir.join("opencode.jsonc"));
    }
    if let Ok(path) = host_config_path_os(Host::OpenCode, is_windows, home, env) {
        paths.push(path.with_extension("jsonc"));
        paths.push(path);
    }
    any_json_mcp_entry(&paths, "mcp", true)
}

fn json_file_has_mcp_entry(path: &Path, key: &str, check_nested_servers: bool) -> bool {
    let Ok(raw) = fs::read_to_string(path) else {
        return false;
    };
    let cleaned = strip_jsonc(&strip_jsonc(&raw, true), false);
    serde_json::from_str::<Value>(&cleaned)
        .ok()
        .as_ref()
        .and_then(|value| value.get(key))
        .and_then(Value::as_object)
        .is_some_and(|map| {
            map.contains_key(SERVER_NAME)
                || (check_nested_servers
                    && map
                        .get("servers")
                        .and_then(Value::as_object)
                        .is_some_and(|nested| nested.contains_key(SERVER_NAME)))
        })
}

fn strip_jsonc(raw: &str, strip_comments: bool) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'"' => {
                out.push(b'"');
                i += 1;
                while i < bytes.len() {
                    let b = bytes[i];
                    out.push(b);
                    i += 1;
                    if b == b'\\' && i < bytes.len() {
                        out.push(bytes[i]);
                        i += 1;
                    } else if b == b'"' {
                        break;
                    }
                }
            }
            b'/' if strip_comments && bytes.get(i + 1) == Some(&b'/') => {
                i += 2;
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
            }
            b'/' if strip_comments && bytes.get(i + 1) == Some(&b'*') => {
                i += 2;
                while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                    if bytes[i] == b'\n' {
                        out.push(b'\n');
                    }
                    i += 1;
                }
                i = (i + 2).min(bytes.len());
            }
            b',' if !strip_comments => {
                let next = bytes[i + 1..].iter().find(|b| !b.is_ascii_whitespace());
                if !matches!(next, Some(b'}' | b']')) {
                    out.push(b',');
                }
                i += 1;
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8(out).unwrap_or_default()
}

fn toml_file_has_recall(path: &Path) -> Option<bool> {
    let raw = match fs::read_to_string(path) {
        Ok(raw) => raw,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Some(false),
        Err(_) => return None,
    };
    let config = raw.parse::<toml::Table>().ok()?;
    match config.get("mcp_servers") {
        None => Some(false),
        Some(servers) => Some(servers.as_table()?.contains_key(SERVER_NAME)),
    }
}

fn yaml_file_has_hermes_recall(path: &Path) -> bool {
    let Ok(raw) = fs::read_to_string(path) else {
        return false;
    };
    let mut child_indent: Option<usize> = None;
    for line in raw.lines() {
        let indent = line.bytes().take_while(|&b| b == b' ').count();
        let trimmed = line[indent..].split('#').next().unwrap_or_default().trim();
        if trimmed.is_empty() {
            continue;
        }
        if indent == 0 {
            child_indent =
                (trimmed == "mcp_servers:" || trimmed.starts_with("mcp_servers: ")).then_some(0);
        } else if let Some(expected) = child_indent {
            let level = if expected == 0 {
                child_indent = Some(indent);
                indent
            } else {
                expected
            };
            if indent == level
                && (trimmed == "recall:"
                    || trimmed.starts_with("recall: ")
                    || trimmed.starts_with("\"recall\":")
                    || trimmed.starts_with("'recall':"))
            {
                return true;
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mcp_host::write_mcp_config;

    #[test]
    fn mixed_and_stale_hosts_return_only_detected_unregistered_hosts() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        fs::create_dir_all(home.join(".cursor")).unwrap();
        fs::create_dir_all(home.join(".config/opencode")).unwrap();
        write_mcp_config(Host::OpenCode, &home.join(".config/opencode/opencode.json"), "recall")
            .unwrap();
        let (missing, any_detected) =
            detect_unregistered_hosts_in(&home, false, &|_| None, &|_| false);
        assert!(any_detected);
        assert_eq!(missing, ["cursor-agent"]);

        let stale = tmp.path().join("stale");
        fs::create_dir_all(stale.join(".codex")).unwrap();
        fs::write(stale.join(".codex/config.toml"), "[mcp_servers.recall]\ncommand = \"recall\"\n")
            .unwrap();
        let (stale_missing, _) =
            detect_unregistered_hosts_in(&stale, false, &|_| None, &|bin| bin == "opencode");
        assert_eq!(stale_missing, ["opencode"]);

        fs::write(stale.join(".codex/config.toml"), "mcp_servers = {").unwrap();
        let (unknown, detected) =
            detect_unregistered_hosts_in(&stale, false, &|_| None, &|bin| bin == "codex");
        assert!(detected && unknown.is_empty());

        let jsonc_home = tmp.path().join("jsonc");
        fs::create_dir_all(jsonc_home.join(".config/opencode")).unwrap();
        fs::write(jsonc_home.join(".config/opencode/opencode.jsonc"), "{}\n").unwrap();
        let (jsonc_missing, jsonc_any) =
            detect_unregistered_hosts_in(&jsonc_home, false, &|_| None, &|bin| bin == "opencode");
        assert!(jsonc_any && jsonc_missing.is_empty());
    }

    #[test]
    fn codex_toml_handles_custom_home_comments_and_dotted_keys() {
        let tmp = tempfile::tempdir().unwrap();
        let custom = tmp.path().join("custom-codex");
        fs::create_dir_all(&custom).unwrap();
        let detected = || {
            host_has_recall_mcp(Host::Codex, false, tmp.path(), &|k| {
                (k == "CODEX_HOME").then(|| custom.clone().into_os_string())
            })
        };
        let path = custom.join("config.toml");
        assert_eq!(detected(), Some(false));
        for snippet in [
            r#"mcp_servers = { recall = { command = "custom-recall", args = ["mcp"] } }"#,
            "[mcp_servers.recall] # user note\ncommand = \"recall\"\n",
            "[ mcp_servers . \"recall\" ]\ncommand = \"recall\"\n",
            "[mcp_servers]\nrecall.command = \"recall\"\n",
        ] {
            fs::write(&path, snippet).unwrap();
            assert_eq!(detected(), Some(true), "{snippet}");
        }
        fs::write(&path, "# [mcp_servers.recall]\n[mcp_servers.other]\n").unwrap();
        assert_eq!(detected(), Some(false));
        for invalid in ["mcp_servers = {", "mcp_servers = 42"] {
            fs::write(&path, invalid).unwrap();
            assert_eq!(detected(), None);
        }
        fs::remove_file(&path).unwrap();
        fs::create_dir(&path).unwrap();
        assert_eq!(detected(), None);
    }

    #[test]
    fn opencode_jsonc_ignores_comments_and_unrelated_servers() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let dir = home.join(".config/opencode");
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("opencode.jsonc"),
            "// \"recall\"\n{\"mcp\": {\"other\": {\"type\": \"local\", \"command\": [\"recall\"]}}}\n",
        )
        .unwrap();
        assert_eq!(host_has_recall_mcp(Host::OpenCode, false, &home, &|_| None), Some(false));

        fs::write(
            dir.join("opencode.jsonc"),
            "/* note */\n{\"mcp\": {\"servers\": {\"recall\": {\"type\": \"local\", \"command\": [\"recall\", \"mcp\"],},},}}\n",
        )
        .unwrap();
        assert_eq!(host_has_recall_mcp(Host::OpenCode, false, &home, &|_| None), Some(true));
    }

    #[test]
    fn hermes_yaml_and_antigravity_config_are_detected() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        fs::create_dir_all(home.join(".hermes")).unwrap();
        fs::write(
            home.join(".hermes/config.yaml"),
            "plugins:\n  enabled: []\nmcp_servers:\n  recall:\n    command: recall\n",
        )
        .unwrap();
        assert_eq!(host_has_recall_mcp(Host::Hermes, false, &home, &|_| None), Some(true));

        write_mcp_config(Host::Antigravity, &home.join(".gemini/config/mcp_config.json"), "recall")
            .unwrap();
        assert_eq!(host_has_recall_mcp(Host::Antigravity, false, &home, &|_| None), Some(true));

        fs::create_dir_all(home.join(".config/amp")).unwrap();
        fs::write(
            home.join(".config/amp/settings.json"),
            "// Amp settings\n{\"amp.mcpServers\": {\"recall\": {\"command\": \"recall\"},}}\n",
        )
        .unwrap();
        assert_eq!(host_has_recall_mcp(Host::Amp, false, &home, &|_| None), Some(true));
    }
}
