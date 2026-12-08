use std::ffi::OsString;
use std::io::{IsTerminal, Write};
use std::time::Duration;

use anyhow::{Context, Result, ensure};

use crate::db::store::Store;
use crate::extension::transport::{Operation, Reply};
use crate::host::Host;
use crate::project_scope::ProjectScope;

use super::{Connection, Settings, load_settings, settings_path, validate_scope};

pub(super) fn connect(
    provider: Option<String>,
    project: Option<String>,
    host_name: Option<String>,
    provider_args: &[OsString],
) -> Result<()> {
    let provider = provider.unwrap_or_else(|| "r2".into());
    let binary = crate::extension::remote_binary(&provider)?;
    let _lock = crate::utils::acquire_sync_lock()?;
    let existing = load_settings()?;
    let interactive = std::io::stdin().is_terminal() && std::io::stderr().is_terminal();
    eprintln!("Storage: {provider}");
    let project = match project {
        Some(project) => project,
        None => {
            ensure!(interactive, "non-interactive connect requires --project");
            prompt("Upload scope (path, owner/repo, remote URL, or all)", None)?
        }
    };
    ensure!(!project.trim().is_empty(), "choose an explicit upload scope");
    let store = Store::open()?;
    let mut scope = store.resolve_cli_project_selector(&project)?;
    if let ProjectScope::Directory(path) = &mut scope {
        *path = std::path::absolute(&*path)?.to_string_lossy().into_owned();
    }
    validate_scope(&scope)?;
    let name = match host_name {
        Some(name) => name,
        None => {
            ensure!(interactive, "non-interactive connect requires --host-name");
            let suggested = existing
                .as_ref()
                .map(|settings| settings.host.name.clone())
                .unwrap_or_else(suggested_host_name);
            prompt("This machine's name", Some(&suggested))?
        }
    };
    let mut host = existing.map(|settings| settings.host).unwrap_or_else(|| Host {
        id: uuid::Uuid::new_v4().to_string(),
        name: name.clone(),
        revision: 1,
    });
    if host.name != name {
        host.revision = host.revision.checked_add(1).context("host revision overflow")?;
        host.name = name;
    }
    host.validate()?;
    if interactive {
        eprintln!("Upload scope: {}\nThis machine: {}", scope.value().unwrap_or("all"), host.name);
        let answer = prompt("Continue to destination setup? [y/N]", None)?;
        ensure!(
            matches!(answer.to_ascii_lowercase().as_str(), "y" | "yes"),
            "connection cancelled"
        );
    }
    let mut settings = Settings { host, connection: None };
    let path = settings_path()?;
    store.rotate_remote_epoch()?;
    settings.save_to(&path)?;
    let configured = std::process::Command::new(&binary)
        .arg("--recall-remote-configure")
        .args(provider_args)
        .status()
        .context("cannot start provider configuration; remote remains disconnected")?;
    ensure!(configured.success(), "provider configuration failed; remote remains disconnected");
    ensure!(
        crate::extension::transport::invoke(&binary, &Operation::Probe, Duration::from_secs(30))
            .context("remote probe failed; remote remains disconnected")?
            == Reply::Readable,
        "provider is not readable; remote remains disconnected"
    );
    settings.connection = Some(Connection { provider, scope });
    settings.save_to(&path)?;
    eprintln!(
        "Remote configured. No sessions were uploaded; run recall remote sync to synchronize."
    );
    Ok(())
}

fn prompt(label: &str, default: Option<&str>) -> Result<String> {
    if let Some(default) = default {
        eprint!("{label} [{default}]: ");
    } else {
        eprint!("{label}: ");
    }
    std::io::stderr().flush()?;
    let mut line = String::new();
    ensure!(std::io::stdin().read_line(&mut line)? > 0, "connection cancelled");
    let line = line.trim();
    Ok(if line.is_empty() { default.unwrap_or_default().to_string() } else { line.to_string() })
}

fn suggested_host_name() -> String {
    std::env::var("COMPUTERNAME")
        .ok()
        .or_else(|| {
            std::process::Command::new("hostname")
                .output()
                .ok()
                .filter(|output| output.status.success())
                .and_then(|output| String::from_utf8(output.stdout).ok())
                .map(|name| name.trim().to_string())
        })
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "this-machine".into())
}
