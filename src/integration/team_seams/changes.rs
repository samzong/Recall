use super::*;

fn changes(store: &Store, project: &str, after: &str, limit: usize) -> Vec<serde_json::Value> {
    let mut out = Vec::new();
    crate::export::write_changes(
        store,
        &mut out,
        project,
        Some("codex"),
        after,
        limit,
        crate::export::ChangeFields::Conversation,
    )
    .unwrap();
    String::from_utf8(out).unwrap().lines().map(|s| serde_json::from_str(s).unwrap()).collect()
}

#[test]
fn changes_preserve_identity_across_indexes_but_reject_foreign_progress() {
    let a = Store::open_in_memory().unwrap();
    let b = Store::open_in_memory().unwrap();
    persist(&a, "a", "original", &[]);
    let mut copy = session("other", "github.com/acme/api");
    copy.source_id = "raw-a".into();
    b.insert_session(&copy).unwrap();
    let page = changes(&a, "all", "0", 1);
    let other = changes(&b, "all", "0", 1);
    assert_eq!(page[1]["stable_id"], other[1]["stable_id"]);
    assert_ne!(page[1]["copy_id"], other[1]["copy_id"]);
    assert_ne!(page[0]["stream_id"], other[0]["stream_id"]);
    let cursor = page[2]["cursor"].as_str().unwrap();
    for (store, project, source) in [
        (&b, "all", Some("codex")),
        (&a, "https://github.com/acme/api", Some("codex")),
        (&a, "all", None),
    ] {
        let mut out = Vec::new();
        assert!(
            crate::export::write_changes(
                store,
                &mut out,
                project,
                source,
                cursor,
                1,
                crate::export::ChangeFields::Conversation
            )
            .is_err()
        );
        assert!(out.is_empty());
    }
    a.replace_session_with_usage_and_events(
        "codex",
        "raw-a",
        &session("a", "github.com/acme/api"),
        &[message("a", "edited")],
        &[],
        None,
        &[],
        None,
    )
    .unwrap();
    let update = changes(&a, "all", cursor, 1);
    assert_eq!(update[1]["stable_id"], page[1]["stable_id"]);
    assert_eq!(update[1]["messages"][0]["content"], "edited");
    assert_eq!(changes(&a, "all", cursor, 1), update);
}

#[test]
fn changes_page_through_removals_without_leaking_the_transcript_or_other_projects() {
    let store = Store::open_in_memory().unwrap();
    let repo = "https://github.com/acme/api";
    persist(&store, "a", "private", &[]);
    persist(&store, "b", "private", &[]);
    let page = changes(&store, repo, "0", 0);
    let cursor = page[3]["cursor"].as_str().unwrap();
    store.mark_session_retracted("b").unwrap();
    store.purge_excluded_session_id("a").unwrap();
    let first = changes(&store, repo, cursor, 1);
    let next = first[2]["cursor"].as_str().unwrap();
    let second = changes(&store, repo, next, 1);
    for (records, action, original) in
        [(&first, "retract", &page[2]), (&second, "delete", &page[1])]
    {
        assert_eq!(
            records[1],
            serde_json::json!({
                "record_type":action, "revision":records[1]["revision"],
                "copy_id":original["copy_id"], "stable_id":original["stable_id"]
            })
        );
        assert_eq!(records[2]["count"], 1);
    }
    let last = second[2]["cursor"].as_str().unwrap();
    let idle = changes(&store, repo, last, 1);
    assert_eq!(idle[1]["cursor"], last);
    assert_eq!(changes(&store, "https://github.com/acme/other", "0", 0).len(), 2);
}

#[test]
fn changes_move_a_copy_between_repositories_without_globally_deleting_it() {
    let store = Store::open_in_memory().unwrap();
    persist(&store, "a", "private", &[]);
    store
        .update_session_directory_and_repo(
            "codex",
            "raw-a",
            "/other",
            Some("github.com/acme/other"),
            None,
            None,
        )
        .unwrap();
    let old = changes(&store, "https://github.com/acme/api", "0", 0);
    let new = changes(&store, "https://github.com/acme/other", "0", 0);
    assert_eq!(old[1]["record_type"], "delete");
    assert_eq!(new[1]["record_type"], "upsert");
    assert_eq!(old[1]["stable_id"], new[1]["stable_id"]);
    assert_eq!(changes(&store, "all", "0", 0).len(), 3);
}
