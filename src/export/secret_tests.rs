use super::*;

#[test]
fn rejected_export_emits_no_prefix_and_default_export_preserves_content() {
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

#[test]
fn export_keeps_raw_secret_scanning_before_nested_json_decoding() {
    let encoded = format!("{{\"value\":\"{}{}\\u0041\"}}", "AKIA", "A".repeat(16));
    for field in ["message", "name", "status", "target", "summary"] {
        let store = Store::open_in_memory().unwrap();
        let session = crate::types::test_support::session("nested");
        let messages = vec![crate::types::test_support::message(
            &session.id,
            crate::types::Role::User,
            if field == "message" { &encoded } else { "clean" },
            0,
        )];
        let mut event = SessionEventRecord {
            kind: "tool_call".into(),
            actor: "assistant".into(),
            ..Default::default()
        };
        match field {
            "name" => event.name = Some(encoded.clone()),
            "status" => event.status = Some(encoded.clone()),
            "target" => event.target = Some(encoded.clone()),
            "summary" => event.summary = Some(encoded.clone()),
            _ => {}
        }
        store
            .persist_session_with_usage_and_events(&session, &messages, &[], None, &[event], None)
            .unwrap();
        let mut options = ExportOptions {
            session_ids: vec![session.id],
            sources: None,
            time_range: TimeRange::All,
            scope: ProjectScope::Global,
            thread_role: None,
            limit: None,
            includes: ExportIncludes::full(),
        };
        for included in [true, false] {
            options.includes.messages = included;
            options.includes.events = included;
            let mut output = Vec::new();
            assert!(write_jsonl_with_policy(&store, &options, &mut output, true, true).is_err());
            assert!(output.is_empty(), "{field}");
        }
    }
}
