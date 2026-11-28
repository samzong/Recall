use super::*;
use rusqlite::{Connection, ErrorCode};
use std::sync::mpsc;
use std::time::{Duration, Instant};

#[test]
fn w3d_readonly_sqlite_waits_for_short_writer_and_rejects_writes() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("source.db");
    let writer = Connection::open(&path).unwrap();
    writer.execute_batch("CREATE TABLE data(value INTEGER); INSERT INTO data VALUES(1);").unwrap();
    let reader = open_readonly_sqlite(&path).unwrap();
    assert_eq!(
        reader.query_row("PRAGMA busy_timeout", [], |row| row.get::<_, u32>(0)).unwrap(),
        1500
    );
    let (locked_tx, locked_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let handle = std::thread::spawn(move || {
        writer.execute_batch("BEGIN EXCLUSIVE; UPDATE data SET value=2;").unwrap();
        locked_tx.send(()).unwrap();
        release_rx.recv().unwrap();
        std::thread::sleep(Duration::from_millis(150));
        writer.execute_batch("COMMIT").unwrap();
    });
    locked_rx.recv().unwrap();
    reader.busy_timeout(Duration::ZERO).unwrap();
    let error =
        reader.query_row("SELECT value FROM data", [], |row| row.get::<_, i64>(0)).unwrap_err();
    assert_eq!(error.sqlite_error_code(), Some(ErrorCode::DatabaseBusy));
    let reader = open_readonly_sqlite(&path).unwrap();
    release_tx.send(()).unwrap();
    let start = Instant::now();
    assert_eq!(
        reader.query_row("SELECT value FROM data", [], |row| row.get::<_, i64>(0)).unwrap(),
        2
    );
    assert!(start.elapsed() >= Duration::from_millis(100));
    assert!(start.elapsed() < Duration::from_millis(1500));
    handle.join().unwrap();
    assert_eq!(
        reader.execute("INSERT INTO data VALUES(3)", []).unwrap_err().sqlite_error_code(),
        Some(ErrorCode::ReadOnly)
    );
}

#[test]
fn w3d_leading_dash_prompt_is_passed_as_text() {
    assert_eq!(prompt_start("agent", "--help".into()).args, [" --help"]);
    assert_eq!(prompt_start("agent", "hello".into()).args, ["hello"]);
}
