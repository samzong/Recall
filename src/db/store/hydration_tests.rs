use super::*;

std::thread_local! {
    static AUXILIARY_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[expect(unsafe_code, reason = "Read SQL from the SQLite trace callback")]
unsafe extern "C" fn trace_sql(
    _: std::ffi::c_uint,
    _: *mut std::ffi::c_void,
    statement: *mut std::ffi::c_void,
    _: *mut std::ffi::c_void,
) -> std::ffi::c_int {
    if statement.is_null() {
        return 0;
    }
    let sql = unsafe { rusqlite::ffi::sqlite3_sql(statement.cast()) };
    if !sql.is_null() {
        let bytes = unsafe { std::ffi::CStr::from_ptr(sql) }.to_bytes();
        if [b"FROM session_locations".as_slice(), b"FROM session_sync"]
            .iter()
            .any(|needle| bytes.windows(needle.len()).any(|part| part == *needle))
        {
            let _access =
                AUXILIARY_READS.try_with(|count| count.set(count.get().saturating_add(1)));
        }
    }
    0
}

#[expect(unsafe_code, reason = "Register and remove the SQLite trace callback")]
fn count_auxiliary(conn: &Connection, action: impl FnOnce()) -> usize {
    AUXILIARY_READS.with(|count| count.set(0));
    let status = unsafe {
        rusqlite::ffi::sqlite3_trace_v2(
            conn.handle(),
            rusqlite::ffi::SQLITE_TRACE_STMT,
            Some(trace_sql),
            std::ptr::null_mut(),
        )
    };
    assert_eq!(status, rusqlite::ffi::SQLITE_OK);
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(action));
    let status =
        unsafe { rusqlite::ffi::sqlite3_trace_v2(conn.handle(), 0, None, std::ptr::null_mut()) };
    if let Err(payload) = result {
        std::panic::resume_unwind(payload);
    }
    assert_eq!(status, rusqlite::ffi::SQLITE_OK);
    AUXILIARY_READS.with(std::cell::Cell::get)
}

fn session_bytes(sessions: &[Session]) -> Vec<u8> {
    serde_json::to_vec(
        &sessions
            .iter()
            .map(|session| {
                serde_json::json!({
                    "base": crate::export::session_record_value(session.clone(),
                        crate::types::SessionTopology { thread_role: None, parents: Vec::new() },
                        Vec::new(), Vec::new(), Vec::new()).unwrap(),
                    "is_import": session.is_import,
                    "locations": session.locations,
                    "alternative_versions": session.alternative_versions,
                })
            })
            .collect::<Vec<_>>(),
    )
    .unwrap()
}

#[test]
fn hydration_preserves_rows_duplicates_defaults_and_chunk_boundaries() {
    let store = Store::open_in_memory().unwrap();
    for i in 0..1001 {
        let mut session = crate::types::test_support::session(&format!("batch-{i:04}"));
        session.source_id = session.id.clone();
        session.directory = (i % 2 == 0).then(|| "/project".into());
        store.insert_session(&session).unwrap();
    }
    let tx = store.conn.unchecked_transaction().unwrap();
    tx.execute_batch(
        "INSERT INTO hosts(id,name,revision) VALUES ('b','same',2),('a','same',1);
         INSERT INTO session_locations(session_id,host_id,directory,source_file_path,observed_at)
         SELECT id,'b',directory,NULL,10 FROM sessions;
         INSERT INTO session_locations(session_id,host_id,directory,source_file_path,observed_at)
         SELECT id,'a',NULL,'/source',20 FROM sessions;
         INSERT INTO session_sync(session_id,sync_id,alternative_versions)
         SELECT id,id,3 FROM sessions WHERE id < 'batch-0050';",
    )
    .unwrap();
    tx.commit().unwrap();
    let mut expected: Vec<Session> = Vec::new();
    let old_count = count_auxiliary(&store.conn, || {
        let mut stmt = store.conn.prepare(&format!(
            "SELECT {SESSION_COLUMNS} FROM sessions ORDER BY started_at DESC,source,source_id,id LIMIT 100"
        )).unwrap();
        expected = stmt
            .query_map([], |row| session_from_row(row, &store.conn))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
    });
    let mut actual = Vec::new();
    let new_count = count_auxiliary(&store.conn, || {
        actual = store
            .list_indexed_sessions(
                None,
                crate::db::search::TimeRange::All,
                &crate::project_scope::ProjectScope::Global,
                None,
                Some(100),
                0,
                SessionListSort::Newest,
            )
            .unwrap();
    });
    assert_eq!((old_count, new_count), (200, 2));
    assert_eq!(session_bytes(&expected), session_bytes(&actual));
    assert_eq!(crate::host::label(&actual[0].locations), "same (a), same (b)");
    let mut stmt =
        store.conn.prepare(&format!("SELECT {SESSION_COLUMNS} FROM sessions ORDER BY id")).unwrap();
    let mut sessions = stmt
        .query_map([], session_base_from_row)
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap();
    sessions.push(sessions[0].clone());
    assert_eq!(
        count_auxiliary(&store.conn, || hydrate_sessions(&store.conn, &mut sessions).unwrap()),
        4
    );
    assert_eq!(session_bytes(&sessions[..1]), session_bytes(&sessions[sessions.len() - 1..]));
    assert_eq!(sessions[49].alternative_versions, 3);
    assert_eq!(sessions[50].alternative_versions, 0);
    assert_eq!(count_auxiliary(&store.conn, || hydrate_sessions(&store.conn, &mut []).unwrap()), 0);
}

#[test]
fn hydration_uses_the_base_query_read_snapshot() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("index.db");
    let store = Store::open_at(&path).unwrap();
    let session = crate::types::test_support::session("snapshot");
    store.insert_session(&session).unwrap();
    let writer = Connection::open(&path).unwrap();
    let snapshot = store.conn.unchecked_transaction().unwrap();
    let mut session = snapshot
        .query_row(&format!("SELECT {SESSION_COLUMNS} FROM sessions"), [], session_base_from_row)
        .unwrap();
    writer
        .execute_batch(
            "INSERT INTO hosts(id,name,revision) VALUES ('a','new',1);
         INSERT INTO session_locations(session_id,host_id,observed_at) VALUES ('snapshot','a',1);",
        )
        .unwrap();
    hydrate_sessions(&snapshot, std::slice::from_mut(&mut session)).unwrap();
    assert!(session.locations.is_empty());
    snapshot.commit().unwrap();
    hydrate_sessions(&store.conn, std::slice::from_mut(&mut session)).unwrap();
    assert_eq!(session.locations[0].host.name, "new");
}

#[test]
fn session_duration_bounds_across_read_paths() -> Result<()> {
    use crate::db::search::{
        FileHistoryQuery, FileHistoryTarget, SearchEngine, SearchFilters, TimeRange,
    };
    use crate::project_scope::ProjectScope;
    use crate::types::{FileEvidence, FileOperation, RawSessionEvent, test_support};

    let store = Store::open_in_memory()?;
    let session = test_support::session("duration");
    store.insert_session(&session)?;
    store.conn.execute(
        "INSERT INTO messages (session_id, role, content, seq) VALUES (?1, 'user', 'duration', 0)",
        [&session.id],
    )?;
    let path = "/work/a.rs";
    let event = RawSessionEvent {
        target: Some(path.into()),
        files: vec![FileEvidence::call(path.into(), FileOperation::Write, None)],
        ..test_support::session_event("file_write")
    };
    store.persist_session_events_for_existing_session(
        &session.source,
        &session.source_id,
        &[event],
        1,
        None,
    )?;
    let engine = SearchEngine::new(&store.conn);
    let history = FileHistoryQuery {
        target: FileHistoryTarget {
            requested_path: path.into(),
            repo_remote: None,
            repo_root: None,
            path: None,
            absolute_path: Some(path.into()),
        },
        sources: None,
        kind: None,
        include_command_candidates: false,
        time_bounds: crate::db::search::TimeBounds::default(),
        time_spec: Default::default(),
    };
    let scope = ProjectScope::Global;
    let filters = SearchFilters::new(ProjectScope::Global);
    let sql = format!("SELECT {SESSION_COLUMNS} FROM sessions");
    let max = i64::from(u32::MAX);
    for stored in
        [None, Some(0), Some(5), Some(max), Some(-1), Some(max + 1), Some(i64::MIN), Some(i64::MAX)]
    {
        store.conn.execute("UPDATE sessions SET duration_minutes = ?1", [stored])?;
        let check =
            |name: &str, result: Result<Option<u32>>| match stored.map(u32::try_from).transpose() {
                Ok(expected) => assert_eq!(result.unwrap(), expected, "{name}: {stored:?}"),
                Err(_) => assert!(result.is_err(), "{name}: {stored:?} decoded as {result:?}"),
            };
        let first = |rows: Vec<Session>| rows[0].duration_minutes;
        let single = |row: Option<Session>| row.unwrap().duration_minutes;
        check(
            "base",
            store
                .conn
                .query_row(&sql, [], session_base_from_row)
                .map(|s| s.duration_minutes)
                .map_err(Into::into),
        );
        check(
            "full",
            store
                .conn
                .query_row(&sql, [], |row| session_from_row(row, &store.conn))
                .map(|s| s.duration_minutes)
                .map_err(Into::into),
        );
        check(
            "indexed",
            store
                .list_indexed_sessions(
                    None,
                    TimeRange::All,
                    &scope,
                    None,
                    None,
                    0,
                    SessionListSort::Newest,
                )
                .map(first),
        );
        check("recent", store.list_recent_sessions(1).map(first));
        check("ids", store.list_sessions_by_ids(std::slice::from_ref(&session.id)).map(first));
        check("id", store.get_session_by_id(&session.id).map(single));
        check(
            "source",
            store.get_session_by_source_id(&session.source, &session.source_id).map(single),
        );
        check("native", store.get_native_session(&session.source, &session.source_id).map(single));
        check(
            "search",
            engine.search("duration", &filters, 1).map(|hits| hits[0].session.duration_minutes),
        );
        check(
            "history",
            engine
                .file_history_page(&history, 1, None)
                .map(|page| page.events[0].hit.session.duration_minutes),
        );
    }
    Ok(())
}
