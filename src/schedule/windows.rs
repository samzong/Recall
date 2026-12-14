mod xml;

#[cfg(target_os = "windows")]
use super::{
    Job, ScheduleCommands, ScheduledRunArgs, aws_environment_with, checked, command_error,
    log_status,
};
#[cfg(target_os = "windows")]
use anyhow::{Context, Result, ensure};
#[cfg(target_os = "windows")]
use serde::{Deserialize, Serialize};
#[cfg(target_os = "windows")]
use std::collections::BTreeMap;
#[cfg(target_os = "windows")]
use std::fs::{self, OpenOptions};
#[cfg(target_os = "windows")]
use std::io::Write;
#[cfg(target_os = "windows")]
use std::path::{Path, PathBuf};
#[cfg(target_os = "windows")]
use std::process::{Command, Stdio};
#[cfg(target_os = "windows")]
use std::time::Duration;
#[cfg(target_os = "windows")]
use xml::{
    MAX_WINDOWS_INTERVAL_SECONDS, ParsedTask, parse_task_xml, render_task_xml, runner_arguments,
};

#[cfg(target_os = "windows")]
#[derive(Serialize, Deserialize)]
struct RunState {
    last_exit_code: i32,
}

#[cfg(target_os = "windows")]
struct TaskManager {
    job: Job,
    sid: String,
    task_name: String,
    schtasks: PathBuf,
    conhost: PathBuf,
    stdout: PathBuf,
    stderr: PathBuf,
    state_path: PathBuf,
}

#[cfg(target_os = "windows")]
impl TaskManager {
    fn new(job: Job) -> Result<Self> {
        let system_root = std::env::var_os("SystemRoot")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
        let system32 = system_root.join("System32");
        let sid = current_user_sid(&system32.join("whoami.exe"))?;
        let base =
            dirs::data_local_dir().context("cannot determine local data directory")?.join("recall");
        let logs = base.join("logs");
        let schedules = base.join("schedules");
        Ok(Self {
            job,
            task_name: job.task_name(&sid),
            sid,
            schtasks: system32.join("schtasks.exe"),
            conhost: system32.join("conhost.exe"),
            stdout: logs.join(format!("{}.stdout.log", job.log_name())),
            stderr: logs.join(format!("{}.stderr.log", job.log_name())),
            state_path: schedules.join(format!("{}.state.json", job.log_name())),
        })
    }

    fn task_exists(&self) -> Result<bool> {
        let output = Command::new(&self.schtasks)
            .args(["/Query", "/TN", &self.task_name])
            .output()
            .with_context(|| format!("cannot run {}", self.schtasks.display()))?;
        if output.status.success() {
            return Ok(true);
        }
        let csv_output = Command::new(&self.schtasks)
            .args(["/Query", "/FO", "CSV", "/NH"])
            .output()
            .with_context(|| format!("cannot run {}", self.schtasks.display()))?;
        if !csv_output.status.success() {
            return command_error("schtasks /Query", &csv_output);
        }
        let expected = format!("\\{}", self.task_name);
        let listed = String::from_utf8_lossy(&csv_output.stdout).lines().any(|line| {
            line.split(',')
                .next()
                .map(|field| field.trim().trim_matches('"') == expected)
                .unwrap_or(false)
        });
        if listed { command_error("schtasks /Query /TN", &output) } else { Ok(false) }
    }

    fn query_task_xml(&self) -> Result<ParsedTask> {
        let output =
            checked(Command::new(&self.schtasks).args(["/Query", "/TN", &self.task_name, "/XML"]))?;
        parse_task_xml(&output.stdout)
    }

    fn install(&self, interval: u32) -> Result<()> {
        ensure!(
            (60..=MAX_WINDOWS_INTERVAL_SECONDS).contains(&interval),
            "Windows Task Scheduler supports intervals from 60s to 31 days ({MAX_WINDOWS_INTERVAL_SECONDS}s)"
        );
        let binary = std::env::current_exe().context("cannot resolve Recall executable")?;
        let home = dirs::home_dir().context("cannot determine home directory")?;
        let aws = if self.job == Job::RemoteSync {
            aws_environment_with(&home, |name| std::env::var_os(name))?
        } else {
            BTreeMap::new()
        };
        let runner_args = runner_arguments(&binary, self.job, &aws)?;
        let start_boundary = chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string();
        let xml_bytes = render_task_xml(
            &self.sid,
            current_logon_type(),
            &start_boundary,
            interval,
            &self.conhost,
            &runner_args,
        )?;
        let logs_dir = self.stdout.parent().context("log path has no parent")?;
        let schedules_dir = self.state_path.parent().context("schedule path has no parent")?;
        fs::create_dir_all(logs_dir)?;
        fs::create_dir_all(schedules_dir)?;
        if self.task_exists()? {
            let _ = Command::new(&self.schtasks).args(["/End", "/TN", &self.task_name]).output();
        }
        let mut temporary = tempfile::NamedTempFile::new_in(schedules_dir)?;
        temporary.write_all(&xml_bytes)?;
        temporary.flush()?;
        let xml_path = temporary.into_temp_path();
        checked(
            Command::new(&self.schtasks)
                .args(["/Create", "/TN", &self.task_name, "/XML"])
                .arg(&*xml_path)
                .arg("/F"),
        )?;
        drop(xml_path);
        match fs::remove_file(&self.state_path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        ensure!(
            self.task_exists()?,
            "scheduled task {} was not registered after creation",
            self.task_name
        );
        checked(Command::new(&self.schtasks).args(["/Run", "/TN", &self.task_name]))?;
        println!(
            "Installed: {}\nInterval: {interval}s\nBinary: {}\nStdout: {}\nStderr: {}\nFirst sync: started now.",
            self.task_name,
            binary.display(),
            self.stdout.display(),
            self.stderr.display()
        );
        Ok(())
    }

    fn uninstall(&self) -> Result<()> {
        if self.task_exists()? {
            let _ = Command::new(&self.schtasks)
                .args(["/Change", "/TN", &self.task_name, "/DISABLE"])
                .output();
            let _ = Command::new(&self.schtasks).args(["/End", "/TN", &self.task_name]).output();
            checked(Command::new(&self.schtasks).args(["/Delete", "/TN", &self.task_name, "/F"]))?;
        }
        match fs::remove_file(&self.state_path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        println!(
            "Not installed: {}\nLogs retained: {}",
            self.task_name,
            self.stdout.parent().unwrap().display()
        );
        Ok(())
    }

    fn status(&self) -> Result<()> {
        let installed = self.task_exists()?;
        let parsed = if installed { self.query_task_xml().ok() } else { None };
        let loaded =
            if installed { parsed.as_ref().map(|t| t.enabled).unwrap_or(true) } else { false };
        println!(
            "{}: {}\nLoaded: {}",
            if installed { "Installed" } else { "Not installed" },
            self.task_name,
            if loaded { "yes" } else { "no" }
        );
        if installed {
            let last_exit = match fs::read_to_string(&self.state_path) {
                Ok(text) => serde_json::from_str::<RunState>(&text)
                    .map(|state| state.last_exit_code.to_string())
                    .unwrap_or_else(|_| "unavailable".to_string()),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    "(never exited)".to_string()
                }
                Err(error) => return Err(error.into()),
            };
            println!("Last exit code: {last_exit}");
            if let Some(task) = parsed {
                println!(
                    "Interval: {}s\nBinary: {}\nBinary exists: {}",
                    task.interval,
                    task.binary,
                    if Path::new(&task.binary).try_exists()? { "yes" } else { "no" }
                );
            } else {
                println!("Interval: unavailable");
            }
        }
        log_status("Stdout", &self.stdout)?;
        log_status("Stderr", &self.stderr)?;
        Ok(())
    }
}

#[cfg(target_os = "windows")]
fn current_logon_type() -> &'static str {
    unsafe extern "system" {
        fn ProcessIdToSessionId(dwProcessId: u32, pSessionId: *mut u32) -> i32;
    }
    let mut session_id = 1u32;
    let ok = unsafe { ProcessIdToSessionId(std::process::id(), &mut session_id) };
    if ok != 0 && session_id == 0 { "S4U" } else { "InteractiveToken" }
}

#[cfg(target_os = "windows")]
fn current_user_sid(whoami: &Path) -> Result<String> {
    let output = checked(Command::new(whoami).args(["/user", "/fo", "csv", "/nh"]))?;
    let line = String::from_utf8_lossy(&output.stdout);
    let sid = line
        .trim()
        .rsplit(',')
        .next()
        .map(|value| value.trim().trim_matches('"'))
        .context("whoami did not report a user SID")?;
    ensure!(
        !sid.is_empty() && sid.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'),
        "unexpected user SID from whoami: {sid}"
    );
    Ok(sid.to_string())
}

#[cfg(target_os = "windows")]
fn write_run_state(schedules_dir: &Path, state_path: &Path, code: i32) -> Result<()> {
    let payload = serde_json::to_vec(&RunState { last_exit_code: code })?;
    let mut last_error = None;
    for attempt in 0..5 {
        let mut temporary = tempfile::NamedTempFile::new_in(schedules_dir)?;
        temporary.write_all(&payload)?;
        temporary.flush()?;
        match temporary.persist(state_path) {
            Ok(_) => return Ok(()),
            Err(error) => {
                last_error = Some(error.error);
                if attempt < 4 {
                    std::thread::sleep(Duration::from_millis(25));
                }
            }
        }
    }
    Err(last_error.unwrap().into())
}

#[cfg(target_os = "windows")]
pub(super) fn run_scheduled(args: ScheduledRunArgs) -> Result<()> {
    let job = Job::from_runner_name(&args.job)?;
    let base =
        dirs::data_local_dir().context("cannot determine local data directory")?.join("recall");
    let logs = base.join("logs");
    let schedules = base.join("schedules");
    fs::create_dir_all(&logs)?;
    fs::create_dir_all(&schedules)?;
    let stdout_file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(logs.join(format!("{}.stdout.log", job.log_name())))?;
    let stderr_file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(logs.join(format!("{}.stderr.log", job.log_name())))?;
    let binary = std::env::current_exe().context("cannot resolve Recall executable")?;
    let mut command = Command::new(&binary);
    command
        .args(job.arguments())
        .stdin(Stdio::null())
        .stdout(Stdio::from(stdout_file))
        .stderr(Stdio::from(stderr_file));
    for name in [
        "AWS_ACCESS_KEY_ID",
        "AWS_SECRET_ACCESS_KEY",
        "AWS_SESSION_TOKEN",
        "AWS_PROFILE",
        "AWS_DEFAULT_PROFILE",
        "AWS_SHARED_CREDENTIALS_FILE",
        "AWS_CONFIG_FILE",
    ] {
        command.env_remove(name);
    }
    if job == Job::RemoteSync {
        if let Some(value) = args.aws_profile {
            command.env("AWS_PROFILE", value);
        }
        if let Some(value) = args.aws_default_profile {
            command.env("AWS_DEFAULT_PROFILE", value);
        }
        if let Some(value) = args.aws_shared_credentials_file {
            command.env("AWS_SHARED_CREDENTIALS_FILE", value);
        }
        if let Some(value) = args.aws_config_file {
            command.env("AWS_CONFIG_FILE", value);
        }
    }
    let status = command.status().with_context(|| format!("cannot start {}", binary.display()))?;
    let code = status.code().unwrap_or(1);
    let state_path = schedules.join(format!("{}.state.json", job.log_name()));
    write_run_state(&schedules, &state_path, code)?;
    if code != 0 {
        std::process::exit(code);
    }
    Ok(())
}

#[cfg(target_os = "windows")]
pub(super) fn run(command: ScheduleCommands, job: Job) -> Result<()> {
    let manager = TaskManager::new(job)?;
    match command {
        ScheduleCommands::Install { interval } => manager.install(interval),
        ScheduleCommands::Uninstall => manager.uninstall(),
        ScheduleCommands::Status => manager.status(),
    }
}

#[cfg(test)]
mod tests;
