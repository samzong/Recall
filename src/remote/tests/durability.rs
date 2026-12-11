use super::*;

#[test]
fn excluded_unscanned_native_session_cannot_reach_uploads() {
    let store = Store::open_in_memory().unwrap();
    let id = seed(&store, "excluded native transcript", true);
    assert!(store.has_native_binding(&id).unwrap());
    let excluded = globset::GlobSetBuilder::new()
        .add(globset::Glob::new("/synthetic/project").unwrap())
        .build()
        .unwrap();
    purge_excluded_sessions(&store, Some(&excluded), &[], false).unwrap();
    store.prepare_remote(&ProjectScope::Global, &[], &mut |_, _| {}).unwrap();
    assert!(store.remote_uploads(&ProjectScope::Global, &[], &HashSet::new()).unwrap().is_empty());
    assert!(store.get_session_by_id(&id).unwrap().is_none());
}

pub(super) fn offline_chain(store: &Store) -> Vec<String> {
    let id = seed(store, &"offline revision payload ".repeat(512), true);
    let mut keys = Vec::new();
    for step in 0..3 {
        store
            .conn
            .execute(
                "UPDATE sessions SET title = ?1 WHERE id = ?2",
                rusqlite::params![format!("offline edit {step}"), id],
            )
            .unwrap();
        store.prepare_remote(&ProjectScope::Global, &[], &mut |_, _| {}).unwrap();
        let hash: String = store
            .conn
            .query_row(
                "SELECT current_revision FROM session_sync WHERE session_id = ?1",
                [&id],
                |row| row.get(0),
            )
            .unwrap();
        keys.push(format!("v1/revisions/{hash}.json"));
    }
    keys
}

#[test]
fn offline_revisions_publish_parents_before_children() {
    let store = Store::open_in_memory().unwrap();
    let mut keys = offline_chain(&store);
    keys.reverse();
    let published = Mutex::new(BTreeMap::new());
    let directory = tempfile::tempdir().unwrap();
    let count = upload_objects(
        &store,
        &mut crate::sync_progress::SyncProgress::disabled(),
        &|op| {
            let Operation::Put { key, input_path, .. } = op else {
                anyhow::bail!("unexpected operation");
            };
            let name = object::Name::parse(key)?;
            let mut published = published.lock().unwrap();
            let raw = name.decode(
                &std::fs::read(input_path)?,
                name.base().and_then(|base| published.get(base)).map(Vec::as_slice),
            )?;
            let revision: Revision = serde_json::from_slice(&raw)?;
            if let Some(parent) = revision.parent {
                ensure!(
                    published.contains_key(&format!("v1/revisions/{parent}.json")),
                    "parent was not durable before child"
                );
            }
            published.insert(name.canonical, raw);
            Ok(Reply::Published)
        },
        keys,
        &HashSet::new(),
        directory.path(),
    )
    .unwrap();
    assert_eq!(count, 3);
}

#[test]
fn failed_parent_upload_never_publishes_a_child_delta() {
    let store = Store::open_in_memory().unwrap();
    let keys = offline_chain(&store);
    let attempted = Mutex::new(Vec::new());
    let root = keys[0].clone();
    let directory = tempfile::tempdir().unwrap();
    let result = upload_objects(
        &store,
        &mut crate::sync_progress::SyncProgress::disabled(),
        &|op| {
            let Operation::Put { key, .. } = op else {
                anyhow::bail!("unexpected operation");
            };
            let name = object::Name::parse(key)?;
            attempted.lock().unwrap().push(name.canonical.clone());
            if name.canonical == root {
                anyhow::bail!("injected parent upload failure");
            }
            Ok(Reply::Published)
        },
        keys,
        &HashSet::new(),
        directory.path(),
    );
    assert!(result.unwrap_err().to_string().contains("injected parent upload failure"));
    assert_eq!(*attempted.lock().unwrap(), vec![root]);
}

#[test]
fn revision_with_missing_local_parent_uploads_a_full_snapshot() {
    let store = Store::open_in_memory().unwrap();
    let keys = offline_chain(&store);
    let hash = keys[0].trim_start_matches("v1/revisions/").trim_end_matches(".json");
    let mut revision = store.remote_revision(hash).unwrap().unwrap();
    revision.parent = Some("a".repeat(64));
    let body = serde_json::to_vec(&revision).unwrap();
    let key = format!("v1/revisions/{}.json", digest(&body));
    store.cache_remote(&key, &body).unwrap();
    let directory = tempfile::tempdir().unwrap();
    let count = upload_objects(
        &store,
        &mut crate::sync_progress::SyncProgress::disabled(),
        &|op| {
            let Operation::Put { key, input_path, .. } = op else {
                anyhow::bail!("unexpected operation");
            };
            ensure!(key.ends_with(".json.zst"), "missing parent encoded as delta");
            ensure!(
                object::Name::parse(key)?.decode(&std::fs::read(input_path)?, None)? == body,
                "snapshot changed"
            );
            Ok(Reply::Published)
        },
        vec![key],
        &HashSet::new(),
        directory.path(),
    )
    .unwrap();
    assert_eq!(count, 1);
}

#[test]
fn excluded_remotes_purge_never_deletes_native_sessions() {
    let store = Store::open_in_memory().unwrap();
    for (source_id, remote, native) in [
        ("native", "git@github.com:acme/api.git", true),
        ("imported", "https://github.com/acme/other", false),
        ("personal", "https://github.com/me/blog", false),
    ] {
        let record = serde_json::json!({
            "schema_version": 7, "record_type": "session",
            "session": {"source":"codex", "source_id":source_id, "title":"Fixture",
                "started_at":100, "directory":"/synthetic/project", "repo_remote": remote},
            "messages":[{"seq":0,"role":"user","timestamp":100,"content":"payload"}],
            "usage_events":[], "events":[]
        });
        crate::import::import_jsonl(&store, false, record.to_string().as_bytes()).unwrap();
        if native {
            store.clear_import_marker("codex", source_id).unwrap();
        }
    }
    let excluded = vec!["github.com/acme".to_string()];

    purge_excluded_sessions(&store, None, &excluded, false).unwrap();

    let present =
        |source_id: &str| store.get_session_by_source_id("codex", source_id).unwrap().is_some();
    assert!(present("native"));
    assert!(!present("imported"));
    assert!(present("personal"));
}
