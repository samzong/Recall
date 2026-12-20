use super::*;

#[test]
fn changed_during_parse_is_rejected() {
    let store = setup_store();
    let path = temp_file_with_mtime("changed-during-parse");
    let entry = FileScanEntry {
        session_id: "sess-changing".to_string(),
        stat_target: path.clone(),
        directory: None,
    };
    store.insert_session(&make_session("s1", "sess-changing", Some(0), 1)).unwrap();

    let result = run_file_scan_with_options_and_snapshot(
        &sync_context(&store),
        None,
        FileScanOptions::default(),
        vec![entry],
        |entry| {
            let fingerprint = file_metadata_snapshot(&entry.stat_target)?;
            Some(FileScanSnapshot::new(fingerprint.mtime_ms()?, fingerprint))
        },
        |entry, mtime_ms| {
            fs::write(&entry.stat_target, "changed while parsing with a different length")?;
            Ok(Some(stub_raw_session(&entry.session_id, mtime_ms)))
        },
    )
    .unwrap();

    assert!(result.sessions.is_empty());
    assert!(result.observations.is_empty());
    assert_eq!(result.stats.unstable_sessions, 1);

    let entry = FileScanEntry {
        session_id: "sess-changing".to_string(),
        stat_target: path.clone(),
        directory: None,
    };
    let retry = run_file_scan_with_options_and_snapshot(
        &sync_context(&store),
        None,
        FileScanOptions::default(),
        vec![entry],
        |entry| {
            let fingerprint = file_metadata_snapshot(&entry.stat_target)?;
            Some(FileScanSnapshot::new(fingerprint.mtime_ms()?, fingerprint))
        },
        |entry, mtime_ms| Ok(Some(stub_raw_session(&entry.session_id, mtime_ms))),
    )
    .unwrap();

    assert_eq!(retry.sessions.len(), 1);
    assert_eq!(retry.observations.len(), 1);
    assert_eq!(retry.stats.unstable_sessions, 0);
    fs::remove_file(&path).unwrap();
}

#[test]
fn cached_snapshot_skips_resampling_until_parse_and_rejects_changes() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("session.jsonl");
    fs::write(&path, "initial").unwrap();
    let sampled = file_metadata_snapshot(&path).unwrap();
    let mtime_ms = sampled.mtime_ms().unwrap();
    let entry =
        FileScanEntry { session_id: "cached".into(), stat_target: path.clone(), directory: None };
    let store = setup_store();
    store.insert_session(&make_session("s1", "cached", Some(mtime_ms), 1)).unwrap();
    let unchanged = run_file_scan_with_cached_snapshot(
        &sync_context(&store),
        None,
        FileScanOptions::default(),
        vec![entry.clone()],
        |_| Some(FileScanSnapshot::new(mtime_ms, sampled.clone())),
        |_| panic!("unchanged files must reuse discovery metadata"),
        |_, _| panic!("unchanged files must skip parsing"),
    )
    .unwrap();
    assert_eq!(unchanged.stats.skipped_sessions, 1);
    let empty_store = setup_store();
    let changed = run_file_scan_with_cached_snapshot(
        &sync_context(&empty_store),
        None,
        FileScanOptions::default(),
        vec![entry],
        |_| Some(FileScanSnapshot::new(mtime_ms, sampled.clone())),
        |entry| {
            let sampled = file_metadata_snapshot(&entry.stat_target)?;
            Some(FileScanSnapshot::new(sampled.mtime_ms()?, sampled))
        },
        |entry, mtime_ms| {
            fs::write(&entry.stat_target, "changed during parsing")?;
            Ok(Some(stub_raw_session(&entry.session_id, mtime_ms)))
        },
    )
    .unwrap();
    assert!(changed.sessions.is_empty());
    assert_eq!(changed.stats.unstable_sessions, 1);
}
