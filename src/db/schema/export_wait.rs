use rusqlite::{Connection, Transaction, TransactionBehavior};

pub(super) fn migrate_v37(conn: &Connection) -> anyhow::Result<()> {
    let tx = Transaction::new_unchecked(conn, TransactionBehavior::Immediate)?;
    if super::read_schema_version(&tx)? >= 37 {
        return Ok(());
    }
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS export_marks (
             scope TEXT PRIMARY KEY, stamp TEXT NOT NULL
         ) WITHOUT ROWID;",
    )?;
    for (name, event, row) in [
        ("current", "AFTER UPDATE OF mutation_seq ON sessions", "NEW"),
        (
            "move",
            "BEFORE UPDATE OF repo_remote ON sessions WHEN OLD.repo_remote IS NOT NEW.repo_remote",
            "OLD",
        ),
        ("delete", "BEFORE DELETE ON sessions", "OLD"),
    ] {
        tx.execute_batch(&format!(
            "CREATE TRIGGER IF NOT EXISTS export_mark_{name} {event} BEGIN
                INSERT INTO export_marks SELECT recall_sha256('remote:' || {row}.repo_remote), hex(randomblob(16))
                WHERE {row}.repo_remote IS NOT NULL
                ON CONFLICT(scope) DO UPDATE SET stamp = excluded.stamp;
             END;"
        ))?;
    }
    for (name, event, directory) in [
        (
            "directory",
            "AFTER UPDATE OF mutation_seq ON sessions",
            "SELECT NEW.directory WHERE EXISTS (SELECT 1 FROM native_bindings WHERE session_id = NEW.id)",
        ),
        (
            "leave",
            "BEFORE UPDATE OF directory ON sessions WHEN OLD.directory IS NOT NEW.directory",
            "SELECT OLD.directory WHERE EXISTS (SELECT 1 FROM native_bindings WHERE session_id = OLD.id)",
        ),
        (
            "forget",
            "BEFORE DELETE ON sessions",
            "SELECT OLD.directory WHERE EXISTS (SELECT 1 FROM native_bindings WHERE session_id = OLD.id)",
        ),
        (
            "bind",
            "AFTER INSERT ON native_bindings",
            "SELECT directory FROM sessions WHERE id = NEW.session_id",
        ),
        (
            "unbind",
            "BEFORE DELETE ON native_bindings",
            "SELECT directory FROM sessions WHERE id = OLD.session_id",
        ),
    ] {
        tx.execute_batch(&format!(
            "CREATE TRIGGER IF NOT EXISTS export_mark_{name} {event} BEGIN
                INSERT INTO export_marks
                WITH RECURSIVE path(dir) AS ({directory}),
                roots(dir, pos) AS (
                    SELECT dir, instr(replace(dir, char(92), '/'), '/') FROM path
                    UNION ALL
                    SELECT dir, pos + instr(replace(substr(dir, pos + 1), char(92), '/'), '/')
                    FROM roots WHERE pos > 0 AND instr(replace(substr(dir, pos + 1), char(92), '/'), '/') > 0
                )
                SELECT recall_sha256(key), hex(randomblob(16)) FROM (
                    SELECT 'exact:' || dir AS key FROM path WHERE dir IS NOT NULL
                    UNION ALL
                    SELECT 'child:' || lower(substr(dir, 1, pos - 1)) FROM roots WHERE pos > 0
                ) WHERE true ON CONFLICT(scope) DO UPDATE SET stamp = excluded.stamp;
             END;"
        ))?;
    }
    tx.execute_batch("PRAGMA user_version = 37;")?;
    tx.commit()?;
    Ok(())
}
