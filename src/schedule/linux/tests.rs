use super::super::Job;
use super::units::*;
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

#[test]
fn systemd_version_parser_extracts_major_version() {
    assert_eq!(parse_systemd_version("systemd 255 (255.4-1ubuntu8.4)\n+PAM\n").unwrap(), 255);
    assert_eq!(parse_systemd_version("systemd 239 (239-82.el8)\n").unwrap(), 239);
    assert!(parse_systemd_version("").is_err());
    assert!(parse_systemd_version("openrc 0.52\n").is_err());
}

#[test]
fn manager_unit_dir_follows_manager_xdg_then_home_then_passwd() {
    let passwd_home = Path::new("/home/passwd-user");
    let with_xdg = parse_show_environment("HOME=/home/env\nXDG_CONFIG_HOME=/srv/config\n");
    assert_eq!(
        resolve_unit_dir_from_env(&with_xdg, passwd_home),
        PathBuf::from("/srv/config/systemd/user")
    );
    let relative_xdg = parse_show_environment("HOME=/home/env\nXDG_CONFIG_HOME=relative/cfg\n");
    assert_eq!(
        resolve_unit_dir_from_env(&relative_xdg, passwd_home),
        PathBuf::from("/home/env/.config/systemd/user")
    );
    let empty = parse_show_environment("");
    assert_eq!(
        resolve_unit_dir_from_env(&empty, passwd_home),
        PathBuf::from("/home/passwd-user/.config/systemd/user")
    );

    let quoted_spaces =
        parse_show_environment("HOME=/home/alice\nXDG_CONFIG_HOME=$'/home/alice/My Config'\n");
    assert_eq!(
        quoted_spaces.get("XDG_CONFIG_HOME").map(String::as_str),
        Some("/home/alice/My Config")
    );
    let utf8_escaped = parse_show_environment("XDG_CONFIG_HOME=$'/home/caf\\xc3\\xa9/config'\n");
    assert_eq!(utf8_escaped.get("XDG_CONFIG_HOME").map(String::as_str), Some("/home/café/config"));
    assert_eq!(
        resolve_unit_dir(
            Some("/home/alice/My Config/systemd/user /etc/systemd/user"),
            &quoted_spaces,
            Path::new("/home/alice"),
        ),
        PathBuf::from("/home/alice/My Config/systemd/user")
    );
    let imported = parse_show_environment("HOME=/home/alice\nXDG_CONFIG_HOME=/x/cfg\n");
    assert_eq!(
        resolve_unit_dir(
            Some("/home/alice/.config/systemd/user /etc/systemd/user /usr/lib/systemd/user"),
            &imported,
            Path::new("/home/alice"),
        ),
        PathBuf::from("/home/alice/.config/systemd/user")
    );
}

#[test]
fn last_exit_code_distinguishes_pending_zero_failure_and_signal() {
    let pending = parse_show_properties(
        "ActiveState=inactive\nExecMainStartTimestampMonotonic=0\nExecMainCode=0\nExecMainStatus=0\n",
    );
    assert_eq!(last_exit_code_from_properties(&pending), "(never exited)");

    let running = parse_show_properties(
        "ActiveState=activating\nExecMainStartTimestampMonotonic=123\nExecMainCode=1\nExecMainStatus=0\n",
    );
    assert_eq!(last_exit_code_from_properties(&running), "(never exited)");

    let ok = parse_show_properties(
        "ActiveState=inactive\nExecMainStartTimestampMonotonic=123\nExecMainCode=1\nExecMainStatus=0\n",
    );
    assert_eq!(last_exit_code_from_properties(&ok), "0");

    let failed = parse_show_properties(
        "ActiveState=failed\nExecMainStartTimestampMonotonic=123\nExecMainCode=1\nExecMainStatus=78\n",
    );
    assert_eq!(last_exit_code_from_properties(&failed), "78");

    let killed = parse_show_properties(
        "ActiveState=failed\nExecMainStartTimestampMonotonic=123\nExecMainCode=2\nExecMainStatus=9\n",
    );
    assert_eq!(last_exit_code_from_properties(&killed), "signal 9");
}

#[test]
fn job_environment_preserves_xdg_git_dir_and_remote_aws_allowlist() {
    let home = Path::new("/home/alice");
    let config = Path::new("/home/alice/.config");
    let data = Path::new("/home/alice/.local/share");
    let state = Path::new("/home/alice/.local/state");
    let nix_git = Path::new("/run/current-system/sw/bin");
    let variables = BTreeMap::from([
        ("AWS_SHARED_CREDENTIALS_FILE", Some("~/.aws/r2")),
        ("AWS_CONFIG_FILE", Some("/etc/aws/config")),
        ("AWS_PROFILE", Some("recall-r2")),
        ("AWS_DEFAULT_PROFILE", Some("fallback")),
        ("AWS_ACCESS_KEY_ID", Some("ignored")),
        ("AWS_SECRET_ACCESS_KEY", Some("ignored")),
    ]);
    let variable = |name: &str| variables.get(name).copied().flatten().map(OsString::from);
    let local =
        job_environment_with(Job::LocalSync, home, config, data, state, Some(nix_git), variable)
            .unwrap();
    assert_eq!(local.get("HOME").map(String::as_str), Some("/home/alice"));
    assert_eq!(local.get("XDG_CONFIG_HOME").map(String::as_str), Some("/home/alice/.config"));
    assert_eq!(local.get("XDG_DATA_HOME").map(String::as_str), Some("/home/alice/.local/share"));
    assert_eq!(local.get("XDG_STATE_HOME").map(String::as_str), Some("/home/alice/.local/state"));
    assert!(local["PATH"].starts_with("/run/current-system/sw/bin:"));
    assert!(!local.contains_key("AWS_PROFILE"));
    assert!(!local.contains_key("AWS_SECRET_ACCESS_KEY"));

    let remote = job_environment_with(
        Job::RemoteSync,
        home,
        config,
        data,
        state,
        Some(Path::new("/usr/bin")),
        variable,
    )
    .unwrap();
    assert_eq!(remote["PATH"], BASELINE_PATH);
    assert_eq!(remote.get("AWS_PROFILE").map(String::as_str), Some("recall-r2"));
    assert_eq!(remote.get("AWS_DEFAULT_PROFILE").map(String::as_str), Some("fallback"));
    assert_eq!(
        remote.get("AWS_SHARED_CREDENTIALS_FILE").map(String::as_str),
        Some("/home/alice/.aws/r2")
    );
    assert_eq!(remote.get("AWS_CONFIG_FILE").map(String::as_str), Some("/etc/aws/config"));
    assert!(!remote.contains_key("AWS_ACCESS_KEY_ID"));
    assert!(!remote.contains_key("AWS_SECRET_ACCESS_KEY"));
}

#[test]
fn rendered_units_roundtrip_special_characters_and_reject_control_chars() {
    let binary = Path::new("/opt/Recall & \"Tools\" %100 $HOME/recall");
    let stdout = Path::new("/home/alice/.local/state/recall/logs/sync %out.log");
    let stderr = Path::new("/home/alice/.local/state/recall/logs/sync %err.log");
    let environment = job_environment_with(
        Job::RemoteSync,
        Path::new("/home/alice"),
        Path::new("/home/alice/.config"),
        Path::new("/home/alice/.local/share"),
        Path::new("/home/alice/.local/state"),
        None,
        |name| match name {
            "AWS_PROFILE" => Some("team%1\"quote".into()),
            _ => None,
        },
    )
    .unwrap();
    let service = render_service(Job::RemoteSync, binary, stdout, stderr, &environment).unwrap();
    let local_service =
        render_service(Job::LocalSync, binary, stdout, stderr, &environment).unwrap();
    let timer = render_timer(Job::RemoteSync, 1800);
    assert!(service.contains("UMask=0077\n"));
    assert!(service.contains("Type=oneshot\n"));
    assert!(
        service.contains(
            "UnsetEnvironment=AWS_ACCESS_KEY_ID AWS_SECRET_ACCESS_KEY AWS_SESSION_TOKEN\n"
        )
    );
    assert!(
        local_service.contains(
            "UnsetEnvironment=AWS_ACCESS_KEY_ID AWS_SECRET_ACCESS_KEY AWS_SESSION_TOKEN\n"
        )
    );
    assert!(service.contains("%%100 $HOME"));
    assert!(!service.contains("$$HOME"));
    assert!(service.contains("Environment=\"AWS_PROFILE=team%%1\\\"quote\"\n"));
    assert!(timer.contains("OnActiveSec=1800s\n"));
    assert!(timer.contains("OnUnitActiveSec=1800s\n"));
    assert!(timer.contains("WantedBy=timers.target\n"));
    let parsed = parse_rendered_units(&service, &timer).unwrap();
    assert_eq!(parsed.binary, binary.to_str().unwrap());
    assert_eq!(parsed.interval, 1800);
    assert_eq!(parsed.stdout, stdout);
    assert_eq!(parsed.stderr, stderr);

    assert!(
        render_service(Job::LocalSync, Path::new("recall"), stdout, stderr, &environment).is_err()
    );
    assert!(
        render_service(
            Job::LocalSync,
            Path::new("/bad\nExecStart=/evil/recall"),
            stdout,
            stderr,
            &environment
        )
        .is_err()
    );
    assert!(
        render_service(
            Job::LocalSync,
            Path::new("/usr/local/bin/recall"),
            Path::new(" /leading-space.log"),
            stderr,
            &environment
        )
        .is_err()
    );
}

#[test]
fn rollback_after_failed_timer_write() {
    check_rollback(false);
}

#[test]
fn rollback_after_rejected_reload() {
    check_rollback(true);
}

fn check_rollback(reject_reload: bool) {
    use std::fs;

    let directory = tempfile::tempdir().unwrap();
    let service = directory.path().join("recall-sync.service");
    let timer = directory.path().join("recall-sync.timer");
    fs::write(&service, b"old service\n").unwrap();
    fs::write(&timer, b"old timer\n").unwrap();
    let error = super::replace_units(
        directory.path(),
        [(&service, "new service"), (&timer, "new timer")],
        |file, path| {
            if path == timer && !reject_reload {
                assert_eq!(fs::read(&service).unwrap(), b"new service");
                return file.persist(directory.path());
            }
            file.persist(path)
        },
        || {
            assert!(reject_reload);
            assert_eq!(fs::read(&service).unwrap(), b"new service");
            assert_eq!(fs::read(&timer).unwrap(), b"new timer");
            anyhow::bail!("reload rejected")
        },
    )
    .unwrap_err();
    if reject_reload {
        assert_eq!(error.to_string(), "reload rejected");
    } else {
        assert!(error.downcast_ref::<tempfile::PersistError>().is_some());
        assert!(error.to_string().contains(&timer.display().to_string()));
    }
    drop(error);
    assert_eq!(fs::read(&service).unwrap(), b"old service\n");
    assert_eq!(fs::read(&timer).unwrap(), b"old timer\n");
    assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 2);
}
