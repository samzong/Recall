#[cfg(any(target_os = "macos", target_os = "linux", target_os = "windows", test))]
use anyhow::Context;
use anyhow::Result;
use clap::{Args, Subcommand};
#[cfg(any(target_os = "macos", target_os = "linux", target_os = "windows", test))]
use std::collections::BTreeMap;
#[cfg(any(target_os = "macos", target_os = "linux", target_os = "windows", test))]
use std::ffi::OsString;
#[cfg(any(target_os = "macos", target_os = "linux", target_os = "windows"))]
use std::fs;
#[cfg(any(target_os = "macos", target_os = "linux", target_os = "windows", test))]
use std::path::Path;
use std::path::PathBuf;
#[cfg(any(target_os = "macos", target_os = "linux", target_os = "windows"))]
use std::process::{Command, Output};

#[derive(Subcommand)]
pub(crate) enum SyncCommands {
    #[command(about = "Manage scheduled global sync")]
    Schedule {
        #[command(subcommand)]
        command: ScheduleCommands,
    },
}

#[derive(Clone, Copy, Subcommand)]
pub(crate) enum ScheduleCommands {
    #[command(about = "Install or reload the scheduled sync job for this command")]
    Install {
        #[arg(
            long,
            default_value = "30m",
            value_parser = parse_interval,
            help = "Sync interval: integer seconds (s), minutes (m), or hours (h); minimum 60s"
        )]
        interval: u32,
    },
    #[command(about = "Unload and remove the scheduled sync job; retain logs")]
    Uninstall,
    #[command(about = "Show installation, load state, binary path, and recent log activity")]
    Status,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Job {
    LocalSync,
    RemoteSync,
}

#[derive(Args)]
pub(crate) struct ScheduledRunArgs {
    #[arg(long)]
    pub(crate) job: String,
    #[arg(long, allow_hyphen_values = true)]
    pub(crate) aws_profile: Option<String>,
    #[arg(long, allow_hyphen_values = true)]
    pub(crate) aws_default_profile: Option<String>,
    #[arg(long, allow_hyphen_values = true)]
    pub(crate) aws_shared_credentials_file: Option<PathBuf>,
    #[arg(long, allow_hyphen_values = true)]
    pub(crate) aws_config_file: Option<PathBuf>,
}

#[cfg(any(target_os = "macos", target_os = "linux", target_os = "windows", test))]
impl Job {
    #[cfg(any(target_os = "macos", target_os = "linux", target_os = "windows"))]
    pub(super) fn log_name(self) -> &'static str {
        match self {
            Self::LocalSync => "sync",
            Self::RemoteSync => "remote-sync",
        }
    }

    pub(super) fn arguments(self) -> &'static [&'static str] {
        match self {
            Self::LocalSync => &["sync", "--project", "all"],
            Self::RemoteSync => &["remote", "sync"],
        }
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub(super) fn command(self) -> &'static str {
        match self {
            Self::LocalSync => "recall sync schedule",
            Self::RemoteSync => "recall remote sync schedule",
        }
    }
}

#[cfg(any(target_os = "macos", target_os = "linux", target_os = "windows"))]
fn log_timestamp(timestamp: jiff::Timestamp) -> String {
    let nanos = timestamp.subsec_nanosecond();
    let time = if nanos == 0 {
        format!("{timestamp:.0}")
    } else if nanos % 1_000_000 == 0 {
        format!("{timestamp:.3}")
    } else if nanos % 1_000 == 0 {
        format!("{timestamp:.6}")
    } else {
        format!("{timestamp:.9}")
    };
    time.replace('Z', "+00:00")
}

#[cfg(any(target_os = "macos", target_os = "linux", target_os = "windows"))]
pub(super) fn log_status(name: &str, path: &Path) -> Result<()> {
    let modified = match fs::metadata(path) {
        Ok(metadata) => log_timestamp(jiff::Timestamp::try_from(metadata.modified()?)?),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => "none".to_string(),
        Err(error) => return Err(error.into()),
    };
    println!("{name}: {}\n{name} last modified: {modified}", path.display());
    Ok(())
}

#[cfg(any(target_os = "macos", target_os = "linux", target_os = "windows"))]
pub(super) fn checked(command: &mut Command) -> Result<Output> {
    let output = command
        .output()
        .with_context(|| format!("cannot run {}", command.get_program().to_string_lossy()))?;
    if !output.status.success() {
        return command_error(&command.get_program().to_string_lossy(), &output);
    }
    Ok(output)
}

#[cfg(any(target_os = "macos", target_os = "linux", target_os = "windows"))]
pub(super) fn command_error<T>(name: &str, output: &Output) -> Result<T> {
    anyhow::bail!(
        "{name} exited with {}: {}",
        output.status,
        String::from_utf8_lossy(&output.stderr).trim()
    )
}

#[cfg(any(target_os = "macos", target_os = "linux", target_os = "windows", test))]
pub(super) fn aws_environment_with(
    home: &Path,
    variable: impl Fn(&str) -> Option<OsString>,
) -> Result<BTreeMap<&'static str, String>> {
    let mut environment = BTreeMap::new();
    for name in ["AWS_SHARED_CREDENTIALS_FILE", "AWS_CONFIG_FILE"] {
        if let Some(value) = variable(name) {
            environment.insert(name, aws_file_path(Path::new(&value), home)?);
        }
    }
    for name in ["AWS_PROFILE", "AWS_DEFAULT_PROFILE"] {
        if let Some(value) = variable(name) {
            environment.insert(
                name,
                value
                    .into_string()
                    .map_err(|_| anyhow::anyhow!("AWS profile must be valid UTF-8"))?,
            );
        }
    }
    Ok(environment)
}

#[cfg(any(target_os = "macos", target_os = "linux", target_os = "windows", test))]
fn aws_file_path(value: &Path, home: &Path) -> Result<String> {
    let path = if value.as_os_str().is_empty() {
        PathBuf::new()
    } else if let Ok(suffix) = value.strip_prefix("~") {
        home.join(suffix)
    } else {
        std::path::absolute(value)?
    };
    Ok(path.to_str().context("AWS file path must be valid UTF-8")?.to_string())
}

fn parse_interval(value: &str) -> std::result::Result<u32, String> {
    let invalid = || {
        "interval must be an integer followed by s, m, or h (for example 30m, 1h, or 900s), from 60s to 2147483647s".to_string()
    };
    let (number, multiplier) = match value.as_bytes().last() {
        Some(b's') => (&value[..value.len() - 1], 1),
        Some(b'm') => (&value[..value.len() - 1], 60),
        Some(b'h') => (&value[..value.len() - 1], 3600),
        _ => return Err(invalid()),
    };
    if number.is_empty() || !number.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(invalid());
    }
    number
        .parse::<u32>()
        .ok()
        .and_then(|n| n.checked_mul(multiplier))
        .filter(|seconds| (60..=i32::MAX as u32).contains(seconds))
        .ok_or_else(invalid)
}

pub(crate) fn run(command: ScheduleCommands, job: Job) -> Result<()> {
    #[cfg(target_os = "macos")]
    {
        macos::run(command, job)
    }
    #[cfg(target_os = "linux")]
    {
        linux::run(command, job)
    }
    #[cfg(target_os = "windows")]
    {
        windows::run(command, job)
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    {
        let _ = (command, job);
        unsupported(std::env::consts::OS)
    }
}

pub(crate) fn run_scheduled(args: ScheduledRunArgs) -> Result<()> {
    #[cfg(target_os = "windows")]
    {
        windows::run_scheduled(args)
    }
    #[cfg(not(target_os = "windows"))]
    {
        drop(args);
        anyhow::bail!("internal scheduled runner is only supported on Windows")
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
fn unsupported(os: &str) -> Result<()> {
    anyhow::bail!("not supported yet on {os}")
}

#[cfg(target_os = "macos")]
pub(crate) mod macos;

#[cfg(any(target_os = "linux", all(unix, test)))]
pub(crate) mod linux;

#[cfg(any(target_os = "windows", test))]
mod windows;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn intervals_have_explicit_units_and_bounded_seconds() {
        for (value, expected) in [
            ("30m", 1800),
            ("1h", 3600),
            ("900s", 900),
            ("1m", 60),
            ("2147483647s", i32::MAX as u32),
        ] {
            assert_eq!(parse_interval(value).unwrap(), expected);
        }
        for value in [
            "",
            "30",
            "s",
            "0m",
            "59s",
            "1.5h",
            "1h30m",
            "-1m",
            "+1m",
            " 1m",
            "2147483648s",
            "4294967295h",
            "999999999999s",
            "€",
        ] {
            assert!(parse_interval(value).is_err(), "accepted {value}");
        }
    }
}
