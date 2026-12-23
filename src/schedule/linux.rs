pub(crate) mod units;

#[cfg(target_os = "linux")]
use super::{Job, ScheduleCommands, checked, log_status};
#[cfg(any(target_os = "linux", test))]
use anyhow::{Context, Result};
#[cfg(target_os = "linux")]
use anyhow::{bail, ensure};
#[cfg(target_os = "linux")]
use std::collections::BTreeMap;
#[cfg(any(target_os = "linux", test))]
use std::fs;
#[cfg(any(target_os = "linux", test))]
use std::io::Write;
#[cfg(any(target_os = "linux", test))]
use std::path::{Path, PathBuf};
#[cfg(target_os = "linux")]
use std::process::Command;
#[cfg(target_os = "linux")]
use units::{
    job_environment_with, last_exit_code_from_properties, parse_rendered_units,
    parse_show_environment, parse_show_properties, parse_systemd_version, render_service,
    render_timer, resolve_unit_dir,
};

#[cfg(target_os = "linux")]
const MIN_SYSTEMD_VERSION: u32 = 240;

#[cfg(target_os = "linux")]
impl Job {
    fn service_name(self) -> String {
        format!("{}.service", self.unit_stem())
    }

    fn timer_name(self) -> String {
        format!("{}.timer", self.unit_stem())
    }
}

#[cfg(target_os = "linux")]
struct UnitManager {
    job: Job,
    uid: u32,
    service_path: PathBuf,
    timer_path: PathBuf,
    stdout: PathBuf,
    stderr: PathBuf,
}

#[cfg(target_os = "linux")]
impl UnitManager {
    fn new(job: Job) -> Result<Self> {
        let uid = current_uid()?;
        ensure_systemd_version(job)?;
        let unit_dir = user_unit_dir(uid)
            .with_context(|| format!("cannot schedule recall {}", job.arguments().join(" ")))?;
        let home = crate::dirs::home_dir().context("cannot determine home directory")?;
        let state_dir = crate::dirs::state_dir().unwrap_or_else(|| home.join(".local/state"));
        let logs = state_dir.join("recall/logs");
        Ok(Self {
            job,
            uid,
            service_path: unit_dir.join(job.service_name()),
            timer_path: unit_dir.join(job.timer_name()),
            stdout: logs.join(format!("{}.stdout.log", job.log_name())),
            stderr: logs.join(format!("{}.stderr.log", job.log_name())),
        })
    }

    fn systemctl(&self) -> Command {
        systemctl_user_command(self.uid)
    }

    fn show(&self, unit: &str, properties: &[&str]) -> Result<BTreeMap<String, String>> {
        let mut command = self.systemctl();
        command.arg("show").arg(unit);
        for property in properties {
            command.arg("-p").arg(property);
        }
        let output = checked(&mut command)?;
        Ok(parse_show_properties(&String::from_utf8_lossy(&output.stdout)))
    }

    fn install(&self, interval: u32) -> Result<()> {
        let binary = resolve_executable()?;
        let home = crate::dirs::home_dir().context("cannot determine home directory")?;
        let config_dir = crate::dirs::config_dir().context("cannot determine config directory")?;
        let data_dir = crate::dirs::data_dir().context("cannot determine data directory")?;
        let state_dir = crate::dirs::state_dir().unwrap_or_else(|| home.join(".local/state"));
        let git_dir = find_git_dir();
        let environment = job_environment_with(
            self.job,
            &home,
            &config_dir,
            &data_dir,
            &state_dir,
            git_dir.as_deref(),
            |name| std::env::var_os(name),
        )?;
        let service_content =
            render_service(self.job, &binary, &self.stdout, &self.stderr, &environment)?;
        let timer_content = render_timer(self.job, interval);
        let unit_dir = self.service_path.parent().context("systemd unit path has no parent")?;
        fs::create_dir_all(unit_dir)?;
        fs::create_dir_all(self.stdout.parent().context("log path has no parent")?)?;
        let timer_name = self.job.timer_name();
        let service_name = self.job.service_name();
        let _lock = lock_units(unit_dir)?;
        let units = [
            (&self.service_path, service_content.as_str()),
            (&self.timer_path, timer_content.as_str()),
        ];
        replace_units(unit_dir, units, |file, path| file.persist(path), || {
            checked(self.systemctl().arg("daemon-reload"))?;
            let timer_props = self.show(&timer_name, &["LoadState", "FragmentPath"])?;
            let load_state = timer_props.get("LoadState").map_or("", String::as_str);
            let fragment_path = timer_props.get("FragmentPath").map_or("", String::as_str);
            ensure!(load_state == "loaded" && Path::new(fragment_path) == self.timer_path,
                "systemd user manager did not load {} (LoadState={load_state}, FragmentPath={fragment_path})",
                self.timer_path.display()
            );
            Ok(())
        }).inspect_err(|_| {
            let _reload = self.systemctl().arg("daemon-reload").output();
        })?;
        let command = self.job.command();
        checked(self.systemctl().args(["enable", &timer_name])).with_context(|| {
            format!(
                "could not enable {timer_name}; inspect `{command} status` or remove it with `{command} uninstall`"
            )
        })?;
        checked(self.systemctl().args(["restart", &timer_name])).with_context(|| {
            format!(
                "could not start {timer_name}; inspect `{command} status` or remove it with `{command} uninstall`"
            )
        })?;
        let _reset = self.systemctl().args(["reset-failed", &service_name]).output();
        checked(self.systemctl().args(["start", "--no-block", &service_name])).with_context(
            || {
                format!(
                    "could not start the first sync; inspect `{command} status` or remove it with `{command} uninstall`"
                )
            },
        )?;
        let linger_note = lingering_note(self.uid);
        println!(
            "Installed: {}\nInterval: {interval}s\nBinary: {}\nService: {}\nTimer: {}\nStdout: {}\nStderr: {}\nFirst sync: started now.{linger_note}",
            self.job.unit_stem(),
            binary.display(),
            self.service_path.display(),
            self.timer_path.display(),
            self.stdout.display(),
            self.stderr.display()
        );
        Ok(())
    }

    fn uninstall(&self) -> Result<()> {
        let unit_dir = self.service_path.parent().context("systemd unit path has no parent")?;
        let _lock = if unit_dir.try_exists()? { Some(lock_units(unit_dir)?) } else { None };
        let timer_name = self.job.timer_name();
        let service_name = self.job.service_name();
        let _disable = self.systemctl().args(["disable", "--now", &timer_name]).output();
        let _stop = self.systemctl().args(["stop", &service_name]).output();
        let _reset = self.systemctl().args(["reset-failed", &service_name]).output();
        for path in [&self.timer_path, &self.service_path] {
            match fs::remove_file(path) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(error.into()),
            }
        }
        checked(self.systemctl().arg("daemon-reload"))?;
        println!(
            "Not installed: {}\nLogs retained: {}",
            self.job.unit_stem(),
            self.stdout.parent().context("log path has no parent")?.display()
        );
        Ok(())
    }

    fn status(&self) -> Result<()> {
        let installed = self.service_path.try_exists()? && self.timer_path.try_exists()?;
        let timer_props = self.show(&self.job.timer_name(), &["LoadState", "ActiveState"])?;
        let loaded = timer_props.get("ActiveState").map(String::as_str) == Some("active");
        println!(
            "{}: {}\nLoaded: {}\nService: {}\nTimer: {}",
            if installed { "Installed" } else { "Not installed" },
            self.job.unit_stem(),
            if loaded { "yes" } else { "no" },
            self.service_path.display(),
            self.timer_path.display()
        );
        if loaded {
            let service_props = self.show(
                &self.job.service_name(),
                &[
                    "ActiveState",
                    "ExecMainCode",
                    "ExecMainStatus",
                    "ExecMainStartTimestampMonotonic",
                ],
            )?;
            println!("Last exit code: {}", last_exit_code_from_properties(&service_props));
        }
        if installed {
            let service_text = fs::read_to_string(&self.service_path)
                .context("cannot read scheduled sync service unit")?;
            let timer_text = fs::read_to_string(&self.timer_path)
                .context("cannot read scheduled sync timer unit")?;
            let definition = parse_rendered_units(&service_text, &timer_text)?;
            println!(
                "Interval: {}s\nBinary: {}\nBinary exists: {}",
                definition.interval,
                definition.binary,
                if Path::new(&definition.binary).try_exists()? { "yes" } else { "no" }
            );
            log_status("Stdout", &definition.stdout)?;
            log_status("Stderr", &definition.stderr)?;
        } else {
            log_status("Stdout", &self.stdout)?;
            log_status("Stderr", &self.stderr)?;
        }
        let linger_note = lingering_note(self.uid);
        if !linger_note.is_empty() {
            println!("{}", linger_note.trim_start_matches('\n'));
        }
        Ok(())
    }
}

#[cfg(target_os = "linux")]
fn lock_units(directory: &Path) -> Result<fs::File> {
    let lock = fs::File::open(directory)?;
    lock.try_lock().with_context(|| format!("cannot lock {}", directory.display()))?;
    Ok(lock)
}

#[cfg(any(target_os = "linux", test))]
fn replace_units(
    directory: &Path,
    units: [(&PathBuf, &str); 2],
    mut persist: impl FnMut(tempfile::NamedTempFile, &Path) -> Result<fs::File, tempfile::PersistError>,
    validate: impl FnOnce() -> Result<()>,
) -> Result<()> {
    let backup = tempfile::tempdir_in(directory)?;
    let mut published = Vec::new();
    let result = (|| {
        for (path, content) in units {
            let mut temporary = tempfile::NamedTempFile::new_in(directory)?;
            temporary.write_all(content.as_bytes())?;
            let saved = backup.path().join(path.file_name().context("invalid unit path")?);
            let previous = match fs::hard_link(path, &saved) {
                Ok(()) => Some(saved),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
                Err(error) => {
                    return Err(error)
                        .with_context(|| format!("cannot preserve {}", path.display()));
                }
            };
            persist(temporary, path).with_context(|| format!("cannot write {}", path.display()))?;
            published.push((path, previous));
        }
        validate()
    })();
    if let Err(error) = result {
        let mut failure = None;
        for (path, previous) in published.into_iter().rev() {
            let restored = match previous {
                Some(saved) => fs::rename(saved, path),
                None => fs::remove_file(path),
            };
            if let Err(cause) = restored {
                failure = Some(format!("cannot restore {}: {cause}", path.display()));
            }
        }
        if let Some(failure) = failure {
            return Err(error.context(format!("{failure}; backups in {}", backup.keep().display())));
        }
        return Err(error);
    }
    Ok(())
}

#[cfg(target_os = "linux")]
pub(crate) fn current_uid() -> Result<u32> {
    let output = checked(Command::new("id").arg("-u"))?;
    std::str::from_utf8(&output.stdout)?.trim().parse::<u32>().context("invalid user id")
}

#[cfg(target_os = "linux")]
fn passwd_home_dir(uid: u32) -> Option<PathBuf> {
    let content = fs::read_to_string("/etc/passwd").ok()?;
    let uid_str = uid.to_string();
    for line in content.lines() {
        let mut fields = line.split(':');
        let _name = fields.next()?;
        let _pass = fields.next()?;
        let line_uid = fields.next()?;
        let _gid = fields.next()?;
        let _gecos = fields.next()?;
        let home = fields.next()?;
        if line_uid == uid_str && !home.is_empty() {
            return Some(PathBuf::from(home));
        }
    }
    None
}

#[cfg(target_os = "linux")]
pub(crate) fn systemctl_user_command(uid: u32) -> Command {
    let mut command = Command::new("systemctl");
    command.arg("--user");
    let runtime_unset = std::env::var_os("XDG_RUNTIME_DIR").is_none_or(|value| value.is_empty());
    if runtime_unset {
        let runtime_dir = format!("/run/user/{uid}");
        let bus = Path::new(&runtime_dir).join("bus");
        if let Ok(meta) = fs::metadata(&bus) {
            use std::os::unix::fs::MetadataExt;
            if meta.uid() == uid {
                command.env("XDG_RUNTIME_DIR", runtime_dir);
            }
        }
    }
    command
}

#[cfg(target_os = "linux")]
fn ensure_systemd_version(job: Job) -> Result<()> {
    let manual = format!("recall {}", job.arguments().join(" "));
    let output = Command::new("systemctl").arg("--version").output().with_context(|| {
        format!("systemd is unavailable; schedule `{manual}` with your system scheduler")
    })?;
    if !output.status.success() {
        bail!(
            "systemd is unavailable ({}); schedule `{manual}` with your system scheduler",
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    let version = parse_systemd_version(&String::from_utf8_lossy(&output.stdout))?;
    ensure!(
        version >= MIN_SYSTEMD_VERSION,
        "systemd {MIN_SYSTEMD_VERSION} or newer is required for scheduled sync (found {version}); schedule `{manual}` with your system scheduler"
    );
    Ok(())
}

#[cfg(target_os = "linux")]
pub(crate) fn user_unit_dir(uid: u32) -> Result<PathBuf> {
    let output = checked(systemctl_user_command(uid).arg("show-environment"))
        .context("systemd user manager is unavailable")?;
    let manager_env = parse_show_environment(&String::from_utf8_lossy(&output.stdout));
    let unit_path = query_manager_unit_path(uid);
    let passwd_home = passwd_home_dir(uid)
        .or_else(crate::dirs::home_dir)
        .context("cannot determine home directory")?;
    Ok(resolve_unit_dir(unit_path.as_deref(), &manager_env, &passwd_home))
}

#[cfg(target_os = "linux")]
fn query_manager_unit_path(uid: u32) -> Option<String> {
    let output =
        systemctl_user_command(uid).args(["show", "-p", "UnitPath", "--value"]).output().ok()?;
    if output.status.success() {
        Some(String::from_utf8_lossy(&output.stdout).trim().to_string())
    } else {
        None
    }
}

#[cfg(target_os = "linux")]
fn resolve_executable() -> Result<PathBuf> {
    let actual = std::env::current_exe().context("cannot resolve Recall executable")?;
    let canonical_actual = fs::canonicalize(&actual).unwrap_or_else(|_| actual.clone());
    if let Some(arg0) = std::env::args_os().next() {
        let arg0_path = PathBuf::from(&arg0);
        let candidate = if arg0_path.components().count() > 1 {
            std::path::absolute(&arg0_path).ok()
        } else {
            std::env::var_os("PATH").and_then(|paths| {
                std::env::split_paths(&paths)
                    .map(|dir| dir.join(&arg0_path))
                    .find(|path| path.is_file())
            })
        };
        if let Some(candidate) = candidate
            && candidate.is_absolute()
            && fs::canonicalize(&candidate).ok().as_ref() == Some(&canonical_actual)
        {
            return Ok(candidate);
        }
    }
    Ok(actual)
}

#[cfg(target_os = "linux")]
fn find_git_dir() -> Option<PathBuf> {
    let paths = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&paths) {
        let candidate = dir.join("git");
        if candidate.is_file() {
            use std::os::unix::fs::PermissionsExt;
            if candidate.metadata().is_ok_and(|meta| meta.permissions().mode() & 0o111 != 0) {
                return std::path::absolute(dir).ok();
            }
        }
    }
    None
}

#[cfg(target_os = "linux")]
fn lingering_note(uid: u32) -> String {
    let headless = std::env::var_os("DISPLAY").is_none_or(|v| v.is_empty())
        && std::env::var_os("WAYLAND_DISPLAY").is_none_or(|v| v.is_empty());
    if !headless {
        return String::new();
    }
    let Ok(output) = Command::new("loginctl")
        .args(["show-user", &uid.to_string(), "-p", "Linger", "--value"])
        .output()
    else {
        return String::new();
    };
    if output.status.success() && String::from_utf8_lossy(&output.stdout).trim() == "no" {
        "\nNote: user lingering is disabled. Scheduled sync runs while you are logged in. Run `loginctl enable-linger` to keep it running after logout.".to_string()
    } else {
        String::new()
    }
}

#[cfg(target_os = "linux")]
pub(super) fn run(command: ScheduleCommands, job: Job) -> Result<()> {
    let manager = UnitManager::new(job)?;
    match command {
        ScheduleCommands::Install { interval } => manager.install(interval),
        ScheduleCommands::Uninstall => manager.uninstall(),
        ScheduleCommands::Status => manager.status(),
    }
}

#[cfg(test)]
mod tests;
