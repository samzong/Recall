use super::*;

#[test]
fn structured_timeline_pairs_only_source_relations_and_orders_by_event_sequence() {
    let messages = [
        message(Role::User, "Question", 0),
        message(Role::Assistant, "Before tools", 1),
        message(Role::Assistant, "After tools", 2),
    ];
    let mut events = vec![
        event(4, "tool_result", Some(2), Some("call-1")),
        event(1, "tool_call", Some(1), None),
        event(5, "tool_result", Some(2), Some("call-1")),
        event(0, "tool_call", Some(1), Some("call-1")),
        event(2, "tool_result", Some(1), None),
    ];
    events[0].name = Some("Read".to_string());
    events[1].name = Some("Independent".to_string());
    events[2].status = Some("complete".to_string());
    events[3].name = Some("Read".to_string());
    events[3].target = Some("src/lib.rs".to_string());
    events[4].name = Some("Independent".to_string());

    let html = render_html_with_events(&session("s1"), &messages, &events);

    assert!(html.contains("3 tool executions"));
    assert_eq!(html.matches("call + result").count(), 1);
    assert_eq!(html.matches("Result: Tool result").count(), 3);
    assert_eq!(html.matches("class=\"lname\">Independent</span>").count(), 2);
    let before = html.find("Before tools").unwrap();
    let call = html.find("Target: src/lib.rs").unwrap();
    let first_result = html.find("Result: Tool result").unwrap();
    let after = html.find("After tools").unwrap();
    assert!(before < call);
    assert!(call < first_result);
    assert!(first_result < after);
}

#[test]
fn structured_timeline_filters_unpositioned_meta_and_explicitly_hidden_events() {
    let messages = [message(Role::Assistant, "Visible answer", 10)];
    let mut events = vec![
        event(0, "tool_call", Some(10), None),
        event(1, "tool_call", Some(10), None),
        event(2, "tool_call", Some(10), None),
        event(3, "tool_call", Some(10), None),
        event(4, "tool_call", None, None),
        event(5, "tool_call", Some(99), None),
    ];
    for (event, name) in events.iter_mut().zip([
        "unknown-visibility",
        "hidden",
        "inactive",
        "meta",
        "null-anchor",
        "invalid-anchor",
    ]) {
        event.name = Some(name.to_string());
    }
    events[1].visibility = Some(EvidenceVisibility::Hidden);
    events[2].visibility = Some(EvidenceVisibility::Inactive);
    events[3].is_meta = Some(true);

    let html = render_html_with_events(&session("s1"), &messages, &events);

    assert!(html.contains("unknown-visibility"));
    for excluded in ["hidden", "inactive", "meta", "null-anchor", "invalid-anchor"] {
        assert!(!html.contains(&format!(">{excluded}<")));
    }
}

#[test]
fn structured_timeline_deduplicates_claude_tool_only_messages_anchored_to_prior_text() {
    let mut claude_session = session("s1");
    claude_session.source = "claude-code".to_string();
    let messages = [
        message(Role::User, "Question", 0),
        message(Role::Assistant, "I will inspect it.", 1),
        message(Role::Assistant, "[Read] {\"path\":\"src/lib.rs\"}", 2),
        message(Role::User, "file body", 3),
    ];
    let mut call = event(0, "tool_call", Some(1), Some("tool-1"));
    call.name = Some("Read".to_string());
    call.target = Some("src/lib.rs".to_string());
    let result = event(1, "tool_result", Some(1), Some("tool-1"));

    let html = render_html_with_events(&claude_session, &messages, &[call, result]);

    assert_eq!(html.matches("class=\"log\"").count(), 1);
    assert_eq!(html.matches("class=\"turn user\"").count(), 1);
    assert!(!html.contains("file body"));

    let unpaired = render_html_with_events(
        &claude_session,
        &messages[..3]
            .iter()
            .cloned()
            .chain([message(Role::User, "real follow-up", 3)])
            .collect::<Vec<_>>(),
        &[event(0, "tool_call", Some(1), Some("tool-1"))],
    );
    assert_eq!(unpaired.matches("class=\"turn user\"").count(), 2);
    assert!(unpaired.contains("real follow-up"));
}

#[test]
fn structured_timeline_keeps_prose_in_claude_tool_first_messages() {
    let mut claude_session = session("s1");
    claude_session.source = "claude-code".to_string();
    let messages = [
        message(Role::User, "Question", 0),
        message(
            Role::Assistant,
            "[Read] {\"path\":\"Cargo.toml\"}\nI found the manifest.\n[Read] {\"path\":\"src/lib.rs\"}",
            1,
        ),
        message(Role::User, "library body\nmanifest body", 2),
        message(Role::Assistant, "Continue.", 3),
    ];
    let mut first_call = event(0, "tool_call", Some(0), Some("tool-before"));
    first_call.name = Some("Read".to_string());
    first_call.target = Some("Cargo.toml".to_string());
    let mut second_call = event(1, "tool_call", Some(1), Some("tool-after"));
    second_call.name = Some("Read".to_string());
    second_call.target = Some("src/lib.rs".to_string());
    let second_result = event(2, "tool_result", Some(1), Some("tool-after"));
    let first_result = event(3, "tool_result", Some(1), Some("tool-before"));

    let html = render_html_with_events(
        &claude_session,
        &messages,
        &[first_call, second_call, second_result, first_result],
    );

    assert_eq!(html.matches("class=\"log\"").count(), 2);
    assert_eq!(html.matches("class=\"turn user\"").count(), 1);
    assert!(html.contains("I found the manifest."));
    assert!(html.contains("Continue."));
    assert!(!html.contains("library body"));
    assert!(!html.contains("manifest body"));
}

#[test]
fn structured_timeline_preserves_user_prompt_after_cursor_inline_result() {
    let mut cursor_session = session("s1");
    cursor_session.source = "cursor".to_string();
    let messages = [
        message(Role::Assistant, "[tool:grep] {\"query\":\"needle\"}\n[tool_result:grep] found", 0),
        message(Role::User, "Now update the file", 1),
    ];
    let mut call = event(0, "tool_call", Some(0), Some("bubble-1"));
    call.name = Some("grep".to_string());
    let result = event(1, "tool_result", Some(0), Some("bubble-1"));

    let html = render_html_with_events(&cursor_session, &messages, &[call, result]);

    assert_eq!(html.matches("class=\"log\"").count(), 1);
    assert_eq!(html.matches("class=\"turn user\"").count(), 1);
    assert!(html.contains("Now update the file"));
}

#[test]
fn structured_timeline_falls_back_without_positioned_events_and_deduplicates_when_present() {
    let messages = [
        message(Role::Assistant, "Before\n[tool:Legacy] {\"path\":\"secret\"}\nAfter", 0),
        message(Role::User, "{\"ordinary\":\"json\"}", 1),
        message(Role::Assistant, "[tool:Uncovered] {\"path\":\"keep\"}", 2),
    ];
    let mut unpositioned = event(0, "tool_call", None, Some("call-1"));
    unpositioned.name = Some("Structured".to_string());
    let fallback = render_html_with_events(&session("s1"), &messages, &[unpositioned]);
    assert!(fallback.contains("Legacy"));
    assert!(fallback.contains("secret"));

    let mut positioned = event(0, "tool_call", Some(0), Some("call-1"));
    positioned.name = Some("Structured".to_string());
    positioned.target = Some("src/lib.rs".to_string());
    let structured = render_html_with_events(&session("s1"), &messages, &[positioned]);
    assert!(structured.contains("Before"));
    assert!(structured.contains("After"));
    assert!(structured.contains("Structured"));
    assert!(structured.contains("src/lib.rs"));
    assert!(!structured.contains("Legacy"));
    assert!(!structured.contains("secret"));
    assert!(structured.contains("ordinary"));
    assert!(structured.contains("Uncovered"));
    assert!(structured.contains("keep"));
    assert_eq!(structured.matches("class=\"log\"").count(), 2);
}

#[test]
fn structured_timeline_escapes_public_fields_and_omits_private_payloads() {
    let messages = [message(Role::Assistant, "Answer", 0)];
    let mut call = event(0, "tool_call", Some(0), Some("hostile"));
    call.name = Some("<img src=x onerror=alert(1)>".to_string());
    call.target = Some("**[click](javascript:alert(1))</pre><script>boom</script>".to_string());
    call.status = Some("ok</pre><script>status</script>".to_string());
    call.summary = Some("[tool] raw-argument-secret".to_string());
    call.attrs_json = Some("raw-argument-secret".to_string());
    call.source_path = Some("source-path-secret".to_string());
    let mut result = event(1, "tool_result", Some(0), Some("hostile"));
    result.summary = Some("source-file-content-secret".to_string());

    let html = render_html_with_events(&session("s1"), &messages, &[call, result]);

    assert!(html.contains("&lt;img src=x onerror=alert(1)&gt;"));
    assert!(html.contains("&lt;script&gt;boom&lt;/script&gt;"));
    assert!(html.contains("&lt;script&gt;status&lt;/script&gt;"));
    assert!(!html.contains("<script>boom"));
    assert!(!html.contains("raw-argument-secret"));
    assert!(!html.contains("source-file-content-secret"));
    assert!(!html.contains("source-path-secret"));
    assert!(!html.contains("hostile"));
}

#[test]
fn structured_timeline_applies_event_and_summary_budgets() {
    let messages = (0..300).map(|seq| message(Role::Assistant, "Answer", seq)).collect::<Vec<_>>();
    let mut events = (0..300)
        .map(|event_seq| {
            let mut event = event(event_seq, "tool_call", Some(event_seq), None);
            event.name = Some(format!("tool-{event_seq}"));
            event
        })
        .collect::<Vec<_>>();
    events[0].name = None;
    events[0].summary = Some("a".repeat(STRUCTURED_SUMMARY_CHAR_LIMIT + 20));

    let html = render_html_with_events(&session("s1"), &messages, &events);

    assert_eq!(html.matches("class=\"log\"").count(), STRUCTURED_EVENT_LIMIT);
    assert!(html.contains("Tool timeline truncated."));
    assert!(html.contains(&format!("Summary: {}…", "a".repeat(STRUCTURED_SUMMARY_CHAR_LIMIT - 1))));
    assert!(!html.contains("tool-299"));

    let messages = [message(Role::Assistant, "First", 0), message(Role::Assistant, "Second", 1)];
    let mut grouped_events =
        (0..255).map(|event_seq| event(event_seq, "tool_call", Some(0), None)).collect::<Vec<_>>();
    let mut excluded_call = event(255, "tool_call", Some(1), Some("pair"));
    excluded_call.name = Some("excluded-call".to_string());
    grouped_events.push(excluded_call);
    grouped_events.push(event(256, "tool_result", Some(1), Some("pair")));
    let grouped = render_html_with_events(&session("s1"), &messages, &grouped_events);
    assert_eq!(grouped.matches("class=\"log\"").count(), 255);
    assert!(!grouped.contains("excluded-call"));
}

#[test]
fn html_renderer_omits_local_directory() {
    let html = render_html(&session("s1"), &[]);
    assert!(!html.contains("/tmp/project"));
}

#[test]
fn local_preview_has_no_render_blocking_network_resources() {
    let html = render_session_preview_html(
        &session("s1"),
        &[message(
            Role::Assistant,
            "```mermaid\nflowchart TD\n  A[\"Start\"] --> B[\"End\"]\n```",
            0,
        )],
        &[],
        &SessionDisplayMeta::default(),
    );

    assert!(!html.contains("fonts.googleapis.com"));
    assert!(!html.contains("fonts.gstatic.com"));
    assert!(!html.contains("<script src="));
    assert!(!html.contains("<link rel=\"stylesheet\" href="));
    assert!(html.contains("data-mermaid-block"));
    assert!(html.contains("data-mermaid-diagram"));
}

#[test]
fn html_renderer_places_tldr_before_transcript_and_escapes_it() {
    let html = render_session_html_with_tldr(
        &session("s1"),
        &[message(Role::User, "First question", 0)],
        &[],
        &SessionDisplayMeta::default(),
        Some("**Query:** <script>alert('x')</script>"),
    );

    let tldr = html.find("class=\"tldr\"").unwrap();
    let first_turn = html.find("class=\"turn user\"").unwrap();
    assert!(tldr < first_turn);
    assert!(html.contains("TL;DR"));
    assert!(html.contains("&lt;script&gt;alert("));
    assert!(html.contains("&lt;/script&gt;"));
    assert!(!html.contains("<script>alert"));
}

#[test]
fn html_renderer_escapes_raw_html_and_filters_unsafe_links() {
    let html = render_html(
        &session("s1"),
        &[Message {
            session_id: "local-id".to_string(),
            role: Role::Assistant,
            content:
                "Inline <span>html</span> and [bad](javascript:alert(1)) plus [good](https://example.com).\n\n![alt](https://example.com/image.png)"
                    .to_string(),
            timestamp: None,
            seq: 0,
            ..Default::default()
        }],
    );
    assert!(html.contains("&lt;span&gt;html&lt;/span&gt;"));
    assert!(!html.contains("javascript:"));
    assert!(html.contains("<a href=\"https://example.com\">good</a>"));
    assert!(!html.contains("<img"));
    assert!(html.contains("alt"));
}

#[test]
fn html_renderer_batches_grok_tool_messages() {
    let html = render_html(
        &session("s1"),
        &[
            message(Role::Assistant, "Answer incoming.", 0),
            message(Role::Assistant, "[Read] {\"path\":\"src/share.rs\"}", 1),
            message(Role::Assistant, "[Glob] {\"glob_pattern\":\"**/*\"}", 2),
        ],
    );
    assert!(html.contains("<p>Answer incoming.</p>"));
    assert!(html.contains("class=\"tool-run\""));
    assert!(html.contains("2 tool executions"));
    assert!(html.contains("<span class=\"lname\">Read</span>"));
    assert!(html.contains("<span class=\"lname\">Glob</span>"));
    assert_eq!(html.matches("class=\"turn assistant\"").count(), 1);
    assert!(html.contains("role-label\">Assistant"));
    assert!(html.contains("assistant-body\"><div class=\"prose\"><p>Answer incoming.</p>"));
}

#[test]
fn html_renderer_treats_user_tool_results_as_logs_not_turns() {
    let html = render_html(
        &session("s1"),
        &[
            message(Role::User, "Read the config file.", 0),
            message(Role::Assistant, "[Read] {\"path\":\"config.toml\"}", 1),
            message(Role::User, "{\"method\":\"get_file\",\"content\":\"secret body\"}", 2),
            message(Role::Assistant, "Here is what the config says.", 3),
        ],
    );
    assert_eq!(html.matches("class=\"turn user\"").count(), 1);
    assert!(html.contains("<span class=\"tick-t\">Read the config file.</span>"));
    assert!(!html.contains("<span class=\"tick-t\">{&quot;method&quot;"));
    assert!(html.contains("2 tool executions"));
    assert!(html.contains("secret body"));
    assert!(html.contains("<p>Here is what the config says.</p>"));
}

#[test]
fn html_renderer_escapes_content() {
    let html =
        render_html(&session("s1"), &[message(Role::User, "<script>alert('x')</script>", 0)]);
    assert!(html.contains("&lt;script&gt;alert(&#39;x&#39;)&lt;/script&gt;"));
    assert!(!html.contains("<script>alert"));
}

#[test]
fn html_renderer_replaces_duplicate_final_with_cited_version() {
    let html = render_html(
        &session("s1"),
        &[
            message(Role::Assistant, "Final answer.", 0),
            Message {
                session_id: "local-id".to_string(),
                role: Role::Assistant,
                content:
                    "Final answer.\n<oai-mem-citation>\n<citation_entries>\nMEMORY.md:1-2|note=[used]\n</citation_entries>\n</oai-mem-citation>"
                        .to_string(),
                timestamp: None,
                seq: 1,
                ..Default::default()
            },
        ],
    );
    assert_eq!(html.matches("Final answer.").count(), 1);
    assert!(html.contains("<span class=\"lname\">Citation</span>"));
}

#[test]
fn html_renderer_unwraps_local_and_relative_markdown_links() {
    let content = concat!(
        "See [src/main.rs](/tmp/project/src/main.rs), ",
        "[`lib.rs`](src/lib.rs#L12), ",
        "[rel](./docs/guide.md), ",
        "[up](../README.md), ",
        "[abs](/etc/hosts), ",
        "[home](~/notes.md), ",
        "[file](file:///tmp/project/Cargo.toml), ",
        "[proto](//example.com/x), ",
        "[empty](), ",
        "[bare-hash](#), ",
        "[jump](#user-1), ",
        "[site](https://example.com/docs), and ",
        "[mail](mailto:dev@example.com)."
    );
    let item = session("s-links");
    let msgs = [message(Role::Assistant, content, 0)];
    let preview_html =
        render_session_preview_html(&item, &msgs, &[], &SessionDisplayMeta::default());
    let share_html = render_html(&item, &msgs);

    for html in [&preview_html, &share_html] {
        assert!(!html.contains("/tmp/project"), "{html}");
        for forbidden in [
            "href=\"src/main.rs\"",
            "href=\"src/lib.rs#L12\"",
            "href=\"./docs/guide.md\"",
            "href=\"../README.md\"",
            "href=\"/etc/hosts\"",
            "href=\"~/notes.md\"",
            "href=\"file://",
            "href=\"//example.com/x\"",
            "href=\"\"",
            "href=\"#\"",
        ] {
            assert!(!html.contains(forbidden), "unexpected {forbidden} in {html}");
        }
        for label in [
            "src/main.rs",
            "<code>lib.rs</code>",
            "rel",
            "up",
            "abs",
            "home",
            "file",
            "proto",
            "empty",
            "bare-hash",
        ] {
            assert!(html.contains(label), "missing unwrapped label {label} in {html}");
        }
        assert!(html.contains("<a href=\"#user-1\">jump</a>"), "{html}");
        assert!(html.contains("<a href=\"https://example.com/docs\">site</a>"), "{html}");
        assert!(html.contains("<a href=\"mailto:dev@example.com\">mail</a>"), "{html}");
    }
}
