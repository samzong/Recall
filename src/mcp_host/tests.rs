use super::{
    Host, HostAction, HostOutput, SERVER_ARG, SERVER_NAME, add_args, guard_cli_host_non_stdio_in,
    host_config_path_with, looks_like_not_found, read_cursor_config, remove_args,
    remove_mcp_config, resolve_bin, resolve_hosts, run_host_command, write_cursor_config_file,
    write_mcp_config,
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
    assert_eq!(
        add_args(Host::Copilot, "recall").unwrap(),
        ["mcp", "add", "recall", "--", "recall", "mcp"]
    );
    assert_eq!(
        add_args(Host::Devin, "recall").unwrap(),
        ["mcp", "add", "--scope", "user", "recall", "--", "recall", "mcp"]
    );
    assert_eq!(remove_args(Host::Copilot).unwrap(), ["mcp", "remove", "recall"]);
    assert_eq!(remove_args(Host::Devin).unwrap(), ["mcp", "remove", "--scope", "user", "recall"]);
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

    let home = Path::new("/home/tester");
    let cases = [
        (
            Host::OpenCode,
            Some(("XDG_CONFIG_HOME", "/xdg")),
            PathBuf::from("/xdg/opencode/opencode.json"),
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

    let tmp = tempfile::tempdir().unwrap();
    let copilot_home = tmp.path().join("copilot-home");
    let xdg_home = tmp.path().join("xdg");
    fs::create_dir_all(&copilot_home).unwrap();
    fs::create_dir_all(xdg_home.join("devin")).unwrap();
    let env_lookup = |key: &str| match key {
        "COPILOT_HOME" => Some(copilot_home.to_string_lossy().into_owned()),
        "XDG_CONFIG_HOME" => Some(xdg_home.to_string_lossy().into_owned()),
        _ => None,
    };
    assert!(
        guard_cli_host_non_stdio_in(Host::Copilot, "uninstall", tmp.path(), env_lookup).is_ok()
    );
    assert!(guard_cli_host_non_stdio_in(Host::Devin, "uninstall", tmp.path(), env_lookup).is_ok());

    fs::write(
        copilot_home.join("mcp-config.json"),
        r#"{"mcpServers":{"recall":{"type":"local","command":"recall","args":["mcp"]}}}"#,
    )
    .unwrap();
    fs::write(
        xdg_home.join("devin/mcp_config.json"),
        r#"{"mcpServers":{"recall":{"transport":"stdio","command":"recall","args":["mcp"]}}}"#,
    )
    .unwrap();
    assert!(guard_cli_host_non_stdio_in(Host::Copilot, "install", tmp.path(), env_lookup).is_ok());
    assert!(guard_cli_host_non_stdio_in(Host::Devin, "install", tmp.path(), env_lookup).is_ok());

    fs::write(
        copilot_home.join("mcp-config.json"),
        r#"{"mcpServers":{"recall":{"type":"http","url":"https://example.invalid/mcp"}}}"#,
    )
    .unwrap();
    fs::write(
        xdg_home.join("devin/mcp_config.json"),
        r#"{"mcpServers":{"recall":{"transport":"http","url":"https://example.invalid/mcp"}}}"#,
    )
    .unwrap();
    assert!(
        guard_cli_host_non_stdio_in(Host::Copilot, "uninstall", tmp.path(), env_lookup).is_err()
    );
    assert!(guard_cli_host_non_stdio_in(Host::Devin, "install", tmp.path(), env_lookup).is_err());
    assert!(guard_cli_host_non_stdio_in(Host::Devin, "uninstall", tmp.path(), env_lookup).is_err());

    let win_home = tempfile::tempdir().unwrap();
    let appdata = win_home.path().join("custom-appdata");
    fs::create_dir_all(appdata.join("devin")).unwrap();
    fs::write(
        appdata.join("devin/mcp_config.json"),
        r#"{"mcpServers":{"recall":{"transport":"http","url":"https://example.invalid/mcp"}}}"#,
    )
    .unwrap();
    let win_env = |key: &str| (key == "APPDATA").then(|| appdata.to_string_lossy().into_owned());
    assert!(
        super::paths::guard_cli_host_non_stdio_with(
            Host::Devin,
            "install",
            true,
            win_home.path(),
            win_env,
        )
        .is_err()
    );
    assert!(
        super::paths::guard_cli_host_non_stdio_with(
            Host::Devin,
            "uninstall",
            true,
            win_home.path(),
            win_env,
        )
        .is_err()
    );

    let roaming_home = tempfile::tempdir().unwrap();
    fs::create_dir_all(roaming_home.path().join("AppData/Roaming/devin")).unwrap();
    fs::write(
        roaming_home.path().join("AppData/Roaming/devin/mcp_config.json"),
        r#"{"mcpServers":{"recall":{"transport":"http","url":"https://example.invalid/mcp"}}}"#,
    )
    .unwrap();
    assert!(
        super::paths::guard_cli_host_non_stdio_with(
            Host::Devin,
            "uninstall",
            true,
            roaming_home.path(),
            |_| None,
        )
        .is_err()
    );
    let empty_home = tempfile::tempdir().unwrap();
    let appdata_err = super::paths::guard_cli_host_non_stdio_with(
        Host::Devin,
        "install",
        true,
        empty_home.path(),
        |key| (key == "APPDATA").then(|| "relative/appdata".to_string()),
    )
    .unwrap_err()
    .to_string();
    assert!(appdata_err.contains("APPDATA must be an absolute path"));
    let tilde_devin_err = super::paths::guard_cli_host_non_stdio_with(
        Host::Devin,
        "install",
        false,
        empty_home.path(),
        |key| (key == "XDG_CONFIG_HOME").then(|| "~/xdg-alt".to_string()),
    )
    .unwrap_err()
    .to_string();
    assert!(tilde_devin_err.contains("XDG_CONFIG_HOME must be an absolute path"));
    let tilde_copilot_err = super::paths::guard_cli_host_non_stdio_with(
        Host::Copilot,
        "uninstall",
        false,
        empty_home.path(),
        |key| (key == "COPILOT_HOME").then(|| "~/copilot-alt".to_string()),
    )
    .unwrap_err()
    .to_string();
    assert!(tilde_copilot_err.contains("COPILOT_HOME must be an absolute path"));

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
