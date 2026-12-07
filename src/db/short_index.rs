use std::collections::HashSet;

use anyhow::Result;
use rusqlite::{Connection, Transaction, TransactionBehavior};

use super::store::Store;

const JOB: &str = "short_index";

#[cfg(test)]
pub(crate) fn remove_for_legacy_fixture(conn: &Connection) {
    conn.execute_batch(
        "DROP TRIGGER IF EXISTS messages_short_ad;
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
    tokens
        .iter()
        .map(|token| {
            let mut chars = token.chars();
            gram(chars.next().unwrap(), chars.next())
        })
        .collect::<Vec<_>>()
        .join(" OR ")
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

pub(super) fn insert(
    conn: &Connection,
    id: i64,
    session_id: &str,
    seq: u32,
    content: &str,
) -> Result<()> {
    let grams = terms(content);
    if !grams.is_empty() {
        conn.prepare_cached(
            "INSERT INTO messages_fts_short(rowid,grams,session_id,seq) VALUES (?1,?2,?3,?4)",
        )?
        .execute(rusqlite::params![id, grams, session_id, seq])?;
    }
    Ok(())
}

pub(super) fn ready(conn: &Connection) -> Result<bool> {
    Ok(conn.query_row(
        "SELECT phase='done' FROM background_job_state WHERE job=?1",
        [JOB],
        |r| r.get(0),
    )?)
}

impl Store {
    pub(crate) fn short_index_backfill_pending(&self) -> Result<bool> {
        Ok(!ready(&self.conn)?)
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
        anyhow::ensure!(phase == "backfill", "invalid short index backfill phase");
        let rows: Vec<(i64, String, u32, String)> = {
            let mut stmt = tx.prepare(
                "SELECT id,session_id,seq,content FROM messages
                 WHERE id>?1 AND id<=?2 ORDER BY id LIMIT 128",
            )?;
            stmt.query_map([cursor, end], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
                .collect::<Result<_, _>>()?
        };
        if let Some((last, _, _, _)) = rows.last() {
            for (id, session_id, seq, content) in &rows {
                tx.execute("DELETE FROM messages_fts_short WHERE rowid=?1", [id])?;
                insert(&tx, *id, session_id, *seq, content)?;
            }
            tx.execute(
                "UPDATE background_job_state SET detail=json_set(detail,'$.cursor',?2),
                 updated_at=unixepoch()*1000 WHERE job=?1",
                rusqlite::params![JOB, last],
            )?;
        } else {
            tx.execute(
                "UPDATE background_job_state SET phase='done',updated_at=unixepoch()*1000 WHERE job=?1",
                [JOB],
            )?;
        }
        tx.commit()?;
        Ok(!rows.is_empty())
    }
}
