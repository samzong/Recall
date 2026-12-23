use super::{Job, ScheduleCommands, aws_environment_with, checked, command_error, log_status};
use anyhow::{Context, Result};
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

impl Job {
    fn label(self) -> &'static str {
        match self {
            Self::LocalSync => "io.github.recall-org.recall.sync",
            Self::RemoteSync => "io.github.recall-org.recall.remote-sync",
        }
    }

    fn legacy_label(self) -> &'static str {
        match self {
            Self::LocalSync => "io.github.samzong.recall.sync",
            Self::RemoteSync => "io.github.samzong.recall.remote-sync",
        }
    }
}

struct Agent {
    job: Job,
    plist: PathBuf,
    legacy_plist: PathBuf,
    stdout: PathBuf,
    stderr: PathBuf,
    domain: String,
}

impl Agent {
    fn new(job: Job) -> Result<Self> {
        let home = crate::dirs::home_dir().context("cannot determine home directory")?;
        let uid = checked(Command::new("/usr/bin/id").arg("-u"))?;
        let uid = std::str::from_utf8(&uid.stdout)?.trim().parse::<u32>()?;
        Ok(Self::for_home(job, &home, format!("gui/{uid}")))
    }

    fn for_home(job: Job, home: &Path, domain: String) -> Self {
        let launch_agents = home.join("Library/LaunchAgents");
        let logs = home.join("Library/Logs/recall");
        Self {
            job,
            plist: launch_agents.join(format!("{}.plist", job.label())),
            legacy_plist: launch_agents.join(format!("{}.plist", job.legacy_label())),
            stdout: logs.join(format!("{}.stdout.log", job.log_name())),
            stderr: logs.join(format!("{}.stderr.log", job.log_name())),
            domain,
        }
    }

    fn target_for(&self, label: &str) -> String {
        format!("{}/{label}", self.domain)
    }

    fn target(&self) -> String {
        self.target_for(self.job.label())
    }

    fn legacy_target(&self) -> String {
        self.target_for(self.job.legacy_label())
    }

    fn loaded_target(&self, target: &str) -> Result<Option<String>> {
        let output = Command::new("/bin/launchctl").args(["print", target]).output()?;
        if output.status.success() {
            Ok(Some(String::from_utf8_lossy(&output.stdout).into_owned()))
        } else if output.status.code() == Some(113) {
            Ok(None)
        } else {
            command_error("launchctl print", &output)
        }
    }

    fn loaded_job(&self) -> Result<Option<String>> {
        self.loaded_target(&self.target())
    }

    fn bootout_target(&self, target: &str) -> Result<()> {
        if self.loaded_target(target)?.is_none() {
            return Ok(());
        }
        let output = Command::new("/bin/launchctl").args(["bootout", target]).output()?;
        if !output.status.success() && output.status.code() != Some(113) {
            return command_error(&format!("launchctl bootout {target}"), &output);
        }
        let timeout = Duration::from_secs(30);
        let deadline = Instant::now() + timeout;
        while self.loaded_target(target)?.is_some() {
            anyhow::ensure!(
                Instant::now() < deadline,
                "LaunchAgent {target} is still loaded after {}s waiting for bootout",
                timeout.as_secs()
            );
            std::thread::sleep(Duration::from_millis(100));
        }
        Ok(())
    }

    fn bootout(&self) -> Result<()> {
        self.bootout_target(&self.target())
    }

    fn remove_legacy(&self) -> Result<()> {
        let legacy_exists = fs::symlink_metadata(&self.legacy_plist).is_ok();
        let legacy_target = self.legacy_target();
        let should_bootout = legacy_exists
            || self.loaded_target(&legacy_target)?.as_deref().is_some_and(|job| {
                loaded_plist_path(job).is_none_or(|path| path == self.legacy_plist)
            });
        if should_bootout {
            self.bootout_target(&legacy_target)?;
        }
        remove_plist_if_exists(&self.legacy_plist)
    }

    fn install(&self, interval: u32) -> Result<()> {
        let binary = std::env::current_exe().context("cannot resolve Recall executable")?;
        let environment = job_environment(self.job)?;
        let plist =
            render_plist(self.job, &binary, interval, &self.stdout, &self.stderr, &environment)?;
        let command = self.job.command();
        let label = self.job.label();
        let directory = self.plist.parent().context("LaunchAgent path has no parent")?;
        fs::create_dir_all(directory)?;
        fs::create_dir_all(self.stdout.parent().context("log path has no parent")?)?;
        let mut temporary = tempfile::NamedTempFile::new_in(directory)?;
        temporary.write_all(plist.as_bytes())?;
        checked(Command::new("/usr/bin/plutil").arg("-lint").arg(temporary.path()))?;
        self.remove_legacy()?;
        self.bootout()?;
        temporary.persist(&self.plist).context("cannot write LaunchAgent plist")?;
        checked(Command::new("/bin/launchctl").args(["bootstrap", &self.domain]).arg(&self.plist))
            .with_context(|| format!("could not load {}; inspect `{command} status` or remove it with `{command} uninstall`", self.plist.display()))?;
        anyhow::ensure!(self.loaded_job()?.is_some(), "LaunchAgent was not loaded after bootstrap");
        checked(Command::new("/bin/launchctl").args(["kickstart", &self.target()]))
            .with_context(|| format!("could not start the first sync; inspect `{command} status` or remove it with `{command} uninstall`"))?;
        println!(
            "Installed: {label}\nInterval: {interval}s\nBinary: {}\nPlist: {}\nStdout: {}\nStderr: {}\nFirst sync: started now; macOS may ask for access to multiple folders in sequence (Documents, Downloads, Desktop, or other volumes). Click Allow within {} seconds for each prompt; if the first sync fails, rerun `{command} install`.",
            binary.display(),
            self.plist.display(),
            self.stdout.display(),
            self.stderr.display(),
            crate::repo_identity::GIT_METADATA_PROBE_TIMEOUT.as_secs()
        );
        Ok(())
    }

    fn uninstall(&self) -> Result<()> {
        self.bootout()?;
        remove_plist_if_exists(&self.plist)?;
        self.remove_legacy()?;
        println!(
            "Not installed: {}\nLogs retained: {}",
            self.job.label(),
            self.stdout.parent().context("log path has no parent")?.display()
        );
        Ok(())
    }

    fn status(&self) -> Result<()> {
        let job = self.loaded_job()?;
        let installed = self.plist.try_exists()?;
        println!(
            "{}: {}\nLoaded: {}\nPlist: {}",
            if installed { "Installed" } else { "Not installed" },
            self.job.label(),
            if job.is_some() { "yes" } else { "no" },
            self.plist.display()
        );
        if let Some(job) = job {
            println!("Last exit code: {}", last_exit_code(&job).unwrap_or("unavailable"));
        }
        if installed {
            let output = checked(
                Command::new("/usr/bin/plutil")
                    .args(["-convert", "json", "-o", "-"])
                    .arg(&self.plist),
            )?;
            let definition: Definition = serde_json::from_slice(&output.stdout)
                .context("cannot read scheduled sync configuration")?;
            let binary =
                definition.program_arguments.first().context("LaunchAgent has no binary path")?;
            println!(
                "Interval: {}s\nBinary: {binary}\nBinary exists: {}",
                definition.start_interval,
                if Path::new(binary).try_exists()? { "yes" } else { "no" }
            );
            log_status("Stdout", &definition.standard_out_path)?;
            log_status("Stderr", &definition.standard_error_path)?;
        } else {
            log_status("Stdout", &self.stdout)?;
            log_status("Stderr", &self.stderr)?;
        }
        Ok(())
    }
}

fn remove_plist_if_exists(path: &Path) -> Result<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

fn loaded_plist_path(job: &str) -> Option<&Path> {
    job.lines().find_map(|line| line.trim().strip_prefix("path = ").map(Path::new))
}

fn last_exit_code(job: &str) -> Option<&str> {
    job.lines().find_map(|line| line.trim().strip_prefix("last exit code = "))
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Definition {
    program_arguments: Vec<String>,
    start_interval: u32,
    standard_out_path: PathBuf,
    standard_error_path: PathBuf,
}

pub(crate) fn xml_path(path: &Path) -> Result<String> {
    let text = path.to_str().context("LaunchAgent paths must be valid UTF-8")?;
    xml_text(text)
}

fn xml_text(text: &str) -> Result<String> {
    anyhow::ensure!(
        text.chars()
            .all(|c| matches!(c, '\t' | '\n' | '\r')
                || (c >= ' ' && c != '\u{fffe}' && c != '\u{ffff}')),
        "LaunchAgent value contains a character unsupported by XML"
    );
    Ok(text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('\r', "&#13;"))
}

fn job_environment(job: Job) -> Result<BTreeMap<&'static str, String>> {
    let home = crate::dirs::home_dir().context("cannot determine home directory")?;
    job_environment_with(job, &home, |name| std::env::var_os(name))
}

fn job_environment_with(
    job: Job,
    home: &Path,
    variable: impl Fn(&str) -> Option<OsString>,
) -> Result<BTreeMap<&'static str, String>> {
    let mut environment = BTreeMap::from([(
        "HOME",
        home.to_str().context("home directory must be valid UTF-8")?.to_string(),
    )]);
    environment.insert(
        "PATH",
        "/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin".to_string(),
    );
    if job == Job::RemoteSync {
        environment.extend(aws_environment_with(home, variable)?);
    }
    Ok(environment)
}

fn render_plist(
    job: Job,
    binary: &Path,
    interval: u32,
    stdout: &Path,
    stderr: &Path,
    environment: &BTreeMap<&str, String>,
) -> Result<String> {
    anyhow::ensure!(binary.is_absolute(), "Recall executable path must be absolute");
    let binary = xml_path(binary)?;
    let stdout = xml_path(stdout)?;
    let stderr = xml_path(stderr)?;
    let label = job.label();
    let mut arguments = String::new();
    for arg in job.arguments() {
        arguments.push_str("<string>");
        arguments.push_str(arg);
        arguments.push_str("</string>");
    }
    let values = environment
        .iter()
        .map(|(name, value)| Ok(format!("<key>{name}</key><string>{}</string>", xml_text(value)?)))
        .collect::<Result<String>>()?;
    let environment = format!("    <key>EnvironmentVariables</key><dict>{values}</dict>\n");
    Ok(format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key><string>{label}</string>
    <key>ProgramArguments</key>
    <array><string>{binary}</string>{arguments}</array>
{environment}    <key>StartInterval</key><integer>{interval}</integer>
    <key>KeepAlive</key><false/>
    <key>StandardOutPath</key><string>{stdout}</string>
    <key>StandardErrorPath</key><string>{stderr}</string>
    <key>Umask</key><integer>63</integer>
</dict>
</plist>
"#
    ))
}

pub(super) fn run(command: ScheduleCommands, job: Job) -> Result<()> {
    let agent = Agent::new(job)?;
    match command {
        ScheduleCommands::Install { interval } => agent.install(interval),
        ScheduleCommands::Uninstall => agent.uninstall(),
        ScheduleCommands::Status => agent.status(),
    }
}

#[cfg(test)]
mod tests;
