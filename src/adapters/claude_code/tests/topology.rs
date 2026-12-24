use super::*;

#[test]
fn project_key_to_path_decodes_dashes() {
    assert_eq!(project_key_to_path("-tmp-foo"), "/tmp/foo");
    assert_eq!(project_key_to_path("-Users-x-git-samzong-Recall"), "/Users/x/git/samzong/Recall");
}
#[test]
fn machinery_turn_keeps_usage_but_drops_message() {
    let dir = std::env::temp_dir().join(format!("recall-mach-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("sess.jsonl");
    let mut f = fs::File::create(&path).unwrap();
    writeln!(
        f,
        r#"{{"type":"user","message":{{"role":"user","content":"hi"}},"timestamp":"2026-05-20T10:00:00Z"}}"#
    )
    .unwrap();
    writeln!(
        f,
        r#"{{"type":"assistant","isSidechain":true,"message":{{"role":"assistant","content":"sub-agent work","usage":{{"input_tokens":100,"output_tokens":50}},"model":"claude-x"}},"timestamp":"2026-05-20T10:00:01Z"}}"#
    )
    .unwrap();

    let parsed = parse_conversation_jsonl(&path, 0, true).unwrap();

    assert!(
        parsed.messages.iter().all(|m| m.content != "sub-agent work"),
        "machinery turn must not be a stored message"
    );
    assert!(
        !parsed.usage_events.is_empty(),
        "usage event from the machinery turn must be preserved"
    );
    fs::remove_dir_all(&dir).unwrap();
}
#[test]
fn claude_topology_classifies_primary_and_subagent() {
    let primary = Path::new("/home/x/.claude/projects/proj/parent-uuid.jsonl");
    assert_eq!(
        claude_topology(primary, "parent-uuid", Some("parent-uuid"), None),
        (Some(ThreadRole::Primary), Vec::new())
    );

    let sub = Path::new("/home/x/.claude/projects/proj/parent-uuid/subagents/agent-abc.jsonl");
    assert_eq!(
        claude_topology(sub, "agent-abc", Some("parent-uuid"), None),
        (
            Some(ThreadRole::Subagent),
            vec![ParentLink {
                relation: ParentRelation::Spawn,
                source: "claude-code".to_string(),
                source_id: "parent-uuid".to_string(),
                parent_action_id: None
            }]
        )
    );
    assert_eq!(
        claude_topology(sub, "agent-abc", Some("parent-uuid"), Some("parent-hex")),
        (
            Some(ThreadRole::Subagent),
            vec![ParentLink {
                relation: ParentRelation::Spawn,
                source: "claude-code".to_string(),
                source_id: "agent-parent-hex".to_string(),
                parent_action_id: None
            }]
        )
    );
    assert_eq!(
        claude_topology(sub, "agent-abc", Some("parent-uuid"), Some("agent-parent-hex")),
        (
            Some(ThreadRole::Subagent),
            vec![ParentLink {
                relation: ParentRelation::Spawn,
                source: "claude-code".to_string(),
                source_id: "agent-parent-hex".to_string(),
                parent_action_id: None
            }]
        )
    );
    assert_eq!(
        claude_topology(sub, "agent-abc", Some("parent-uuid"), Some("abc")),
        (
            Some(ThreadRole::Subagent),
            vec![ParentLink {
                relation: ParentRelation::Spawn,
                source: "claude-code".to_string(),
                source_id: "parent-uuid".to_string(),
                parent_action_id: None
            }]
        )
    );

    assert_eq!(
        claude_topology(sub, "agent-abc", None, None),
        (Some(ThreadRole::Subagent), Vec::new())
    );
    assert_eq!(
        claude_topology(sub, "agent-abc", Some("agent-abc"), None),
        (Some(ThreadRole::Subagent), Vec::new())
    );
}
