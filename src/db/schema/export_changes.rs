use rusqlite::functions::FunctionFlags;
use rusqlite::{Connection, Transaction, TransactionBehavior};

pub(super) fn register_digest(conn: &Connection) -> rusqlite::Result<()> {
    conn.create_scalar_function(
        "recall_sha256",
        1,
        FunctionFlags::SQLITE_UTF8
            | FunctionFlags::SQLITE_DETERMINISTIC
            | FunctionFlags::SQLITE_INNOCUOUS,
        |ctx| Ok(crate::db::remote_store::digest(ctx.get_raw(0).as_bytes()?)),
    )
}

pub(super) fn migrate_v36(conn: &Connection) -> anyhow::Result<()> {
    let tx = Transaction::new_unchecked(conn, TransactionBehavior::Immediate)?;
    if super::read_schema_version(&tx)? >= 36 {
        return Ok(());
    }
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS export_index (
             singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
             generation TEXT NOT NULL
         );
         INSERT OR IGNORE INTO export_index VALUES (1, lower(hex(randomblob(16))));
         CREATE TABLE IF NOT EXISTS export_removals (
             revision INTEGER PRIMARY KEY,
             copy_id TEXT NOT NULL,
             stable_id TEXT NOT NULL,
             source_hash TEXT NOT NULL,
             remote_hash TEXT NOT NULL,
             scope_only INTEGER NOT NULL,
             UNIQUE(copy_id, stable_id, remote_hash, scope_only)
         );",
    )?;
    let identity_changed = "OLD.source IS NOT NEW.source OR OLD.source_id IS NOT NEW.source_id";
    let moved = format!(
        "WHEN {identity_changed} OR (OLD.repo_remote IS NOT NULL AND OLD.repo_remote IS NOT NEW.repo_remote)"
    );
    for (name, event, condition, scope_only) in [
        ("delete", "DELETE", "", "0"),
        (
            "move",
            "UPDATE OF source, source_id, repo_remote",
            moved.as_str(),
            "OLD.source IS NEW.source AND OLD.source_id IS NEW.source_id",
        ),
    ] {
        tx.execute_batch(&format!(
            "CREATE TRIGGER IF NOT EXISTS export_{name} BEFORE {event} ON sessions {condition} BEGIN
                 UPDATE local_counters SET value = value + 1 WHERE name = 'mutation_seq';
                 INSERT INTO export_removals VALUES (
                     (SELECT value FROM local_counters WHERE name = 'mutation_seq'),
                     OLD.id, recall_sha256(json_array(OLD.source, OLD.source_id)),
                     recall_sha256(OLD.source), recall_sha256(coalesce(OLD.repo_remote, '')), {scope_only}
                 ) ON CONFLICT(copy_id, stable_id, remote_hash, scope_only)
                   DO UPDATE SET revision = excluded.revision;
             END;"
        ))?;
    }
    tx.execute_batch("PRAGMA user_version = 36;")?;
    tx.commit()?;
    Ok(())
}
