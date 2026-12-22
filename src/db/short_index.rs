use std::collections::HashSet;

use anyhow::Result;
use rusqlite::{Connection, Transaction, TransactionBehavior};

use super::store::Store;

const JOB: &str = "short_index";

#[cfg(test)]
pub(crate) fn remove_for_legacy_fixture(conn: &Connection) {
    conn.execute_batch(
        "DROP TRIGGER IF EXISTS messages_short_ad;
         DROP TABLE IF EXISTS messages_fts_short_next;
         DROP TABLE IF EXISTS messages_fts_short;
         DROP TABLE IF EXISTS messages_fts_short_content;
         DELETE FROM background_job_state WHERE job='short_index';",
    )
    .unwrap();
}

fn gram(first: char, second: Option<char>) -> String {
    match second {
        Some(second) => format!("x{:x}z{:x}", first as u32, second as u32),
        None => format!("x{:x}", first as u32),
    }
}

pub(super) fn terms(content: &str) -> String {
    if !crate::utils::text_needs_trigram(content) {
        return String::new();
    }
    let mut grams = HashSet::new();
    let mut previous = None;
    for current in content.chars().map(|c| c.to_ascii_lowercase()) {
        let current_needs = crate::utils::char_needs_trigram(current);
        if current_needs {
            grams.insert((current, None));
        }
        if let Some((previous, previous_needs)) = previous
            && (current_needs || previous_needs)
        {
            grams.insert((previous, Some(current)));
        }
        previous = Some((current, current_needs));
    }
    let mut terms: Vec<_> = grams.into_iter().map(|(a, b)| gram(a, b)).collect();
    terms.sort_unstable();
    terms.join(" ")
}

pub(super) fn query(tokens: &[String]) -> String {
    query_mode(tokens, false)
}

pub(super) fn query_mode(tokens: &[String], require_all: bool) -> String {
    let joiner = if require_all { " AND " } else { " OR " };
    tokens
        .iter()
        .filter_map(|token| {
            let mut chars = token.chars();
            Some(gram(chars.next()?, chars.next()))
        })
        .collect::<Vec<_>>()
        .join(joiner)
}

pub(super) fn migrate_v26(conn: &Connection) -> Result<()> {
    let tx = Transaction::new_unchecked(conn, TransactionBehavior::Immediate)?;
    if tx.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))? >= 26 {
        return Ok(());
    }
    tx.execute_batch(
        "CREATE VIRTUAL TABLE messages_fts_short USING fts5(
            grams, session_id UNINDEXED, seq UNINDEXED,
            content='', contentless_delete=1, contentless_unindexed=1,
            detail=none, tokenize=ascii
         );
         CREATE TRIGGER messages_short_ad AFTER DELETE ON messages BEGIN
            DELETE FROM messages_fts_short WHERE rowid=old.id;
         END;",
    )?;
    let end: i64 =
        tx.query_row("SELECT COALESCE(MAX(id), ?1) FROM messages", [i64::MIN], |r| r.get(0))?;
    let phase = if end == i64::MIN { "done" } else { "backfill" };
    tx.execute(
        "INSERT INTO background_job_state(job,phase,detail,updated_at)
         VALUES (?1,?2,?3,unixepoch()*1000)",
        rusqlite::params![
            JOB,
            phase,
            serde_json::json!({"cursor": i64::MIN, "end": end}).to_string()
        ],
    )?;
    tx.execute_batch("PRAGMA user_version=26;")?;
    tx.commit()?;
    Ok(())
}

pub(super) fn migrate_v32(conn: &Connection) -> Result<()> {
    let tx = Transaction::new_unchecked(conn, TransactionBehavior::Immediate)?;
    if tx.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))? >= 32 {
        return Ok(());
    }
    let end: i64 =
        tx.query_row("SELECT COALESCE(MAX(id), ?1) FROM messages", [i64::MIN], |r| r.get(0))?;
    let rebuild = end != i64::MIN
        && tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM background_job_state WHERE job=?1 AND phase='done')
             AND EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='messages_fts_short')",
            [JOB],
            |r| r.get::<_, bool>(0),
        )?;
    tx.execute_batch("DROP TRIGGER IF EXISTS messages_short_ad;")?;
    let (phase, layout) = if rebuild {
        tx.execute_batch(
            "CREATE VIRTUAL TABLE messages_fts_short_next USING fts5(
                grams, content='', contentless_delete=1, detail=none, tokenize=ascii
             );
             CREATE TRIGGER messages_short_ad AFTER DELETE ON messages BEGIN
                DELETE FROM messages_fts_short WHERE rowid=old.id;
                DELETE FROM messages_fts_short_next WHERE rowid=old.id;
             END;",
        )?;
        ("rebuild", "dual")
    } else {
        tx.execute_batch(
            "DROP TABLE IF EXISTS messages_fts_short;
             DROP TABLE IF EXISTS messages_fts_short_content;
             CREATE VIRTUAL TABLE messages_fts_short USING fts5(
                grams, content='', contentless_delete=1, detail=none, tokenize=ascii
             );",
        )?;
        create_delete_trigger(&tx)?;
        (if end == i64::MIN { "done" } else { "backfill" }, "lean")
    };
    tx.execute(
        "INSERT INTO background_job_state(job,phase,detail,updated_at)
         VALUES (?1,?2,?3,unixepoch()*1000)
         ON CONFLICT(job) DO UPDATE SET phase=excluded.phase,detail=excluded.detail,
         updated_at=excluded.updated_at",
        rusqlite::params![
            JOB,
            phase,
            serde_json::json!({"cursor": i64::MIN, "end": end, "layout": layout}).to_string()
        ],
    )?;
    tx.execute_batch("PRAGMA user_version=32;")?;
    tx.commit()?;
    Ok(())
}

fn create_delete_trigger(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "CREATE TRIGGER messages_short_ad AFTER DELETE ON messages BEGIN
            DELETE FROM messages_fts_short WHERE rowid=old.id;
         END;",
    )?;
    Ok(())
}

pub(super) fn insert(
    conn: &Connection,
    id: i64,
    session_id: &str,
    seq: u32,
    content: &str,
) -> Result<()> {
    let grams = terms(content);
    if !grams.is_empty() {
        let rebuild: bool = conn.query_row(
            "SELECT phase='rebuild' FROM background_job_state WHERE job=?1",
            [JOB],
            |r| r.get(0),
        )?;
        if rebuild {
            conn.prepare_cached(
                "INSERT INTO messages_fts_short(rowid,grams,session_id,seq) VALUES (?1,?2,?3,?4)",
            )?
            .execute(rusqlite::params![id, grams, session_id, seq])?;
            conn.prepare_cached("INSERT INTO messages_fts_short_next(rowid,grams) VALUES (?1,?2)")?
                .execute(rusqlite::params![id, grams])?;
        } else {
            conn.prepare_cached("INSERT INTO messages_fts_short(rowid,grams) VALUES (?1,?2)")?
                .execute(rusqlite::params![id, grams])?;
        }
    }
    Ok(())
}

pub(super) fn ready(conn: &Connection) -> Result<bool> {
    Ok(conn.query_row(
        "SELECT phase IN ('rebuild','done') FROM background_job_state WHERE job=?1",
        [JOB],
        |r| r.get(0),
    )?)
}

impl Store {
    pub(crate) fn short_index_backfill_pending(&self) -> Result<bool> {
        Ok(self.conn.query_row(
            "SELECT phase!='done' FROM background_job_state WHERE job=?1",
            [JOB],
            |r| r.get(0),
        )?)
    }

    pub(crate) fn backfill_short_index_batch(&self) -> Result<bool> {
        let tx = Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        let (phase, cursor, end): (String, i64, i64) = tx.query_row(
            "SELECT phase,json_extract(detail,'$.cursor'),json_extract(detail,'$.end')
             FROM background_job_state WHERE job=?1",
            [JOB],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        if phase == "done" {
            return Ok(false);
        }
        anyhow::ensure!(
            phase == "backfill" || phase == "rebuild",
            "invalid short index backfill phase"
        );
        let table =
            if phase == "rebuild" { "messages_fts_short_next" } else { "messages_fts_short" };
        let rows: Vec<(i64, String)> = {
            let mut stmt = tx.prepare(
                "SELECT id,content FROM messages
                 WHERE id>?1 AND id<=?2 ORDER BY id LIMIT 128",
            )?;
            stmt.query_map([cursor, end], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<Result<_, _>>()?
        };
        if let Some((last, _)) = rows.last() {
            let mut delete = tx.prepare(&format!("DELETE FROM {table} WHERE rowid=?1"))?;
            let mut insert =
                tx.prepare(&format!("INSERT INTO {table}(rowid,grams) VALUES (?1,?2)"))?;
            for (id, content) in &rows {
                delete.execute([id])?;
                let grams = terms(content);
                if !grams.is_empty() {
                    insert.execute(rusqlite::params![id, grams])?;
                }
            }
            tx.execute(
                "UPDATE background_job_state SET detail=json_set(detail,'$.cursor',?2),
                 updated_at=unixepoch()*1000 WHERE job=?1",
                rusqlite::params![JOB, last],
            )?;
        } else {
            if phase == "rebuild" {
                tx.execute_batch(
                    "DROP TRIGGER IF EXISTS messages_short_ad;
                     DROP TABLE messages_fts_short;
                     DROP TABLE IF EXISTS messages_fts_short_content;
                     ALTER TABLE messages_fts_short_next RENAME TO messages_fts_short;",
                )?;
                create_delete_trigger(&tx)?;
            }
            tx.execute(
                "UPDATE background_job_state SET phase='done',detail=json_set(detail,'$.layout','lean'),
                 updated_at=unixepoch()*1000 WHERE job=?1",
                [JOB],
            )?;
        }
        tx.commit()?;
        Ok(!rows.is_empty())
    }
}
