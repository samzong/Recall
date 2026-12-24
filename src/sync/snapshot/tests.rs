use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use rusqlite::Connection;

use super::{Input, Inventory, Snapshot, data_version};
use crate::adapters;
use crate::adapters::scan_cache::stamp;
use crate::db::store::Store;

fn test_inventory(roots: Vec<Input>) -> Inventory {
    let executable = stamp(&std::env::current_exe().unwrap()).unwrap().unwrap();
    Inventory {
        executable,
        roots,
        host: None,
        files: Vec::new(),
        missing_repos: Vec::new(),
        candidates: 0,
        skipped: 0,
        filtered: 0,
    }
}

fn backdate_dir(path: &Path) {
    fs::File::open(path)
        .unwrap()
        .set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000))
        .unwrap();
}

#[test]
fn stabilize_accepts_readonly_wal_sidecar_churn_and_rejects_new_files() {
    let root = tempfile::tempdir().unwrap();
    let conversations = fs::canonicalize(root.path()).unwrap().join("conversations");
    fs::create_dir(&conversations).unwrap();
    let db_path = conversations.join("11111111-1111-4111-8111-111111111111.db");
    {
        let writer = Connection::open(&db_path).unwrap();
        writer
            .execute_batch(
                "PRAGMA journal_mode=WAL;
                 CREATE TABLE gen_metadata(idx INTEGER, data BLOB);
                 INSERT INTO gen_metadata VALUES(1, X'01');",
            )
            .unwrap();
    }

    backdate_dir(&conversations);
    let mut inventory = test_inventory(vec![Input::Tree(conversations.clone(), 1)]);
    inventory.collect("antigravity").unwrap();

    {
        let reader = adapters::open_readonly_sqlite(&db_path).unwrap();
        let count: i64 =
            reader.query_row("SELECT COUNT(*) FROM gen_metadata", [], |row| row.get(0)).unwrap();
        assert_eq!(count, 1);
    }

    assert_eq!(inventory.changes().unwrap(), vec![conversations.as_path()]);
    assert!(inventory.stabilize("antigravity").unwrap());
    assert!(inventory.changes().unwrap().is_empty());

    backdate_dir(&conversations);
    inventory.collect("antigravity").unwrap();
    let added = conversations.join("22222222-2222-4222-8222-222222222222.db");
    fs::write(&added, b"new").unwrap();
    assert!(!inventory.stabilize("antigravity").unwrap());
    fs::remove_file(&added).unwrap();

    inventory.collect("antigravity").unwrap();
    let wal_path = PathBuf::from(format!("{}-wal", db_path.display()));
    fs::write(&wal_path, b"non-empty-wal-frame").unwrap();
    assert!(!inventory.stabilize("antigravity").unwrap());
}

#[test]
fn save_advances_dirty_inventory_only_when_reads_complete() {
    let root = tempfile::tempdir().unwrap();
    let dir = fs::canonicalize(root.path()).unwrap();
    let idle = dir.join("idle.db");
    let live = dir.join("conversation_summaries.db-wal");
    fs::write(&idle, b"v1").unwrap();
    fs::write(&live, b"wal-1").unwrap();

    let store = Store::open_in_memory().unwrap();
    let roots = vec![Input::File(idle.clone()), Input::File(live.clone())];
    let mut stale = test_inventory(vec![Input::File(idle.clone()), Input::File(live.clone())]);
    stale.collect("antigravity").unwrap();
    store
        .conn
        .execute(
            "INSERT INTO sync_snapshots (source, clean, inventory) VALUES ('antigravity', 0, ?1)",
            [serde_json::to_vec(&stale).unwrap()],
        )
        .unwrap();

    fs::write(&idle, b"v2-updated").unwrap();
    let mut current = test_inventory(roots);
    current.collect("antigravity").unwrap();

    fs::write(&live, b"wal-2-mid-scan").unwrap();

    let snapshot = Snapshot {
        inventory: current,
        version: data_version(&store.conn).unwrap(),
        failures: adapters::scan_cache::incomplete_reads(),
        hit: None,
        changed: HashSet::new(),
        delta: None,
    };
    snapshot.save(&store.conn, "antigravity", 1, 1, 0, None).unwrap();

    let (clean, blob): (i64, Vec<u8>) = store
        .conn
        .query_row(
            "SELECT clean, inventory FROM sync_snapshots WHERE source='antigravity'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(clean, 0);
    let saved: Inventory = serde_json::from_slice(&blob).unwrap();
    let changes: Vec<PathBuf> = saved.changes().unwrap().into_iter().map(PathBuf::from).collect();
    assert_eq!(changes, vec![live.clone()]);

    fs::write(&idle, b"v3-after-incomplete").unwrap();
    let mut next = test_inventory(vec![Input::File(idle.clone()), Input::File(live.clone())]);
    next.collect("antigravity").unwrap();
    let before_failures = adapters::scan_cache::incomplete_reads();
    adapters::scan_cache::incomplete_read();
    let incomplete_snapshot = Snapshot {
        inventory: next,
        version: data_version(&store.conn).unwrap(),
        failures: before_failures,
        hit: None,
        changed: HashSet::new(),
        delta: None,
    };
    incomplete_snapshot.save(&store.conn, "antigravity", 1, 1, 0, None).unwrap();

    let blob_after: Vec<u8> = store
        .conn
        .query_row("SELECT inventory FROM sync_snapshots WHERE source='antigravity'", [], |row| {
            row.get(0)
        })
        .unwrap();
    let saved_after: Inventory = serde_json::from_slice(&blob_after).unwrap();
    let changes_after: HashSet<PathBuf> =
        saved_after.changes().unwrap().into_iter().map(PathBuf::from).collect();
    assert!(changes_after.contains(&idle));
    assert!(changes_after.contains(&live));
}

#[test]
fn last_conversations_change_marks_antigravity_ids() {
    let root = tempfile::tempdir().unwrap();
    let canonical_root = fs::canonicalize(root.path()).unwrap();
    let cid = "55555555-5555-4555-8555-555555555555";
    let cache_file = canonical_root.join("cache").join("last_conversations.json");
    fs::create_dir_all(cache_file.parent().unwrap()).unwrap();
    fs::write(&cache_file, serde_json::json!({ "/work/proj": cid }).to_string()).unwrap();

    let snapshot = Snapshot {
        inventory: test_inventory(vec![Input::File(cache_file.clone())]),
        version: 0,
        failures: 0,
        hit: None,
        changed: HashSet::from([cache_file]),
        delta: None,
    };
    let store = Store::open_in_memory().unwrap();
    let mut context =
        adapters::AdapterSyncContext::from_store_for_test(&store, "antigravity-cli").unwrap();
    snapshot.apply_changes("antigravity-cli", &mut context);
    assert!(context.changed_ids.contains(cid));
}
