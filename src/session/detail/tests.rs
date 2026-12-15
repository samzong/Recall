use super::*;
use crate::db::store::SessionTopologyWrite;
use crate::types::{ParentLink, ParentRelation, Role, ThreadRole};

#[test]
fn show_json_preserves_topology_and_adds_children_and_related() {
    let store = Store::open_in_memory().unwrap();
    let root = Session {
        id: "r1".into(),
        source: "codex".into(),
        source_id: "r1-src".into(),
        title: "Root".into(),
        message_count: 1,
        started_at: 100,
        ..crate::types::test_support::session("r1")
    };
    let child = Session {
        id: "c1".into(),
        source: "codex".into(),
        source_id: "c1-src".into(),
        title: "Child".into(),
        message_count: 1,
        started_at: 200,
        ..crate::types::test_support::session("c1")
    };
    store
        .persist_session_with_usage_and_events_with_topology(
            &root,
            &[crate::types::test_support::message("r1", Role::User, "hi", 0)],
            &[],
            None,
            &[],
            None,
            &SessionTopologyWrite {
                thread_role: Some(ThreadRole::Primary),
                parents: &[],
                parser_version: Some(1),
            },
        )
        .unwrap();
    store
        .persist_session_with_usage_and_events_with_topology(
            &child,
            &[crate::types::test_support::message("c1", Role::User, "sub", 0)],
            &[],
            None,
            &[],
            None,
            &SessionTopologyWrite {
                thread_role: Some(ThreadRole::Subagent),
                parents: &[ParentLink {
                    relation: ParentRelation::Spawn,
                    source: "codex".into(),
                    source_id: "r1-src".into(),
                }],
                parser_version: Some(1),
            },
        )
        .unwrap();

    let root_json = build_session_show_value(
        &store,
        root,
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
        false,
        None,
        None,
    )
    .unwrap();
    assert_eq!(root_json["session"]["topology"]["thread_role"], "primary");
    assert_eq!(root_json["session"]["topology"]["parents"], serde_json::json!([]));
    assert_eq!(root_json["session"]["topology"]["children"][0]["id"], "c1");
    assert_eq!(root_json["session"]["topology"]["children"][0]["relation"], "spawn");
    assert_eq!(root_json["related"][0]["id"], "c1");
    assert_eq!(root_json["related"][0]["parent_id"], "r1");
    assert_eq!(root_json["related"][0]["depth"], 1);
    assert_eq!(root_json["related"][0]["relation"], "spawn");
    assert!(root_json["related"][0].get("via").is_none());

    let child_json = build_session_show_value(
        &store,
        child,
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
        false,
        None,
        None,
    )
    .unwrap();
    assert_eq!(child_json["session"]["topology"]["children"], serde_json::json!([]));
    assert_eq!(child_json["related"], serde_json::json!([]));
}

#[test]
fn show_json_distinguishes_confirmed_native_imported_replicated_and_team_sessions() {
    let store = Store::open_in_memory().unwrap();
    let native = Session {
        id: "native-1".into(),
        source: "codex".into(),
        source_id: "native-src".into(),
        title: "Native".into(),
        message_count: 1,
        started_at: 100,
        is_import: false,
        ..crate::types::test_support::session("native-1")
    };
    store
        .persist_session_with_usage(
            &native,
            &[crate::types::test_support::message("native-1", Role::User, "hi", 0)],
            &[],
            None,
        )
        .unwrap();
    let native_json = build_session_show_value(
        &store,
        store.get_session_by_id("native-1").unwrap().unwrap(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
        false,
        None,
        None,
    )
    .unwrap();
    assert_eq!(native_json["session"]["is_import"], serde_json::json!(false));
    assert_eq!(native_json["session"]["native_bound"], serde_json::json!(true));

    let imported = Session {
        id: "import-1".into(),
        source: "codex".into(),
        source_id: "import-src".into(),
        title: "Imported".into(),
        message_count: 1,
        started_at: 200,
        is_import: true,
        ..crate::types::test_support::session("import-1")
    };
    store
        .persist_session_with_usage(
            &imported,
            &[crate::types::test_support::message("import-1", Role::User, "hi", 0)],
            &[],
            None,
        )
        .unwrap();
    let imported_json = build_session_show_value(
        &store,
        store.get_session_by_id("import-1").unwrap().unwrap(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
        false,
        None,
        None,
    )
    .unwrap();
    assert_eq!(imported_json["session"]["is_import"], serde_json::json!(true));
    assert_eq!(imported_json["session"]["native_bound"], serde_json::json!(false));

    store
        .conn
        .execute("INSERT INTO session_sync(session_id, sync_id) VALUES ('native-1', 'sync-1')", [])
        .unwrap();
    store.delete_session_data("codex", "native-src").unwrap();
    let replicated = store.get_session_by_id("native-1").unwrap().unwrap();
    let replicated_json = build_session_show_value(
        &store,
        replicated,
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
        false,
        None,
        None,
    )
    .unwrap();
    assert_eq!(replicated_json["session"]["is_import"], serde_json::json!(true));
    assert_eq!(replicated_json["session"]["native_bound"], serde_json::json!(false));

    let provisional = Session {
        id: "provisional-1".into(),
        source: "codex".into(),
        source_id: "provisional-src".into(),
        title: "Provisional".into(),
        message_count: 1,
        started_at: 250,
        is_import: false,
        ..crate::types::test_support::session("provisional-1")
    };
    store
        .persist_session_with_usage(
            &provisional,
            &[crate::types::test_support::message("provisional-1", Role::User, "hi", 0)],
            &[],
            None,
        )
        .unwrap();
    store
        .conn
        .execute("UPDATE native_bindings SET confirmed = 0 WHERE session_id = 'provisional-1'", [])
        .unwrap();
    let provisional_json = build_session_show_value(
        &store,
        store.get_session_by_id("provisional-1").unwrap().unwrap(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
        false,
        None,
        None,
    )
    .unwrap();
    assert_eq!(provisional_json["session"]["is_import"], serde_json::json!(false));
    assert_eq!(provisional_json["session"]["native_bound"], serde_json::json!(false));

    let hit = crate::team_federation::TeamHit {
        session_id: "team-1".into(),
        source: "codex".into(),
        title: Some("Team".into()),
        author: Some("alice".into()),
        source_id: Some("team-src".into()),
        started_at: Some(300),
        ..Default::default()
    };
    let team_json = build_team_session_show_value(hit.to_session(), Vec::new(), &hit).unwrap();
    assert_eq!(team_json["session"]["is_import"], serde_json::json!(true));
    assert_eq!(team_json["session"]["native_bound"], serde_json::json!(false));

    let mut exported = Vec::new();
    crate::export::write_jsonl(
        &store,
        &ExportOptions {
            session_ids: vec!["import-1".into()],
            sources: None,
            time_range: TimeRange::All,
            scope: ProjectScope::Global,
            thread_role: None,
            limit: None,
            includes: ExportIncludes {
                messages: true,
                usage: false,
                usage_ownership: false,
                events: false,
            },
        },
        &mut exported,
    )
    .unwrap();
    let exported_record: serde_json::Value = serde_json::from_slice(&exported).unwrap();
    assert!(exported_record["session"].get("is_import").is_none());
    assert!(exported_record["session"].get("native_bound").is_none());
}
