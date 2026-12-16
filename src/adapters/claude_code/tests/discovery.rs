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

    let _ = fs::remove_dir_all(&root);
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

    let _ = fs::remove_dir_all(&root);
}
#[test]
fn duplicate_session_ids_prefer_the_first_claude_root() {
    let preferred = temp_claude_root("duplicate-preferred");
    let fallback = temp_claude_root("duplicate-fallback");
    write_user_jsonl(&preferred.join("projects").join("-tmp-probe"), "shared-session", "preferred");
    write_user_jsonl(&fallback.join("projects").join("-tmp-probe"), "shared-session", "fallback");
    let roots = [preferred.clone(), fallback.clone()];

    let sessions = scan_claude_dirs(&roots).unwrap();
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].messages[0].content, "preferred");

    let store = setup_store();
    let session_roots: Vec<SessionRoot> =
        roots.iter().cloned().map(SessionRoot::ConfigDir).collect();
    let result = scan_roots_for_sync_output(
        &session_roots,
        &[],
        &AdapterSyncContext::from_store_for_test(&store, "claude-code").unwrap(),
        None,
        true,
        false,
        "claude-code",
    )
    .unwrap()
    .scan;
    assert_eq!(result.sessions.len(), 1);
    assert_eq!(result.sessions[0].messages[0].content, "preferred");

    let _ = fs::remove_dir_all(preferred);
    let _ = fs::remove_dir_all(fallback);
}
