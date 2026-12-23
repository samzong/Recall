use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::process::Command;
use std::time::{Duration, Instant};

use super::{Job, Status};
use crate::schedule::{checked, command_error, macos::xml_path};
use anyhow::{Context, Result, ensure};

struct Agent<'a> {
    job: &'a Job,
    domain: String,
    plist: PathBuf,
    home: PathBuf,
}

impl<'a> Agent<'a> {
    fn new(job: &'a Job) -> Result<Self> {
        let home = crate::dirs::home_dir().context("Cannot determine the home directory")?;
        let uid = checked(Command::new("/usr/bin/id").arg("-u"))?;
        let uid = std::str::from_utf8(&uid.stdout)?.trim().parse::<u32>()?;
        let plist = home.join("Library/LaunchAgents").join(format!("{}.plist", job.id));
        Ok(Self { job, domain: format!("gui/{uid}"), plist, home })
    }

    fn target(&self) -> String {
        format!("{}/{}", self.domain, self.job.id)
    }

    fn definition(&self) -> Result<String> {
        let id = &self.job.id;
        let binary = xml_path(&self.job.binary)?;
        let launch = xml_path(&self.job.launch)?;
        let core = xml_path(&self.job.core)?;
        let home = xml_path(&self.home)?;
        Ok(format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0">
<dict>
<key>Label</key><string>{id}</string>
<key>ProgramArguments</key><array>
<string>{binary}</string><string>--recall-service-run</string>
<string>{launch}</string><string>{core}</string>
</array>
<key>EnvironmentVariables</key><dict><key>HOME</key><string>{home}</string></dict>
<key>RunAtLoad</key><true/>
<key>KeepAlive</key><dict><key>SuccessfulExit</key><false/></dict>
<key>ThrottleInterval</key><integer>30</integer>
<key>Umask</key><integer>63</integer>
</dict>
</plist>
"#
        ))
    }

    fn loaded(&self) -> Result<Option<String>> {
        let output = Command::new("/bin/launchctl").args(["print", &self.target()]).output()?;
        match output.status.code() {
            Some(113) => Ok(None),
            Some(0) => Ok(Some(String::from_utf8(output.stdout)?)),
            _ => command_error("launchctl print", &output),
        }
    }

    fn inspect(&self) -> Result<Status> {
        let loaded = self.loaded()?;
        let present = self.plist.try_exists()?;
        let installed = present && fs::read_to_string(&self.plist)? == self.definition()?;
        let mut matches = installed || !present;
        let mut pid = None;
        if let Some(text) = &loaded {
            let field = |key: &str| text.lines().find_map(|line| line.trim().strip_prefix(key));
            pid = field("pid = ").map(str::parse).transpose()?;
            matches &= field("program = ") == self.job.binary.to_str()
                && text.lines().any(|line| Some(line.trim()) == self.job.launch.to_str())
                && text.lines().any(|line| Some(line.trim()) == self.job.core.to_str());
        }
        let output =
            checked(Command::new("/bin/launchctl").args(["print-disabled", &self.domain]))?;
        let disabled = String::from_utf8_lossy(&output.stdout)
            .lines()
            .any(|line| line.trim() == format!("\"{}\" => disabled", self.job.id));
        Ok(Status { enabled: installed && !disabled, pid, matches, stale: false })
    }
}

pub(super) fn available(job: &Job) -> Result<()> {
    let agent = Agent::new(job)?;
    ensure!(agent.loaded()?.is_none(), "LaunchAgent {} already exists", job.id);
    ensure!(!agent.plist.try_exists()?, "LaunchAgent {} already exists", agent.plist.display());
    Ok(())
}

pub(super) fn register(job: &Job) -> Result<()> {
    let agent = Agent::new(job)?;
    let dir = agent.plist.parent().context("Missing LaunchAgents directory")?;
    fs::create_dir_all(dir)?;
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    file.write_all(agent.definition()?.as_bytes())?;
    checked(Command::new("/usr/bin/plutil").arg("-lint").arg(file.path()))?;
    file.persist_noclobber(&agent.plist)?;
    if !agent.inspect()?.enabled {
        checked(Command::new("/bin/launchctl").args(["enable", &agent.target()]))?;
    }
    checked(Command::new("/bin/launchctl").args(["bootstrap", &agent.domain]).arg(&agent.plist))?;
    Ok(())
}

pub(super) fn status(job: &Job) -> Result<Status> {
    Agent::new(job)?.inspect()
}

fn group_alive(pid: u32) -> Result<bool> {
    let output = checked(Command::new("/bin/ps").args(["-axo", "pgid="]))?;
    Ok(std::str::from_utf8(&output.stdout)?
        .lines()
        .any(|line| line.trim().parse::<u32>() == Ok(pid)))
}

pub(super) fn unregister(job: &Job) -> Result<()> {
    let agent = Agent::new(job)?;
    let status = agent.inspect()?;
    ensure!(
        status.matches,
        "LaunchAgent {} does not match {}. Inspect {}.",
        job.id,
        job.binary.display(),
        agent.plist.display()
    );
    super::super::remove_if_exists(&agent.plist)?;
    let group = status
        .pid
        .or_else(|| fs::read_to_string(job.launch.join("ready")).ok()?.trim().parse().ok());
    let deadline = Instant::now() + Duration::from_secs(20);
    while agent.inspect()?.pid.is_some() {
        ensure!(
            Instant::now() < deadline,
            "Worker {} is still active. Retry after it exits.",
            job.binary.display()
        );
        std::thread::sleep(Duration::from_millis(150));
    }
    if agent.loaded()?.is_some() {
        let output = Command::new("/bin/launchctl").args(["bootout", &agent.target()]).output()?;
        if !output.status.success() && output.status.code() != Some(113) {
            return command_error("launchctl bootout", &output);
        }
    }
    while agent.loaded()?.is_some() || group.map(group_alive).transpose()?.unwrap_or(false) {
        ensure!(
            Instant::now() < deadline,
            "LaunchAgent {} or its children are still active. Retry after they exit.",
            job.id
        );
        std::thread::sleep(Duration::from_millis(150));
    }
    Ok(())
}
