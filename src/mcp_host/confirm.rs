use std::ffi::OsString;
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use anyhow::{Context, Result};

use super::detect::host_has_recall_mcp;
use super::paths::{has_desktop_state, host_config_path};
use super::{
    Host, HostAction, HostOutput, SERVER_NAME, add_args, remove_args, remove_mcp_config,
    run_host_command, write_mcp_config,
};

pub(super) enum PlannedTarget {
    Cli(Vec<String>),
    Config(PathBuf),
}

pub(super) struct PlannedHost {
    pub(super) host: Host,
    pub(super) target: PlannedTarget,
}

impl PlannedHost {
    fn describe(&self, home: &Path) -> String {
        match &self.target {
            PlannedTarget::Cli(args) => display_command(self.host.id(), args),
            PlannedTarget::Config(path) => shorten_home_path(path, home),
        }
    }
}

pub(super) fn plan_host(
    host: Host,
    discover: bool,
    home: &Path,
    action: &HostAction,
) -> Result<Option<PlannedHost>> {
    let program = host.find_program();
    let cli_args = match action {
        HostAction::Install { bin } => add_args(host, bin),
        HostAction::Uninstall => remove_args(host),
    };
    if program.is_some()
        && let Some(args) = cli_args
    {
        return Ok(Some(PlannedHost { host, target: PlannedTarget::Cli(args) }));
    }
    if host.config_spec().is_none() {
        return Ok(None);
    }
    if discover && program.is_none() && !has_desktop_state(host, home) {
        return Ok(None);
    }
    Ok(Some(PlannedHost { host, target: PlannedTarget::Config(host_config_path(host)?) }))
}

pub(super) fn apply_plan(plan: &PlannedHost, dry_run: bool, action: &HostAction) -> Result<()> {
    match &plan.target {
        PlannedTarget::Cli(args) => {
            run_host_command(plan.host, args, dry_run, action, &mut |program, args| {
                super::run_host(plan.host, action, program, args)
            })
        }
        PlannedTarget::Config(path) => match action {
            HostAction::Install { bin } => {
                if dry_run {
                    println!("write {} ({SERVER_NAME})", path.display());
                    return Ok(());
                }
                write_mcp_config(plan.host, path, bin)?;
                println!("installed {}", plan.host.id());
                Ok(())
            }
            HostAction::Uninstall => {
                if dry_run {
                    println!("remove {} ({SERVER_NAME})", path.display());
                    return Ok(());
                }
                remove_mcp_config(plan.host, path)?;
                println!("uninstalled {}", plan.host.id());
                Ok(())
            }
        },
    }
}

pub(super) fn spawn_host_output(
    host: Host,
    action: &HostAction,
    program: &str,
    args: &[String],
) -> Result<Output> {
    let mut command = Command::new(program);
    command.args(args).stdout(Stdio::piped()).stderr(Stdio::piped());
    if host == Host::Hermes && matches!(action, HostAction::Install { .. }) {
        let mut child = command
            .stdin(Stdio::piped())
            .spawn()
            .with_context(|| format!("failed to run {program}"))?;
        if let Some(mut stdin) = child.stdin.take() {
            drop(stdin.write_all(b"\n"));
        }
        return child.wait_with_output().with_context(|| format!("failed to run {program}"));
    }
    command.output().with_context(|| format!("failed to run {program}"))
}

pub(super) fn confirm_install<R: BufRead, W: Write>(
    plans: &[PlannedHost],
    home: &Path,
    env: &impl Fn(&str) -> Option<OsString>,
    input: &mut R,
    output: &mut W,
) -> Result<bool> {
    writeln!(output, "Detected MCP hosts on this computer:")?;
    for plan in plans {
        let suffix = if host_has_recall_mcp(plan.host, cfg!(windows), home, env) == Some(true) {
            " [already configured]"
        } else {
            ""
        };
        writeln!(output, "  - {} ({}){suffix}", plan.host.id(), plan.describe(home))?;
    }
    if plans.len() == 1 {
        write!(output, "Install Recall MCP for this host? [y/N] ")?;
    } else {
        write!(output, "Install Recall MCP for these {} hosts? [y/N] ", plans.len())?;
    }
    output.flush()?;
    let mut line = String::new();
    input.read_line(&mut line)?;
    let accepted = matches!(line.trim().to_ascii_lowercase().as_str(), "y" | "yes");
    if !accepted {
        writeln!(output, "Canceled.")?;
    }
    Ok(accepted)
}

pub(super) fn hermes_install_succeeded(output: &HostOutput) -> bool {
    output.success && format!("{}\n{}", output.stdout, output.stderr).contains("Saved 'recall'")
}

fn shorten_home_path(path: &Path, home: &Path) -> String {
    if let Ok(stripped) = path.strip_prefix(home) {
        return format!("~/{}", stripped.to_string_lossy().replace(std::path::MAIN_SEPARATOR, "/"));
    }
    path.display().to_string()
}

pub(super) fn display_command(program: &str, args: &[String]) -> String {
    std::iter::once(program)
        .chain(args.iter().map(String::as_str))
        .map(quote_arg)
        .collect::<Vec<_>>()
        .join(" ")
}

fn quote_arg(arg: &str) -> String {
    if arg.bytes().any(|b| b.is_ascii_whitespace() || b == b'\'') {
        format!("'{}'", arg.replace('\'', "'\\''"))
    } else {
        arg.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mcp_host::{HostAction, add_args, run_host_command};
    use std::io::Cursor;

    #[test]
    fn confirm_install_defaults_to_no_and_accepts_yes() {
        let home = Path::new("/tmp/test-home");
        let plans = vec![
            PlannedHost {
                host: Host::Codex,
                target: PlannedTarget::Cli(add_args(Host::Codex, "recall").unwrap()),
            },
            PlannedHost {
                host: Host::Cursor,
                target: PlannedTarget::Config(home.join(".cursor/mcp.json")),
            },
        ];
        for (input, expected) in [("", false), ("n\n", false), ("y\n", true), ("YES\n", true)] {
            let mut out = Vec::new();
            let accepted =
                confirm_install(&plans, home, &|_| None, &mut Cursor::new(input), &mut out)
                    .unwrap();
            let text = String::from_utf8(out).unwrap();
            assert_eq!(accepted, expected, "{input:?}");
            assert!(text.contains("Detected MCP hosts on this computer:"), "{text}");
            assert!(text.contains("codex (codex mcp add recall -- recall mcp)"), "{text}");
            assert!(text.contains("cursor-agent (~/.cursor/mcp.json)"), "{text}");
            assert_eq!(text.contains("Canceled."), !expected, "{text}");
        }
    }

    #[test]
    fn hermes_install_requires_saved_confirmation_text() {
        let args = add_args(Host::Hermes, "recall").unwrap();
        let action = HostAction::Install { bin: "recall".into() };
        run_host_command(Host::Hermes, &args, false, &action, &mut |_, _| {
            Ok(HostOutput {
                success: true,
                stdout: "Saved 'recall' to ~/.hermes/config.yaml (7/7 tools enabled)\n".into(),
                stderr: String::new(),
            })
        })
        .unwrap();
        let error = run_host_command(Host::Hermes, &args, false, &action, &mut |_, _| {
            Ok(HostOutput { success: true, stdout: "Cancelled.\n".into(), stderr: String::new() })
        })
        .unwrap_err();
        assert!(error.to_string().contains("Cancelled."));
    }
}
