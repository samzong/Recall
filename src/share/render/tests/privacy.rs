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

#[test]
fn equivalent_file_urls_and_repeated_separators_hide_home_and_session_paths() {
    let sanitizer = PathSanitizer::new(Some("/Users/alice/proj"), Some("/Users/alice"));
    for (input, expected) in [
        ("file://localhost/Users/alice/note.md", "file://localhost~/note.md"),
        ("FILE://LOCALHOST/Users/alice/note.md", "FILE://LOCALHOST~/note.md"),
        ("file:////Users/alice/note.md", "file:///~/note.md"),
        ("/Users//alice//proj/src/lib.rs", "src/lib.rs"),
        ("/Users/alice///proj", "."),
        ("/Users/alice2/keep.md", "/Users/alice2/keep.md"),
        ("prefix/Users/alice/note.md", "prefix/Users/alice/note.md"),
        ("file://remote/Users/alice/note.md", "file://remote/Users/alice/note.md"),
    ] {
        assert_eq!(sanitizer.sanitize(input), expected, "{input}");
    }
}

#[test]
fn windows_paths_keep_suffix_separators_and_partial_directory_names() {
    let sanitizer = PathSanitizer::new(Some(r"C:\Users\Alice\proj\"), Some(r"C:\Users\Alice\"));
    for (input, expected) in [
        (r"C:\Users\Alice\proj\src\main.rs", r"src\main.rs"),
        (r"C:\\Users\\Alice\\proj\\src\\main.rs", r"src\\main.rs"),
        ("c:/users/alice/proj/src/main.rs", "src/main.rs"),
        (r"C:\Users\Alice\note.md", r"~\note.md"),
        (r"C:\\Users\\Alice\\note.md", r"~\\note.md"),
        ("C:/Users/Alice/note.md", "~/note.md"),
        ("file:///C:/Users/Alice/note.md", "file:///~/note.md"),
        ("file://localhost/C:/Users/Alice/note.md", "file://localhost/~/note.md"),
        (r"C:\Users\Alice2\keep.md", r"C:\Users\Alice2\keep.md"),
    ] {
        assert_eq!(sanitizer.sanitize(input), expected, "{input}");
    }
    let unc = PathSanitizer::new(Some(r"\\server\share\proj"), Some(r"\\server\share\Alice"));
    assert_eq!(unc.sanitize(r"\\SERVER\share\proj\src\main.rs"), r"src\main.rs");
    assert_eq!(unc.sanitize(r"\\server\share\alice\note.md"), r"~\note.md");
}

#[test]
fn case_matching_respects_explicit_filesystem_semantics() {
    for case_insensitive in [false, true] {
        let sanitizer = PathSanitizer::with_case_sensitivity(
            Some("/Users/Alice/proj"),
            Some("/Users/Alice"),
            case_insensitive,
        );
        assert_eq!(
            sanitizer.sanitize("/users/alice/proj/src/lib.rs /users/alice/note.md"),
            if case_insensitive {
                "src/lib.rs ~/note.md"
            } else {
                "/users/alice/proj/src/lib.rs /users/alice/note.md"
            }
        );
        assert_eq!(sanitizer.sanitize("/users/alice2/keep.md"), "/users/alice2/keep.md");
    }
    for root in ["/", r"C:\", "C:/", ""] {
        let sanitizer = PathSanitizer::new(Some(root), Some(root));
        assert_eq!(
            sanitizer.sanitize("C:/Users/Alice/file /Users/Alice/file"),
            "C:/Users/Alice/file /Users/Alice/file"
        );
    }
}

#[test]
fn filesystem_case_probe_uses_existing_prefix_or_ancestor() {
    let root = tempfile::tempdir().unwrap();
    let directory = root.path().join("CaseProbe");
    std::fs::create_dir(&directory).unwrap();
    let flipped = root.path().join("cASEpROBE");
    let case_insensitive = std::fs::metadata(&flipped).is_ok();
    let home = directory.to_str().unwrap();
    let sanitizer = PathSanitizer::new(None, Some(home));
    let input = format!("{}/note.md", flipped.display());
    assert_eq!(sanitizer.sanitize(&input), if case_insensitive { "~/note.md" } else { &input });
    let missing = directory.join("MissingChild");
    let sanitizer = PathSanitizer::new(None, missing.to_str());
    let input = format!("{}/mISSINGcHILD/note.md", flipped.display());
    assert_eq!(sanitizer.sanitize(&input), if case_insensitive { "~/note.md" } else { &input });
}
