use crate::types::RawUsageEvent;
use anyhow::Result;
use std::collections::{HashMap, HashSet};

pub(super) fn retain_usage_events<'a>(
    tx: &rusqlite::Transaction<'_>,
    session_id: &str,
    source: &str,
    source_id: &str,
    events: &'a [RawUsageEvent],
) -> Result<HashSet<&'a str>> {
    let incoming: HashMap<_, _> =
        events.iter().map(|event| (event.event_key.as_str(), event)).collect();
    if incoming.len() != events.len() {
        tx.execute("DELETE FROM usage_events WHERE session_id = ?1", [session_id])?;
        return Ok(HashSet::new());
    }
    let mut retained = HashSet::new();
    let mut removed = Vec::new();
    let mut stmt = tx.prepare(
        "SELECT id, event_key, event_seq, message_seq, timestamp, model, provider, effort,
                input_tokens, output_tokens, cache_read_tokens, cache_write_tokens, reasoning_tokens,
                token_source, parser_version, source_path, raw_usage_json, source, source_id
         FROM usage_events WHERE session_id = ?1"
    )?;
    let mut rows = stmt.query([session_id])?;
    while let Some(row) = rows.next()? {
        if let Some(event) = incoming.get(row.get_ref(1)?.as_str()?)
            && row.get::<_, i64>(2)? == i64::from(event.event_seq)
            && row.get::<_, Option<i64>>(3)? == event.message_seq.map(i64::from)
            && row.get::<_, i64>(4)? == event.timestamp
            && row.get_ref(5)?.as_str()? == event.model
            && row.get_ref(6)?.as_str()? == event.provider
            && row.get_ref(7)?.as_str_or_null()? == event.effort.as_deref()
            && row.get::<_, i64>(8)? == event.input_tokens
            && row.get::<_, i64>(9)? == event.output_tokens
            && row.get::<_, i64>(10)? == event.cache_read_tokens
            && row.get::<_, i64>(11)? == event.cache_write_tokens
            && row.get::<_, i64>(12)? == event.reasoning_tokens
            && row.get_ref(13)?.as_str()? == event.token_source.as_str()
            && row.get::<_, i64>(14)? == i64::from(event.parser_version)
            && row.get_ref(15)?.as_str_or_null()? == event.source_path.as_deref()
            && row.get_ref(16)?.as_str_or_null()? == event.raw_usage_json.as_deref()
            && row.get_ref(17)?.as_str()? == source
            && row.get_ref(18)?.as_str()? == source_id
        {
            retained.insert(event.event_key.as_str());
        } else {
            removed.push(row.get::<_, i64>(0)?);
        }
    }
    let mut delete = tx.prepare("DELETE FROM usage_events WHERE id = ?1")?;
    for id in removed {
        delete.execute([id])?;
    }
    Ok(retained)
}
