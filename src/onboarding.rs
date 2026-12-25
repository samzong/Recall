use std::collections::HashSet;
use std::fs;
use std::io::{self, BufRead, IsTerminal, Write};
use std::path::Path;

const SKIPPED_STATUS: &str =
    "Skipped setup. Run recall skill install or recall mcp install anytime.";
const INSTALLED_STATUS: &str = "Installed Recall setup for detected agents.";
const PARTIAL_STATUS: &str = "Recall setup finished with warnings.";

#[derive(Clone, Debug, PartialEq, Eq)]
struct SetupNeed {
    missing_skill_hosts: Vec<String>,
    missing_mcp_hosts: Vec<String>,
}

fn write_prompt(need: &SetupNeed, out: &mut impl Write) -> io::Result<()> {
    writeln!(out, "Recall detected local agents without Recall setup:")?;
    if !need.missing_skill_hosts.is_empty() {
        writeln!(out, "  Skill not installed: {}", need.missing_skill_hosts.join(", "))?;
    }
    if !need.missing_mcp_hosts.is_empty() {
        writeln!(out, "  MCP not registered: {}", need.missing_mcp_hosts.join(", "))?;
    }
    let target = match (!need.missing_skill_hosts.is_empty(), !need.missing_mcp_hosts.is_empty()) {
        (true, true) => "Recall Skill and MCP",
        (true, false) => "Recall Skill",
        _ => "Recall MCP",
    };
    let unique: HashSet<&str> = need
        .missing_skill_hosts
        .iter()
        .chain(&need.missing_mcp_hosts)
        .map(String::as_str)
        .collect();
    let noun = if unique.len() == 1 { "this agent" } else { "these agents" };
    write!(out, "Install {target} for {noun} now? [y/N] ")?;
    out.flush()
}

pub(crate) fn maybe_run_first_launch_setup() -> Option<String> {
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() || !io::stderr().is_terminal() {
        return None;
    }
    let marker = crate::db::store::Store::default_db_path().ok()?.with_file_name("onboarding.json");
    if marker.is_file() {
        return None;
    }
    let home = crate::dirs::home_dir()?;
    let (missing_skill_hosts, has_skill_host) = detect_missing_skill_hosts(&home);
    let (missing_mcp_hosts, has_mcp_host) = crate::mcp_host::detect_unregistered_hosts_status();
    run_onboarding_flow(
        &marker,
        &SetupNeed { missing_skill_hosts, missing_mcp_hosts },
        has_skill_host || has_mcp_host,
        &mut io::stdin().lock(),
        &mut io::stderr().lock(),
        |selected| execute_install(&home, selected),
    )
}

fn user_skill_base(home: &Path) -> kitup::BaseOptions {
    kitup::BaseOptions {
        home: Some(home.to_path_buf()),
        cwd: Some(home.to_path_buf()),
        hosts_file: None,
    }
}

fn detect_missing_skill_hosts(home: &Path) -> (Vec<String>, bool) {
    let Ok(status) = kitup::status_bundled_skill(&kitup::StatusOptions {
        base: user_skill_base(home),
        app_id: "recall".to_string(),
        skill_name: "recall".to_string(),
        scope: kitup::Scope::User,
        agents: kitup::AgentSelector::Auto,
    }) else {
        return (Vec::new(), false);
    };
    if !status.errors.is_empty() {
        return (Vec::new(), false);
    }
    let occupied: HashSet<_> = status
        .installed
        .iter()
        .map(|entry| &entry.target)
        .chain(status.conflicts.iter().map(|entry| &entry.target))
        .flat_map(target_concrete_host_ids)
        .collect();
    let mut missing = Vec::new();
    for id in status.missing.iter().flat_map(target_concrete_host_ids) {
        if !occupied.contains(id) && !missing.iter().any(|existing: &String| existing == id) {
            missing.push(id.to_string());
        }
    }
    let has_skill_host = !occupied.is_empty() || !missing.is_empty();
    (missing, has_skill_host)
}

fn target_concrete_host_ids(target: &kitup::TargetResult) -> impl Iterator<Item = &str> {
    target
        .host_id
        .iter()
        .chain(&target.host_ids)
        .map(String::as_str)
        .filter(|id| *id != "universal")
}

fn still_missing(
    selected: &[String],
    detect: impl FnOnce() -> (Vec<String>, bool),
    warnings: &mut Vec<String>,
) -> Vec<String> {
    if selected.is_empty() {
        return Vec::new();
    }
    let (current, _) = detect();
    let mut confirmed = Vec::new();
    for host in selected {
        if current.contains(host) {
            confirmed.push(host.clone());
        } else {
            warnings.push(format!(
                "Skipped setup for {host} because its configuration changed or could not be verified."
            ));
        }
    }
    confirmed
}

fn execute_install(home: &Path, need: &SetupNeed) -> Vec<String> {
    let mut warnings = Vec::new();
    let skills = still_missing(
        &need.missing_skill_hosts,
        || detect_missing_skill_hosts(home),
        &mut warnings,
    );
    if !skills.is_empty() {
        match kitup::install_bundled_skill(&kitup::InstallOptions {
            base: user_skill_base(home),
            app_id: "recall".to_string(),
            skill_bundle: crate::cli::recall_skill_bundle(),
            scope: kitup::Scope::User,
            agents: kitup::AgentSelector::Explicit(skills),
            force: false,
        }) {
            Ok(report) => {
                for item in report.errors {
                    warnings.push(format!(
                        "warning: failed to install Recall Agent Skill: {}",
                        item.reason
                    ));
                }
            }
            Err(error) => {
                warnings.push(format!("warning: failed to install Recall Agent Skill: {error}"));
            }
        }
    }
    let servers = still_missing(
        &need.missing_mcp_hosts,
        crate::mcp_host::detect_unregistered_hosts_status,
        &mut warnings,
    );
    if !servers.is_empty() {
        let bin = (!crate::utils::binary_on_path("recall"))
            .then(|| std::env::current_exe().ok())
            .flatten();
        if let Err(error) = crate::mcp_host::install(&servers, false, false, bin) {
            warnings.push(format!("warning: failed to install Recall MCP server: {error:#}"));
        }
    }
    warnings
}

fn run_onboarding_flow<R: BufRead, W: Write>(
    marker: &Path,
    need: &SetupNeed,
    any_host_detected: bool,
    input: &mut R,
    err: &mut W,
    install: impl FnOnce(&SetupNeed) -> Vec<String>,
) -> Option<String> {
    if marker.is_file() {
        return None;
    }
    if need.missing_skill_hosts.is_empty() && need.missing_mcp_hosts.is_empty() {
        if any_host_detected {
            write_marker(marker);
        }
        return None;
    }
    let accepted = write_prompt(need, err).is_ok()
        && loop {
            let mut line = String::new();
            if input.read_line(&mut line).unwrap_or(0) == 0 {
                break false;
            }
            match line.trim().to_ascii_lowercase().as_str() {
                "" | "n" | "no" => break false,
                "y" | "yes" => break true,
                _ => {
                    if writeln!(err, "Enter y (yes) or n (no).").is_err()
                        || write!(err, "Install now? [y/N] ").is_err()
                        || err.flush().is_err()
                    {
                        break false;
                    }
                }
            }
        };
    write_marker(marker);
    if !accepted {
        return Some(SKIPPED_STATUS.to_string());
    }
    let warnings = install(need);
    for warning in &warnings {
        drop(writeln!(err, "{warning}"));
    }
    Some(if warnings.is_empty() { INSTALLED_STATUS } else { PARTIAL_STATUS }.to_string())
}

fn write_marker(path: &Path) {
    if let Some(parent) = path.parent()
        && fs::create_dir_all(parent).is_ok()
    {
        drop(fs::write(path, b"{\"version\":1}\n"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn run_case(
        marker: &Path,
        need: &SetupNeed,
        any_host_detected: bool,
        raw: &str,
        install: impl FnOnce(&SetupNeed) -> Vec<String>,
    ) -> (Option<String>, String) {
        let mut err = Vec::new();
        let status = run_onboarding_flow(
            marker,
            need,
            any_host_detected,
            &mut Cursor::new(raw.as_bytes()),
            &mut err,
            install,
        );
        (status, String::from_utf8(err).unwrap())
    }

    #[test]
    fn default_no_and_eof_skip_install_record_marker_and_return_hint() {
        let need = SetupNeed {
            missing_skill_hosts: vec!["cursor".to_string()],
            missing_mcp_hosts: vec!["cursor-agent".to_string()],
        };
        for raw in ["\n", "n\n", "NO\n", ""] {
            let dir = tempfile::tempdir().unwrap();
            let marker = dir.path().join("onboarding.json");
            let mut called = false;
            let (status, text) = run_case(&marker, &need, true, raw, |_| {
                called = true;
                Vec::new()
            });
            assert!(!called && marker.is_file());
            assert_eq!(status.as_deref(), Some(SKIPPED_STATUS));
            assert!(text.contains("Skill not installed: cursor"), "{text}");
            assert!(text.contains("MCP not registered: cursor-agent"), "{text}");
            assert!(text.contains("[y/N]"), "{text}");
        }
    }

    #[test]
    fn yes_reprompts_on_invalid_input_surfaces_warnings_and_skips_second_launch() {
        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("onboarding.json");
        let need =
            SetupNeed { missing_skill_hosts: vec![], missing_mcp_hosts: vec!["codex".to_string()] };
        let mut called = false;
        let (status, text) = run_case(&marker, &need, true, "maybe\nYES\n", |selected| {
            called = true;
            assert_eq!(selected, &need);
            vec!["warning: simulated host failure".to_string()]
        });
        assert!(called && marker.is_file());
        assert_eq!(status.as_deref(), Some(PARTIAL_STATUS));
        assert!(text.contains("Install Recall MCP for this agent now? [y/N] "), "{text}");
        assert!(text.contains("Enter y (yes) or n (no)."), "{text}");
        assert!(text.contains("warning: simulated host failure"), "{text}");

        let (second, text2) =
            run_case(&marker, &need, true, "y\n", |_| panic!("second launch must not install"));
        assert!(second.is_none() && text2.is_empty());
    }

    #[test]
    fn partial_skill_install_still_detects_missing_host_and_clears_after_install() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        fs::create_dir_all(home.join(".codex")).unwrap();
        fs::create_dir_all(home.join(".agents/skills/recall")).unwrap();
        fs::write(home.join(".agents/skills/recall/SKILL.md"), "---\nname: recall\n---\n").unwrap();
        fs::create_dir_all(home.join(".claude")).unwrap();

        let (missing, has_host) = detect_missing_skill_hosts(home);
        assert!(has_host && missing == vec!["claude-code".to_string()]);

        let need = SetupNeed { missing_skill_hosts: missing, missing_mcp_hosts: vec![] };
        assert!(execute_install(home, &need).is_empty());
        assert!(home.join(".claude/skills/recall/SKILL.md").is_file());

        let (after, still_has_host) = detect_missing_skill_hosts(home);
        assert!(still_has_host && after.is_empty());
    }

    #[test]
    fn missing_secondary_skill_never_refreshes_an_installed_copy() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        fs::create_dir(home.join(".codex")).unwrap();
        let need =
            SetupNeed { missing_skill_hosts: vec!["codex".to_string()], missing_mcp_hosts: vec![] };
        assert!(execute_install(home, &need).is_empty());
        let installed = home.join(".agents/skills/recall");
        let secondary = home.join(".codex/skills/recall");
        fs::create_dir_all(&secondary).unwrap();
        let metadata = installed.join(".kitup.json");
        fs::copy(&metadata, secondary.join(".kitup.json")).unwrap();
        let mut old: serde_json::Value =
            serde_json::from_slice(&fs::read(&metadata).unwrap()).unwrap();
        old["hash"] = format!("sha256:{}", "a".repeat(64)).into();
        fs::write(&metadata, old.to_string()).unwrap();
        let skill = installed.join("SKILL.md");
        fs::write(&skill, "older skill").unwrap();

        assert_eq!(detect_missing_skill_hosts(home), (Vec::new(), true));
        assert_eq!(execute_install(home, &need).len(), 1);
        assert_eq!(fs::read_to_string(skill).unwrap(), "older skill");
        assert_eq!(fs::read_to_string(metadata).unwrap(), old.to_string());
        assert!(!secondary.join("SKILL.md").exists());
    }

    #[test]
    fn complete_machine_writes_marker_silently_and_bare_machine_stays_unmarked() {
        let dir = tempfile::tempdir().unwrap();
        let empty = SetupNeed { missing_skill_hosts: vec![], missing_mcp_hosts: vec![] };

        let complete_marker = dir.path().join("complete.json");
        let (status, text) =
            run_case(&complete_marker, &empty, true, "", |_| panic!("must not install"));
        assert!(status.is_none() && complete_marker.is_file() && text.is_empty());

        let bare_marker = dir.path().join("bare.json");
        let (status_bare, _) =
            run_case(&bare_marker, &empty, false, "", |_| panic!("must not install"));
        assert!(status_bare.is_none() && !bare_marker.is_file());
    }
}
