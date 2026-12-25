use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};
use serde_json::{Map, Value};

use crate::utils::binary_on_path;

const SERVER_NAME: &str = "recall";
const DEFAULT_BIN: &str = "recall";
const SERVER_ARG: &str = "mcp";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Host {
    Claude,
    Codex,
    Cursor,
    Antigravity,
    Grok,
    Copilot,
    Devin,
    OpenCode,
    GeminiCli,
    Kimi,
    Qwen,
    Kiro,
    Droid,
    Qoder,
    Pi,
    Rx,
}

#[derive(Clone, Copy)]
struct ConfigSpec {
    env_var: Option<&'static str>,
    default_dir: &'static str,
    file: &'static str,
}

impl Host {
    const ALL: [Self; 16] = [
        Self::Claude,
        Self::Codex,
        Self::Cursor,
        Self::Antigravity,
        Self::Grok,
        Self::Copilot,
        Self::Devin,
        Self::OpenCode,
        Self::GeminiCli,
        Self::Kimi,
        Self::Qwen,
        Self::Kiro,
        Self::Droid,
        Self::Qoder,
        Self::Pi,
        Self::Rx,
    ];

    fn id(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::Cursor => "cursor-agent",
            Self::Antigravity => "agy",
            Self::Grok => "grok",
            Self::Copilot => "copilot",
            Self::Devin => "devin",
            Self::OpenCode => "opencode",
            Self::GeminiCli => "gemini-cli",
            Self::Kimi => "kimi",
            Self::Qwen => "qwen",
            Self::Kiro => "kiro",
            Self::Droid => "droid",
            Self::Qoder => "qoder",
            Self::Pi => "pi",
            Self::Rx => "rx",
        }
    }

    fn find_program(self) -> Option<&'static str> {
        let candidates: &[&str] = match self {
            Self::GeminiCli => &["gemini"],
            Self::Kiro => &["kiro-cli", "kiro"],
            Self::Qoder => &["qoder", "qodercli"],
            Self::Rx => &["rx", "rxa"],
            _ => return binary_on_path(self.id()).then(|| self.id()),
        };
        candidates.iter().copied().find(|bin| binary_on_path(bin))
    }

    fn primary_binary(self) -> &'static str {
        match self {
            Self::GeminiCli => "gemini",
            Self::Kiro => "kiro-cli",
            Self::Qoder => "qoder",
            Self::Rx => "rx",
            _ => self.id(),
        }
    }

    fn config_spec(self) -> Option<ConfigSpec> {
        let cfg = |env_var, default_dir, file| Some(ConfigSpec { env_var, default_dir, file });
        match self {
            Self::Cursor => cfg(None, ".cursor", "mcp.json"),
            Self::OpenCode => cfg(Some("XDG_CONFIG_HOME"), ".config", "opencode/opencode.json"),
            Self::GeminiCli => cfg(Some("GEMINI_CLI_HOME"), "", ".gemini/settings.json"),
            Self::Kimi => cfg(Some("KIMI_CODE_HOME"), ".kimi-code", "mcp.json"),
            Self::Qwen => cfg(Some("QWEN_HOME"), ".qwen", "settings.json"),
            Self::Kiro => cfg(None, ".kiro/settings", "mcp.json"),
            Self::Droid => cfg(None, ".factory", "mcp.json"),
            Self::Qoder => cfg(Some("QODER_CONFIG_DIR"), ".qoder", "settings.json"),
            Self::Pi => cfg(Some("PI_CODING_AGENT_DIR"), ".pi/agent", "mcp.json"),
            Self::Rx => cfg(Some("RX_HOME"), ".rx", "mcp.json"),
            _ => None,
        }
    }

    fn server_key(self) -> &'static str {
        if self == Self::OpenCode { "mcp" } else { "mcpServers" }
    }

    fn parse(raw: &str) -> Result<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "claude" | "claude-code" => Ok(Self::Claude),
            "codex" => Ok(Self::Codex),
            "cursor" | "cursor-agent" => Ok(Self::Cursor),
            "agy" | "antigravity" | "antigravity-cli" => Ok(Self::Antigravity),
            "grok" => Ok(Self::Grok),
            "copilot" | "copilot-cli" | "github-copilot" => Ok(Self::Copilot),
            "devin" => Ok(Self::Devin),
            "opencode" => Ok(Self::OpenCode),
            "gemini" | "gemini-cli" => Ok(Self::GeminiCli),
            "kimi" | "kimi-code" | "kimi-cli" => Ok(Self::Kimi),
            "qwen" | "qwen-code" => Ok(Self::Qwen),
            "kiro" | "kiro-cli" => Ok(Self::Kiro),
            "droid" | "factory-droid" => Ok(Self::Droid),
            "qoder" | "qoder-cli" => Ok(Self::Qoder),
            "pi" => Ok(Self::Pi),
            "rx" | "rx-agent" | "rxa" => Ok(Self::Rx),
            other => bail!("unknown MCP host '{other}'; supported hosts: {}", supported_host_ids()),
        }
    }
}

fn supported_host_ids() -> String {
    Host::ALL.iter().map(|host| host.id()).collect::<Vec<_>>().join(", ")
}

enum HostAction {
    Install { bin: String },
    Uninstall,
}

pub(crate) fn install(agents: &[String], dry_run: bool, bin: Option<PathBuf>) -> Result<()> {
    let hosts = resolve_hosts(agents)?;
    let bin = resolve_bin(bin)?;
    run_hosts(&hosts, agents, dry_run, &HostAction::Install { bin })
}

pub(crate) fn uninstall(agents: &[String], dry_run: bool) -> Result<()> {
    run_hosts(&resolve_hosts(agents)?, agents, dry_run, &HostAction::Uninstall)
}

fn resolve_hosts(agents: &[String]) -> Result<Vec<Host>> {
    if agents.is_empty() || agents.iter().any(|agent| agent.trim() == "*") {
        return Ok(Host::ALL.to_vec());
    }

    let mut hosts = Vec::new();
    for agent in agents {
        let host = Host::parse(agent)?;
        if !hosts.contains(&host) {
            hosts.push(host);
        }
    }
    Ok(hosts)
}

fn resolve_bin(bin: Option<PathBuf>) -> Result<String> {
    let Some(path) = bin else {
        return Ok(DEFAULT_BIN.to_string());
    };
    if path.as_os_str().is_empty() {
        bail!("--bin must not be empty");
    }
    if path.is_absolute() {
        ensure_bin_file(&path)?;
        return Ok(path.to_string_lossy().into_owned());
    }
    if path.components().count() == 1 {
        return Ok(path.to_string_lossy().into_owned());
    }

    let absolute = std::env::current_dir()
        .context("failed to resolve current directory for --bin")?
        .join(path);
    ensure_bin_file(&absolute)?;
    Ok(absolute.to_string_lossy().into_owned())
}

fn ensure_bin_file(path: &Path) -> Result<()> {
    if path.is_file() {
        return Ok(());
    }
    bail!("--bin {} is not a file", path.display());
}

fn add_args(host: Host, bin: &str) -> Option<Vec<String>> {
    let args: &[&str] = match host {
        Host::Claude | Host::Grok | Host::Devin => {
            &["mcp", "add", "--scope", "user", SERVER_NAME, "--", bin, SERVER_ARG]
        }
        Host::Codex | Host::Antigravity | Host::Copilot => {
            &["mcp", "add", SERVER_NAME, "--", bin, SERVER_ARG]
        }
        _ => return None,
    };
    Some(args.iter().map(|arg| (*arg).to_owned()).collect())
}

fn remove_args(host: Host) -> Option<Vec<String>> {
    let args: &[&str] = match host {
        Host::Claude => &["mcp", "remove", SERVER_NAME, "-s", "user"],
        Host::Codex | Host::Antigravity | Host::Copilot => &["mcp", "remove", SERVER_NAME],
        Host::Grok | Host::Devin => &["mcp", "remove", "--scope", "user", SERVER_NAME],
        _ => return None,
    };
    Some(args.iter().map(|arg| (*arg).to_owned()).collect())
}

fn run_hosts(hosts: &[Host], agents: &[String], dry_run: bool, action: &HostAction) -> Result<()> {
    let discover = agents.is_empty() || agents.iter().any(|agent| agent.trim() == "*");
    let mut changed = 0usize;
    let mut errors = Vec::new();

    for &host in hosts {
        let program = host.find_program();
        if program.is_none() && (discover || host.config_spec().is_none()) {
            eprintln!("skipped {}: `{}` is not on PATH", host.id(), host.primary_binary());
            continue;
        }
        match apply_host(host, dry_run, action) {
            Ok(()) => changed += 1,
            Err(error) => errors.push(error),
        }
    }

    if changed == 0 && errors.is_empty() {
        bail!("no supported MCP hosts found on PATH ({})", supported_host_ids());
    }
    if !errors.is_empty() {
        let detail = errors.iter().map(ToString::to_string).collect::<Vec<_>>().join("; ");
        if changed == 0 {
            bail!("failed to update Recall MCP: {detail}");
        }
        bail!("updated some hosts, but failed: {detail}");
    }
    Ok(())
}

fn apply_host(host: Host, dry_run: bool, action: &HostAction) -> Result<()> {
    match action {
        HostAction::Install { bin } => {
            if let Some(args) = add_args(host, bin) {
                run_host_command(host, &args, dry_run, action, &mut run_host)
            } else {
                let path = host_config_path(host)?;
                if dry_run {
                    println!("write {} ({})", path.display(), SERVER_NAME);
                    return Ok(());
                }
                write_mcp_config(host, &path, bin)?;
                println!("installed {}", host.id());
                Ok(())
            }
        }
        HostAction::Uninstall => {
            if let Some(args) = remove_args(host) {
                run_host_command(host, &args, dry_run, action, &mut run_host)
            } else {
                let path = host_config_path(host)?;
                if dry_run {
                    println!("remove {} ({})", path.display(), SERVER_NAME);
                    return Ok(());
                }
                remove_mcp_config(host, &path)?;
                println!("uninstalled {}", host.id());
                Ok(())
            }
        }
    }
}

fn host_config_path(host: Host) -> Result<PathBuf> {
    let home = crate::dirs::home_dir().context("cannot determine home directory")?;
    host_config_path_with(host, &home, |key| std::env::var(key).ok())
}

fn host_config_path_with(
    host: Host,
    home: &Path,
    env: impl Fn(&str) -> Option<String>,
) -> Result<PathBuf> {
    let Some(spec) = host.config_spec() else {
        bail!("{} does not use an MCP configuration file", host.id());
    };
    let root =
        spec.env_var.and_then(|key| env_dir(env(key).as_deref(), home)).unwrap_or_else(|| {
            if spec.default_dir.is_empty() {
                home.to_path_buf()
            } else {
                home.join(spec.default_dir)
            }
        });
    Ok(root.join(spec.file))
}

fn env_dir(value: Option<&str>, home: &Path) -> Option<PathBuf> {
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

fn update_cursor_config(path: &Path, mutate: impl FnOnce(&mut Value) -> Result<()>) -> Result<()> {
    let mut config = read_cursor_config(path)?;
    mutate(&mut config)?;
    write_cursor_config_file(path, &config)
}

fn uses_non_stdio_transport(host: Host, entry: &Map<String, Value>) -> bool {
    let expected = if host == Host::OpenCode { "local" } else { "stdio" };
    ["url", "httpUrl", "serverUrl", "qoder_url"].iter().any(|key| entry.contains_key(*key))
        || entry.get("type").is_some_and(|transport| transport != expected)
}

fn write_mcp_config(host: Host, path: &Path, bin: &str) -> Result<()> {
    let key = host.server_key();
    update_cursor_config(path, |config| {
        let servers = config
            .as_object_mut()
            .and_then(|root| {
                root.entry(key).or_insert_with(|| Value::Object(Map::new())).as_object_mut()
            })
            .with_context(|| format!("invalid {}: {key} must be an object", path.display()))?;
        let (target_key, servers) = if host == Host::OpenCode && servers.contains_key("servers") {
            let nested =
                servers.get_mut("servers").and_then(Value::as_object_mut).with_context(|| {
                    format!("invalid {}: mcp.servers must be an object", path.display())
                })?;
            ("mcp.servers", nested)
        } else {
            (key, servers)
        };
        let entry = servers
            .entry(SERVER_NAME)
            .or_insert_with(|| Value::Object(Map::new()))
            .as_object_mut()
            .with_context(|| {
                format!("invalid {}: {target_key}.{SERVER_NAME} must be an object", path.display())
            })?;
        if uses_non_stdio_transport(host, entry) {
            bail!(
                "cannot install {}: {} {target_key}.{SERVER_NAME} uses a non-stdio transport",
                host.id(),
                path.display()
            );
        }
        if host == Host::OpenCode {
            entry.insert("type".to_string(), Value::String("local".to_string()));
            entry.insert("command".to_string(), serde_json::json!([bin, SERVER_ARG]));
            entry.insert("enabled".to_string(), Value::Bool(true));
        } else {
            entry.insert("type".to_string(), Value::String("stdio".to_string()));
            entry.insert("command".to_string(), Value::String(bin.to_string()));
            entry.insert("args".to_string(), serde_json::json!([SERVER_ARG]));
        }
        Ok(())
    })
}

fn remove_server_entry(
    host: Host,
    path: &Path,
    target_key: &str,
    servers: &mut Map<String, Value>,
) -> Result<()> {
    if servers
        .get(SERVER_NAME)
        .and_then(Value::as_object)
        .is_some_and(|entry| uses_non_stdio_transport(host, entry))
    {
        bail!(
            "cannot uninstall {}: {} {target_key}.{SERVER_NAME} uses a non-stdio transport",
            host.id(),
            path.display()
        );
    }
    servers.remove(SERVER_NAME);
    Ok(())
}

fn remove_mcp_config(host: Host, path: &Path) -> Result<()> {
    if !path.is_file() {
        return Ok(());
    }
    let key = host.server_key();
    update_cursor_config(path, |config| {
        if let Some(servers) = config.get_mut(key).and_then(Value::as_object_mut) {
            remove_server_entry(host, path, key, servers)?;
            if host == Host::OpenCode
                && let Some(nested) = servers.get_mut("servers")
            {
                let nested = nested.as_object_mut().with_context(|| {
                    format!("invalid {}: mcp.servers must be an object", path.display())
                })?;
                remove_server_entry(host, path, "mcp.servers", nested)?;
            }
        }
        Ok(())
    })
}

fn read_cursor_config(path: &Path) -> Result<Value> {
    match fs::read_to_string(path) {
        Ok(raw) if raw.trim().is_empty() => Ok(serde_json::json!({})),
        Ok(raw) => serde_json::from_str(&raw)
            .with_context(|| format!("failed to parse {}", path.display())),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(serde_json::json!({})),
        Err(error) => Err(error).with_context(|| format!("failed to read {}", path.display())),
    }
}

fn write_cursor_config_file(path: &Path, config: &Value) -> Result<()> {
    let resolved_path = match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            let target = fs::canonicalize(path)
                .with_context(|| format!("failed to resolve symbolic link {}", path.display()))?;
            if !target.is_file() {
                bail!("symbolic link {} does not resolve to a file", path.display());
            }
            Some(target)
        }
        Ok(_) => None,
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => {
            return Err(error).with_context(|| format!("failed to inspect {}", path.display()));
        }
    };
    let path = resolved_path.as_deref().unwrap_or(path);
    let parent = path
        .parent()
        .ok_or_else(|| anyhow::anyhow!("MCP config path has no parent: {}", path.display()))?;
    fs::create_dir_all(parent).with_context(|| format!("failed to create {}", parent.display()))?;

    let body = format!("{}\n", serde_json::to_string_pretty(config)?);
    let mut temp = tempfile::NamedTempFile::new_in(parent)
        .with_context(|| format!("failed to create temporary file in {}", parent.display()))?;
    temp.write_all(body.as_bytes())
        .with_context(|| format!("failed to write temporary config in {}", parent.display()))?;
    temp.as_file()
        .sync_all()
        .with_context(|| format!("failed to sync temporary config in {}", parent.display()))?;
    temp.persist(path)
        .map_err(|error| error.error)
        .with_context(|| format!("failed to replace {}", path.display()))?;
    Ok(())
}

fn run_host_command(
    host: Host,
    args: &[String],
    dry_run: bool,
    action: &HostAction,
    run: &mut impl FnMut(&str, &[String]) -> Result<HostOutput>,
) -> Result<()> {
    if dry_run {
        println!("{}", display_command(host.id(), args));
        return Ok(());
    }
    let removing = matches!(action, HostAction::Uninstall);
    let output = run(host.id(), args)?;
    if output.success
        || (removing && looks_like_not_found(&format!("{}\n{}", output.stdout, output.stderr)))
    {
        println!("{} {}", if removing { "uninstalled" } else { "installed" }, host.id());
        return Ok(());
    }
    bail!("{}: {}", display_command(host.id(), args), output.summary())
}

struct HostOutput {
    success: bool,
    stdout: String,
    stderr: String,
}

impl HostOutput {
    fn summary(&self) -> String {
        let stderr = self.stderr.trim();
        if !stderr.is_empty() {
            return stderr.to_string();
        }
        let stdout = self.stdout.trim();
        if stdout.is_empty() { "host command failed".to_string() } else { stdout.to_string() }
    }
}

fn run_host(program: &str, args: &[String]) -> Result<HostOutput> {
    let output = Command::new(program)
        .args(args)
        .output()
        .with_context(|| format!("failed to run {program}"))?;
    let result = HostOutput {
        success: output.status.success(),
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
    };
    if !result.stdout.is_empty() {
        print!("{}", result.stdout);
        if !result.stdout.ends_with('\n') {
            println!();
        }
    }
    if !result.stderr.is_empty() {
        eprint!("{}", result.stderr);
        if !result.stderr.ends_with('\n') {
            eprintln!();
        }
    }
    Ok(result)
}

fn looks_like_not_found(text: &str) -> bool {
    text.lines().any(|line| {
        let lower = line.to_ascii_lowercase();
        if [
            "command not found",
            "directory not found",
            "file not found",
            "path not found",
            "no such file",
            "unknown command",
            "unrecognized",
            "subcommand",
        ]
        .iter()
        .any(|error| lower.contains(error))
        {
            return false;
        }
        lower.contains("no mcp server")
            || (lower
                .split(|ch: char| {
                    !ch.is_ascii_alphanumeric() && !matches!(ch, '_' | '-' | '/' | '\\' | '.')
                })
                .any(|token| token == SERVER_NAME)
                && ["not found", "does not exist", "not registered", "not configured"]
                    .iter()
                    .any(|error| lower.contains(error)))
    })
}

fn display_command(program: &str, args: &[String]) -> String {
    std::iter::once(program)
        .chain(args.iter().map(String::as_str))
        .map(quote_arg)
        .collect::<Vec<_>>()
        .join(" ")
}

fn quote_arg(arg: &str) -> String {
    if arg.bytes().any(|b| b.is_ascii_whitespace() || b == b'\'') {
        format!("'{}'", arg.replace('\'', "'\\''"))
    } else {
        arg.to_string()
    }
}

#[cfg(test)]
mod tests;
