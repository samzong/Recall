use super::{
    Host, HostAction, HostOutput, SERVER_ARG, SERVER_NAME, add_args, host_config_path_with,
    looks_like_not_found, read_cursor_config, remove_args, remove_mcp_config, resolve_bin,
    resolve_hosts, run_host_command, write_cursor_config_file, write_mcp_config,
};
use std::fs;
use std::path::{Path, PathBuf};

#[test]
fn install_preserves_user_owned_server_fields() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mcp.json");
    write_cursor_config_file(
        &path,
        &serde_json::json!({
            "mcpServers": {
                "other": { "command": "other-bin" },
                SERVER_NAME: {
                    "command": "/opt/recall",
                    "args": [SERVER_ARG],
                    "env": { "RECALL_DB": "/data/recall.db" }
                }
            }
        }),
    )
    .unwrap();

    write_mcp_config(Host::Cursor, &path, "/usr/local/bin/recall").unwrap();

    let parsed = read_cursor_config(&path).unwrap();
    assert_eq!(parsed["mcpServers"][SERVER_NAME]["command"], "/usr/local/bin/recall");
    assert_eq!(parsed["mcpServers"][SERVER_NAME]["type"], "stdio");
    assert_eq!(parsed["mcpServers"][SERVER_NAME]["env"]["RECALL_DB"], "/data/recall.db");
    assert_eq!(parsed["mcpServers"]["other"]["command"], "other-bin");
}

#[test]
fn remote_server_is_never_mutated() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mcp.json");
    write_cursor_config_file(
        &path,
        &serde_json::json!({
            "mcpServers": {
                SERVER_NAME: {
                    "type": "http",
                    "url": "https://example.com/mcp",
                    "headers": { "Authorization": "Bearer preserved" }
                }
            }
        }),
    )
    .unwrap();
    let before = fs::read_to_string(&path).unwrap();

    assert!(write_mcp_config(Host::Cursor, &path, "/usr/local/bin/recall").is_err());
    assert_eq!(fs::read_to_string(&path).unwrap(), before);
    assert!(remove_mcp_config(Host::Cursor, &path).is_err());
    assert_eq!(fs::read_to_string(&path).unwrap(), before);
}

#[cfg(unix)]
#[test]
fn cursor_config_write_preserves_symlink() {
    use std::os::unix::fs::symlink;

    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("owned-mcp.json");
    let path = dir.path().join("mcp.json");
    write_cursor_config_file(&target, &serde_json::json!({ "owner": "user" })).unwrap();
    symlink(&target, &path).unwrap();

    write_cursor_config_file(&path, &serde_json::json!({ "owner": "recall" })).unwrap();

    assert!(path.is_symlink());
    assert_eq!(read_cursor_config(&target).unwrap()["owner"], "recall");
}

#[test]
fn failed_install_keeps_existing_registration() {
    let mut registered = true;
    let args = add_args(Host::Claude, "recall").unwrap();
    let action = HostAction::Install { bin: "recall".into() };
    let error = run_host_command(Host::Claude, &args, false, &action, &mut |_, args| match args[1]
        .as_str()
    {
        "add" if registered => Ok(HostOutput {
            success: false,
            stdout: String::new(),
            stderr: "MCP server recall already exists".into(),
        }),
        "add" => Ok(HostOutput {
            success: false,
            stdout: String::new(),
            stderr: "simulated transient add failure".into(),
        }),
        "remove" => {
            registered = false;
            Ok(HostOutput { success: true, stdout: String::new(), stderr: String::new() })
        }
        action => panic!("unexpected host action: {action}"),
    })
    .unwrap_err();

    assert!(registered, "existing registration was removed: {error}");
}

#[test]
fn resolve_bin_rejects_missing_absolute_file() {
    let error = resolve_bin(Some(PathBuf::from("/definitely-missing-recall-bin"))).unwrap_err();
    assert!(error.to_string().contains("is not a file"));
}

#[test]
fn cursor_config_read_write() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mcp.json");
    assert_eq!(read_cursor_config(&path).unwrap(), serde_json::json!({}));

    write_cursor_config_file(
        &path,
        &serde_json::json!({
            "mcpServers": {
                SERVER_NAME: { "command": "/tmp/recall", "args": [SERVER_ARG] }
            }
        }),
    )
    .unwrap();
    let parsed = read_cursor_config(&path).unwrap();
    assert_eq!(parsed["mcpServers"][SERVER_NAME]["command"], "/tmp/recall");
    assert_eq!(parsed["mcpServers"][SERVER_NAME]["args"], serde_json::json!([SERVER_ARG]));
}

#[test]
fn host_error_text_classifies_missing() {
    for message in [
        "MCP server recall not found",
        "MCP server 'RECALL' does not exist",
        "MCP server recall is not registered",
        "MCP server recall is not configured",
        "No MCP server named 'recall' found.",
        "No MCP server found with name: recall",
        "No MCP server configured",
        "warning: configuration directory not found\nMCP server 'recall' not found",
    ] {
        assert!(looks_like_not_found(message), "{message}");
    }
    for message in [
        "connection refused",
        "Error: config directory not found",
        "Error: /Users/x/.recall/config.toml not found",
        "codex: command not found",
        "Error: subcommand 'mcp' not found",
        "recall: command not found",
        "recall directory not found",
        "recall file not found",
        "recall path not found",
        "recall: no such file or directory",
        "unknown command: recall not found",
        "unrecognized recall: not configured",
        "No MCP server: unrecognized subcommand",
        "MCP server recall-tools not found",
        "MCP server prerecall not found",
        "MCP server recall2 not found",
        "MCP server recall_backup not found",
        "Error: /tmp/recall not found",
        r"Error: C:\recall not found",
        "Error: recall.json not found",
        "recall\nconfiguration not found",
    ] {
        assert!(!looks_like_not_found(message), "{message}");
    }
}

#[test]
fn uninstall_propagates_unrelated_host_errors() {
    let args = remove_args(Host::Codex).unwrap();
    for message in [
        "Error: config directory not found",
        "Error: /Users/x/.recall/config.toml not found",
        "codex: command not found",
        "Error: subcommand 'mcp' not found",
    ] {
        let error =
            run_host_command(Host::Codex, &args, false, &HostAction::Uninstall, &mut |_, _| {
                Ok(HostOutput { success: false, stdout: String::new(), stderr: message.into() })
            })
            .unwrap_err();
        assert!(error.to_string().contains(message));
    }
    run_host_command(Host::Codex, &args, false, &HostAction::Uninstall, &mut |_, _| {
        Ok(HostOutput {
            success: false,
            stdout: String::new(),
            stderr: "MCP server 'recall' not found".into(),
        })
    })
    .unwrap();
}

#[test]
fn remove_args_match_host_clis() {
    assert_eq!(remove_args(Host::Claude).unwrap(), ["mcp", "remove", "recall", "-s", "user"]);
    assert_eq!(remove_args(Host::Codex).unwrap(), ["mcp", "remove", "recall"]);
    assert_eq!(remove_args(Host::Antigravity).unwrap(), ["mcp", "remove", "recall"]);
    assert_eq!(remove_args(Host::Grok).unwrap(), ["mcp", "remove", "--scope", "user", "recall"]);
    assert!(add_args(Host::Copilot, "recall").is_none());
    assert!(add_args(Host::Devin, "recall").is_none());
    assert!(remove_args(Host::Copilot).is_none());
    assert!(remove_args(Host::Devin).is_none());
    assert!(remove_args(Host::Cursor).is_none());
    assert!(remove_args(Host::OpenCode).is_none());
    assert!(remove_args(Host::GeminiCli).is_none());
}

#[test]
fn resolve_bin_defaults_to_path_name() {
    assert_eq!(resolve_bin(None).unwrap(), "recall");
    assert_eq!(resolve_bin(Some(PathBuf::from("recall"))).unwrap(), "recall");
}

#[test]
fn resolve_hosts_accepts_aliases_and_dedups() {
    assert_eq!(
        resolve_hosts(&["claude-code".into(), "CLAUDE".into(), "codex".into()]).unwrap(),
        vec![Host::Claude, Host::Codex]
    );
    assert_eq!(
        resolve_hosts(&["cursor".into(), "cursor-agent".into()]).unwrap(),
        vec![Host::Cursor]
    );
    assert_eq!(
        resolve_hosts(&["agy".into(), "antigravity".into(), "antigravity-cli".into()]).unwrap(),
        vec![Host::Antigravity]
    );
    assert_eq!(resolve_hosts(&["grok".into(), "GROK".into()]).unwrap(), vec![Host::Grok]);
}

#[test]
fn resolve_hosts_defaults_to_all() {
    assert_eq!(resolve_hosts(&[]).unwrap(), Host::ALL.to_vec());
    assert_eq!(resolve_hosts(&["*".into()]).unwrap(), Host::ALL.to_vec());
}

#[test]
fn resolve_hosts_rejects_unknown() {
    let error = resolve_hosts(&["unknown-host".into()]).unwrap_err().to_string();
    assert!(error.contains("unknown MCP host 'unknown-host'"));
}

#[test]
fn opencode_config_uses_local_schema_and_guards_remote() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("opencode.json");
    write_cursor_config_file(
        &path,
        &serde_json::json!({
            "mcp": {
                "other": { "type": "local", "command": ["other"] },
                SERVER_NAME: { "environment": { "RECALL_DB": "/tmp/db" } }
            }
        }),
    )
    .unwrap();

    write_mcp_config(Host::OpenCode, &path, "/usr/local/bin/recall").unwrap();
    let parsed = read_cursor_config(&path).unwrap();
    assert_eq!(parsed["mcp"][SERVER_NAME]["type"], "local");
    assert_eq!(
        parsed["mcp"][SERVER_NAME]["command"],
        serde_json::json!(["/usr/local/bin/recall", SERVER_ARG])
    );
    assert_eq!(parsed["mcp"][SERVER_NAME]["enabled"], true);
    assert_eq!(parsed["mcp"][SERVER_NAME]["environment"]["RECALL_DB"], "/tmp/db");
    assert_eq!(parsed["mcp"]["other"]["command"], serde_json::json!(["other"]));

    remove_mcp_config(Host::OpenCode, &path).unwrap();
    assert!(read_cursor_config(&path).unwrap()["mcp"].get(SERVER_NAME).is_none());

    write_cursor_config_file(
        &path,
        &serde_json::json!({ "mcp": { "servers": { SERVER_NAME: { "type": "local", "command": ["old"] } } } }),
    )
    .unwrap();
    write_mcp_config(Host::OpenCode, &path, "/usr/local/bin/recall").unwrap();
    assert_eq!(read_cursor_config(&path).unwrap()["mcp"]["servers"][SERVER_NAME]["enabled"], true);
    remove_mcp_config(Host::OpenCode, &path).unwrap();
    assert!(read_cursor_config(&path).unwrap()["mcp"]["servers"].get(SERVER_NAME).is_none());

    write_cursor_config_file(
        &path,
        &serde_json::json!({ "mcp": { SERVER_NAME: { "type": "remote", "url": "https://example.com/mcp" } } }),
    )
    .unwrap();
    assert!(write_mcp_config(Host::OpenCode, &path, "/usr/local/bin/recall").is_err());
    assert!(remove_mcp_config(Host::OpenCode, &path).is_err());

    let jsonc_dir = tempfile::tempdir().unwrap();
    let jsonc_path = jsonc_dir.path().join("opencode.json");
    fs::write(jsonc_dir.path().join("opencode.jsonc"), "{}\n").unwrap();
    assert!(write_mcp_config(Host::OpenCode, &jsonc_path, "/usr/local/bin/recall").is_err());
    assert!(remove_mcp_config(Host::OpenCode, &jsonc_path).is_err());
}

#[test]
fn expanded_hosts_resolve_aliases_and_env_config_paths() {
    let inputs = [
        "github-copilot",
        "devin",
        "opencode",
        "gemini",
        "gemini-cli",
        "kimi-code",
        "qwen-code",
        "kiro-cli",
        "factory-droid",
        "qoder-cli",
        "pi",
        "rx-agent",
    ]
    .map(String::from);
    assert_eq!(
        resolve_hosts(&inputs).unwrap(),
        [
            Host::Copilot,
            Host::Devin,
            Host::OpenCode,
            Host::GeminiCli,
            Host::Kimi,
            Host::Qwen,
            Host::Kiro,
            Host::Droid,
            Host::Qoder,
            Host::Pi,
            Host::Rx,
        ]
    );

    let tmp = tempfile::tempdir().unwrap();
    let home_buf = tmp.path().join("home");
    let home = home_buf.as_path();
    let cop = tmp.path().join("cop");
    let cop_str = cop.to_string_lossy().into_owned();
    let xdg = tmp.path().join("xdg");
    let xdg_str = xdg.to_string_lossy().into_owned();
    let cases = [
        (Host::Copilot, None, home.join(".copilot/mcp-config.json")),
        (Host::Copilot, Some(("COPILOT_HOME", "")), home.join(".copilot/mcp-config.json")),
        (Host::Copilot, Some(("COPILOT_HOME", cop_str.as_str())), cop.join("mcp-config.json")),
        (Host::Devin, None, home.join(".config/devin/mcp_config.json")),
        (
            Host::Devin,
            Some(("XDG_CONFIG_HOME", xdg_str.as_str())),
            xdg.join("devin/mcp_config.json"),
        ),
        (
            Host::OpenCode,
            Some(("XDG_CONFIG_HOME", xdg_str.as_str())),
            xdg.join("opencode/opencode.json"),
        ),
        (
            Host::GeminiCli,
            Some(("GEMINI_CLI_HOME", "~/gem")),
            home.join("gem/.gemini/settings.json"),
        ),
        (Host::Qwen, Some(("QWEN_HOME", "~/q")), home.join("q/settings.json")),
        (Host::Kimi, None, home.join(".kimi-code/mcp.json")),
        (Host::Kimi, Some(("KIMI_CODE_HOME", "~/kc")), home.join("kc/mcp.json")),
        (Host::Kiro, None, home.join(".kiro/settings/mcp.json")),
        (Host::Droid, None, home.join(".factory/mcp.json")),
        (Host::Qoder, None, home.join(".qoder/settings.json")),
        (Host::Pi, None, home.join(".pi/agent/mcp.json")),
        (Host::Rx, None, home.join(".rx/mcp.json")),
    ];
    for (host, override_env, expected_path) in cases {
        let actual = host_config_path_with(host, home, |key| {
            override_env.and_then(|(k, v)| (k == key).then(|| v.to_string()))
        })
        .unwrap();
        assert_eq!(actual, expected_path);
    }

    for (host, env_key, bad_val) in [
        (Host::Devin, "XDG_CONFIG_HOME", ""),
        (Host::Devin, "XDG_CONFIG_HOME", "   "),
        (Host::Devin, "XDG_CONFIG_HOME", "~/x"),
        (Host::Devin, "XDG_CONFIG_HOME", "rel"),
        (Host::Copilot, "COPILOT_HOME", "   "),
        (Host::Copilot, "COPILOT_HOME", "~/c"),
        (Host::Copilot, "COPILOT_HOME", "rel"),
        (Host::Kimi, "KIMI_CODE_HOME", "rel"),
    ] {
        let err =
            host_config_path_with(host, home, |key| (key == env_key).then(|| bad_val.to_string()))
                .unwrap_err()
                .to_string();
        assert!(err.contains(&format!("{env_key} must be an absolute path")), "{err}");
    }

    let win_appdata = tmp.path().join("appdata");
    assert_eq!(
        super::paths::host_config_path_for_os(Host::Devin, true, home, |key| {
            (key == "APPDATA").then(|| win_appdata.to_string_lossy().into_owned())
        })
        .unwrap(),
        win_appdata.join("devin/mcp_config.json")
    );
    assert_eq!(
        super::paths::host_config_path_for_os(Host::Devin, true, home, |_| None).unwrap(),
        home.join("AppData/Roaming/devin/mcp_config.json")
    );
    for bad_appdata in ["", "relative/appdata"] {
        let appdata_err = super::paths::host_config_path_for_os(Host::Devin, true, home, |key| {
            (key == "APPDATA").then(|| bad_appdata.to_string())
        })
        .unwrap_err()
        .to_string();
        assert!(appdata_err.contains("APPDATA must be an absolute path"), "{appdata_err}");
    }

    let copilot_path = tmp.path().join("mcp-config.json");
    write_mcp_config(Host::Copilot, &copilot_path, "/usr/local/bin/recall").unwrap();
    let copilot_cfg = read_cursor_config(&copilot_path).unwrap();
    assert_eq!(copilot_cfg["mcpServers"][SERVER_NAME]["type"], "local");
    assert_eq!(copilot_cfg["mcpServers"][SERVER_NAME]["tools"], serde_json::json!(["*"]));
    assert_eq!(copilot_cfg["mcpServers"][SERVER_NAME]["command"], "/usr/local/bin/recall");
    assert_eq!(copilot_cfg["mcpServers"][SERVER_NAME]["args"], serde_json::json!([SERVER_ARG]));
    write_cursor_config_file(
        &copilot_path,
        &serde_json::json!({
            "mcpServers": { SERVER_NAME: { "type": "local", "tools": ["search"], "command": "old" } }
        }),
    )
    .unwrap();
    write_mcp_config(Host::Copilot, &copilot_path, "/usr/local/bin/recall").unwrap();
    assert_eq!(
        read_cursor_config(&copilot_path).unwrap()["mcpServers"][SERVER_NAME]["tools"],
        serde_json::json!(["search"])
    );
    remove_mcp_config(Host::Copilot, &copilot_path).unwrap();
    assert!(read_cursor_config(&copilot_path).unwrap()["mcpServers"].get(SERVER_NAME).is_none());

    let devin_path = tmp.path().join("mcp_config.json");
    write_mcp_config(Host::Devin, &devin_path, "/usr/local/bin/recall").unwrap();
    let devin_cfg = read_cursor_config(&devin_path).unwrap();
    assert_eq!(devin_cfg["mcpServers"][SERVER_NAME]["transport"], "stdio");
    assert_eq!(devin_cfg["mcpServers"][SERVER_NAME]["command"], "/usr/local/bin/recall");
    assert_eq!(devin_cfg["mcpServers"][SERVER_NAME]["args"], serde_json::json!([SERVER_ARG]));
    remove_mcp_config(Host::Devin, &devin_path).unwrap();
    assert!(read_cursor_config(&devin_path).unwrap()["mcpServers"].get(SERVER_NAME).is_none());

    write_cursor_config_file(
        &copilot_path,
        &serde_json::json!({ "mcpServers": { SERVER_NAME: { "type": "http", "url": "https://example.invalid/mcp" } } }),
    )
    .unwrap();
    write_cursor_config_file(
        &devin_path,
        &serde_json::json!({ "mcpServers": { SERVER_NAME: { "transport": "http", "url": "https://example.invalid/mcp" } } }),
    )
    .unwrap();
    assert!(write_mcp_config(Host::Copilot, &copilot_path, "/usr/local/bin/recall").is_err());
    assert!(remove_mcp_config(Host::Copilot, &copilot_path).is_err());
    assert!(write_mcp_config(Host::Devin, &devin_path, "/usr/local/bin/recall").is_err());
    assert!(remove_mcp_config(Host::Devin, &devin_path).is_err());

    assert!(
        super::paths::guard_opencode_jsonc_with(
            Host::OpenCode,
            Path::new("/xdg/opencode/opencode.json"),
            "uninstall",
            |key| (key == "OPENCODE_CONFIG").then(|| "/custom/oc.json".to_string()),
        )
        .is_err()
    );
    assert!(
        super::paths::guard_opencode_jsonc_with(
            Host::OpenCode,
            Path::new("/xdg/opencode/opencode.json"),
            "install",
            |key| (key == "OPENCODE_CONFIG_DIR").then(|| "/custom/dir".to_string()),
        )
        .is_err()
    );
}
