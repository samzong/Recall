use super::*;
use crate::extension::transport::{ErrorCode, RemoteError};

#[derive(Default)]
struct Cloud {
    objects: Mutex<BTreeMap<String, Vec<u8>>>,
    operations: Mutex<Vec<String>>,
    fail_put: Mutex<Option<String>>,
    staged_peak: AtomicUsize,
}

impl Cloud {
    fn invoke(&self, operation: &Operation) -> Result<Reply> {
        let mut objects = self.objects.lock().unwrap();
        let mut operations = self.operations.lock().unwrap();
        Ok(match operation {
            Operation::List { prefix, .. } => {
                operations.push(format!("list:{prefix}"));
                Reply::Listed(Page {
                    objects: objects
                        .iter()
                        .filter(|(key, _)| key.starts_with(prefix))
                        .map(|(key, body)| Object { key: key.clone(), size: body.len() as u64 })
                        .collect(),
                    next_cursor: None,
                })
            }
            Operation::Get { key, output_path, max_bytes } => {
                operations.push(format!("get:{key}"));
                if key.starts_with("v1-index/journal/") {
                    let staged = std::fs::read_dir(output_path.parent().unwrap())?
                        .filter_map(Result::ok)
                        .filter(|entry| {
                            entry.file_name().to_string_lossy().starts_with("journal-raw-")
                        })
                        .count();
                    self.staged_peak.fetch_max(staged, Ordering::SeqCst);
                }
                let body = objects.get(key).ok_or_else(|| RemoteError {
                    code: ErrorCode::ObjectMissing,
                    message: "missing fixture".into(),
                })?;
                ensure!(body.len() as u64 <= *max_bytes, "oversized fixture");
                std::fs::write(output_path, body)?;
                Reply::Downloaded(body.len() as u64)
            }
            Operation::Put { key, input_path, size, sha256 } => {
                if self
                    .fail_put
                    .lock()
                    .unwrap()
                    .as_ref()
                    .is_some_and(|prefix| key.starts_with(prefix))
                {
                    anyhow::bail!("injected put failure");
                }
                operations.push(format!("put:{key}"));
                let body = std::fs::read(input_path)?;
                ensure!(body.len() as u64 == *size && digest(&body) == *sha256, "bad fixture put");
                if objects.get(key).is_some_and(|old| old != &body) {
                    return Err(RemoteError {
                        code: ErrorCode::Conflict,
                        message: "immutable fixture conflict".into(),
                    }
                    .into());
                }
                objects.insert(key.clone(), body);
                Reply::Published
            }
            Operation::Probe => Reply::Readable,
        })
    }
    fn sync(&self, store: &Store) -> Result<SyncSummary> {
        exchange(
            store,
            &Connection { provider: "r2".into(), scope: ProjectScope::Global },
            None,
            &[],
            "",
            &mut crate::sync_progress::SyncProgress::disabled(),
            &|op| self.invoke(op),
        )
    }
    fn incremental(&self, store: &Store) -> Result<usize> {
        let dir = tempfile::tempdir()?;
        let mut count = 0;
        let result = crate::remote::journal::discover(
            store,
            "reader-test",
            &|op| self.invoke(op),
            dir.path(),
            &mut count,
        );
        assert_eq!(std::fs::read_dir(dir.path())?.count(), 0);
        result?;
        Ok(count)
    }
}

#[test]
fn journal_publication_precedes_no_payload_and_incremental_reader_avoids_legacy_lists() {
    let cloud = Cloud::default();
    let writer = Store::open_in_memory().unwrap();
    let reader = Store::open_in_memory().unwrap();
    seed(&writer, "first journal fixture", true);
    cloud.sync(&writer).unwrap();
    let operations = cloud.operations.lock().unwrap().clone();
    let journal = operations.iter().position(|op| op.starts_with("put:v1-index/journal/")).unwrap();
    let last_payload = operations.iter().rposition(|op| op.starts_with("put:v1/")).unwrap();
    assert!(last_payload < journal);
    cloud.operations.lock().unwrap().clear();
    assert!(cloud.incremental(&reader).unwrap() > 0);
    reader.merge_remote().unwrap();
    assert_eq!(reader.stats().unwrap().0, 1);
    assert!(!cloud.operations.lock().unwrap().iter().any(|op| op.starts_with("list:v1/")));
    cloud.operations.lock().unwrap().clear();
    assert_eq!(cloud.incremental(&reader).unwrap(), 0);
    assert!(!cloud.operations.lock().unwrap().iter().any(|op| op.starts_with("get:v1/")));
    let cursor: u64 = reader
        .conn
        .query_row("SELECT next_seq FROM remote_reader_state", [], |r| r.get(0))
        .unwrap();
    assert_eq!(cursor, 2);
}

#[test]
fn default_mixed_reader_finds_legacy_only_payload_on_the_next_sync() {
    let cloud = Cloud::default();
    let reader = Store::open_in_memory().unwrap();
    cloud.sync(&reader).unwrap();
    let legacy = Store::open_in_memory().unwrap();
    seed(&legacy, "legacy only fixture", true);
    legacy.prepare_remote(&ProjectScope::Global, &[], &mut |_, _| {}).unwrap();
    for key in legacy.cached_sizes().unwrap().keys() {
        cloud
            .objects
            .lock()
            .unwrap()
            .insert(key.clone(), legacy.cached_remote(key).unwrap().unwrap());
    }
    assert!(!cloud.objects.lock().unwrap().keys().any(|key| key.starts_with("v1-index/")));
    assert!(cloud.sync(&reader).unwrap().downloaded > 0);
    assert_eq!(reader.stats().unwrap().0, 1);
}

#[test]
fn journal_failure_retries_identical_bytes_and_backup_conflict_rotates_writer() {
    let cloud = Cloud::default();
    let writer = Store::open_in_memory().unwrap();
    let id = seed(&writer, "before interruption", true);
    *cloud.fail_put.lock().unwrap() = Some("v1-index/journal/".into());
    assert!(cloud.sync(&writer).is_err());
    let pending: Vec<u8> = writer
        .conn
        .query_row("SELECT pending_journal_json FROM remote_writer_state", [], |r| r.get(0))
        .unwrap();
    assert!(!cloud.objects.lock().unwrap().keys().any(|key| key.starts_with("v1-index/journal/")));
    *cloud.fail_put.lock().unwrap() = None;
    cloud.sync(&writer).unwrap();
    let objects = cloud.objects.lock().unwrap().clone();
    let (old_key, old_body) =
        objects.iter().find(|(key, _)| key.starts_with("v1-index/journal/")).unwrap();
    assert_eq!(&pending, old_body);
    writer.conn.execute("UPDATE remote_writer_state SET next_seq=1,prev_digest=NULL", []).unwrap();
    writer
        .conn
        .execute("UPDATE messages SET content='after backup restore' WHERE session_id=?1", [&id])
        .unwrap();
    cloud.sync(&writer).unwrap();
    let objects = cloud.objects.lock().unwrap();
    assert_eq!(&objects[old_key], old_body);
    assert_eq!(objects.keys().filter(|key| key.starts_with("v1-index/writers/")).count(), 2);
    assert_eq!(
        objects
            .keys()
            .filter(|key| key.starts_with("v1-index/journal/")
                && key.ends_with("00000000000000000001.json"))
            .count(),
        2
    );
    assert_eq!(
        writer
            .conn
            .query_row("SELECT COUNT(*) FROM remote_journal_outbox", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        0
    );
}

#[test]
fn malformed_or_missing_payload_cannot_advance_a_reader_cursor_or_cache_partial_work() {
    let cloud = Cloud::default();
    let writer = Store::open_in_memory().unwrap();
    seed(&writer, "integrity fixture", true);
    cloud.sync(&writer).unwrap();
    let original = cloud.objects.lock().unwrap().clone();
    let key = original.keys().find(|key| key.starts_with("v1/revisions/")).unwrap().clone();
    for body in [None, Some(b"malformed".to_vec())] {
        *cloud.objects.lock().unwrap() = original.clone();
        if let Some(body) = body {
            cloud.objects.lock().unwrap().insert(key.clone(), body);
        } else {
            cloud.objects.lock().unwrap().remove(&key);
        }
        let reader = Store::open_in_memory().unwrap();
        assert!(cloud.incremental(&reader).is_err());
        assert!(reader.cached_sizes().unwrap().is_empty());
        assert_eq!(
            reader
                .conn
                .query_row("SELECT COUNT(*) FROM remote_reader_state", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            0
        );
    }
}

#[test]
fn failed_payload_put_never_publishes_a_journal() {
    let cloud = Cloud::default();
    let writer = Store::open_in_memory().unwrap();
    seed(&writer, "failed payload fixture", true);
    *cloud.fail_put.lock().unwrap() = Some("v1/".into());
    assert!(cloud.sync(&writer).is_err());
    assert!(!cloud.objects.lock().unwrap().keys().any(|key| key.starts_with("v1-index/")));
}

#[test]
fn failed_payload_retry_cannot_bypass_a_later_exclusion() {
    let cloud = Cloud::default();
    let writer = Store::open_in_memory().unwrap();
    seed(&writer, "excluded after interrupted upload", true);
    *cloud.fail_put.lock().unwrap() = Some("v1/".into());
    assert!(cloud.sync(&writer).is_err());
    *cloud.fail_put.lock().unwrap() = None;
    let excluded = globset::GlobSetBuilder::new()
        .add(globset::Glob::new("/synthetic/project").unwrap())
        .build()
        .unwrap();
    exchange(
        &writer,
        &Connection { provider: "r2".into(), scope: ProjectScope::Global },
        Some(&excluded),
        &[],
        &excluded_paths_digest(&["/synthetic/project".to_string()]).unwrap(),
        &mut crate::sync_progress::SyncProgress::disabled(),
        &|op| cloud.invoke(op),
    )
    .unwrap();
    assert!(cloud.objects.lock().unwrap().is_empty());
}

#[test]
fn journal_chunks_resume_at_the_same_bytes_after_an_interrupted_second_chunk() {
    let cloud = Cloud::default();
    let writer = Store::open_in_memory().unwrap();
    let reader = Store::open_in_memory().unwrap();
    let epoch = writer.bind_remote_epoch("chunk-fixture").unwrap();
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("payload");
    let mut payloads = Vec::new();
    for _ in 0..300 {
        let raw=serde_json::to_vec(&serde_json::json!({"kind":"locations","version":1,"sync_id":uuid::Uuid::new_v4().to_string(),"locations":[]})).unwrap();
        let hash = digest(&raw);
        let key = format!("v1/metadata/{hash}.json");
        writer.cache_remote(&key, &raw).unwrap();
        payloads.push((key, raw));
    }
    writer
        .queue_remote_uploads(
            &epoch,
            &payloads.iter().map(|(key, _)| key.clone()).collect::<Vec<_>>(),
        )
        .unwrap();
    for (key, raw) in &payloads {
        std::fs::write(&path, raw).unwrap();
        assert_eq!(
            cloud
                .invoke(&Operation::Put {
                    key: key.clone(),
                    input_path: path.clone(),
                    size: raw.len() as u64,
                    sha256: digest(raw)
                })
                .unwrap(),
            Reply::Published
        );
        writer.confirm_remote_upload(key, key, raw.len() as u64, None).unwrap();
    }
    let first = writer.freeze_journal(&epoch).unwrap().unwrap();
    *cloud.fail_put.lock().unwrap() =
        Some(format!("v1-index/journal/{}/00000000000000000002.json", first.writer));
    assert!(
        crate::remote::journal::publish(
            &writer,
            &epoch,
            &HashSet::new(),
            &|op| cloud.invoke(op),
            directory.path(),
        )
        .is_err()
    );
    assert_eq!(cloud.incremental(&reader).unwrap(), 256);
    let pending = writer.freeze_journal(&epoch).unwrap().unwrap();
    assert_eq!(pending.seq, 2);
    *cloud.fail_put.lock().unwrap() = None;
    crate::remote::journal::publish(
        &writer,
        &epoch,
        &HashSet::new(),
        &|op| cloud.invoke(op),
        directory.path(),
    )
    .unwrap();
    assert_eq!(cloud.incremental(&reader).unwrap(), 44);
    assert_eq!(reader.cached_sizes().unwrap().len(), 300);
    assert_eq!(cloud.staged_peak.load(Ordering::SeqCst), 0);
    let objects = cloud.objects.lock().unwrap();
    assert_eq!(
        objects[&format!("v1-index/journal/{}/00000000000000000002.json", first.writer)],
        pending.body
    );
    for (key, body) in objects.iter().filter(|(key, _)| key.starts_with("v1-index/journal/")) {
        let chunk: crate::db::remote_store::journal::JournalChunk =
            serde_json::from_slice(body).unwrap();
        assert!(chunk.entries.len() <= 256 && body.len() <= 1024 * 1024, "{key}");
    }
}

#[test]
fn legacy_delta_base_requires_fallback_without_listing_in_incremental_discovery() {
    let cloud = Cloud::default();
    let writer = Store::open_in_memory().unwrap();
    let reader = Store::open_in_memory().unwrap();
    let keys = super::durability::offline_chain(&writer);
    let directory = tempfile::tempdir().unwrap();
    upload_objects(
        &writer,
        &mut crate::sync_progress::SyncProgress::disabled(),
        &|op| cloud.invoke(op),
        keys[..2].to_vec(),
        &HashSet::new(),
        directory.path(),
    )
    .unwrap();
    assert!(cloud.objects.lock().unwrap().keys().any(|key| key.contains(".delta-")));
    cloud.sync(&writer).unwrap();
    cloud.operations.lock().unwrap().clear();
    let result = cloud.incremental(&reader);
    assert!(!cloud.operations.lock().unwrap().iter().any(|op| op.starts_with("list:v1/")));
    assert!(result.is_err());
    assert!(reader.cached_sizes().unwrap().is_empty());
    assert_eq!(
        reader
            .conn
            .query_row("SELECT COUNT(*) FROM remote_reader_state", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        0
    );
    assert_eq!(cloud.sync(&reader).unwrap().downloaded, 3);
    assert_eq!(reader.stats().unwrap().0, 1);
}

#[test]
fn upgraded_writer_delta_dependencies_need_no_legacy_lists() {
    let cloud = Cloud::default();
    let writer = Store::open_in_memory().unwrap();
    let reader = Store::open_in_memory().unwrap();
    super::durability::offline_chain(&writer);
    cloud.sync(&writer).unwrap();
    assert!(cloud.objects.lock().unwrap().keys().any(|key| key.contains(".delta-")));
    cloud.operations.lock().unwrap().clear();
    assert_eq!(cloud.incremental(&reader).unwrap(), 3);
    assert!(!cloud.operations.lock().unwrap().iter().any(|op| op.starts_with("list:v1/")));
}

#[test]
fn journal_fast_path_skips_v1_lists_heals_lost_writer_and_recovers_on_exclusion_or_error() {
    let cloud = Cloud::default();
    let writer = Store::open_in_memory().unwrap();
    let reader = Store::open_in_memory().unwrap();
    let id = seed(&writer, "fast path initial message", true);
    cloud.sync(&writer).unwrap();
    cloud.sync(&reader).unwrap();
    assert_eq!(reader.stats().unwrap().0, 1);

    cloud.operations.lock().unwrap().clear();
    let w_noop = cloud.sync(&writer).unwrap();
    assert_eq!((w_noop.downloaded, w_noop.uploaded), (0, 0));
    let ops = cloud.operations.lock().unwrap().clone();
    assert!(!ops.iter().any(|op| op.starts_with("list:v1/")));
    assert!(!ops.iter().any(|op| op.starts_with("get:v1-index/writers/")));
    assert!(!ops.iter().any(|op| op.ends_with("00000000000000000001.json")));

    cloud.operations.lock().unwrap().clear();
    let r_noop = cloud.sync(&reader).unwrap();
    assert_eq!((r_noop.downloaded, r_noop.uploaded), (0, 0));
    let ops = cloud.operations.lock().unwrap().clone();
    assert!(!ops.iter().any(|op| op.starts_with("list:v1/")));
    assert!(!ops.iter().any(|op| op.starts_with("get:v1-index/writers/")));

    writer
        .conn
        .execute(
            "UPDATE messages SET content = 'fast path second revision' WHERE session_id = ?1",
            [&id],
        )
        .unwrap();
    cloud.operations.lock().unwrap().clear();
    let w_inc = cloud.sync(&writer).unwrap();
    assert_eq!(w_inc.uploaded, 1);
    let ops = cloud.operations.lock().unwrap().clone();
    assert!(!ops.iter().any(|op| op.starts_with("list:v1/")));
    assert!(!ops.iter().any(|op| op.starts_with("put:v1-index/writers/")));
    assert!(ops.iter().any(|op| op.ends_with("00000000000000000002.json")));

    cloud.operations.lock().unwrap().clear();
    let r_inc = cloud.sync(&reader).unwrap();
    assert_eq!((r_inc.downloaded, r_inc.uploaded), (1, 0));
    let ops = cloud.operations.lock().unwrap().clone();
    assert!(!ops.iter().any(|op| op.starts_with("list:v1/")));
    let r_session = reader.list_recent_sessions(10).unwrap().pop().unwrap();
    assert_eq!(reader.get_messages(&r_session.id).unwrap()[0].content, "fast path second revision");

    cloud.operations.lock().unwrap().clear();
    let r_after = cloud.sync(&reader).unwrap();
    assert_eq!((r_after.downloaded, r_after.uploaded), (0, 0));
    assert!(!cloud.operations.lock().unwrap().iter().any(|op| op.starts_with("list:v1/")));

    let writer_key = cloud
        .objects
        .lock()
        .unwrap()
        .keys()
        .find(|key| key.starts_with("v1-index/writers/"))
        .unwrap()
        .clone();
    cloud.objects.lock().unwrap().remove(&writer_key);
    let dummy_id = uuid::Uuid::new_v4().to_string();
    cloud.objects.lock().unwrap().insert(
        format!("v1-index/writers/{dummy_id}.json"),
        serde_json::to_vec(&serde_json::json!({
            "version": 1,
            "writer_epoch": dummy_id,
            "initial_seq": 1
        }))
        .unwrap(),
    );
    writer
        .conn
        .execute(
            "UPDATE messages SET content = 'healed writer registration' WHERE session_id = ?1",
            [&id],
        )
        .unwrap();
    cloud.operations.lock().unwrap().clear();
    assert_eq!(cloud.sync(&writer).unwrap().uploaded, 1);
    assert!(cloud.operations.lock().unwrap().iter().any(|op| op == &format!("put:{writer_key}")));
    assert_eq!(cloud.sync(&reader).unwrap().downloaded, 1);
    assert_eq!(
        reader.get_messages(&r_session.id).unwrap()[0].content,
        "healed writer registration"
    );

    let excluded = globset::GlobSetBuilder::new()
        .add(globset::Glob::new("/synthetic/project").unwrap())
        .build()
        .unwrap();
    let ex_digest = excluded_paths_digest(&["/synthetic/project".to_string()]).unwrap();
    exchange(
        &reader,
        &Connection { provider: "r2".into(), scope: ProjectScope::Global },
        Some(&excluded),
        &[],
        &ex_digest,
        &mut crate::sync_progress::SyncProgress::disabled(),
        &|op| cloud.invoke(op),
    )
    .unwrap();
    assert_eq!(reader.stats().unwrap().0, 0);
    cloud.operations.lock().unwrap().clear();
    cloud.sync(&reader).unwrap();
    assert!(cloud.operations.lock().unwrap().iter().any(|op| op.starts_with("list:v1/revisions/")));
    assert_eq!(reader.stats().unwrap().0, 1);

    let writer_id = writer_key
        .strip_prefix("v1-index/writers/")
        .unwrap()
        .strip_suffix(".json")
        .unwrap()
        .to_string();
    cloud.objects.lock().unwrap().insert(
        format!("v1-index/journal/{writer_id}/00000000000000000004.json"),
        b"corrupt".to_vec(),
    );
    cloud.operations.lock().unwrap().clear();
    cloud.sync(&reader).unwrap();
    assert!(cloud.operations.lock().unwrap().iter().any(|op| op.starts_with("list:v1/revisions/")));
}
