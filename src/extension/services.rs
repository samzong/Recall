use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::{
    ExtensionManifest, InstalledState, Source, extension_root, load_installed_state,
    package_binary_path, semver_key, source, transport, validate_extension_name,
};

#[cfg(target_os = "macos")]
#[path = "services/macos.rs"]
mod platform;
#[cfg(target_os = "linux")]
#[path = "services/linux.rs"]
mod platform;
#[cfg(windows)]
#[path = "services/windows.rs"]
mod platform;

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
mod platform {
    use super::*;
    pub(super) fn available(_: &Job) -> Result<()> {
        bail!("Unsupported service platform")
    }
    pub(super) fn register(_: &Job) -> Result<()> {
        bail!("Unsupported service platform")
    }
    pub(super) fn status(_: &Job) -> Result<Status> {
        bail!("Unsupported service platform")
    }
    pub(super) fn unregister(_: &Job) -> Result<()> {
        bail!("Unsupported service platform")
    }
}

#[derive(clap::Subcommand)]
pub(crate) enum Action {
    #[command(about = "List installed extension services")]
    List,
    #[command(about = "Show the version, sign-in setting and worker status")]
    Info { name: String },
    #[command(about = "Start the service now and at sign-in")]
    Start { name: String },
    #[command(about = "Stop the service and remove its sign-in registration")]
    Stop { name: String },
    #[command(about = "Restart the service now and start it at sign-in")]
    Restart { name: String },
}

#[derive(Default, Deserialize)]
struct Status {
    enabled: bool,
    pid: Option<u32>,
    matches: bool,
    stale: bool,
}

struct Job {
    id: String,
    binary: PathBuf,
    launch: PathBuf,
    core: PathBuf,
}

#[derive(Deserialize, Serialize)]
struct Registration {
    version: String,
    source: Source,
    generation: String,
    core: PathBuf,
}

pub(super) fn directory(root: &Path, name: &str) -> PathBuf {
    root.join("services").join(name)
}

pub(super) fn install_manifest(
    root: &Path,
    name: &str,
    binary: &Path,
) -> Result<ExtensionManifest> {
    let output = transport::manifest_output(binary, Some(&directory(root, name)))?;
    serde_json::from_slice(&output).context("invalid extension manifest JSON")
}

pub(super) fn declared(binary: &Path) -> Result<bool> {
    let path = binary.with_file_name("manifest.json");
    if !path.try_exists()? {
        return Ok(false);
    }
    let bytes = fs::read(&path).with_context(|| format!("Cannot read {}", path.display()))?;
    Ok(serde_json::from_slice::<ExtensionManifest>(&bytes)
        .is_ok_and(|manifest| manifest.service_version == Some(1)))
}

impl Registration {
    fn read(root: &Path, name: &str) -> Result<Option<Self>> {
        let path = directory(root, name).join("registration.json");
        if !path.try_exists()? {
            return Ok(None);
        }
        let record: Self = serde_json::from_slice(&fs::read(&path)?)
            .with_context(|| format!("Cannot read {}", path.display()))?;
        semver_key(&record.version)?;
        Uuid::parse_str(&record.generation)?;
        ensure!(record.core.is_absolute(), "Invalid Core path in {}", path.display());
        Ok(Some(record))
    }

    fn job(&self, root: &Path, name: &str) -> Job {
        let dir = directory(root, name);
        let hash = format!("{:x}", Sha256::digest(dir.as_os_str().as_encoded_bytes()));
        Job {
            id: format!("io.recall.service.{}", &hash[..24]),
            binary: package_binary_path(root, name, &self.version),
            launch: dir.join(&self.generation),
            core: self.core.clone(),
        }
    }
}

impl Job {
    fn ready(&self, status: &Status) -> bool {
        status.matches
            && !status.stale
            && status.pid.is_some_and(|pid| {
                pid != 0
                    && fs::read_to_string(self.launch.join("ready"))
                        .is_ok_and(|s| s.trim() == pid.to_string())
            })
            && !self.launch.join("stop").try_exists().unwrap_or(true)
    }

    fn launch(&self) -> Result<()> {
        platform::register(self)?;
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            let status = platform::status(self)?;
            if status.enabled && self.ready(&status) {
                return Ok(());
            }
            ensure!(
                Instant::now() < deadline,
                "The worker did not report readiness within 15 seconds."
            );
            std::thread::sleep(Duration::from_millis(200));
        }
    }
}

pub(super) fn stop(root: &Path, name: &str) -> Result<()> {
    if let Some(record) = Registration::read(root, name)? {
        let job = record.job(root, name);
        fs::create_dir_all(&job.launch)?;
        fs::write(job.launch.join("stop"), [])?;
        platform::unregister(&job)?;
        fs::remove_file(directory(root, name).join("registration.json"))?;
        fs::remove_dir_all(job.launch)?;
    }
    Ok(())
}

pub(super) fn before_switch(
    root: &Path,
    state: &InstalledState,
    manifest: &ExtensionManifest,
    source: Source,
) -> Result<bool> {
    let name = &manifest.name;
    let Some(record) = Registration::read(root, name)? else { return Ok(false) };
    let job = record.job(root, name);
    let status = platform::status(&job)?;
    let resume = manifest.service_version == Some(1)
        && status.enabled
        && status.matches
        && !job.launch.join("stop").try_exists()?
        && state.extensions.get(name).is_some_and(|current| current.version == record.version)
        && record.source == source
        && source::recorded(root, name, &record.version) == Some(source);
    stop(root, name)?;
    if !resume {
        eprintln!("Stopped {name} and removed its sign-in registration.");
    }
    Ok(resume)
}

pub(super) fn start(root: &Path, name: &str, version: &str, restart: bool) -> Result<()> {
    let source = source::recorded(root, name, version)
        .with_context(|| format!("Cannot verify {name} {version}. Reinstall the extension."))?;
    if !restart
        && let Some(record) = Registration::read(root, name)?
        && record.version == version
        && record.source == source
        && record.core == std::env::current_exe()?
    {
        let job = record.job(root, name);
        let status = platform::status(&job)?;
        if status.enabled && job.ready(&status) {
            return Ok(());
        }
    }
    stop(root, name)?;
    let record = Registration {
        version: version.to_owned(),
        source,
        generation: Uuid::new_v4().to_string(),
        core: std::env::current_exe()?,
    };
    let job = record.job(root, name);
    let dir = directory(root, name);
    platform::available(&job)?;
    fs::create_dir_all(&dir)?;
    fs::create_dir(&job.launch)?;
    let mut file = tempfile::NamedTempFile::new_in(&dir)?;
    file.write_all(&serde_json::to_vec_pretty(&record)?)?;
    file.as_file().sync_all()?;
    file.persist_noclobber(dir.join("registration.json"))?;
    if let Err(error) = job.launch() {
        stop(root,name).with_context(|| {
            format!("Failed to start {name} ({error:#}). Cleanup failed. Retry recall services stop {name}.")
        })?;
        return Err(error).with_context(|| {
            format!("Failed to start {name} {version}. Retry recall services start {name}.")
        });
    }
    Ok(())
}

fn show(root: &Path, name: &str, version: &str) -> Result<()> {
    let mut status = Status::default();
    let mut state = "stopped";
    if let Some(record) = Registration::read(root, name)? {
        let job = record.job(root, name);
        status = platform::status(&job)?;
        state = if job.launch.join("stop").try_exists()? {
            "stopping"
        } else if record.version != version
            || !status.matches
            || record.core != std::env::current_exe()?
            || source::recorded(root, name, version) != Some(record.source)
        {
            "mismatch"
        } else if job.ready(&status) {
            "ready"
        } else if status.pid.is_some() {
            "starting"
        } else {
            "inactive"
        };
        if matches!(state, "mismatch" | "inactive" | "stopping") {
            eprintln!(
                "{name} registration for {} is {state}. Run recall services stop {name} or recall services restart {name}.",
                record.version
            );
        }
    }
    let sign_in = if status.enabled { "yes" } else { "no" };
    let pid = status.pid.map_or_else(|| "-".to_owned(), |pid| pid.to_string());
    println!("{name:<17} {version:<12} {sign_in:<8} {state:<10} {pid}");
    Ok(())
}

pub(crate) fn run(action: Action) -> Result<()> {
    let root = extension_root()?;
    let _lock = source::lock(&root)?;
    let installed = load_installed_state(&root)?;
    let header = "Name              Version      Sign-in  State      PID";
    let name = match &action {
        Action::List => {
            println!("{header}");
            for (name, ext) in installed.extensions {
                validate_extension_name(&name)?;
                semver_key(&ext.version)?;
                if declared(&package_binary_path(&root, &name, &ext.version))?
                    || Registration::read(&root, &name)?.is_some()
                {
                    show(&root, &name, &ext.version)?;
                }
            }
            return Ok(());
        }
        Action::Info { name }
        | Action::Start { name }
        | Action::Stop { name }
        | Action::Restart { name } => name,
    };
    validate_extension_name(name)?;
    let version = &installed
        .extensions
        .get(name)
        .with_context(|| format!("Extension {name} is not installed."))?
        .version;
    semver_key(version)?;
    let record = Registration::read(&root, name)?;
    if !(record.is_some() && matches!(action, Action::Stop { .. } | Action::Info { .. }))
        && !declared(&package_binary_path(&root, name, version))?
    {
        bail!("{name} {version} does not declare a service.");
    }
    match action {
        Action::Stop { .. } => stop(&root, name)?,
        Action::Start { .. } => start(&root, name, version, false)?,
        Action::Restart { .. } => start(&root, name, version, true)?,
        _ => {}
    }
    println!("{header}");
    show(&root, name, version)
}
