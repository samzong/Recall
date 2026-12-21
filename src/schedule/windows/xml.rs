use super::super::Job;
use anyhow::{Context, Result, bail, ensure};
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::Path;

pub(super) const MAX_WINDOWS_INTERVAL_SECONDS: u32 = 31 * 24 * 3600;

impl Job {
    pub(super) fn task_name(self, sid: &str) -> String {
        match self {
            Self::LocalSync => format!("RecallSync-{sid}"),
            Self::RemoteSync => format!("RecallRemoteSync-{sid}"),
        }
    }

    pub(super) fn runner_name(self) -> &'static str {
        match self {
            Self::LocalSync => "local-sync",
            Self::RemoteSync => "remote-sync",
        }
    }

    pub(super) fn from_runner_name(value: &str) -> Result<Self> {
        match value {
            "local-sync" => Ok(Self::LocalSync),
            "remote-sync" => Ok(Self::RemoteSync),
            _ => bail!("unknown scheduled job: {value}"),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct ParsedTask {
    pub(super) enabled: bool,
    pub(super) interval: u32,
    pub(super) binary: String,
}

pub(super) fn format_iso_duration(seconds: u32) -> Result<String> {
    ensure!(
        (60..=MAX_WINDOWS_INTERVAL_SECONDS).contains(&seconds),
        "Windows Task Scheduler supports intervals from 60s to 31 days ({MAX_WINDOWS_INTERVAL_SECONDS}s)"
    );
    let days = seconds / 86_400;
    let rem = seconds % 86_400;
    let hours = rem / 3_600;
    let rem = rem % 3_600;
    let minutes = rem / 60;
    let secs = rem % 60;
    let mut out = String::from("P");
    if days > 0 {
        write!(out, "{days}D")?;
    }
    if hours > 0 || minutes > 0 || secs > 0 {
        out.push('T');
        if hours > 0 {
            write!(out, "{hours}H")?;
        }
        if minutes > 0 {
            write!(out, "{minutes}M")?;
        }
        if secs > 0 {
            write!(out, "{secs}S")?;
        }
    }
    Ok(out)
}

pub(super) fn parse_iso_duration(text: &str) -> Result<u32> {
    let rest = text.trim().strip_prefix('P').context("ISO duration must start with P")?;
    ensure!(!rest.is_empty(), "empty ISO duration");
    let mut in_time = false;
    let mut num = String::new();
    let mut total: u64 = 0;
    for ch in rest.chars() {
        if ch == 'T' {
            ensure!(!in_time && num.is_empty(), "invalid T marker in ISO duration: {text}");
            in_time = true;
            continue;
        }
        if ch.is_ascii_digit() {
            num.push(ch);
            continue;
        }
        ensure!(!num.is_empty(), "missing number before {ch} in ISO duration: {text}");
        let value = num.parse::<u64>().context("invalid number in ISO duration")?;
        num.clear();
        let multiplier = match (in_time, ch) {
            (false, 'D') => 86_400,
            (true, 'H') => 3_600,
            (true, 'M') => 60,
            (true, 'S') => 1,
            _ => bail!("unsupported unit {ch} in ISO duration: {text}"),
        };
        total = total
            .checked_add(value.checked_mul(multiplier).context("ISO duration overflow")?)
            .context("ISO duration overflow")?;
    }
    ensure!(num.is_empty(), "trailing digits in ISO duration: {text}");
    u32::try_from(total).context("ISO duration exceeds u32")
}

fn ensure_xml_safe(text: &str) -> Result<()> {
    ensure!(
        text.chars().all(|c| c >= ' ' && c != '\u{fffe}' && c != '\u{ffff}'),
        "Task Scheduler value contains an unsupported control character"
    );
    Ok(())
}

fn xml_escape(text: &str) -> Result<String> {
    ensure_xml_safe(text)?;
    Ok(text
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;"))
}

fn xml_unescape(text: &str) -> String {
    text.replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

pub(super) fn quote_windows_argv(args: &[String]) -> Result<String> {
    let mut out = String::new();
    for (index, arg) in args.iter().enumerate() {
        ensure_xml_safe(arg)?;
        if index > 0 {
            out.push(' ');
        }
        out.push('"');
        let mut backslashes = 0usize;
        for ch in arg.chars() {
            if ch == '\\' {
                backslashes += 1;
            } else if ch == '"' {
                for _ in 0..=(backslashes * 2) {
                    out.push('\\');
                }
                out.push('"');
                backslashes = 0;
            } else {
                for _ in 0..backslashes {
                    out.push('\\');
                }
                out.push(ch);
                backslashes = 0;
            }
        }
        for _ in 0..(backslashes * 2) {
            out.push('\\');
        }
        out.push('"');
    }
    Ok(out)
}

pub(super) fn unquote_windows_argv(line: &str) -> Result<Vec<String>> {
    let mut args = Vec::new();
    let mut chars = line.chars().peekable();
    while let Some(&ch) = chars.peek() {
        if ch.is_ascii_whitespace() {
            chars.next();
            continue;
        }
        let mut arg = String::new();
        let mut in_quotes = false;
        while let Some(c) = chars.next() {
            if c == '\\' {
                let mut backslashes = 1usize;
                while chars.peek() == Some(&'\\') {
                    chars.next();
                    backslashes += 1;
                }
                if chars.peek() == Some(&'"') {
                    for _ in 0..(backslashes / 2) {
                        arg.push('\\');
                    }
                    if backslashes % 2 == 1 {
                        chars.next();
                        arg.push('"');
                    }
                } else {
                    for _ in 0..backslashes {
                        arg.push('\\');
                    }
                }
            } else if c == '"' {
                in_quotes = !in_quotes;
            } else if c.is_ascii_whitespace() && !in_quotes {
                break;
            } else {
                arg.push(c);
            }
        }
        ensure!(!in_quotes, "unterminated quote in Windows task arguments");
        args.push(arg);
    }
    Ok(args)
}

pub(super) fn runner_arguments(
    binary: &Path,
    job: Job,
    aws: &BTreeMap<&str, String>,
) -> Result<Vec<String>> {
    let binary_text = binary.to_str().context("Recall executable path must be valid UTF-8")?;
    ensure!(
        binary.is_absolute() || binary_text.len() >= 3 && binary_text.as_bytes()[1] == b':',
        "Recall executable path must be absolute"
    );
    let mut args = vec![
        "--headless".to_string(),
        binary_text.to_string(),
        "__scheduled-run".to_string(),
        "--job".to_string(),
        job.runner_name().to_string(),
    ];
    for (env_key, flag) in [
        ("AWS_PROFILE", "--aws-profile"),
        ("AWS_DEFAULT_PROFILE", "--aws-default-profile"),
        ("AWS_SHARED_CREDENTIALS_FILE", "--aws-shared-credentials-file"),
        ("AWS_CONFIG_FILE", "--aws-config-file"),
    ] {
        if let Some(value) = aws.get(env_key) {
            args.push(flag.to_string());
            args.push(value.clone());
        }
    }
    Ok(args)
}

pub(super) fn render_task_xml(
    sid: &str,
    logon_type: &str,
    start_boundary: &str,
    interval: u32,
    conhost: &Path,
    runner_args: &[String],
) -> Result<Vec<u8>> {
    let duration = format_iso_duration(interval)?;
    let conhost_text = conhost.to_str().context("conhost path must be valid UTF-8")?;
    let sid = xml_escape(sid)?;
    let logon_type = xml_escape(logon_type)?;
    let start_boundary = xml_escape(start_boundary)?;
    let conhost_xml = xml_escape(conhost_text)?;
    let args_xml = xml_escape(&quote_windows_argv(runner_args)?)?;
    let xml = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-16\"?>\r\n\
<Task version=\"1.2\" xmlns=\"http://schemas.microsoft.com/windows/2004/02/mit/task\">\r\n\
  <Principals>\r\n\
    <Principal id=\"Author\">\r\n\
      <UserId>{sid}</UserId>\r\n\
      <LogonType>{logon_type}</LogonType>\r\n\
      <RunLevel>LeastPrivilege</RunLevel>\r\n\
    </Principal>\r\n\
  </Principals>\r\n\
  <Triggers>\r\n\
    <TimeTrigger>\r\n\
      <Repetition>\r\n\
        <Interval>{duration}</Interval>\r\n\
        <StopAtDurationEnd>false</StopAtDurationEnd>\r\n\
      </Repetition>\r\n\
      <StartBoundary>{start_boundary}</StartBoundary>\r\n\
      <Enabled>true</Enabled>\r\n\
    </TimeTrigger>\r\n\
  </Triggers>\r\n\
  <Settings>\r\n\
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>\r\n\
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>\r\n\
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>\r\n\
    <AllowHardTerminate>true</AllowHardTerminate>\r\n\
    <StartWhenAvailable>true</StartWhenAvailable>\r\n\
    <RunOnlyIfNetworkAvailable>false</RunOnlyIfNetworkAvailable>\r\n\
    <AllowStartOnDemand>true</AllowStartOnDemand>\r\n\
    <Enabled>true</Enabled>\r\n\
    <Hidden>false</Hidden>\r\n\
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>\r\n\
  </Settings>\r\n\
  <Actions Context=\"Author\">\r\n\
    <Exec>\r\n\
      <Command>{conhost_xml}</Command>\r\n\
      <Arguments>{args_xml}</Arguments>\r\n\
    </Exec>\r\n\
  </Actions>\r\n\
</Task>\r\n"
    );
    let mut bytes = Vec::with_capacity(2 + xml.len() * 2);
    bytes.extend_from_slice(&[0xFF, 0xFE]);
    for unit in xml.encode_utf16() {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    Ok(bytes)
}

fn decode_xml_bytes(raw: &[u8]) -> Result<String> {
    if let Some(body) = raw.strip_prefix(&[0xFF, 0xFE]) {
        ensure!(body.len().is_multiple_of(2), "invalid UTF-16LE XML length");
        let units: Vec<u16> =
            body.as_chunks::<2>().0.iter().copied().map(u16::from_le_bytes).collect();
        return String::from_utf16(&units).context("invalid UTF-16LE task XML");
    }
    if let Some(body) = raw.strip_prefix(&[0xFE, 0xFF]) {
        ensure!(body.len().is_multiple_of(2), "invalid UTF-16BE XML length");
        let units: Vec<u16> =
            body.as_chunks::<2>().0.iter().copied().map(u16::from_be_bytes).collect();
        return String::from_utf16(&units).context("invalid UTF-16BE task XML");
    }
    if let Ok(text) = std::str::from_utf8(raw) {
        return Ok(text.strip_prefix('\u{feff}').unwrap_or(text).to_string());
    }
    #[cfg(target_os = "windows")]
    if let Some(text) = decode_windows_console_bytes(raw) {
        return Ok(text.strip_prefix('\u{feff}').unwrap_or(&text).to_string());
    }
    bail!("invalid UTF-8 task XML")
}

#[cfg(target_os = "windows")]
#[expect(unsafe_code, reason = "Decode console output with the Windows code page")]
fn decode_windows_console_bytes(raw: &[u8]) -> Option<String> {
    unsafe extern "system" {
        fn GetConsoleOutputCP() -> u32;
        fn GetACP() -> u32;
        fn MultiByteToWideChar(
            code_page: u32,
            dw_flags: u32,
            lp_multi_byte_str: *const u8,
            cb_multi_byte: i32,
            lp_wide_char_str: *mut u16,
            cch_wide_char: i32,
        ) -> i32;
    }
    const MB_ERR_INVALID_CHARS: u32 = 0x0000_0008;
    if raw.is_empty() {
        return Some(String::new());
    }
    let len = i32::try_from(raw.len()).ok()?;
    let console_cp = unsafe { GetConsoleOutputCP() };
    let acp = unsafe { GetACP() };
    for (cp, flags) in
        [(console_cp, MB_ERR_INVALID_CHARS), (acp, MB_ERR_INVALID_CHARS), (console_cp, 0), (acp, 0)]
    {
        if cp == 0 {
            continue;
        }
        let needed =
            unsafe { MultiByteToWideChar(cp, flags, raw.as_ptr(), len, std::ptr::null_mut(), 0) };
        if needed <= 0 {
            continue;
        }
        let mut wide = vec![0u16; usize::try_from(needed).ok()?];
        let written =
            unsafe { MultiByteToWideChar(cp, flags, raw.as_ptr(), len, wide.as_mut_ptr(), needed) };
        if written == needed
            && let Ok(text) = String::from_utf16(&wide)
        {
            return Some(text);
        }
    }
    None
}

fn extract_tag<'a>(xml: &'a str, tag: &str) -> Option<&'a str> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = xml.find(&open)? + open.len();
    let end = xml[start..].find(&close)?;
    Some(&xml[start..start + end])
}

pub(super) fn parse_task_xml(raw: &[u8]) -> Result<ParsedTask> {
    let xml = decode_xml_bytes(raw)?;
    let settings = extract_tag(&xml, "Settings").context("task XML missing Settings section")?;
    let settings_enabled = extract_tag(settings, "Enabled").is_none_or(|v| v.trim() != "false");
    let trigger_enabled = extract_tag(&xml, "TimeTrigger")
        .and_then(|section| extract_tag(section, "Enabled"))
        .is_none_or(|v| v.trim() != "false");
    let interval_raw = extract_tag(&xml, "Interval").context("task XML missing Interval")?;
    let interval = parse_iso_duration(interval_raw)?;
    let args_raw = extract_tag(&xml, "Arguments").context("task XML missing Arguments")?;
    let args = unquote_windows_argv(&xml_unescape(args_raw))?;
    ensure!(
        args.first().map(String::as_str) == Some("--headless") && args.len() >= 2,
        "task XML Arguments does not start with --headless <binary>"
    );
    Ok(ParsedTask {
        enabled: settings_enabled && trigger_enabled,
        interval,
        binary: args[1].clone(),
    })
}
