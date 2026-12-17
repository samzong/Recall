use std::collections::BTreeMap;
use std::fs;
use std::io::{ErrorKind, Write};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};

use super::{Job, Status};
use crate::schedule::checked;
use crate::schedule::linux::{
    current_uid, systemctl_user_command, units::escape_systemd_quoted, user_unit_dir,
};

struct Unit {
    uid: u32,
    name: String,
    path: PathBuf,
    exec: String,
}

fn quoted(path: &Path, argument: bool) -> Result<String> {
    ensure!(path.is_absolute(), "Expected an absolute path: {}", path.display());
    escape_systemd_quoted(None, path.to_str().context("Invalid UTF-8 service path")?, argument)
}

impl Unit {
    fn new(job: &Job) -> Result<Self> {
        let uid = current_uid()?;
        let name = format!("{}.service", job.id);
        let path = user_unit_dir(uid)?.join(&name);
        let exec = format!(
            "ExecStart={} --recall-service-run {} {}",
            quoted(&job.binary, false)?,
            quoted(&job.launch, true)?,
            quoted(&job.core, true)?
        );
        Ok(Self { uid, name, path, exec })
    }

    fn install(&self, job: &Job) -> Result<()> {
        let mut env = String::new();
        for (key, path) in [
            ("HOME", dirs::home_dir()),
            ("XDG_CONFIG_HOME", dirs::config_dir()),
            ("XDG_DATA_HOME", dirs::data_dir()),
            ("XDG_STATE_HOME", dirs::state_dir()),
        ] {
            let path = path.with_context(|| format!("Cannot resolve {key}"))?;
            let value = path.to_str().with_context(|| format!("Invalid UTF-8 in {key}"))?;
            env.push_str(&format!(
                "Environment={}\n",
                escape_systemd_quoted(Some(key), value, false)?
            ));
        }
        let dir = self.path.parent().context("Missing user unit directory")?;
        fs::create_dir_all(dir)?;
        let mut file = tempfile::NamedTempFile::new_in(dir)?;
        let ready = quoted(&job.launch.join("ready"), true)?;
        let stop = quoted(&job.launch.join("stop"), true)?;
        writeln!(
            file,
            "[Unit]
Description=Recall extension service
StartLimitIntervalSec=120
StartLimitBurst=4

[Service]
Type=exec
ExecCondition=/usr/bin/test ! -e {stop}
ExecStartPre=/bin/rm -f -- {ready}
{env}{}
UMask=0077
Restart=on-failure
RestartSec=5
KillMode=control-group
TimeoutStopSec=10

[Install]
WantedBy=default.target",
            self.exec
        )?;
        file.as_file().sync_all()?;
        file.persist_noclobber(&self.path)
            .with_context(|| format!("Cannot create {}", self.path.display()))?;
        Ok(())
    }

    fn run(&self, args: &[&str]) -> Result<String> {
        let output = checked(systemctl_user_command(self.uid).args(args))
            .with_context(|| format!("systemctl --user {} for {}", args[0], self.name))?;
        Ok(String::from_utf8(output.stdout)?)
    }

    fn inspect(&self) -> Result<Snapshot> {
        let output = self.run(&[
            "show", &self.name, "--all",
            "--property=LoadState,ActiveState,MainPID,UnitFileState,ControlGroup,FragmentPath,DropInPaths,NeedDaemonReload,ExecCondition",
        ])?;
        let props: BTreeMap<_, _> =
            output.lines().filter_map(|line| line.split_once('=')).collect();
        let get = |key: &str| {
            props.get(key).copied().with_context(|| format!("Missing {key} for {}", self.name))
        };
        let missing = get("LoadState")? == "not-found";
        let pid = get("MainPID")?.parse::<u32>()?;
        let active_state = get("ActiveState")?;
        let active = !matches!(active_state, "inactive" | "failed");
        if !missing || active || pid != 0 {
            ensure!(
                Path::new(get("FragmentPath")?) == self.path
                    && get("DropInPaths")?.is_empty()
                    && fs::read_to_string(&self.path)
                        .with_context(|| format!("Cannot read {}", self.path.display()))?
                        .lines()
                        .any(|line| line == self.exec),
                "Conflicting systemd unit for {}",
                self.name
            );
        }
        Ok(Snapshot {
            enabled: get("UnitFileState")? == "enabled",
            runtime: get("UnitFileState")? == "enabled-runtime",
            loaded: get("LoadState")? == "loaded"
                && get("NeedDaemonReload")? == "no"
                && props.get("ExecCondition").is_some_and(|value| !value.is_empty()),
            pid: (pid != 0).then_some(pid),
            group: get("ControlGroup")?.to_owned(),
            active,
            failed: active_state == "failed",
            missing,
        })
    }
}

struct Snapshot {
    enabled: bool,
    runtime: bool,
    loaded: bool,
    pid: Option<u32>,
    group: String,
    active: bool,
    failed: bool,
    missing: bool,
}

fn worker_matches(pid: u32, job: &Job) -> Result<bool> {
    let path = format!("/proc/{pid}/cmdline");
    let args = match fs::read(&path) {
        Ok(data) => data,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e).with_context(|| format!("Cannot inspect {path}")),
    };
    let parts: Vec<_> = args.split(|b| *b == 0).collect();
    Ok(parts.ends_with(&[
        job.binary.as_os_str().as_bytes(),
        b"--recall-service-run",
        job.launch.as_os_str().as_bytes(),
        job.core.as_os_str().as_bytes(),
        b"",
    ]))
}

fn group_empty(group: &str) -> Result<bool> {
    if group.is_empty() {
        return Ok(true);
    }
    let root = Path::new("/sys/fs/cgroup");
    ensure!(
        root.join("cgroup.controllers").try_exists()?,
        "Cannot verify {group} without cgroup v2"
    );
    let path = root.join(group.trim_start_matches('/')).join("cgroup.events");
    match fs::read_to_string(&path) {
        Ok(events) => Ok(events.lines().any(|line| line == "populated 0")),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(true),
        Err(e) => Err(e).with_context(|| format!("Cannot read {}", path.display())),
    }
}

pub(super) fn available(job: &Job) -> Result<()> {
    let unit = Unit::new(job)?;
    ensure!(unit.inspect()?.missing, "Unit {} already exists", unit.name);
    ensure!(
        Path::new("/sys/fs/cgroup/cgroup.controllers").try_exists()?,
        "Recall services require cgroup v2"
    );
    ensure!(!unit.path.try_exists()?, "Unit {} already exists", unit.path.display());
    Ok(())
}

pub(super) fn register(job: &Job) -> Result<()> {
    let unit = Unit::new(job)?;
    unit.install(job)?;
    unit.run(&["daemon-reload"])?;
    ensure!(
        unit.inspect()?.loaded,
        "Cannot load {} with ExecCondition. Recall services require systemd 243 or newer.",
        unit.path.display()
    );
    unit.run(&["enable", &unit.name])?;
    unit.run(&["start", &unit.name])?;
    Ok(())
}

pub(super) fn status(job: &Job) -> Result<Status> {
    let state = Unit::new(job)?.inspect()?;
    let matches = state.loaded
        && match state.pid {
            Some(pid) => worker_matches(pid, job)?,
            None => true,
        };
    Ok(Status { enabled: state.enabled, pid: state.pid, matches, stale: false })
}

pub(super) fn unregister(job: &Job) -> Result<()> {
    let unit = Unit::new(job)?;
    let mut state = unit.inspect()?;
    if state.missing && unit.path.try_exists()? {
        unit.run(&["daemon-reload"])?;
        state = unit.inspect()?;
    }
    if state.missing {
        ensure!(!unit.path.try_exists()?, "Cannot identify {}", unit.path.display());
        return Ok(());
    }
    let deadline = Instant::now() + Duration::from_secs(20);
    let group = state.group.clone();
    if state.enabled {
        unit.run(&["disable", &unit.name])?;
        state = unit.inspect()?;
    }
    if state.runtime {
        unit.run(&["disable", "--runtime", &unit.name])?;
        state = unit.inspect()?;
    }
    while state.active || state.pid.is_some() || !group_empty(&group)? {
        ensure!(Instant::now() < deadline, "Processes still active for {}", unit.name);
        thread::sleep(Duration::from_millis(200));
        state = unit.inspect()?;
    }
    ensure!(!state.enabled && !state.runtime, "Could not disable {}", unit.name);
    if state.failed {
        unit.run(&["reset-failed", &unit.name])?;
    }
    fs::remove_file(&unit.path)
        .with_context(|| format!("Cannot remove {}", unit.path.display()))?;
    unit.run(&["daemon-reload"])?;
    Ok(())
}
