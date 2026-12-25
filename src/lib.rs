pub(crate) mod adapters;
pub(crate) mod atif;
pub(crate) mod bench;
#[cfg(feature = "bench")]
pub mod bench_api;
pub(crate) mod cli;
pub(crate) mod config;
pub(crate) mod db;
pub(crate) mod dirs;
pub(crate) mod ephemeral;
pub(crate) mod event_evidence;
pub(crate) mod export;
pub(crate) mod extension;
pub(crate) mod git_observations;
pub(crate) mod handoff;
pub(crate) mod host;
pub(crate) mod import;
pub(crate) mod info;
pub(crate) mod mcp;
pub(crate) mod mcp_host;
pub(crate) mod onboarding;
pub(crate) mod project_scope;
pub(crate) mod query;
pub(crate) mod remote;
pub(crate) mod repo_identity;
pub(crate) mod schedule;
pub(crate) mod session;
pub(crate) mod session_action;
pub(crate) mod share;
pub(crate) mod share_init;
pub(crate) mod skill_audit;
pub(crate) mod sync;
pub(crate) mod sync_progress;
pub(crate) mod team_federation;
pub(crate) mod transcript;
pub(crate) mod tui;
pub(crate) mod types;
pub(crate) mod usage;
pub(crate) mod utils;
pub(crate) mod wrapped;

pub(crate) const PROTOCOL_VERSION: u32 = 2;

#[cfg(test)]
mod integration;

pub fn init() {
    drop(
        tracing_subscriber::fmt()
            .with_writer(sync_progress::ProgressAwareStderr)
            .with_env_filter(
                tracing_subscriber::EnvFilter::try_from_default_env()
                    .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn")),
            )
            .try_init(),
    );
}

pub fn run() -> anyhow::Result<()> {
    cli::run()
}
