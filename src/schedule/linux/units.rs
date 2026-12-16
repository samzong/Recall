use super::super::{Job, aws_environment_with};
use anyhow::{Context, Result, bail, ensure};
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

pub(super) const BASELINE_PATH: &str =
    "/usr/local/bin:/usr/bin:/bin:/usr/local/sbin:/usr/sbin:/sbin";

impl Job {
    pub(super) fn unit_stem(self) -> &'static str {
        match self {
            Self::LocalSync => "recall-sync",
            Self::RemoteSync => "recall-remote-sync",
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Definition {
    pub(super) binary: String,
    pub(super) interval: u32,
    pub(super) stdout: PathBuf,
    pub(super) stderr: PathBuf,
}

pub(super) fn parse_systemd_version(output: &str) -> Result<u32> {
    let first = output.lines().next().context("missing systemctl version line")?;
    let mut parts = first.split_whitespace();
    ensure!(parts.next() == Some("systemd"), "unexpected systemctl version output: {first}");
    let version = parts
        .next()
        .context("missing systemd version number")?
        .parse::<u32>()
        .context("invalid systemd version number")?;
    Ok(version)
}

pub(super) fn parse_show_environment(output: &str) -> BTreeMap<String, String> {
    let mut env = BTreeMap::new();
    for line in output.lines() {
        if let Some((key, value)) = line.split_once('=')
            && !key.is_empty()
        {
            env.insert(key.to_string(), unquote_systemd_env_value(value));
        }
    }
    env
}

fn unquote_systemd_env_value(value: &str) -> String {
    if let Some(inner) = value.strip_prefix("$'").and_then(|s| s.strip_suffix('\'')) {
        return unescape_ansi_c(inner);
    }
    if let Some(inner) = value.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')) {
        return inner.to_string();
    }
    if let Some(inner) = value.strip_prefix('"').and_then(|s| s.strip_suffix('"')) {
        let mut out = String::with_capacity(inner.len());
        let mut chars = inner.chars();
        while let Some(ch) = chars.next() {
            if ch == '\\'
                && let Some(next) = chars.next()
            {
                out.push(next);
            } else {
                out.push(ch);
            }
        }
        return out;
    }
    value.to_string()
}

fn unescape_ansi_c(input: &str) -> String {
    let mut out = Vec::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            let mut buf = [0u8; 4];
            out.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
            continue;
        }
        match chars.next() {
            Some('\\') => out.push(b'\\'),
            Some('\'') => out.push(b'\''),
            Some('"') => out.push(b'"'),
            Some('n') => out.push(b'\n'),
            Some('r') => out.push(b'\r'),
            Some('t') => out.push(b'\t'),
            Some('x') => {
                let mut hex = String::new();
                for _ in 0..2 {
                    if let Some(&c) = chars.peek()
                        && c.is_ascii_hexdigit()
                    {
                        hex.push(chars.next().unwrap());
                    }
                }
                if let Ok(byte) = u8::from_str_radix(&hex, 16) {
                    out.push(byte);
                }
            }
            Some(other) => {
                let mut buf = [0u8; 4];
                out.extend_from_slice(other.encode_utf8(&mut buf).as_bytes());
            }
            None => out.push(b'\\'),
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub(super) fn resolve_unit_dir_from_env(
    manager_env: &BTreeMap<String, String>,
    passwd_home: &Path,
) -> PathBuf {
    if let Some(config_home) = manager_env.get("XDG_CONFIG_HOME")
        && Path::new(config_home).is_absolute()
    {
        return PathBuf::from(config_home).join("systemd/user");
    }
    if let Some(home) = manager_env.get("HOME")
        && Path::new(home).is_absolute()
    {
        return PathBuf::from(home).join(".config/systemd/user");
    }
    passwd_home.join(".config/systemd/user")
}

fn unit_path_contains(unit_path: &str, candidate: &Path) -> bool {
    let Some(needle) = candidate.to_str() else {
        return false;
    };
    if needle.is_empty() {
        return false;
    }
    let bytes = unit_path.as_bytes();
    let mut offset = 0;
    while let Some(pos) = unit_path[offset..].find(needle) {
        let start = offset + pos;
        let end = start + needle.len();
        let left_ok = start == 0 || bytes[start - 1] == b' ';
        let right_ok = end == bytes.len() || bytes[end] == b' ';
        if left_ok && right_ok {
            return true;
        }
        offset = start + 1;
    }
    false
}

pub(super) fn resolve_unit_dir(
    unit_path: Option<&str>,
    manager_env: &BTreeMap<String, String>,
    passwd_home: &Path,
) -> PathBuf {
    let from_env = resolve_unit_dir_from_env(manager_env, passwd_home);
    let from_passwd = passwd_home.join(".config/systemd/user");
    if let Some(up) = unit_path.map(str::trim).filter(|s| !s.is_empty()) {
        if unit_path_contains(up, &from_env) {
            return from_env;
        }
        if unit_path_contains(up, &from_passwd) {
            return from_passwd;
        }
        for token in up.split_whitespace() {
            if token.starts_with('/')
                && token.ends_with("/systemd/user")
                && !token.starts_with("/run/")
                && !token.starts_with("/etc/")
                && !token.starts_with("/usr/")
                && !token.starts_with("/lib/")
            {
                return PathBuf::from(token);
            }
        }
    }
    from_env
}

pub(super) fn parse_show_properties(output: &str) -> BTreeMap<String, String> {
    let mut props = BTreeMap::new();
    for line in output.lines() {
        if let Some((key, value)) = line.split_once('=') {
            props.insert(key.trim().to_string(), value.trim().to_string());
        }
    }
    props
}

pub(super) fn last_exit_code_from_properties(props: &BTreeMap<String, String>) -> String {
    if props.get("ActiveState").map(String::as_str) == Some("activating") {
        return "(never exited)".to_string();
    }
    let started = props.get("ExecMainStartTimestampMonotonic").map(String::as_str).unwrap_or("0");
    let code = props.get("ExecMainCode").map(String::as_str).unwrap_or("0");
    if started == "0" || code == "0" {
        return "(never exited)".to_string();
    }
    let status = props.get("ExecMainStatus").map(String::as_str).unwrap_or("unavailable");
    if code == "1" { status.to_string() } else { format!("signal {status}") }
}

fn ensure_systemd_safe(text: &str) -> Result<()> {
    ensure!(
        text.chars().all(|c| c >= ' ' && c != '\u{7f}'),
        "systemd unit value contains an unsupported control character"
    );
    Ok(())
}

fn escape_exec_binary(text: &str) -> Result<String> {
    ensure_systemd_safe(text)?;
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for ch in text.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '%' => out.push_str("%%"),
            _ => out.push(ch),
        }
    }
    out.push('"');
    Ok(out)
}

fn escape_exec_arg(text: &str) -> Result<String> {
    ensure_systemd_safe(text)?;
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for ch in text.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '%' => out.push_str("%%"),
            '$' => out.push_str("$$"),
            _ => out.push(ch),
        }
    }
    out.push('"');
    Ok(out)
}

fn escape_env_assignment(name: &str, value: &str) -> Result<String> {
    ensure_systemd_safe(name)?;
    ensure_systemd_safe(value)?;
    let mut out = String::with_capacity(name.len() + value.len() + 4);
    out.push('"');
    out.push_str(name);
    out.push('=');
    for ch in value.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '%' => out.push_str("%%"),
            _ => out.push(ch),
        }
    }
    out.push('"');
    Ok(out)
}

fn escape_append_path(path: &Path) -> Result<String> {
    let text = path.to_str().context("systemd unit paths must be valid UTF-8")?;
    ensure_systemd_safe(text)?;
    ensure!(text == text.trim(), "systemd log path must not start or end with whitespace");
    Ok(text.replace('%', "%%"))
}

fn unescape_exec_first_token(line: &str) -> Result<String> {
    let mut chars = line.trim_start().chars().peekable();
    ensure!(chars.next() == Some('"'), "ExecStart binary must be double-quoted");
    let mut out = String::new();
    while let Some(ch) = chars.next() {
        match ch {
            '"' => return Ok(out),
            '\\' => {
                let escaped = chars.next().context("unterminated escape in ExecStart")?;
                out.push(escaped);
            }
            '%' => {
                ensure!(chars.next() == Some('%'), "unexpected specifier in ExecStart");
                out.push('%');
            }
            _ => out.push(ch),
        }
    }
    bail!("unterminated quote in ExecStart")
}

fn unescape_percent(text: &str) -> Result<String> {
    let mut chars = text.chars();
    let mut out = String::with_capacity(text.len());
    while let Some(ch) = chars.next() {
        if ch == '%' {
            ensure!(chars.next() == Some('%'), "unexpected specifier in unit path");
            out.push('%');
        } else {
            out.push(ch);
        }
    }
    Ok(out)
}

pub(super) fn job_environment_with(
    job: Job,
    home: &Path,
    config_dir: &Path,
    data_dir: &Path,
    state_dir: &Path,
    git_dir: Option<&Path>,
    variable: impl Fn(&str) -> Option<OsString>,
) -> Result<BTreeMap<&'static str, String>> {
    let mut path_entries: Vec<String> = Vec::new();
    if let Some(dir) = git_dir
        && dir.is_absolute()
    {
        let dir_text = dir.to_str().context("git directory must be valid UTF-8")?;
        if !BASELINE_PATH.split(':').any(|entry| entry == dir_text) {
            path_entries.push(dir_text.to_string());
        }
    }
    path_entries.push(BASELINE_PATH.to_string());
    let mut environment = BTreeMap::from([
        ("HOME", home.to_str().context("home directory must be valid UTF-8")?.to_string()),
        (
            "XDG_CONFIG_HOME",
            config_dir.to_str().context("config directory must be valid UTF-8")?.to_string(),
        ),
        (
            "XDG_DATA_HOME",
            data_dir.to_str().context("data directory must be valid UTF-8")?.to_string(),
        ),
        (
            "XDG_STATE_HOME",
            state_dir.to_str().context("state directory must be valid UTF-8")?.to_string(),
        ),
        ("PATH", path_entries.join(":")),
    ]);
    if job == Job::RemoteSync {
        environment.extend(aws_environment_with(home, variable)?);
    }
    Ok(environment)
}

pub(super) fn render_service(
    job: Job,
    binary: &Path,
    stdout: &Path,
    stderr: &Path,
    environment: &BTreeMap<&str, String>,
) -> Result<String> {
    ensure!(binary.is_absolute(), "Recall executable path must be absolute");
    let binary_text = binary.to_str().context("Recall executable path must be valid UTF-8")?;
    let mut exec_tokens = Vec::with_capacity(1 + job.arguments().len());
    exec_tokens.push(escape_exec_binary(binary_text)?);
    for arg in job.arguments() {
        exec_tokens.push(escape_exec_arg(arg)?);
    }
    let exec_start = exec_tokens.join(" ");
    let mut env_lines = String::new();
    for (name, value) in environment {
        env_lines.push_str("Environment=");
        env_lines.push_str(&escape_env_assignment(name, value)?);
        env_lines.push('\n');
    }
    let stdout = escape_append_path(stdout)?;
    let stderr = escape_append_path(stderr)?;
    let stem = job.unit_stem();
    Ok(format!(
        "[Unit]\nDescription=Recall scheduled sync ({stem})\n\n[Service]\nType=oneshot\nExecStart={exec_start}\n{env_lines}UnsetEnvironment=AWS_ACCESS_KEY_ID AWS_SECRET_ACCESS_KEY AWS_SESSION_TOKEN\nUMask=0077\nStandardOutput=append:{stdout}\nStandardError=append:{stderr}\n"
    ))
}

pub(super) fn render_timer(job: Job, interval: u32) -> String {
    let stem = job.unit_stem();
    format!(
        "[Unit]\nDescription=Recall scheduled sync timer ({stem})\n\n[Timer]\nOnActiveSec={interval}s\nOnUnitActiveSec={interval}s\nAccuracySec=1s\n\n[Install]\nWantedBy=timers.target\n"
    )
}

pub(super) fn parse_rendered_units(service_text: &str, timer_text: &str) -> Result<Definition> {
    let mut binary = None;
    let mut stdout = None;
    let mut stderr = None;
    for line in service_text.lines() {
        if let Some(rest) = line.strip_prefix("ExecStart=") {
            binary = Some(unescape_exec_first_token(rest)?);
        } else if let Some(rest) = line.strip_prefix("StandardOutput=append:") {
            stdout = Some(PathBuf::from(unescape_percent(rest)?));
        } else if let Some(rest) = line.strip_prefix("StandardError=append:") {
            stderr = Some(PathBuf::from(unescape_percent(rest)?));
        }
    }
    let interval = timer_text
        .lines()
        .find_map(|line| line.strip_prefix("OnUnitActiveSec="))
        .and_then(|value| value.strip_suffix('s'))
        .context("timer unit has no OnUnitActiveSec interval")?
        .parse::<u32>()
        .context("invalid timer OnUnitActiveSec interval")?;
    Ok(Definition {
        binary: binary.context("service unit has no ExecStart binary path")?,
        interval,
        stdout: stdout.context("service unit has no StandardOutput path")?,
        stderr: stderr.context("service unit has no StandardError path")?,
    })
}
