use super::*;

#[test]
fn html_renderer_uses_reading_layout_and_code_blocks() {
    let html =
        render_html(&session("s1"), &[message(Role::User, "Run this:\n```bash\nnpm test\n```", 0)]);
    assert!(html.contains("--read-width:716px"));
    assert!(html.contains("class=\"site-header\""));
    assert!(html.contains("class=\"user-block\""));
    assert!(html.contains("<pre class=\"code-block\">"));
    assert!(html.contains("npm test"));
}

#[test]
fn html_renderer_wraps_box_drawing_tables_in_preformatted_block() {
    let html = render_html(
        &session("s1"),
        &[message(
            Role::User,
            "Author rejection cases:\n\n┌────────┬──────────────────────────┐\n│ Field  │ Reject when matched      │\n└────────┴──────────────────────────┘",
            0,
        )],
    );
    assert!(html.contains("preformatted"));
    assert!(html.contains("┌────"));
    assert!(!html.contains("<p>┌"));
    assert!(html.contains("overflow-x:auto"));
    assert!(html.contains("overflow-wrap:anywhere"));
}

#[test]
fn html_renderer_dedents_fenced_code_blocks() {
    let html = render_html(
        &session("s1"),
        &[message(
            Role::Assistant,
            "Example:\n```yaml\n     skill:\n       root: skills/mosoo\n```",
            0,
        )],
    );
    assert!(
        html.contains(
            "<pre class=\"code-block\"><code class=\"language-yaml\">skill:\n  root: skills/mosoo</code></pre>"
        )
    );
}

#[test]
fn path_sanitizer_strips_session_dir_and_replaces_home_in_targets_and_logs() {
    let mut s = session("s-sanitize");
    s.directory = Some("/Users/tester/git/Recall".to_string());
    let sanitizer = PathSanitizer::new(s.directory.as_deref(), Some("/Users/tester"));
    assert_eq!(sanitizer.sanitize("/Users/tester/git/Recall/src/lib.rs"), "src/lib.rs");
    assert_eq!(
        sanitizer.sanitize("/Users/tester/.local/state/confer/rooms.json"),
        "~/.local/state/confer/rooms.json"
    );

    let mut ev = event(0, "file_read", Some(0), None);
    ev.name = Some("Read".to_string());
    ev.target = Some("/Users/tester/git/Recall/src/share/render.rs".to_string());
    let messages = [
        message(Role::User, "Check files", 0),
        message(Role::Assistant, "[Read] {\"path\":\"/Users/tester/git/Recall/Cargo.toml\"}", 1),
    ];
    let html = render_html_with_events(&s, &messages, &[ev]);
    assert!(html.contains("Target: src/share/render.rs"));
    assert!(!html.contains("/Users/tester/git/Recall/src/share/render.rs"));
    assert!(html.contains("Cargo.toml"));
    assert!(!html.contains("/Users/tester/git/Recall/Cargo.toml"));
}

#[test]
fn multi_session_bundle_renders_three_column_tree_spawn_cards_and_fork_trimming() {
    let mut root_s = session("root-src");
    root_s.id = "root-id".into();
    root_s.source = "codex".into();
    root_s.title = "Main Thread".into();

    let mut spawn_s = session("spawn-src");
    spawn_s.id = "spawn-id".into();
    spawn_s.source = "claude-code".into();
    spawn_s.title = "Spawned Agent".into();

    let mut fork_s = session("fork-src");
    fork_s.id = "fork-id".into();
    fork_s.source = "codex".into();
    fork_s.title = "Forked Agent".into();

    let mut orphan_fork = session("orphan-fork-src");
    orphan_fork.id = "orphan-fork-id".into();
    orphan_fork.source = "codex".into();
    orphan_fork.title = "Orphan Fork".into();

    let root_msgs =
        vec![message(Role::User, "Start task", 0), message(Role::Assistant, "Spawning helper", 1)];
    let fork_msgs = vec![
        message(Role::User, "Start task", 0),
        message(Role::Assistant, "Spawning helper", 1),
        message(Role::User, "Fork follow-up", 2),
    ];
    let fork_events = vec![event(0, "tool_call", Some(0), None), {
        let mut e = event(1, "tool_call", Some(2), None);
        e.name = Some("ForkTool".into());
        e
    }];

    let inputs = vec![
        BundledSessionInput {
            session: root_s,
            messages: root_msgs,
            events: vec![],
            display_meta: SessionDisplayMeta::default(),
            parent_id: None,
            depth: 0,
            relation: None,
            via: None,
            role_label: None,
            display_title: "Main Thread".into(),
            spawn_anchor: None,
        },
        BundledSessionInput {
            session: spawn_s,
            messages: vec![message(Role::User, "Sub prompt", 0)],
            events: vec![],
            display_meta: SessionDisplayMeta::default(),
            parent_id: Some("root-id".into()),
            depth: 1,
            relation: Some(RelatedRelation::Spawn),
            via: None,
            role_label: None,
            display_title: "Spawned Agent".into(),
            spawn_anchor: Some(1),
        },
        BundledSessionInput {
            session: fork_s,
            messages: fork_msgs.clone(),
            events: fork_events,
            display_meta: SessionDisplayMeta::default(),
            parent_id: Some("root-id".into()),
            depth: 1,
            relation: Some(RelatedRelation::Fork),
            via: None,
            role_label: None,
            display_title: "Forked Agent".into(),
            spawn_anchor: None,
        },
        BundledSessionInput {
            session: orphan_fork,
            messages: fork_msgs,
            events: vec![],
            display_meta: SessionDisplayMeta::default(),
            parent_id: Some("missing-parent".into()),
            depth: 1,
            relation: Some(RelatedRelation::Fork),
            via: None,
            role_label: None,
            display_title: "Orphan Fork".into(),
            spawn_anchor: None,
        },
    ];

    let html = render_bundle_html(&inputs, None, false).unwrap();
    assert!(html.contains("<meta name=\"recall-session-count\" content=\"4\">"));
    assert!(html.contains("[hidden]{display:none !important}"));
    assert!(html.contains("<meta name=\"recall-bundle-sessions\" content=\"codex:root-src,claude-code:spawn-src,codex:fork-src,codex:orphan-fork-src\">"));
    assert!(html.contains("Codex + Claude · 4 sessions"));
    assert!(html.contains("class=\"layout has-tree\""));
    assert!(html.contains("class=\"session-tree\""));
    assert!(html.contains("class=\"mobile-tree-switcher\""));
    assert!(html.contains("id=\"panel-root\""));
    assert!(html.contains("id=\"panel-s1\""));
    assert!(html.contains("id=\"panel-s2\""));
    assert!(html.contains("id=\"root-user-1\""));
    assert!(html.contains("id=\"s2-user-1\""));
    assert!(html.contains("<a class=\"spawn-card\" href=\"?s=s1\" data-panel-target=\"s1\">"));
    assert!(html.contains("<div class=\"fork-banner\">Inherited first 2 messages from <a href=\"?s=root\" data-panel-target=\"root\">Main Thread</a></div>"));
    assert!(html.contains("ForkTool"));
    let s2_start = html.find("id=\"panel-s2\"").unwrap();
    let s3_start = html.find("id=\"panel-s3\"").unwrap();
    let s2_html = &html[s2_start..s3_start];
    assert!(!s2_html.contains("Start task"));
    assert!(s2_html.contains("Fork follow-up"));
    let s3_html = &html[s3_start..];
    assert!(!s3_html.contains("fork-banner"));
    assert!(s3_html.contains("Start task"));
}

#[test]
fn single_session_bundle_keeps_two_column_invariance_and_rejects_over_cap() {
    let one = BundledSessionInput {
        session: session("only"),
        messages: vec![message(Role::User, "Hello", 0)],
        events: vec![],
        display_meta: SessionDisplayMeta::default(),
        parent_id: None,
        depth: 0,
        relation: None,
        via: None,
        role_label: None,
        display_title: "Only".into(),
        spawn_anchor: None,
    };
    let single = render_bundle_html(std::slice::from_ref(&one), None, false).unwrap();
    assert!(!single.contains("<body class=\"has-tree\">"));
    assert!(!single.contains("class=\"layout has-tree\""));
    assert!(!single.contains("recall-session-count"));
    assert!(single.contains("id=\"user-1\""));

    let too_many: Vec<BundledSessionInput> = (0..=MAX_BUNDLE_SESSIONS)
        .map(|i| {
            let mut item = one.clone();
            item.session.id = format!("id-{i}");
            item.session.source_id = format!("src-{i}");
            item
        })
        .collect();
    let err = render_bundle_html(&too_many, None, false).unwrap_err();
    assert!(err.to_string().contains("65"));
    assert!(err.to_string().contains("64"));
}
