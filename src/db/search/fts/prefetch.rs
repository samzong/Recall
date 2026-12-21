use rusqlite::{Connection, OptionalExtension};

pub(super) fn dense_search(conn: &Connection, query: &str) -> rusqlite::Result<()> {
    const MAX_PREFETCH_BYTES: u64 = 32 * 1024 * 1024;
    const MESSAGE_ID_GROUP: u64 = 32;
    const BYTES_PER_MATCHED_GROUP: u64 = 128 * 1024;

    let Some(size) = conn.path().and_then(|path| std::fs::metadata(path).ok()).map(|m| m.len())
    else {
        return Ok(());
    };
    if size == 0 || size > MAX_PREFETCH_BYTES {
        return Ok(());
    }
    let spread = conn.query_row(
        "SELECT DISTINCT rowid / ?2 FROM messages_fts
         WHERE messages_fts MATCH ?1 LIMIT 1 OFFSET ?3",
        rusqlite::params![query, MESSAGE_ID_GROUP, size / BYTES_PER_MATCHED_GROUP],
        |_| Ok(()),
    );
    if spread.optional()?.is_some() {
        warm_database_pages(conn, size);
    }
    Ok(())
}

#[expect(unsafe_code, reason = "Read pages through the SQLite VFS")]
fn warm_database_pages(conn: &Connection, size: u64) {
    use rusqlite::ffi;

    let mut file: *mut ffi::sqlite3_file = std::ptr::null_mut();
    let status = unsafe {
        ffi::sqlite3_file_control(
            conn.handle(),
            rusqlite::MAIN_DB.as_ptr(),
            ffi::SQLITE_FCNTL_FILE_POINTER,
            (&raw mut file).cast(),
        )
    };
    if status != ffi::SQLITE_OK {
        return;
    }
    let Some(methods) = (unsafe { file.as_ref() }).map(|file| file.pMethods) else {
        return;
    };
    let Some(read) = (unsafe { methods.as_ref() }).and_then(|methods| methods.xRead) else {
        return;
    };
    let mut buffer = vec![0u8; 64 * 1024];
    let mut offset = 0;
    while offset < size {
        let count = (size - offset).min(buffer.len() as u64);
        let (Ok(length), Ok(start)) = (i32::try_from(count), i64::try_from(offset)) else {
            return;
        };
        if unsafe { read(file, buffer.as_mut_ptr().cast(), length, start) } != ffi::SQLITE_OK {
            return;
        }
        offset += count;
    }
}
