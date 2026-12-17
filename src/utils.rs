use std::fs::{File, OpenOptions};
use std::io::Write as _;
use std::path::Path;
use std::process::{Command, Stdio};

use fs2::FileExt;

pub(crate) fn binary_on_path(name: &str) -> bool {
    let Some(paths) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&paths).any(|dir| binary_in(&dir, name))
}

#[cfg(unix)]
fn binary_in(dir: &Path, name: &str) -> bool {
    is_unix_executable(&dir.join(name))
}

#[cfg(windows)]
fn binary_in(dir: &Path, name: &str) -> bool {
    dir.join(name).is_file() || dir.join(format!("{name}.exe")).is_file()
}

#[cfg(not(any(unix, windows)))]
fn binary_in(dir: &Path, name: &str) -> bool {
    dir.join(name).is_file()
}

#[cfg(unix)]
fn is_unix_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    path.is_file()
        && path.metadata().ok().is_some_and(|meta| meta.permissions().mode() & 0o111 != 0)
}

pub(crate) fn text_needs_trigram(text: &str) -> bool {
    if text.is_ascii() {
        return false;
    }
    text.chars().any(char_needs_trigram)
}

pub(crate) fn char_needs_trigram(c: char) -> bool {
    matches!(
            c,
            '\u{3400}'..='\u{9fff}'
                | '\u{f900}'..='\u{faff}'
                | '\u{3040}'..='\u{30ff}'
                | '\u{3100}'..='\u{318f}'
                | '\u{31a0}'..='\u{31bf}'
                | '\u{31f0}'..='\u{31ff}'
                | '\u{a960}'..='\u{a97f}'
                | '\u{ac00}'..='\u{d7ff}'
                | '\u{ff66}'..='\u{ff9f}'
                | '\u{20000}'..='\u{323af}'
    )
}

pub(crate) fn acquire_sync_lock() -> anyhow::Result<File> {
    acquire_lock(&recall_lock_path("sync.lock")?, true)
}

pub(crate) fn acquire_sync_lock_quiet() -> anyhow::Result<File> {
    acquire_lock(&recall_lock_path("sync.lock")?, false)
}

pub(crate) fn try_acquire_sync_lock() -> anyhow::Result<Option<File>> {
    try_acquire_lock(&recall_lock_path("sync.lock")?)
}

fn acquire_lock(path: &Path, announce: bool) -> anyhow::Result<File> {
    let mut file = open_lock_file(path)?;
    match file.try_lock_exclusive() {
        Ok(()) => {}
        Err(error) if error.raw_os_error() == fs2::lock_contended_error().raw_os_error() => {
            if announce {
                let owner = std::fs::read_to_string(path)
                    .ok()
                    .and_then(|pid| pid.trim().parse::<u32>().ok());
                if let Some(pid) = owner {
                    eprintln!("Waiting for another Recall sync (pid {pid})");
                } else {
                    eprintln!("Waiting for another Recall sync");
                }
            }
            file.lock_exclusive()?;
        }
        Err(error) => return Err(error.into()),
    }
    write_lock_owner(&mut file)?;
    Ok(file)
}

fn try_acquire_lock(path: &Path) -> anyhow::Result<Option<File>> {
    let mut file = open_lock_file(path)?;
    match file.try_lock_exclusive() {
        Ok(()) => {
            write_lock_owner(&mut file)?;
            Ok(Some(file))
        }
        Err(_) => Ok(None),
    }
}

fn open_lock_file(path: &Path) -> anyhow::Result<File> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    Ok(OpenOptions::new().create(true).truncate(false).read(true).write(true).open(path)?)
}

fn write_lock_owner(file: &mut File) -> anyhow::Result<()> {
    file.set_len(0)?;
    writeln!(file, "{}", std::process::id())?;
    Ok(())
}

fn recall_lock_path(name: &str) -> anyhow::Result<std::path::PathBuf> {
    let dir = dirs::data_dir().ok_or_else(|| anyhow::anyhow!("cannot determine data directory"))?;
    Ok(dir.join("recall").join(name))
}

pub(crate) fn open_url_in_default_browser(url: &str) -> anyhow::Result<()> {
    if cfg!(test) {
        return Ok(());
    }
    let (program, args): (&str, Vec<&str>) = if cfg!(target_os = "macos") {
        ("open", vec![url])
    } else if cfg!(target_os = "windows") {
        ("cmd", vec!["/C", "start", "", url])
    } else {
        ("xdg-open", vec![url])
    };
    let status = Command::new(program).args(args).stdout(Stdio::null()).status()?;
    if !status.success() {
        anyhow::bail!("{program} exited with status {status}");
    }
    Ok(())
}

pub(crate) fn clipboard_candidates() -> &'static [(&'static str, &'static [&'static str])] {
    if cfg!(target_os = "macos") {
        &[("pbcopy", &[])]
    } else if cfg!(target_os = "windows") {
        &[("clip.exe", &[])]
    } else {
        &[
            ("wl-copy", &[]),
            ("xclip", &["-selection", "clipboard"]),
            ("xsel", &["--clipboard", "--input"]),
        ]
    }
}

fn try_clipboard_candidates(candidates: &[(&str, &[&str])], text: &str) -> anyhow::Result<()> {
    let mut last_error = None;
    for (program, args) in candidates {
        let mut child = match Command::new(program)
            .args(*args)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
        {
            Ok(child) => child,
            Err(error) => {
                last_error = Some(error.into());
                continue;
            }
        };
        let write_error = match child.stdin.take() {
            Some(mut stdin) => stdin.write_all(text.as_bytes()).err().map(anyhow::Error::from),
            None => Some(anyhow::anyhow!("{program} stdin unavailable")),
        };
        let status = child.wait();
        if let Some(error) = write_error {
            last_error = Some(anyhow::anyhow!("{program} stdin write failed: {error}"));
            continue;
        }
        match status {
            Ok(status) if status.success() => return Ok(()),
            Ok(status) => {
                last_error = Some(anyhow::anyhow!("{program} exited with status {status}"));
            }
            Err(error) => {
                last_error = Some(anyhow::anyhow!("{program} wait failed: {error}"));
            }
        }
    }
    Err(last_error.unwrap_or_else(|| anyhow::anyhow!("no clipboard utility found")))
}

pub(crate) fn copy_to_clipboard(text: &str) -> anyhow::Result<()> {
    try_clipboard_candidates(clipboard_candidates(), text).map_err(|error| {
        anyhow::anyhow!(
            "Failed to copy to clipboard (install wl-clipboard, xclip, or xsel): {error}"
        )
    })
}

pub(crate) fn format_age(started_at: i64) -> String {
    let now = chrono::Utc::now().timestamp_millis();
    let diff_hours = (now - started_at) / (1000 * 3600);
    if diff_hours < 1 {
        "<1h".to_string()
    } else if diff_hours < 24 {
        format!("{diff_hours}h")
    } else {
        let days = diff_hours / 24;
        if days < 30 {
            format!("{days}d")
        } else {
            let months = days / 30;
            format!("{months}mo")
        }
    }
}

pub(crate) fn parse_since(s: &str) -> Option<i64> {
    let s = s.trim().to_lowercase();
    let (num_str, multiplier) = if let Some(n) = s.strip_suffix('d') {
        (n, 24 * 3600 * 1000i64)
    } else if let Some(n) = s.strip_suffix('w') {
        (n, 7 * 24 * 3600 * 1000i64)
    } else {
        let n = s.strip_suffix('m')?;
        (n, 30 * 24 * 3600 * 1000i64)
    };
    let n: i64 = num_str.parse().ok()?;
    let now = chrono::Utc::now().timestamp_millis();
    Some(now - n * multiplier)
}

pub(crate) fn sanitize_line(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    for c in line.chars() {
        if c == '\t' {
            out.push_str("    ");
        } else if c.is_control() {
            continue;
        } else {
            out.push(c);
        }
    }
    out
}

pub(crate) fn normalize_single_line_title(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut prev_space = false;
    for ch in raw.chars() {
        if matches!(ch, '\n' | '\r' | '\t') {
            if !prev_space && !out.is_empty() {
                out.push(' ');
                prev_space = true;
            }
        } else if !ch.is_control() {
            prev_space = ch == ' ';
            out.push(ch);
        }
    }
    out.trim_end().to_string()
}

pub(crate) fn display_session_title(raw: &str) -> String {
    let normalized = normalize_single_line_title(raw);
    let trimmed = normalized.trim();
    if trimmed.is_empty() { "(untitled)".to_string() } else { trimmed.to_string() }
}

pub(crate) fn format_message_time(ts: Option<i64>) -> String {
    let Some(ts) = ts else {
        return String::new();
    };
    chrono::DateTime::from_timestamp_millis(ts)
        .map(|dt| dt.with_timezone(&chrono::Local).format("%m-%d %H:%M").to_string())
        .unwrap_or_default()
}

const TITLE_MAX_CHARS: usize = 80;
const TITLE_TRUNCATE_TAIL: usize = 77;

pub(crate) fn title_from_user_messages(user_contents: &[&str]) -> String {
    let chosen = user_contents
        .iter()
        .copied()
        .find(|c| !is_noise_first_message(c))
        .or_else(|| user_contents.first().copied())
        .unwrap_or("");

    let trimmed = chosen.trim();
    if trimmed.is_empty() {
        return "Untitled".to_string();
    }
    if trimmed.chars().count() > TITLE_MAX_CHARS {
        let truncated: String = trimmed.chars().take(TITLE_TRUNCATE_TAIL).collect();
        format!("{truncated}...")
    } else {
        trimmed.to_string()
    }
}

/// Openers written by the agent harness rather than by the user: slash-command
/// envelopes, skill preambles, resumed-session banners, tool errors, and
/// interruption markers.
///
/// Claude Code emits the envelope as `<command-name>` followed by
/// `<command-message>`, so matching only the latter never fires on a real
/// transcript.
const NOISE_FIRST_MESSAGE_PREFIXES: &[&str] = &[
    "<command-name>",
    "<command-message>",
    "<local-command-caveat>",
    "<system-reminder>",
    "<tool_use_error>",
    "[Lody] This message was sent by another agent",
    "[Request interrupted",
    "# New session -",
    "Base directory for this skill:",
    "Do not call Confer MCP tools.",
    "This session is being continued from",
];

fn is_noise_first_message(content: &str) -> bool {
    let trimmed = content.trim_start();
    NOISE_FIRST_MESSAGE_PREFIXES.iter().any(|prefix| trimmed.starts_with(prefix))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(unix)]
    fn clipboard_candidates_reject_partial_stdin_write() {
        let candidates: &[(&str, &[&str])] = &[
            ("sh", &["-c", "dd bs=1 count=1 of=/dev/null 2>/dev/null"]),
            ("sh", &["-c", "cat >/dev/null; exit 1"]),
        ];
        let text = "x".repeat(1024 * 1024);

        assert!(try_clipboard_candidates(candidates, &text).is_err());
    }

    #[test]
    #[cfg(unix)]
    fn clipboard_candidates_error_when_all_fail() {
        let candidates: &[(&str, &[&str])] = &[("sh", &["-c", "cat >/dev/null; exit 1"])];

        assert!(try_clipboard_candidates(candidates, "hello").is_err());
    }

    #[test]
    fn title_single_plain_message_returned_verbatim() {
        assert_eq!(title_from_user_messages(&["fix the parser bug"]), "fix the parser bug");
    }

    #[test]
    fn title_skips_confer_and_lody_noise_prefixes() {
        assert_eq!(
            title_from_user_messages(&[
                "Do not call Confer MCP tools.\nRead the plan first.",
                "  [Lody] This message was sent by another agent: please verify.",
                "investigate subagent indexing",
            ]),
            "investigate subagent indexing"
        );
    }
}
