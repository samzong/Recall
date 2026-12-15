use rusqlite::Connection;

use super::{add_column_if_missing, read_schema_version};

const MUTATION_BUMP: &str = "INSERT INTO local_counters(name, value) VALUES ('mutation_seq', 1)
         ON CONFLICT(name) DO UPDATE SET value = value + 1;
     UPDATE sessions SET mutation_seq =
         (SELECT value FROM local_counters WHERE name = 'mutation_seq')
     WHERE id = NEW.id;";

pub(super) fn migrate_v33(conn: &Connection) -> anyhow::Result<()> {
    let tx = conn.unchecked_transaction()?;
    for statement in [
        "ALTER TABLE sessions ADD COLUMN git_branch TEXT",
        "ALTER TABLE sessions ADD COLUMN head_commit TEXT",
        "ALTER TABLE sessions ADD COLUMN team_retracted INTEGER NOT NULL DEFAULT 0
         CHECK (team_retracted IN (0, 1))",
        "ALTER TABLE sessions ADD COLUMN mutation_seq INTEGER NOT NULL DEFAULT 0",
    ] {
        add_column_if_missing(&tx, statement)?;
    }
    tx.execute_batch(&format!(
        "CREATE TABLE IF NOT EXISTS local_counters (name TEXT PRIMARY KEY, value INTEGER NOT NULL);
         UPDATE sessions SET mutation_seq = rowid WHERE mutation_seq = 0;
         CREATE INDEX IF NOT EXISTS idx_sessions_mutation_seq ON sessions(mutation_seq, id);
         INSERT INTO local_counters(name, value)
             VALUES ('mutation_seq', COALESCE((SELECT MAX(mutation_seq) FROM sessions), 0))
             ON CONFLICT(name) DO UPDATE SET value = MAX(local_counters.value, excluded.value);
         DROP TRIGGER IF EXISTS sessions_mutation_insert;
         DROP TRIGGER IF EXISTS sessions_mutation_update;
         CREATE TRIGGER sessions_mutation_insert AFTER INSERT ON sessions BEGIN
             {MUTATION_BUMP}
         END;
         CREATE TRIGGER sessions_mutation_update AFTER UPDATE ON sessions
         WHEN NEW.mutation_seq = OLD.mutation_seq BEGIN
             {MUTATION_BUMP}
         END;"
    ))?;
    if read_schema_version(&tx)? >= 32 {
        tx.execute_batch("PRAGMA user_version = 33;")?;
    }
    tx.commit()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::{SCHEMA_VERSION, init, read_schema_version};
    use crate::db::store::Store;
    use crate::types::test_support::session;

    #[test]
    fn migration_adds_columns_triggers_and_is_idempotent() {
        let store = Store::open_in_memory().unwrap();
        store.conn.pragma_update(None, "user_version", 33).unwrap();
        super::migrate_v33(&store.conn).unwrap();
        assert_eq!(read_schema_version(&store.conn).unwrap(), 33);
        init(&store.conn).unwrap();
        assert_eq!(read_schema_version(&store.conn).unwrap(), SCHEMA_VERSION);
        let columns: Vec<String> = store
            .conn
            .prepare("SELECT name FROM pragma_table_info('sessions')")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        for column in ["git_branch", "head_commit", "team_retracted", "mutation_seq"] {
            assert!(columns.iter().any(|name| name == column), "{column}");
        }
    }

    #[test]
    fn mutation_sequence_advances_on_insert_and_update_but_not_on_itself() {
        let store = Store::open_in_memory().unwrap();
        store.insert_session(&session("a")).unwrap();
        store.insert_session(&session("b")).unwrap();
        let seq = |id: &str| -> i64 {
            store
                .conn
                .query_row("SELECT mutation_seq FROM sessions WHERE id = ?1", [id], |row| {
                    row.get(0)
                })
                .unwrap()
        };
        assert_eq!((seq("a"), seq("b")), (1, 2));
        store.conn.execute("UPDATE sessions SET title = 'changed' WHERE id = 'a'", []).unwrap();
        assert_eq!((seq("a"), seq("b")), (3, 2));
        let counter: i64 = store
            .conn
            .query_row("SELECT value FROM local_counters WHERE name = 'mutation_seq'", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(counter, 3);
    }

    #[test]
    fn upsert_keeps_team_retracted_flag() {
        let store = Store::open_in_memory().unwrap();
        store.insert_session(&session("a")).unwrap();
        store.conn.execute("UPDATE sessions SET team_retracted = 1 WHERE id = 'a'", []).unwrap();
        let mut refreshed = session("a");
        refreshed.title = "later turn".into();
        store.persist_session_with_usage(&refreshed, &[], &[], None).unwrap();
        let retracted: i64 = store
            .conn
            .query_row("SELECT team_retracted FROM sessions WHERE id = 'a'", [], |row| row.get(0))
            .unwrap();
        assert_eq!(retracted, 1);
    }
}
