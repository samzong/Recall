use super::*;

#[test]
fn titles_prose_code_and_tldr_hide_session_paths() {
    let mut item = session("s1");
    item.title = "/tmp/project/private.rs".into();
    let text = "Read /tmp/project/private.rs\n\n```text\n/tmp/project/private.rs\n```";
    let html = render_session_html_with_tldr(
        &item,
        &[message(Role::User, text, 0)],
        &[],
        &SessionDisplayMeta::default(),
        Some(text),
    );
    assert!(!html.contains("/tmp/project"));
    assert!(html.contains("private.rs"));
}

#[test]
fn markdown_drops_all_image_inner_events() {
    let mut out = String::new();
    render_markdown_blocks(
        &mut out,
        "![private-alt [private-link](https://example.com)](https://example.com/image)",
    );
    assert!(!out.contains("private-alt"));
    assert!(!out.contains("private-link"));
}

#[test]
fn mermaid_blocks_sanitize_paths_and_escape_untrusted_source() {
    let valid_and_hostile = concat!(
        "```mermaid\n",
        "flowchart TD\n",
        "  A[\"/tmp/project/private.rs\"] --> B[\"</pre><script>alert(1)</script><img src=x onerror=alert(1)>\"]\n",
        "```\n\n",
        "```mermaid\n",
        "flowchart TD\n",
        "  Broken -->\n",
        "```"
    );
    let html = render_html(&session("s1"), &[message(Role::Assistant, valid_and_hostile, 0)]);

    assert!(!html.contains("/tmp/project"));
    assert!(html.contains("private.rs"));
    assert!(!html.contains("<script>alert"));
    assert!(!html.contains("<img"));
    assert!(html.contains("&lt;script&gt;alert(1)&lt;/script&gt;"));
    assert!(html.contains("&lt;img src=x onerror=alert(1)&gt;"));
    assert_eq!(html.matches("class=\"language-mermaid\"").count(), 2);
    assert!(html.contains("Broken --&gt;"));
    assert!(html.contains(MERMAID_ENHANCE_SCRIPT));

    let plain = render_html(&session("s2"), &[message(Role::Assistant, "No diagrams here.", 0)]);
    assert!(!plain.contains(MERMAID_ENHANCE_SCRIPT));
}
