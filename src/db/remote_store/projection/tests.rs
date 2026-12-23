use super::*;
use crate::db::remote_store::objects::Topology;

fn revision(identity: &str, parent: Option<String>, text: &str) -> (String, Vec<u8>) {
    let record = serde_json::json!({"schema_version":7,"record_type":"session",
        "session":{"source":"codex","source_id":"projection-fixture","title":text,"started_at":100,"message_count":1,"updated_at":101},
        "messages":[{"seq":0,"role":"user","timestamp":100,"content":text}],"usage_events":[],"events":[]});
    let raw = serde_json::to_vec(&Revision {
        version: 1,
        sync_id: identity.into(),
        parent,
        parent_sessions: vec![],
        record,
    })
    .unwrap();
    (digest(&raw), raw)
}

fn cache_revision(store: &Store, r: &(String, Vec<u8>)) {
    store.cache_remote(&format!("v1/revisions/{}.json", r.0), &r.1).unwrap();
}
fn cache_metadata(store: &Store, metadata: &Metadata) -> String {
    let raw = serde_json::to_vec(metadata).unwrap();
    let hash = digest(&raw);
    store.cache_remote(&format!("v1/metadata/{hash}.json"), &raw).unwrap();
    hash
}
fn retained(store: &Store) -> Vec<(String, Vec<u8>)> {
    store.conn.prepare("SELECT digest,body FROM sync_revisions UNION ALL SELECT digest,body FROM sync_objects ORDER BY digest").unwrap()
        .query_map([],|r|Ok((r.get(0)?,r.get(1)?))).unwrap().collect::<rusqlite::Result<_>>().unwrap()
}
fn legacy(store: &Store) {
    let triggers = store
        .conn
        .prepare(
            "SELECT name FROM sqlite_master WHERE type='trigger' AND name GLOB 'sync_metadata_*'",
        )
        .unwrap()
        .query_map([], |r| r.get::<_, String>(0))
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap();
    for trigger in triggers {
        store.conn.execute_batch(&format!("DROP TRIGGER {trigger}")).unwrap();
    }
    for index in [
        "idx_sync_objects_owner",
        "idx_sync_objects_left",
        "idx_sync_objects_right",
        "idx_sync_objects_unprojected",
        "idx_sync_revisions_unprojected",
    ] {
        store.conn.execute_batch(&format!("DROP INDEX {index}")).unwrap();
    }
    for table in ["sync_pending_metadata", "remote_presence", "remote_outbox"] {
        store.conn.execute_batch(&format!("DROP TABLE {table}")).unwrap();
    }
    for column in ["kind", "sync_id", "left_digest", "right_digest", "metadata_format"] {
        store
            .conn
            .execute_batch(&format!("ALTER TABLE sync_objects DROP COLUMN {column}"))
            .unwrap();
    }
    for column in [
        "parent",
        "parent_sessions_json",
        "record_fingerprint",
        "source",
        "source_id",
        "message_count",
        "updated_at",
        "raw_size",
        "payload_state",
    ] {
        store
            .conn
            .execute_batch(&format!("ALTER TABLE sync_revisions DROP COLUMN {column}"))
            .unwrap();
    }
    store
        .conn
        .execute_batch(
            "DELETE FROM background_job_state WHERE job='sync_projection'; PRAGMA user_version=29;",
        )
        .unwrap();
}

#[test]
fn projection_upgrade_preserves_merge_at_zero_half_and_full_backfill() {
    let a = "00000000-0000-4000-8000-000000000001";
    let b = "00000000-0000-4000-8000-000000000002";
    let root = revision(a, None, "root");
    let child = revision(a, Some(root.0.clone()), "same");
    let equivalent = revision(a, Some("a".repeat(64)), "same");
    let fork = revision(a, Some(root.0.clone()), "fork");
    let peer = revision(b, None, "same");
    let mut outcomes = Vec::new();
    for percentage in [0, 50, 100] {
        let store = Store::open_in_memory().unwrap();
        for r in [&root, &child, &equivalent, &fork, &peer] {
            cache_revision(&store, r);
        }
        cache_metadata(
            &store,
            &Metadata::Association { version: 1, left: child.0.clone(), right: peer.0.clone() },
        );
        cache_metadata(
            &store,
            &Metadata::Locations {
                version: 1,
                sync_id: b.into(),
                locations: vec![crate::host::Location {
                    host: crate::host::Host {
                        id: "00000000-0000-4000-8000-000000000003".into(),
                        name: "fixture".into(),
                        revision: 1,
                    },
                    directory: Some("/synthetic/late".into()),
                    source_file_path: None,
                    observed_at: 200,
                }],
            },
        );
        let before = retained(&store);
        legacy(&store);
        crate::db::schema::init(&store.conn).unwrap();
        assert!(store.sync_projection_pending().unwrap());
        if percentage == 50 {
            cache_revision(&store, &child);
            cache_revision(&store, &peer);
        }
        if percentage == 100 {
            while store.backfill_sync_projection_batch().unwrap() {}
        }
        store.merge_remote().unwrap();
        let ids = store
            .conn
            .prepare("SELECT session_id FROM session_sync")
            .unwrap()
            .query_map([], |r| r.get::<_, String>(0))
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap();
        assert_eq!(ids.len(), 1);
        let id = &ids[0];
        let summaries = store.revision_summaries(id).unwrap();
        assert_eq!(summaries.len(), 2);
        let session = store.get_session_by_id(id).unwrap().unwrap();
        assert_eq!(session.locations.len(), 1);
        let uploads = store.remote_uploads(&ProjectScope::Global, &[], &HashSet::new()).unwrap();
        store.conn.execute_batch("PRAGMA query_only=ON").unwrap();
        assert_eq!(summaries, store.revision_summaries(id).unwrap());
        assert_eq!(
            session.alternative_versions,
            store.get_session_by_id(id).unwrap().unwrap().alternative_versions
        );
        store.conn.execute_batch("PRAGMA query_only=OFF").unwrap();
        outcomes.push((summaries, uploads, session.alternative_versions));
        assert_eq!(retained(&store), before);
    }
    assert_eq!(outcomes[0], outcomes[1]);
    assert_eq!(outcomes[1], outcomes[2]);
}

#[test]
fn projection_metadata_survives_missing_revisions_and_requeues_locations() {
    let store = Store::open_in_memory().unwrap();
    let a = "00000000-0000-4000-8000-000000000001";
    let b = "00000000-0000-4000-8000-000000000002";
    let left = revision(a, None, "same");
    let right = revision(b, None, "same");
    cache_metadata(
        &store,
        &Metadata::Locations {
            version: 1,
            sync_id: a.into(),
            locations: vec![crate::host::Location {
                host: crate::host::Host {
                    id: "00000000-0000-4000-8000-000000000003".into(),
                    name: "fixture".into(),
                    revision: 1,
                },
                directory: None,
                source_file_path: None,
                observed_at: 100,
            }],
        },
    );
    cache_metadata(
        &store,
        &Metadata::Association { version: 1, left: left.0.clone(), right: right.0.clone() },
    );
    store.merge_remote().unwrap();
    let pending = || {
        store
            .conn
            .query_row("SELECT COUNT(*) FROM sync_pending_metadata", [], |r| r.get::<_, i64>(0))
            .unwrap()
    };
    assert_eq!(pending(), 2);
    cache_revision(&store, &left);
    store.merge_remote().unwrap();
    assert_eq!(pending(), 1);
    cache_revision(&store, &right);
    store.merge_remote().unwrap();
    assert_eq!(pending(), 0);
    let id = store
        .conn
        .query_row("SELECT session_id FROM sync_aliases WHERE sync_id=?1", [b], |r| {
            r.get::<_, String>(0)
        })
        .unwrap();
    assert_eq!(crate::host::locations(&store.conn, &id).unwrap().len(), 1);
    store.conn.execute("DELETE FROM session_locations WHERE session_id=?1", [&id]).unwrap();
    store
        .conn
        .execute("UPDATE sync_aliases SET session_id=session_id WHERE sync_id=?1", [a])
        .unwrap();
    store.merge_remote().unwrap();
    assert_eq!(crate::host::locations(&store.conn, &id).unwrap().len(), 1);
}

#[test]
fn projection_fingerprint_matches_value_equality_across_key_order_and_parent() {
    let a = serde_json::from_str::<Value>(r#"{"z":[{"b":2,"a":1}],"a":-0.0}"#).unwrap();
    let b = serde_json::from_str::<Value>(r#"{"a":0.0,"z":[{"a":1,"b":2}]}"#).unwrap();
    assert_eq!(a, b);
    assert_eq!(record_fingerprint(&a).unwrap(), record_fingerprint(&b).unwrap());
    let (ha, ra) = revision("00000000-0000-4000-8000-000000000001", None, "same");
    let (hb, rb) = revision("00000000-0000-4000-8000-000000000001", Some(ha.clone()), "same");
    let a =
        RevisionSummary::from_revision(&serde_json::from_slice(&ra).unwrap(), ra.len()).unwrap();
    let b =
        RevisionSummary::from_revision(&serde_json::from_slice(&rb).unwrap(), rb.len()).unwrap();
    assert_ne!(ha, hb);
    assert!(a.same_record(&b));
}

#[test]
fn projection_epoch_reconciliation_never_reuses_old_destination_ack() {
    let store = Store::open_in_memory().unwrap();
    let r = revision("00000000-0000-4000-8000-000000000001", None, "same");
    cache_revision(&store, &r);
    let key = format!("v1/revisions/{}.json", r.0);
    let state = || {
        store
            .conn
            .query_row("SELECT payload_state FROM sync_revisions", [], |r| r.get::<_, String>(0))
            .unwrap()
    };
    assert_eq!(state(), "FULL_UNCONFIRMED");
    let first = store.bind_remote_epoch("destination-a").unwrap();
    store
        .reconcile_remote_presence(&first, &[(key.clone(), key.clone(), r.1.len() as u64, None)])
        .unwrap();
    assert_eq!(state(), "FULL_ACKED");
    let second = store.bind_remote_epoch("destination-b").unwrap();
    assert_ne!(first, second);
    assert_eq!(state(), "FULL_UNCONFIRMED");
    store.reconcile_remote_presence(&second, &[]).unwrap();
    store.queue_remote_uploads(&second, std::slice::from_ref(&key)).unwrap();
    assert_eq!(store.journal_retries(&second).unwrap(), std::slice::from_ref(&key));
    store.conn.execute("INSERT INTO remote_outbox VALUES (?1,?2)", [&second, &key]).unwrap();
    store.confirm_remote_upload(&key, &key, r.1.len() as u64, None).unwrap();
    assert_eq!(state(), "FULL_ACKED");
    assert_eq!(
        store
            .conn
            .query_row("SELECT COUNT(*) FROM remote_outbox", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        0
    );
    assert_ne!(second, store.rotate_remote_epoch().unwrap());
    assert_eq!(state(), "FULL_UNCONFIRMED");
}

#[test]
fn projection_steady_state_reads_no_cached_bodies_even_when_heads_are_dirty() {
    let store = Store::open_in_memory().unwrap();
    let a = "00000000-0000-4000-8000-000000000001";
    let root = revision(a, None, "root");
    let child = revision(a, Some(root.0.clone()), "child");
    cache_revision(&store, &root);
    cache_revision(&store, &child);
    cache_metadata(
        &store,
        &Metadata::Locations { version: 1, sync_id: a.into(), locations: vec![] },
    );
    store.merge_remote().unwrap();
    let id = store
        .conn
        .query_row("SELECT session_id FROM sync_aliases", [], |r| r.get::<_, String>(0))
        .unwrap();
    store
        .conn
        .execute("INSERT INTO sync_pending_heads VALUES (?1) ON CONFLICT DO NOTHING", [&id])
        .unwrap();
    BODY_READS.with(|reads| reads.set((0, 0)));
    store.merge_remote().unwrap();
    store.revision_summaries(&id).unwrap();
    store.remote_uploads(&ProjectScope::Global, &[], &HashSet::new()).unwrap();
    assert_eq!(BODY_READS.with(std::cell::Cell::get), (0, 0));
    store
        .conn
        .execute("UPDATE sync_revisions SET record_fingerprint=NULL WHERE digest=?1", [&root.0])
        .unwrap();
    store.revision_summaries(&id).unwrap();
    assert_eq!(BODY_READS.with(std::cell::Cell::get), (0, 1));
}

#[test]
#[ignore = "Requires an isolated database in RECALL_W3A_PROBE_DB"]
fn projection_real_scale_backfill_probe() {
    let path = std::env::var("RECALL_W3A_PROBE_DB").expect("isolated probe database required");
    let source =
        Connection::open_with_flags(&path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    source.execute_batch("PRAGMA query_only=ON").unwrap();
    let upgraded = std::path::Path::new(&path).with_extension("upgraded.db");
    let store = Store::open_at(&upgraded).unwrap();
    for table in ["sync_objects", "sync_revisions"] {
        let columns =
            if table == "sync_objects" { "digest,body,size" } else { "digest,sync_id,body,size" };
        let placeholders = if table == "sync_objects" { "?,?,?" } else { "?,?,?,?" };
        let mut stmt = source.prepare(&format!("SELECT {columns} FROM {table}")).unwrap();
        let mut rows = stmt.query([]).unwrap();
        while let Some(row) = rows.next().unwrap() {
            let values = (0..if table == "sync_objects" { 3 } else { 4 })
                .map(|i| row.get::<_, rusqlite::types::Value>(i).unwrap())
                .collect::<Vec<_>>();
            store
                .conn
                .execute(
                    &format!("INSERT INTO {table}({columns}) VALUES ({placeholders})"),
                    rusqlite::params_from_iter(values),
                )
                .unwrap();
        }
    }
    legacy(&store);
    drop(store);
    let store = Store::open_at(&upgraded).unwrap();
    let before = retained(&store);
    let objects: i64 =
        store.conn.query_row("SELECT COUNT(*) FROM sync_objects", [], |r| r.get(0)).unwrap();
    let revisions: i64 =
        store.conn.query_row("SELECT COUNT(*) FROM sync_revisions", [], |r| r.get(0)).unwrap();
    let mut batches = 0;
    while store.sync_projection_pending().unwrap() {
        let dirty: i64 = store
            .conn
            .query_row("SELECT COUNT(*) FROM sync_pending_snapshots", [], |r| r.get(0))
            .unwrap();
        store.backfill_sync_projection_batch().unwrap();
        batches += 1;
        assert_eq!(
            dirty,
            store
                .conn
                .query_row("SELECT COUNT(*) FROM sync_pending_snapshots", [], |r| r
                    .get::<_, i64>(0))
                .unwrap()
        );
    }
    assert_eq!(before, retained(&store));
    store.merge_remote().unwrap();
    BODY_READS.with(|reads| reads.set((0, 0)));
    store.merge_remote().unwrap();
    assert_eq!(BODY_READS.with(std::cell::Cell::get), (0, 0));
    assert_eq!(before, retained(&store));
    println!(
        "objects={objects} revisions={revisions} batches={batches} metadata_body_reads=0 revision_body_reads=0 body_retention=100%"
    );
}
