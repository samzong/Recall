use super::*;

#[test]
fn invocation_probe_accepts_only_discovery_tool_input_and_deduplicates_a_session() {
    let root = temp_claude_root("invocation-probe");
    let project = root.join("projects").join("-tmp-probe");
    let path = write_user_jsonl(&project, "claude-session", "normal nonce-claude reference");
    let call = serde_json::json!({
        "type": "assistant",
        "message": {
            "content": [{
                "type": "tool_use",
                "name": "mcp__recall__list_recent_sessions",
                "input": {"invocation_nonce": "nonce-claude"}
            }]
        }
    });
    let mut file = fs::OpenOptions::new().append(true).open(path).unwrap();
    writeln!(file, "{call}").unwrap();
    writeln!(file, "{call}").unwrap();

    let result = probe_invocation_nonce_in(
        std::slice::from_ref(&root),
        "nonce-claude",
        InvocationProbeBudget::default(),
    );
    assert!(result.complete);
    assert_eq!(result.source_ids, vec!["claude-session".to_string()]);

    let normal = probe_invocation_nonce_in(
        std::slice::from_ref(&root),
        "normal nonce-claude reference",
        InvocationProbeBudget::default(),
    );
    assert!(normal.complete);
    assert!(normal.source_ids.is_empty());

    fs::remove_dir_all(&root).unwrap();
}
#[test]
fn invocation_probe_reports_multiple_source_sessions_without_guessing() {
    let root = temp_claude_root("invocation-probe-multiple");
    let project = root.join("projects").join("-tmp-probe");
    for session_id in ["claude-one", "claude-two"] {
        let path = write_user_jsonl(&project, session_id, "ordinary");
        let call = serde_json::json!({
            "type": "assistant",
            "message": {
                "content": [{
                    "type": "tool_use",
                    "name": "mcp__recall__search_sessions",
                    "input": {"query": "history", "invocation_nonce": "nonce-shared"}
                }]
            }
        });
        let mut file = fs::OpenOptions::new().append(true).open(path).unwrap();
        writeln!(file, "{call}").unwrap();
    }

    let result = probe_invocation_nonce_in(
        std::slice::from_ref(&root),
        "nonce-shared",
        InvocationProbeBudget::default(),
    );
    assert!(result.complete);
    assert_eq!(result.source_ids.len(), 2);

    fs::remove_dir_all(&root).unwrap();
}
#[test]
fn duplicate_session_ids_prefer_the_first_claude_root() {
    let preferred = temp_claude_root("duplicate-preferred");
    let fallback = temp_claude_root("duplicate-fallback");
    write_user_jsonl(&preferred.join("projects").join("-tmp-probe"), "shared-session", "preferred");
    write_user_jsonl(&fallback.join("projects").join("-tmp-probe"), "shared-session", "fallback");
    let roots = [preferred.clone(), fallback.clone()];

    let session_roots: Vec<_> = roots.into_iter().map(SessionRoot::ConfigDir).collect();
    let context = AdapterSyncContext::empty_for_test("claude-code");
    for force in [false, true] {
        let output = scan_roots_for_sync_output(
            &session_roots,
            &[],
            &context,
            ScanSettings { since_ts: None, include_events: true, force },
            "claude-code",
        )
        .unwrap();
        assert_eq!(output.scan.sessions.len(), 1);
        assert_eq!(output.scan.sessions[0].messages[0].content, "preferred");
    }

    fs::remove_dir_all(preferred).unwrap();
    fs::remove_dir_all(fallback).unwrap();
}
