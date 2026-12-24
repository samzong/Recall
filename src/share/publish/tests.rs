use super::*;
use crate::share::render::render_session_html;
use crate::share::test_session as session;
use crate::types::{Message, Role, SessionEventRecord};

#[test]
fn share_id_prefers_source_id() {
    assert_eq!(
        share_id_for_session(&session("019e6d8d-588b-7fd2-a326-c525469ed120")),
        "019e6d8d-588b-7fd2-a326-c525469ed120"
    );
}

#[test]
fn lookup_pages_project_domain_uses_wrangler_project_domains() {
    let projects = serde_json::json!([
        {
            "Project Name": "other",
            "Project Domains": "other.pages.dev"
        },
        {
            "Project Name": "recall-share-a1b2c3d4e5f6",
            "Project Domains": "custom.example.com, recall-share-a1b2c3d4e5f6.pages.dev"
        }
    ]);
    assert_eq!(
        lookup_pages_project_domain(&projects, "recall-share-a1b2c3d4e5f6").as_deref(),
        Some("recall-share-a1b2c3d4e5f6.pages.dev")
    );
    assert_eq!(lookup_pages_project_domain(&projects, "missing"), None);
}

#[test]
fn share_id_sanitizes_path_chars() {
    assert_eq!(share_id_for_session(&session("foo/bar baz")), "foo-bar-baz");
}

#[test]
fn local_preview_and_publish_dry_run_share_identical_timeline_semantics() {
    let session = session("same-timeline");
    let messages = [Message {
        session_id: "local-id".to_string(),
        role: Role::Assistant,
        content: "Answer".to_string(),
        timestamp: None,
        seq: 0,
        ..Default::default()
    }];
    let events = [session_event(0, "tool_call"), session_event(1, "tool_result")];
    let local = create_session_preview(&session, &messages, &events, &[]).unwrap();
    let local_html = fs::read_to_string(local.path()).unwrap();
    let publish_dir = tempfile::tempdir().unwrap();
    let config = AppConfig {
        share: Some(ShareConfig {
            provider: PROVIDER_CLOUDFLARE_PAGES.to_string(),
            project_name: "recall-share-test".to_string(),
            project_domain: "recall-share-test.pages.dev".to_string(),
            publish_dir: publish_dir.path().to_string_lossy().to_string(),
        }),
        ..Default::default()
    };
    let (_, published_html) = build_bundle_publish_preview(
        &config,
        &[crate::share::BundledSessionInput {
            display_title: session.title.clone(),
            session,
            messages: messages.to_vec(),
            events: events.to_vec(),
            display_meta: Default::default(),
            parent_id: None,
            depth: 0,
            relation: None,
            via: None,
            role_label: None,
            spawn_anchor: None,
        }],
        &ShareRenderOptions::default(),
    )
    .unwrap();

    assert!(published_html.contains("call + result"));
    assert!(
        published_html.find("Target: src/lib.rs").unwrap()
            < published_html.find("Result: Tool result").unwrap()
    );
    assert!(local_html.contains("call + result"));
    assert!(
        local_html.find("Target: src/lib.rs").unwrap()
            < local_html.find("Result: Tool result").unwrap()
    );
}

#[test]
fn publish_dir_rejects_unmanaged_files() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("canary-secret"), "do not publish").unwrap();

    let error = init_publish_dir(dir.path()).unwrap_err();

    assert!(error.to_string().contains("not managed by Recall"));
    assert!(!dir.path().join("_headers").exists());
    assert!(!dir.path().join("robots.txt").exists());

    let spoofed = tempfile::tempdir().unwrap();
    fs::write(spoofed.path().join(PUBLISH_DIR_MARKER), "not Recall").unwrap();
    assert!(init_publish_dir(spoofed.path()).is_err());

    let managed = tempfile::tempdir().unwrap();
    init_publish_dir(managed.path()).unwrap();
    assert!(managed.path().join(PUBLISH_DIR_MARKER).is_file());
    init_publish_dir(managed.path()).unwrap();
    fs::write(managed.path().join("later-canary"), "do not publish").unwrap();
    assert!(init_publish_dir(managed.path()).is_err());

    let legacy = tempfile::tempdir().unwrap();
    fs::write(legacy.path().join("_headers"), HEADERS).unwrap();
    fs::write(legacy.path().join("robots.txt"), ROBOTS).unwrap();
    let session = session("legacy-session");
    let meta = collect_session_display_meta(&session, &[]);
    fs::write(
        legacy.path().join("legacy-session.html"),
        render_session_html(&session, &[], &[], &meta),
    )
    .unwrap();
    init_publish_dir(legacy.path()).unwrap();
    assert!(legacy.path().join(PUBLISH_DIR_MARKER).is_file());
    init_publish_dir(legacy.path()).unwrap();
}

#[test]
fn dry_run_output_and_overwrite_diff_work_with_multi_session_bundle() {
    use crate::session::related::RelatedRelation;
    use crate::share::meta::SessionDisplayMeta;
    use crate::types::{Message, Role};

    let publish_dir = tempfile::tempdir().unwrap();
    init_publish_dir(publish_dir.path()).unwrap();
    let output_dir = tempfile::tempdir().unwrap();
    let out_path = output_dir.path().join("nested/share.html");

    let config = AppConfig {
        share: Some(ShareConfig {
            provider: PROVIDER_CLOUDFLARE_PAGES.to_string(),
            project_name: "recall-share-test".to_string(),
            project_domain: "recall-share-test.pages.dev".to_string(),
            publish_dir: publish_dir.path().to_string_lossy().to_string(),
        }),
        ..Default::default()
    };

    let mut s1 = session("root-src");
    s1.id = "r1".into();
    s1.source = "codex".into();
    let mut s2 = session("child-a");
    s2.id = "c1".into();
    s2.source = "claude-code".into();
    let mut s3 = session("child-b");
    s3.id = "c2".into();
    s3.source = "codex".into();

    let make_input = |s: Session, parent: Option<&str>, depth: usize| BundledSessionInput {
        messages: vec![Message {
            session_id: s.id.clone(),
            role: Role::User,
            content: "hi".into(),
            timestamp: None,
            seq: 0,
            ..Default::default()
        }],
        events: vec![],
        display_meta: SessionDisplayMeta::default(),
        parent_id: parent.map(String::from),
        depth,
        relation: parent.map(|_| RelatedRelation::Spawn),
        via: None,
        role_label: None,
        display_title: s.title.clone(),
        spawn_anchor: None,
        session: s,
    };

    let prior_bundle = vec![make_input(s1.clone(), None, 0), make_input(s2, Some("r1"), 1)];
    let prior_html = render_bundle_html(&prior_bundle, None, true).unwrap();
    fs::write(publish_dir.path().join("root-src.html"), &prior_html).unwrap();
    init_publish_dir(publish_dir.path()).unwrap();

    let next_bundle = vec![make_input(s1, None, 0), make_input(s3, Some("r1"), 1)];
    let preview =
        dry_run_bundle_to_output(&config, &next_bundle, &ShareRenderOptions::default(), &out_path)
            .unwrap();
    assert!(out_path.is_file());
    let written = fs::read_to_string(&out_path).unwrap();
    assert!(written.contains("codex:child-b"));
    assert_eq!(fs::read_to_string(publish_dir.path().join("root-src.html")).unwrap(), prior_html);
    assert_eq!(
        preview.bundle_diff,
        Some(BundleDiff {
            added: vec!["codex:child-b".to_string()],
            removed: vec!["claude-code:child-a".to_string()],
        })
    );
}

fn session_event(event_seq: u32, kind: &str) -> SessionEventRecord {
    SessionEventRecord {
        command_evidence_status: None,
        files: Vec::new(),
        event_seq,
        timestamp: None,
        kind: kind.to_string(),
        actor: if kind == "tool_result" { "tool" } else { "assistant" }.to_string(),
        name: (kind == "tool_call").then(|| "Read".to_string()),
        status: None,
        target: (kind == "tool_call").then(|| "src/lib.rs".to_string()),
        message_seq: Some(0),
        summary: None,
        source_path: None,
        source_event_id: Some(format!("source-{event_seq}")),
        tool_call_id: Some("call-1".to_string()),
        is_meta: None,
        visibility: None,
        attrs_json: None,
        parser_version: 1,
        ..Default::default()
    }
}

#[test]
fn secret_gate_refuses_before_output_and_reports_only_safe_metadata() {
    let dir = tempfile::tempdir().unwrap();
    let output = dir.path().join("share.html");
    fs::write(&output, "keep").unwrap();
    let token = format!("{}{}", "ghp_", "A".repeat(36));
    let mut selected = session("selected");
    selected.title = token.clone();
    let input = BundledSessionInput {
        display_title: selected.title.clone(),
        session: selected,
        messages: Vec::new(),
        events: Vec::new(),
        display_meta: Default::default(),
        parent_id: None,
        depth: 0,
        relation: None,
        via: None,
        role_label: None,
        spawn_anchor: None,
    };
    let config = AppConfig::default();
    let inputs = [input];
    let options = ShareRenderOptions::default();
    for result in [
        dry_run_bundle_to_output(&config, &inputs, &options, &output),
        preview_bundle_with_options(&config, &inputs, &options),
    ] {
        let error = result.unwrap_err().to_string();
        assert!(error.contains("github_token"));
        assert!(error.contains("--allow-secrets"));
        assert!(!error.contains(&token));
    }
    assert_eq!(fs::read_to_string(&output).unwrap(), "keep");
    let options = ShareRenderOptions { allow_secrets: true, ..Default::default() };
    let preview = dry_run_bundle_to_output(&config, &inputs, &options, &output).unwrap();
    assert_eq!(preview.secret_warnings.len(), 1);
    assert!(fs::read_to_string(&output).unwrap().contains(&token));
}

#[test]
fn public_fields_and_rendered_credentials_are_gated_before_writes() {
    let dir = tempfile::tempdir().unwrap();
    let output = dir.path().join("share.html");
    let token = format!("ghp_{}", "A".repeat(36));
    for field in [
        "name",
        "status",
        "model",
        "thinking",
        "source",
        "source_id",
        "display_title",
        "role_label",
        "markdown_escape",
    ] {
        let selected = session("selected");
        let mut item = BundledSessionInput {
            display_title: selected.title.clone(),
            session: selected,
            messages: vec![Message {
                session_id: "local-id".into(),
                role: Role::Assistant,
                content: "Safe content".into(),
                timestamp: None,
                seq: 0,
                ..Default::default()
            }],
            events: vec![session_event(0, "tool_call")],
            display_meta: Default::default(),
            parent_id: None,
            depth: 0,
            relation: None,
            via: None,
            role_label: None,
            spawn_anchor: None,
        };
        match field {
            "name" => item.events[0].name = Some(token.clone()),
            "status" => item.events[0].status = Some(token.clone()),
            "model" => item.display_meta.models.push(token.clone()),
            "thinking" => item.display_meta.thinking_depths.push(token.clone()),
            "source" => item.session.source = token.clone(),
            "source_id" => item.session.source_id = token.clone(),
            "display_title" => item.display_title = token.clone(),
            "role_label" => {
                item.role_label = Some(token.clone());
                item.via = Some("confer".into());
            }
            "markdown_escape" => item.messages[0].content = format!("ghp\\_{}", "A".repeat(36)),
            _ => panic!("unknown field {field}"),
        }
        let mut child = item.clone();
        child.session.id = "child".into();
        child.parent_id = Some(item.session.id.clone());
        child.spawn_anchor = Some(0);
        let inputs = [item, child];
        fs::write(&output, "keep").unwrap();
        for result in [
            dry_run_bundle_to_output(
                &AppConfig::default(),
                &inputs,
                &ShareRenderOptions::default(),
                &output,
            ),
            preview_bundle_with_options(
                &AppConfig::default(),
                &inputs,
                &ShareRenderOptions::default(),
            ),
        ] {
            let error = result.unwrap_err().to_string();
            assert!(error.contains("github_token"), "{field}: {error}");
            assert!(!error.contains(&token));
        }
        assert_eq!(fs::read_to_string(&output).unwrap(), "keep");
        let allowed = ShareRenderOptions { allow_secrets: true, ..Default::default() };
        let preview =
            dry_run_bundle_to_output(&AppConfig::default(), &inputs, &allowed, &output).unwrap();
        assert!(!preview.secret_warnings.is_empty(), "{field}");
        assert!(fs::read_to_string(&output).unwrap().contains(&token), "{field}");
    }
}

#[test]
fn rendered_basic_auth_placeholders_remain_shareable() {
    let dir = tempfile::tempdir().unwrap();
    let output = dir.path().join("share.html");
    let placeholder = "https://alice:<token>@example.com";
    for content in [
        placeholder.to_string(),
        format!("`{placeholder}`"),
        format!("```text\n{placeholder}\n```"),
        placeholder.to_uppercase(),
        format!(
            "```json\n{}\n```",
            r#"{"homepage":"https://github.com","email":"dev@example.org"}"#,
        ),
    ] {
        let messages = [Message {
            session_id: "local-id".into(),
            role: Role::Assistant,
            content,
            timestamp: None,
            seq: 0,
            ..Default::default()
        }];
        let mut event = session_event(0, "tool_call");
        event.target = Some(placeholder.into());
        let selected = session("placeholder");
        let input = BundledSessionInput {
            display_title: selected.title.clone(),
            session: selected,
            messages: messages.to_vec(),
            events: vec![event],
            display_meta: Default::default(),
            parent_id: None,
            depth: 0,
            relation: None,
            via: None,
            role_label: None,
            spawn_anchor: None,
        };
        let preview = dry_run_bundle_to_output(
            &AppConfig::default(),
            &[input],
            &ShareRenderOptions::default(),
            &output,
        )
        .unwrap();
        assert!(preview.secret_warnings.is_empty());
        assert!(output.is_file());
    }
}
