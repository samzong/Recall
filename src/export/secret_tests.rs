use super::*;

#[test]
fn rejected_export_emits_no_prefix_and_default_export_preserves_content() {
    crate::db::schema::register_sqlite_vec();
    let store = Store::open_in_memory().unwrap();
    let clean = crate::types::test_support::session("clean");
    store.insert_session(&clean).unwrap();
    let mut secret = crate::types::test_support::session("secret");
    secret.id = "secret-id".into();
    secret.title = format!("{}{}", "ghp_", "A".repeat(36));
    store.insert_session(&secret).unwrap();
    let options = ExportOptions {
        session_ids: vec![clean.id, secret.id],
        sources: None,
        time_range: TimeRange::All,
        scope: ProjectScope::Global,
        thread_role: None,
        limit: None,
        includes: ExportIncludes::full(),
    };
    let mut output = Vec::new();
    let error = write_jsonl_with_policy(&store, &options, &mut output, true, true).unwrap_err();
    assert!(output.is_empty());
    assert!(error.to_string().contains("github_token"));
    assert!(!error.to_string().contains(&secret.title));
    write_jsonl(&store, &options, &mut output).unwrap();
    assert!(String::from_utf8(output).unwrap().contains(&secret.title));
}
