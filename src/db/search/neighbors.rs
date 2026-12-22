use std::collections::HashMap;

use rusqlite::{Connection, params};

use super::MessageHit;

const NEIGHBOR_EXCERPT_CHARS: usize = 160;
pub(crate) const MAX_AROUND_NEIGHBORS: u32 = 2;
type NeighborAnchorKey = (String, u32);
type NeighborPair = (Vec<NeighborExcerpt>, Vec<NeighborExcerpt>);

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct NeighborExcerpt {
    pub(crate) seq: u32,
    pub(crate) role: String,
    pub(crate) excerpt: String,
}

pub(crate) fn attach_neighbors(
    conn: &Connection,
    hits: &mut [MessageHit],
    around: u32,
) -> anyhow::Result<()> {
    if around == 0 || hits.is_empty() {
        return Ok(());
    }
    anyhow::ensure!(
        around <= MAX_AROUND_NEIGHBORS,
        "around must be between 0 and {MAX_AROUND_NEIGHBORS}"
    );
    let count = i64::from(around);
    let mut cache: HashMap<NeighborAnchorKey, NeighborPair> = HashMap::new();
    let mut before_stmt = conn.prepare_cached(
        "SELECT seq, role, content
         FROM messages
         WHERE session_id = ?1 AND seq < ?2
         ORDER BY seq DESC
         LIMIT ?3",
    )?;
    let mut after_stmt = conn.prepare_cached(
        "SELECT seq, role, content
         FROM messages
         WHERE session_id = ?1 AND seq > ?2
         ORDER BY seq ASC
         LIMIT ?3",
    )?;
    for hit in hits {
        let key = (hit.session_id.clone(), hit.seq);
        if !cache.contains_key(&key) {
            let mut before = before_stmt
                .query_map(params![&hit.session_id, hit.seq, count], |row| {
                    let content: String = row.get(2)?;
                    Ok(NeighborExcerpt {
                        seq: row.get(0)?,
                        role: row.get(1)?,
                        excerpt: truncate_neighbor(&content),
                    })
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            before.reverse();
            let after = after_stmt
                .query_map(params![&hit.session_id, hit.seq, count], |row| {
                    let content: String = row.get(2)?;
                    Ok(NeighborExcerpt {
                        seq: row.get(0)?,
                        role: row.get(1)?,
                        excerpt: truncate_neighbor(&content),
                    })
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            cache.insert(key.clone(), (before, after));
        }
        if let Some((before, after)) = cache.get(&key) {
            hit.context_before.clone_from(before);
            hit.context_after.clone_from(after);
        }
    }
    Ok(())
}

pub(crate) fn load_neighbors(
    conn: &Connection,
    session_id: &str,
    seq: u32,
    around: u32,
) -> anyhow::Result<NeighborPair> {
    if around == 0 {
        return Ok((Vec::new(), Vec::new()));
    }
    anyhow::ensure!(
        around <= MAX_AROUND_NEIGHBORS,
        "around must be between 0 and {MAX_AROUND_NEIGHBORS}"
    );
    let count = i64::from(around);
    let mut before_stmt = conn.prepare_cached(
        "SELECT seq, role, content
         FROM messages
         WHERE session_id = ?1 AND seq < ?2
         ORDER BY seq DESC
         LIMIT ?3",
    )?;
    let mut after_stmt = conn.prepare_cached(
        "SELECT seq, role, content
         FROM messages
         WHERE session_id = ?1 AND seq > ?2
         ORDER BY seq ASC
         LIMIT ?3",
    )?;
    let mut before = before_stmt
        .query_map(params![session_id, seq, count], |row| {
            let content: String = row.get(2)?;
            Ok(NeighborExcerpt {
                seq: row.get(0)?,
                role: row.get(1)?,
                excerpt: truncate_neighbor(&content),
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    before.reverse();
    let after = after_stmt
        .query_map(params![session_id, seq, count], |row| {
            let content: String = row.get(2)?;
            Ok(NeighborExcerpt {
                seq: row.get(0)?,
                role: row.get(1)?,
                excerpt: truncate_neighbor(&content),
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok((before, after))
}

fn truncate_neighbor(content: &str) -> String {
    let mut chars = content.chars();
    let mut excerpt: String = chars.by_ref().take(NEIGHBOR_EXCERPT_CHARS).collect();
    if chars.next().is_some() {
        excerpt.push('…');
    }
    excerpt
}
