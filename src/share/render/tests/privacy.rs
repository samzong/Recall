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
