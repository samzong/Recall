use std::collections::{HashMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};

use rusqlite::Connection;

use super::{
    EVENT_PARSER_VERSION, MAX_SQL_VARS_PER_BATCH, ScanOptions, USAGE_PARSER_VERSION,
    load_message_counts, load_session_rows, scan_session_messages, v2,
};
use crate::adapters::file_scan::reconcile::unavailable_scan_output;
use crate::adapters::{
    AdapterSyncContext, InventoryIssue, ReconcilePlan, SyncScanOutput, SyncScanResult,
    SyncScanStats,
};

pub(crate) fn scan_for_sync_conn(
    conn: &Connection,
    context: &AdapterSyncContext,
    since_ts: Option<i64>,
    include_events: bool,
) -> anyhow::Result<SyncScanResult> {
    scan_for_sync_conn_with_options(conn, context, since_ts, include_events, ScanOptions::default())
}

pub(crate) fn scan_for_sync_conn_with_options(
    conn: &Connection,
    context: &AdapterSyncContext,
    since_ts: Option<i64>,
    include_events: bool,
    options: ScanOptions,
) -> anyhow::Result<SyncScanResult> {
    scan_for_sync_conn_inner(conn, context, since_ts, include_events, context.is_force(), options)
}

pub(crate) fn scan_for_sync_output_with_options(
    conn: Option<Connection>,
    context: &AdapterSyncContext,
    since_ts: Option<i64>,
    include_events: bool,
    force: bool,
    options: ScanOptions,
) -> anyhow::Result<SyncScanOutput> {
    let Some(conn) = conn else {
        return Ok(unavailable_scan_output(context));
    };
    let db_path_str = conn.path().filter(|path| !path.is_empty()).map(str::to_string);
    let db_path = db_path_str.as_deref().map_or_default(PathBuf::from);
    let snapshot = conn.unchecked_transaction()?;
    let native_v2 =
        options.native_topology && crate::adapters::sqlite_has_table(&snapshot, "session_v2")?;
    let legacy = crate::adapters::sqlite_has_table(&snapshot, "session")?;
    if !legacy && !native_v2 {
        return Ok(unavailable_scan_output(context));
    }
    let (live, issues) = load_all_session_ids(&snapshot, &db_path, legacy, native_v2)?;
    let force_reparse = force || context.is_force();
    let effective_since = if force_reparse { None } else { since_ts };
    let scan = scan_for_sync_conn_inner(
        &snapshot,
        context,
        effective_since,
        include_events,
        force_reparse,
        options,
    )?;
    snapshot.commit()?;
    let reconcile = if issues.is_empty() {
        let imported = context.imported_source_ids();
        let mut stale = HashSet::new();
        if let Some(db_path_str) = db_path_str.as_deref() {
            let canonical_db = std::fs::canonicalize(db_path_str).ok();
            for indexed in context.session_paths() {
                if !live.contains(&indexed.source_id)
                    && !imported.contains(&indexed.source_id)
                    && indexed.source_file_path.as_deref().is_some_and(|path| {
                        path == db_path_str
                            || canonical_db.as_deref().is_some_and(|canonical| {
                                std::fs::canonicalize(path).ok().as_deref() == Some(canonical)
                            })
                    })
                {
                    stale.insert(indexed.source_id.clone());
                }
            }
        }
        ReconcilePlan::ExactTombstones(stale)
    } else {
        ReconcilePlan::PartialInventory(issues)
    };
    Ok(SyncScanOutput { scan, reconcile: Some(reconcile) })
}

fn load_all_session_ids(
    conn: &Connection,
    db_path: &Path,
    legacy: bool,
    native_v2: bool,
) -> anyhow::Result<(HashSet<String>, Vec<InventoryIssue>)> {
    let mut ids = HashSet::new();
    let mut issues = Vec::new();
    for (present, sql) in
        [(legacy, "SELECT id FROM session"), (native_v2, "SELECT id FROM session_v2")]
    {
        if !present {
            continue;
        }
        let mut stmt = conn.prepare(sql)?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
        for row in rows {
            match row {
                Ok(id) => {
                    ids.insert(id);
                }
                Err(_) => issues.push(InventoryIssue {
                    path: db_path.to_path_buf(),
                    category: io::ErrorKind::InvalidData,
                }),
            }
        }
    }
    Ok((ids, issues))
}

fn scan_for_sync_conn_inner(
    conn: &Connection,
    context: &AdapterSyncContext,
    since_ts: Option<i64>,
    include_events: bool,
    force: bool,
    options: ScanOptions,
) -> anyhow::Result<SyncScanResult> {
    let (sessions, filtered_sessions) =
        load_session_rows(conn, since_ts, context.target_source_id(), options)?;
    let existing = context.session_meta();
    let usage_state = context.usage_state();
    let event_state = context.event_state();
    let metadata_state = context.metadata_state();
    let legacy_ids: Vec<String> = sessions
        .iter()
        .filter(|s| !s.v2 || s.legacy_tail.is_some())
        .map(|s| s.id.clone())
        .collect();
    let mut current_counts = load_message_counts(conn, &legacy_ids, options)?;
    let v2_ids = sessions.iter().filter(|s| s.v2).map(|s| s.id.clone()).collect::<Vec<_>>();
    let v2_tails: HashMap<String, i64> = sessions
        .iter()
        .filter(|s| s.v2)
        .filter_map(|s| s.legacy_tail.map(|tail| (s.id.clone(), tail)))
        .collect();
    for chunk in v2_ids.chunks(MAX_SQL_VARS_PER_BATCH) {
        for (sid, count) in v2::message_counts(conn, chunk, &v2_tails)? {
            *current_counts.entry(sid).or_insert(0) += count;
        }
    }

    let mut stats = SyncScanStats {
        candidates: u32::try_from(sessions.len())?,
        filtered_sessions,
        ..Default::default()
    };
    let mut candidates = Vec::new();

    for session in sessions {
        if !force && let Some(old) = existing.get(&session.id) {
            let current_message_count = current_counts.get(&session.id).copied().unwrap_or(0);
            if session.time_updated == old.updated_at
                && current_message_count == old.message_count
                && crate::adapters::sync_state::session_state_is_current(
                    USAGE_PARSER_VERSION,
                    EVENT_PARSER_VERSION,
                    usage_state.get(&session.id).copied(),
                    event_state.get(&session.id).copied(),
                    session.time_updated,
                    include_events,
                )
                && crate::adapters::sync_state::parser_state_is_current(
                    options.metadata_parser_version(session.v2),
                    metadata_state.get(&session.id).copied(),
                    session.time_updated,
                )
            {
                stats.skipped_sessions += 1;
                continue;
            }
        }
        candidates.push(session);
    }

    let sessions = scan_session_messages(conn, candidates, include_events, options)?;
    stats.parsed = u32::try_from(sessions.len())?;
    Ok(SyncScanResult { sessions, stats, observations: Vec::new() })
}
