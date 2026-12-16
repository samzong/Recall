use std::io::Cursor;

use super::*;
use crate::db::store::{SessionTopologyWrite, Store};
use crate::import;
use crate::types::{Role, Session};

fn sample_session(id: &str, source: &str, source_id: &str, is_import: bool) -> Session {
    Session {
        id: id.into(),
        source: source.into(),
        source_id: source_id.into(),
        title: format!("Title {id}"),
        message_count: 1,
        started_at: 1_700_000_000_000,
        updated_at: Some(1_700_000_010_000),
        is_import,
        ..crate::types::test_support::session(id)
    }
}

#[test]
fn forget_multi_sync_id_and_cross_device_same_source_id_isolation() {
    let store = Store::open_in_memory().unwrap();
    let local = sample_session("local-uuid", "codex", "shared-src-id", false);
    store
        .persist_session_with_usage(
            &local,
            &[crate::types::test_support::message("local-uuid", Role::User, "local msg", 0)],
            &[],
            None,
        )
        .unwrap();
    store
        .conn
        .execute_batch(
            "INSERT INTO session_sync(session_id, sync_id) VALUES ('local-uuid', 'sync-primary');
             INSERT INTO sync_aliases(sync_id, session_id) VALUES ('sync-primary', 'local-uuid');
             INSERT INTO sync_aliases(sync_id, session_id) VALUES ('sync-alias', 'local-uuid');",
        )
        .unwrap();

    let remote_only = sample_session("device-b-uuid", "codex", "shared-src-id", true);
    store
        .conn
        .execute(
            "INSERT INTO sessions(id, source, source_id, title, started_at, updated_at, message_count, is_import)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, 1, 1)",
            params![
                remote_only.id,
                remote_only.source,
                remote_only.source_id,
                remote_only.title,
                remote_only.started_at,
                remote_only.updated_at
            ],
        )
        .unwrap();
    store
        .conn
        .execute_batch(
            "INSERT INTO session_sync(session_id, sync_id) VALUES ('device-b-uuid', 'sync-device-b');
             INSERT INTO sync_aliases(sync_id, session_id) VALUES ('sync-device-b', 'device-b-uuid');",
        )
        .unwrap();

    let outcomes = store.forget_sessions(&[ForgetTarget::Id("local-uuid".into())]).unwrap();
    assert_eq!(outcomes.len(), 1);
    assert!(outcomes[0].native_ignored);
    assert!(outcomes[0].purged_index);
    assert_eq!(outcomes[0].ignored_sync_ids, vec!["sync-alias", "sync-primary"]);
    assert!(store.get_session_by_id("local-uuid").unwrap().is_none());
    assert!(store.is_native_session_ignored("codex", "shared-src-id").unwrap());
    assert!(store.is_sync_id_ignored("sync-primary").unwrap());
    assert!(store.is_sync_id_ignored("sync-alias").unwrap());
    assert!(!store.is_sync_id_ignored("sync-device-b").unwrap());
    assert!(store.get_session_by_id("device-b-uuid").unwrap().is_some());

    let idempotent = store.forget_sessions(&[ForgetTarget::Id("local-uuid".into())]).unwrap();
    assert!(idempotent[0].already_forgotten);
    assert!(!idempotent[0].purged_index);
    assert_eq!(idempotent[0].ignored_sync_ids, vec!["sync-alias", "sync-primary"]);

    let store_remote = Store::open_in_memory().unwrap();
    store_remote
        .conn
        .execute(
            "INSERT INTO sessions(id, source, source_id, title, started_at, updated_at, message_count, is_import)
             VALUES ('remote-only-uuid', 'codex', 'remote-src', 'Remote', 100, 200, 1, 1)",
            [],
        )
        .unwrap();
    store_remote
        .conn
        .execute_batch(
            "INSERT INTO session_sync(session_id, sync_id) VALUES ('remote-only-uuid', 'sync-r1');
             INSERT INTO sync_aliases(sync_id, session_id) VALUES ('sync-r1', 'remote-only-uuid');",
        )
        .unwrap();
    let remote_outcomes =
        store_remote.forget_sessions(&[ForgetTarget::Id("remote-only-uuid".into())]).unwrap();
    assert!(!remote_outcomes[0].native_ignored);
    assert_eq!(remote_outcomes[0].ignored_sync_ids, vec!["sync-r1"]);
    assert!(!store_remote.is_native_session_ignored("codex", "remote-src").unwrap());
    assert!(store_remote.is_sync_id_ignored("sync-r1").unwrap());
}

#[test]
fn merge_aliases_skips_ignored_sync_id_before_creating_session_row() {
    let store = Store::open_in_memory().unwrap();
    let sync_id = "00000000-0000-4000-8000-000000000001";
    let record = serde_json::json!({
        "schema_version": crate::export::RECORD_SCHEMA_VERSION,
        "record_type": "session",
        "session": {
            "id": "orig-remote",
            "source": "codex",
            "source_id": "remote-src-1",
            "title": "Remote Session",
            "directory": "/tmp/demo",
            "started_at": 1_700_000_000_000_i64,
            "updated_at": 1_700_000_010_000_i64,
            "message_count": 1,
            "topology": { "thread_role": null, "parents": [] }
        },
        "messages": [
            { "seq": 0, "role": "user", "timestamp": 1_700_000_000_000_i64, "content": "hello remote" }
        ],
        "usage_events": [],
        "events": []
    });
    let revision = serde_json::json!({
        "version": 1,
        "sync_id": sync_id,
        "parent": null,
        "parent_sessions": [],
        "record": record
    });
    let bytes = serde_json::to_vec(&revision).unwrap();
    let digest = crate::db::remote_store::digest(&bytes);
    store.cache_remote(&format!("v1/revisions/{digest}.json"), &bytes).unwrap();

    let other_sync_id = "00000000-0000-4000-8000-000000000002";
    let other_revision = serde_json::json!({
        "version": 1,
        "sync_id": other_sync_id,
        "parent": null,
        "parent_sessions": [],
        "record": record
    });
    let other_bytes = serde_json::to_vec(&other_revision).unwrap();
    let other_digest = crate::db::remote_store::digest(&other_bytes);
    store.cache_remote(&format!("v1/revisions/{other_digest}.json"), &other_bytes).unwrap();
    let assoc = serde_json::json!({
        "kind": "association",
        "version": 1,
        "left": digest,
        "right": other_digest,
    });
    let assoc_bytes = serde_json::to_vec(&assoc).unwrap();
    let assoc_digest = crate::db::remote_store::digest(&assoc_bytes);
    store.cache_remote(&format!("v1/metadata/{assoc_digest}.json"), &assoc_bytes).unwrap();

    store
        .conn
        .execute(
            "INSERT INTO ignored_sync_ids(sync_id, original_session_id, source, source_id, team_retracted, ignored_at)
             VALUES (?1, 'orig-remote', 'codex', 'remote-src-1', 0, 100)",
            [sync_id],
        )
        .unwrap();

    store.merge_remote().unwrap();
    let session_count: i64 =
        store.conn.query_row("SELECT COUNT(*) FROM sessions", [], |r| r.get(0)).unwrap();
    let ignored_alias_count: i64 = store
        .conn
        .query_row("SELECT COUNT(*) FROM sync_aliases WHERE sync_id = ?1", [sync_id], |r| r.get(0))
        .unwrap();
    assert_eq!(session_count, 1);
    assert_eq!(ignored_alias_count, 0);

    store.unforget_session(None, None, Some(sync_id)).unwrap();
    store.merge_remote().unwrap();
    let unforgot_alias_count: i64 = store
        .conn
        .query_row("SELECT COUNT(*) FROM sync_aliases WHERE sync_id = ?1", [sync_id], |r| r.get(0))
        .unwrap();
    assert_eq!(unforgot_alias_count, 1);
}

#[test]
fn controlled_restore_preserves_uuid_sync_ids_and_team_retracted() {
    let store = Store::open_in_memory().unwrap();
    let original = sample_session("keep-uuid-1", "codex", "keep-src-1", false);
    store
        .persist_session_with_usage(
            &original,
            &[crate::types::test_support::message("keep-uuid-1", Role::User, "secret note", 0)],
            &[],
            None,
        )
        .unwrap();
    store
        .conn
        .execute_batch(
            "UPDATE sessions SET team_retracted = 1 WHERE id = 'keep-uuid-1';
             INSERT INTO session_sync(session_id, sync_id) VALUES ('keep-uuid-1', 'sync-keep-1');
             INSERT INTO sync_aliases(sync_id, session_id) VALUES ('sync-keep-1', 'keep-uuid-1');
             INSERT INTO sync_aliases(sync_id, session_id) VALUES ('sync-keep-2', 'keep-uuid-1');",
        )
        .unwrap();

    store.forget_sessions(&[ForgetTarget::Id("keep-uuid-1".into())]).unwrap();
    assert!(store.get_session_by_id("keep-uuid-1").unwrap().is_none());

    let identity = store.read_restore_identity("codex", "keep-src-1", None, None).unwrap().unwrap();
    assert_eq!(identity.original_session_id.as_deref(), Some("keep-uuid-1"));
    assert_eq!(identity.primary_sync_id.as_deref(), Some("sync-keep-1"));
    assert_eq!(identity.sync_ids, vec!["sync-keep-1", "sync-keep-2"]);
    assert!(identity.team_retracted);
    assert!(identity.matched_native);

    let restored = sample_session("keep-uuid-1", "codex", "keep-src-1", true);
    let outcome = store
        .restore_controlled_session(
            &restored,
            &[crate::types::test_support::message("keep-uuid-1", Role::User, "secret note", 0)],
            &[],
            &[],
            None,
            &[],
            None,
            &SessionTopologyWrite { thread_role: None, parents: &[], parser_version: None },
            None,
            identity.team_retracted,
            identity.primary_sync_id.as_deref(),
            &identity.sync_ids,
            None,
            true,
            false,
        )
        .unwrap();
    assert!(outcome.removed_native);
    assert_eq!(outcome.removed_sync_ids, vec!["sync-keep-1", "sync-keep-2"]);

    let fetched = store.get_session_by_id("keep-uuid-1").unwrap().unwrap();
    assert!(fetched.is_import);
    assert!(!store.has_native_binding("keep-uuid-1").unwrap());
    assert!(!store.is_native_session_ignored("codex", "keep-src-1").unwrap());
    assert!(!store.is_sync_id_ignored("sync-keep-1").unwrap());
    assert!(!store.is_sync_id_ignored("sync-keep-2").unwrap());
    let retracted: i64 = store
        .conn
        .query_row("SELECT team_retracted FROM sessions WHERE id = 'keep-uuid-1'", [], |r| r.get(0))
        .unwrap();
    assert_eq!(retracted, 1);
    let primary: String = store
        .conn
        .query_row("SELECT sync_id FROM session_sync WHERE session_id = 'keep-uuid-1'", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(primary, "sync-keep-1");
    let alias_count: i64 = store
        .conn
        .query_row("SELECT COUNT(*) FROM sync_aliases WHERE session_id = 'keep-uuid-1'", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(alias_count, 2);
}

#[test]
fn import_jsonl_skips_forgotten_native_session_in_real_and_dry_run() {
    let store = Store::open_in_memory().unwrap();
    store
        .forget_sessions(&[ForgetTarget::SourcePair {
            source: "codex".into(),
            source_id: "ignored-imp-1".into(),
        }])
        .unwrap();

    let line = serde_json::json!({
        "schema_version": 7,
        "record_type": "session",
        "session": {
            "id": "orig-imp-1",
            "source": "codex",
            "source_id": "ignored-imp-1",
            "title": "Ignored Import",
            "started_at": 1_700_000_000_000_i64,
            "message_count": 1,
            "local_only": true,
            "topology": { "thread_role": null, "parents": [] }
        },
        "messages": [
            { "seq": 0, "role": "user", "timestamp": 1_700_000_000_000_i64, "content": "hi" }
        ],
        "usage_events": [],
        "events": []
    })
    .to_string();

    let dry = import::import_jsonl(&store, true, Cursor::new(format!("{line}\n"))).unwrap();
    assert_eq!(dry.total, 1);
    assert_eq!(dry.imported, 0);
    assert_eq!(dry.skipped, 1);

    let real = import::import_jsonl(&store, false, Cursor::new(format!("{line}\n"))).unwrap();
    assert_eq!(real.total, 1);
    assert_eq!(real.imported, 0);
    assert_eq!(real.skipped, 1);
    assert!(store.get_session_by_source_id("codex", "ignored-imp-1").unwrap().is_none());

    let decoded = import::decode_restore_jsonl_reader(Cursor::new(format!("{line}\n"))).unwrap();
    assert_eq!(decoded.exported_id.as_deref(), Some("orig-imp-1"));
    assert!(decoded.local_only);
}

#[test]
fn restore_preserves_cross_device_sync_isolation_and_validates_sync_id() {
    let store = Store::open_in_memory().unwrap();
    store
        .conn
        .execute_batch(
            "INSERT INTO ignored_native_sessions(source, source_id, original_session_id, primary_sync_id, team_retracted, ignored_at)
             VALUES ('codex', 'shared-src', 'orig-a', 'sync-a', 0, 100);
             INSERT INTO ignored_sync_ids(sync_id, original_session_id, source, source_id, team_retracted, ignored_at)
             VALUES ('sync-a', 'orig-a', 'codex', 'shared-src', 0, 100),
                    ('sync-b', 'orig-b', 'codex', 'shared-src', 1, 200),
                    ('sync-other', 'orig-other', 'codex', 'other-src', 0, 300);",
        )
        .unwrap();

    let mismatch =
        store.read_restore_identity("codex", "shared-src", Some("sync-other"), Some("orig-b"));
    assert!(mismatch.is_err());

    let id_b = store
        .read_restore_identity("codex", "shared-src", Some("sync-b"), Some("orig-b"))
        .unwrap()
        .unwrap();
    assert_eq!(id_b.original_session_id.as_deref(), Some("orig-b"));
    assert_eq!(id_b.primary_sync_id.as_deref(), Some("sync-b"));
    assert_eq!(id_b.sync_ids, vec!["sync-b"]);
    assert!(id_b.team_retracted);
    assert!(!id_b.matched_native);

    let restored_b = sample_session("orig-b", "codex", "shared-src", true);
    let outcome = store
        .restore_controlled_session(
            &restored_b,
            &[crate::types::test_support::message("orig-b", Role::User, "remote b", 0)],
            &[],
            &[],
            None,
            &[],
            None,
            &SessionTopologyWrite { thread_role: None, parents: &[], parser_version: None },
            None,
            id_b.team_retracted,
            id_b.primary_sync_id.as_deref(),
            &id_b.sync_ids,
            Some("sync-b"),
            id_b.matched_native,
            false,
        )
        .unwrap();
    assert!(!outcome.removed_native);
    assert_eq!(outcome.removed_sync_ids, vec!["sync-b"]);
    assert!(store.is_native_session_ignored("codex", "shared-src").unwrap());
    assert!(store.is_sync_id_ignored("sync-a").unwrap());
    assert!(!store.is_sync_id_ignored("sync-b").unwrap());
    assert_eq!(store.purge_ignored_native_sessions_for_source("codex").unwrap(), 0);
    assert!(store.get_session_by_id("orig-b").unwrap().is_some());
    let native_tombstones = store.list_ignored_native_sessions(Some("codex")).unwrap();
    assert_eq!(native_tombstones.len(), 1);
    assert_eq!(native_tombstones[0].original_session_id.as_deref(), Some("orig-a"));

    let store2 = Store::open_in_memory().unwrap();
    store2
        .conn
        .execute_batch(
            "INSERT INTO ignored_native_sessions(source, source_id, original_session_id, primary_sync_id, team_retracted, ignored_at)
             VALUES ('codex', 'shared-2', NULL, NULL, 0, 100);
             INSERT INTO ignored_sync_ids(sync_id, original_session_id, source, source_id, team_retracted, ignored_at)
             VALUES ('sync-remote-only', 'orig-remote', 'codex', 'shared-2', 0, 200);",
        )
        .unwrap();
    let native_null =
        store2.read_restore_identity("codex", "shared-2", None, None).unwrap().unwrap();
    assert!(native_null.matched_native);
    assert!(native_null.sync_ids.is_empty());

    let store3 = Store::open_in_memory().unwrap();
    store3
        .conn
        .execute_batch(
            "INSERT INTO ignored_sync_ids(sync_id, original_session_id, source, source_id, team_retracted, ignored_at)
             VALUES ('sync-x', 'orig-x', 'codex', 'ambig', 0, 100),
                    ('sync-y', 'orig-y', 'codex', 'ambig', 0, 200);",
        )
        .unwrap();
    assert!(store3.read_restore_identity("codex", "ambig", None, None).is_err());
    let picked =
        store3.read_restore_identity("codex", "ambig", None, Some("orig-y")).unwrap().unwrap();
    assert_eq!(picked.sync_ids, vec!["sync-y"]);
}
