use std::fmt::Write;

#[test]
fn command_candidates_decode_literals_without_inventing_execution() {
    use crate::types::{CommandEvidenceStatus, FileEvidenceKind};
    let patch =
        "*** Begin Patch\n*** Update File: /repo/DEVELOPMENT.md\n@@\n-old\n+new\n*** End Patch";
    for script in [
        format!("text(await tools.apply_patch({}));", serde_json::to_string(patch).unwrap()),
        format!(
            "const patch = {};\ntext(await tools.apply_patch(patch));",
            serde_json::to_string(patch).unwrap()
        ),
        format!("if (false) {{ await tools.apply_patch(`{patch}`); }}"),
        format!("text({});", serde_json::to_string(patch).unwrap()),
        format!("const patch = {} + suffix;", serde_json::to_string(patch).unwrap()),
    ] {
        let (files, status) =
            super::command_file_evidence("exec", Some(&serde_json::json!(script)), None);
        assert_eq!(status, CommandEvidenceStatus::Unsupported);
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].path, "/repo/DEVELOPMENT.md");
        assert_eq!(files[0].kind, FileEvidenceKind::Command);
        assert!(files[0].cwd.is_none());
    }
    for script in [
        format!(
            "text({});",
            serde_json::to_string(&format!("tools.apply_patch({patch:?})")).unwrap()
        ),
        format!("/* tools.apply_patch(`{patch}`) */"),
    ] {
        assert!(
            super::command_file_evidence("exec", Some(&serde_json::json!(script)), None)
                .0
                .is_empty()
        );
    }
    let (files, status) = super::command_file_evidence(
        "exec",
        Some(&serde_json::json!(
            "await tools.apply_patch(`*** Begin Patch\n*** Update File: ${file}\n*** End Patch`);"
        )),
        None,
    );
    assert!(files.is_empty());
    assert_eq!(status, CommandEvidenceStatus::Unsupported);
}

#[cfg(windows)]
#[test]
fn joining_recorded_directories_cannot_create_a_network_share() {
    assert_eq!(super::command_directory(Some("//example.invalid"), "share"), None);
    assert_eq!(super::command_directory(Some("/repo"), "src").as_deref(), Some("/repo/src"));
}

#[test]
fn command_candidates_keep_directory_and_heredoc_boundaries() {
    use crate::types::{CommandEvidenceStatus, FileOperation};
    let command = "git restore --staged -- index-only\ngit restore -- 'file one'\ncd /second && mv -- old new\ngit checkout -- ambiguous\napply_patch <<'PATCH'\n*** Begin Patch\n*** Delete File: /repo/deleted\n*** Add File: /repo/added\n+${literal}\n*** End Patch\nPATCH\ncat <<'QUOTE'\ngit restore -- not-executed\nQUOTE";
    let script = format!(
        "await tools.exec_command({{cmd:{},workdir:'/first',yield_time_ms:1000}});",
        serde_json::to_string(command).unwrap()
    );
    let (files, status) =
        super::command_file_evidence("functions.exec", Some(&serde_json::json!(script)), None);
    assert_eq!(status, CommandEvidenceStatus::Unsupported);
    assert_eq!(
        files.iter().map(|file| file.path.as_str()).collect::<Vec<_>>(),
        ["file one", "old", "new", "ambiguous", "/repo/deleted", "/repo/added"]
    );
    assert_eq!(files[0].cwd.as_deref(), Some("/first"));
    assert_eq!(files[1].cwd.as_deref(), Some("/second"));
    assert_eq!(files[1].operation, FileOperation::MoveFrom);
    assert_eq!(files[2].operation, FileOperation::MoveTo);
    assert!(files[3].cwd.is_none());
    assert_eq!(files[4].operation, FileOperation::Delete);
    let (files, status) = super::command_file_evidence(
        "exec",
        Some(&serde_json::json!(
            "tools.exec_command({cmd:'git checkout -- relative', workdir: destination});"
        )),
        None,
    );
    assert_eq!(status, CommandEvidenceStatus::Unsupported);
    assert_eq!(files.len(), 1);
    assert!(files[0].cwd.is_none());
    let (files, status) = super::command_file_evidence(
        "exec_command",
        Some(
            &serde_json::json!({"cmd":"printf 'git restore -- absent'\ngit -C /target restore -- file", "workdir":"/session"}),
        ),
        None,
    );
    assert_eq!(status, CommandEvidenceStatus::Complete);
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].cwd.as_deref(), Some("/target"));
}

#[test]
fn heredoc_target_is_distinct_from_printed_command_text() {
    let command = "cat > scripts/regenerate-changelog <<'HOOK'\n#!/bin/sh\ngit restore -- printed-only\nHOOK\ncat <<'TEXT'\ncat > not-written <<INNER\nTEXT";
    let (files, _) = super::shell_file_evidence(command, Some("/repo"));
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].path, "scripts/regenerate-changelog");
    assert_eq!(files[0].cwd.as_deref(), Some("/repo"));
    assert_eq!(files[0].kind, crate::types::FileEvidenceKind::Command);
    let (files, _) = super::command_file_evidence(
        "exec_command",
        Some(&serde_json::json!({"cmd":"git restore -- tracked"})),
        Some("/native-turn"),
    );
    assert_eq!(files[0].cwd.as_deref(), Some("/native-turn"));
    let (files, status) = super::shell_file_evidence(
        "python <<'PY'\nignored()\nPY\ngit restore -- uncertain",
        Some("/repo"),
    );
    assert_eq!(status, crate::types::CommandEvidenceStatus::Unsupported);
    assert_eq!(files.len(), 1);
    assert!(files[0].cwd.is_none());
    for command in [
        "apply_patch <<'PATCH' 2>/dev/null\n*** Begin Patch\n*** Update File: /repo/a.rs\n@@\n-old\n+new\n*** End Patch\nPATCH",
        "git restore -- ' '",
    ] {
        let (files, status) = super::shell_file_evidence(command, Some("/repo"));
        assert_eq!(status, crate::types::CommandEvidenceStatus::Unsupported);
        assert!(files.iter().all(|file| !file.path.trim().is_empty()));
    }
}

#[test]
fn command_scan_limits_are_explicit() {
    use crate::types::CommandEvidenceStatus;
    let script = " ".repeat(1_048_577);
    let (files, status) =
        super::command_file_evidence("exec", Some(&serde_json::json!(script)), None);
    assert!(files.is_empty());
    assert_eq!(status, CommandEvidenceStatus::LimitExceeded);
    let (files, status) =
        super::command_file_evidence("exec", Some(&serde_json::json!("a;".repeat(16_385))), None);
    assert!(files.is_empty());
    assert_eq!(status, CommandEvidenceStatus::LimitExceeded);
    let mut patch = String::from("*** Begin Patch\n");
    for i in 0..257 {
        writeln!(patch, "*** Add File: /repo/{i}\n+x").unwrap();
    }
    patch.push_str("*** End Patch");
    let script = format!("tools.apply_patch({});", serde_json::to_string(&patch).unwrap());
    let (files, status) =
        super::command_file_evidence("exec", Some(&serde_json::json!(script)), None);
    assert_eq!(files.len(), 256);
    assert_eq!(status, CommandEvidenceStatus::LimitExceeded);
}

#[test]
fn value_summary_unwraps_content_block_arrays_without_altering_non_text_json() {
    let codex_blocks = serde_json::json!([
        {"type": "input_text", "text": "Script completed\nWall time 0.6 seconds\nOutput:\n"},
        {"type": "input_text", "text": format!("error: \"quoted\"\n{}", "x".repeat(5_000))}
    ]);
    let unwrapped = super::value_summary(&codex_blocks);
    assert!(unwrapped.starts_with("error: \"quoted\"\n"));
    assert!(!unwrapped.contains("input_text"));
    assert!(!unwrapped.contains("Wall time"));

    let claude_blocks = serde_json::json!([
        {"type": "image", "source": {"type": "base64", "data": "AAAA"}},
        {"type": "text", "text": "permission denied"}
    ]);
    assert_eq!(super::value_summary(&claude_blocks), "permission denied");

    let kiro_blocks = serde_json::json!([{"Text": "ok from kiro"}]);
    assert_eq!(super::value_summary(&kiro_blocks), "ok from kiro");

    let structured = serde_json::json!([{"id": 1, "name": "a"}, {"id": 2, "name": "b"}]);
    assert_eq!(super::value_summary(&structured), structured.to_string());
}

#[test]
fn tool_result_event_preserves_head_and_tail_beyond_4096_bytes() {
    let context = super::EventContext {
        event_seq: 1,
        timestamp: Some(1_000),
        source_path: None,
        source_event_id: None,
        message_seq: Some(0),
        parser_version: 1,
    };
    let long_output = format!(
        "Command exited with code 1.\n{}\nfatal: untracked files: exit status 128",
        "中".repeat(2_000)
    );
    let ev = super::tool_result_event(context, Some("run_command".into()), Some(long_output));
    let summary = ev.summary.as_deref().unwrap();
    assert!(summary.len() <= super::EVENT_SUMMARY_MAX_BYTES, "len={}", summary.len());
    assert!(summary.starts_with("Command exited with code 1."));
    assert!(summary.contains("\n…\n"));
    assert!(summary.ends_with("fatal: untracked files: exit status 128"));
}
