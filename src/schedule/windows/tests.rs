use super::super::Job;
use super::xml::*;
use std::collections::BTreeMap;
use std::path::Path;

#[test]
fn iso_duration_roundtrips_and_enforces_31_day_limit() {
    for (seconds, expected) in [
        (60, "PT1M"),
        (90, "PT1M30S"),
        (1800, "PT30M"),
        (3600, "PT1H"),
        (86_400, "P1D"),
        (90_061, "P1DT1H1M1S"),
        (MAX_WINDOWS_INTERVAL_SECONDS, "P31D"),
    ] {
        let formatted = format_iso_duration(seconds).unwrap();
        assert_eq!(formatted, expected);
        assert_eq!(parse_iso_duration(&formatted).unwrap(), seconds);
    }
    assert!(format_iso_duration(59).is_err());
    assert!(format_iso_duration(MAX_WINDOWS_INTERVAL_SECONDS + 1).is_err());
    assert!(parse_iso_duration("30M").is_err());
}

#[test]
fn windows_argv_roundtrips_spaces_quotes_backslashes_and_unicode() {
    let args = vec![
        "--headless".to_string(),
        r#"C:\Users\Alice & Bob\Recall "Bin"\recall.exe"#.to_string(),
        "__scheduled-run".to_string(),
        "--job".to_string(),
        "remote-sync".to_string(),
        "--aws-config-file".to_string(),
        r"C:\Users\张三\aws config\".to_string(),
    ];
    let quoted = quote_windows_argv(&args).unwrap();
    let parsed = unquote_windows_argv(&quoted).unwrap();
    assert_eq!(parsed, args);
    assert!(quote_windows_argv(&["bad\narg".to_string()]).is_err());
}

#[test]
fn task_xml_roundtrips_utf16le_and_utf8_with_special_paths() {
    let binary = Path::new(r"C:\Program Files\Recall & Tools\recall.exe");
    let conhost = Path::new(r"C:\Windows\System32\conhost.exe");
    let aws = BTreeMap::from([
        ("AWS_PROFILE", "team&r2".to_string()),
        ("AWS_SHARED_CREDENTIALS_FILE", r"C:\Users\Alice & Bob\.aws\credentials".to_string()),
    ]);
    let runner_args = runner_arguments(binary, Job::RemoteSync, &aws).unwrap();
    assert_eq!(
        runner_args,
        vec![
            "--headless",
            r"C:\Program Files\Recall & Tools\recall.exe",
            "__scheduled-run",
            "--job",
            "remote-sync",
            "--aws-profile",
            "team&r2",
            "--aws-shared-credentials-file",
            r"C:\Users\Alice & Bob\.aws\credentials",
        ]
    );
    let sid = "S-1-5-21-1000-2000-3000-1001";
    assert_eq!(Job::LocalSync.task_name(sid), format!("RecallSync-{sid}"));
    assert_eq!(Job::RemoteSync.task_name(sid), format!("RecallRemoteSync-{sid}"));
    assert_eq!(Job::from_runner_name("local-sync").unwrap(), Job::LocalSync);
    assert_eq!(Job::from_runner_name("remote-sync").unwrap(), Job::RemoteSync);
    assert!(Job::from_runner_name("unknown").is_err());

    let bytes = render_task_xml(
        sid,
        "InteractiveToken",
        "2026-12-14T00:00:00Z",
        1800,
        conhost,
        &runner_args,
    )
    .unwrap();
    assert!(bytes.starts_with(&[0xFF, 0xFE]));
    let parsed = parse_task_xml(&bytes).unwrap();
    assert_eq!(
        parsed,
        ParsedTask {
            enabled: true,
            interval: 1800,
            binary: r"C:\Program Files\Recall & Tools\recall.exe".to_string(),
        }
    );

    let utf8_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<Task version="1.2">
  <Triggers><TimeTrigger><Repetition><Interval>PT1H</Interval></Repetition><Enabled>true</Enabled></TimeTrigger></Triggers>
  <Settings><Enabled>false</Enabled></Settings>
  <Actions><Exec><Command>C:\Windows\System32\conhost.exe</Command><Arguments>&quot;--headless&quot; &quot;C:\Recall\recall.exe&quot; &quot;__scheduled-run&quot;</Arguments></Exec></Actions>
</Task>"#;
    let parsed_utf8 = parse_task_xml(utf8_xml.as_bytes()).unwrap();
    assert_eq!(
        parsed_utf8,
        ParsedTask { enabled: false, interval: 3600, binary: r"C:\Recall\recall.exe".to_string() }
    );
}

#[test]
fn scheduled_run_cli_accepts_hyphen_prefixed_aws_values() {
    use clap::{Parser, Subcommand};

    #[derive(Parser)]
    struct TestCli {
        #[command(subcommand)]
        command: TestCommands,
    }

    #[derive(Subcommand)]
    enum TestCommands {
        #[command(name = "__scheduled-run")]
        ScheduledRun(super::super::ScheduledRunArgs),
    }

    let binary = Path::new(r"C:\Recall\recall.exe");
    let aws = BTreeMap::from([
        ("AWS_PROFILE", "-prod".to_string()),
        ("AWS_DEFAULT_PROFILE", "--fallback".to_string()),
        ("AWS_SHARED_CREDENTIALS_FILE", r"-creds\aws".to_string()),
        ("AWS_CONFIG_FILE", "--config".to_string()),
    ]);
    let runner_args = runner_arguments(binary, Job::RemoteSync, &aws).unwrap();
    let parsed = TestCli::try_parse_from(&runner_args[1..]).unwrap();
    let TestCommands::ScheduledRun(args) = parsed.command;
    assert_eq!(args.job, "remote-sync");
    assert_eq!(args.aws_profile.as_deref(), Some("-prod"));
    assert_eq!(args.aws_default_profile.as_deref(), Some("--fallback"));
    assert_eq!(args.aws_shared_credentials_file.as_deref(), Some(Path::new(r"-creds\aws")));
    assert_eq!(args.aws_config_file.as_deref(), Some(Path::new("--config")));
}
