use std::path::PathBuf;
use std::process::Command;

use anyhow::{Context, Result, ensure};

use super::{Job, Status};

fn scheduler(job: &Job, operation: &str) -> Result<String> {
    let powershell = PathBuf::from(std::env::var_os("SystemRoot").context("Missing SystemRoot")?)
        .join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
    let output = Command::new(&powershell)
        .args(["-NoProfile", "-NonInteractive", "-Command", include_str!("windows.ps1")])
        .env("RECALL_SERVICE_OPERATION", operation)
        .env("RECALL_SERVICE_ID", &job.id)
        .env("RECALL_SERVICE_BINARY", &job.binary)
        .env("RECALL_SERVICE_LAUNCH", &job.launch)
        .env("RECALL_SERVICE_CORE", &job.core)
        .output()
        .with_context(|| format!("Cannot run {}", powershell.display()))?;
    ensure!(
        output.status.success(),
        "Task Scheduler {operation} failed for {}: {}",
        job.id,
        String::from_utf8_lossy(&output.stderr).trim()
    );
    Ok(String::from_utf8(output.stdout)?)
}

pub(super) fn available(job: &Job) -> Result<()> {
    scheduler(job, "available")?;
    Ok(())
}

pub(super) fn register(job: &Job) -> Result<()> {
    scheduler(job, "register")?;
    Ok(())
}

pub(super) fn status(job: &Job) -> Result<Status> {
    serde_json::from_str(&scheduler(job, "status")?)
        .with_context(|| format!("Invalid Task Scheduler status for {}", job.id))
}

pub(super) fn unregister(job: &Job) -> Result<()> {
    scheduler(job, "unregister")?;
    Ok(())
}
