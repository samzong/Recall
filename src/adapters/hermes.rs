use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use rusqlite::Connection;
use tracing::{debug, warn};

use crate::adapters::file_scan;
use crate::adapters::{
    AdapterSyncContext, InventoryIssue, ReconcilePlan, ResumeCommand, ScanSettings, SourceAdapter,
    SyncScanOutput, SyncScanResult,
};

mod events;
mod parse;
mod schema;
mod usage;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_behavior;

pub(crate) const SOURCE_ID: &str = "hermes-agent";
const LABEL: &str = "HM";
const DB_FILENAME: &str = "state.db";
const PROFILES_DIR: &str = "profiles";
const DELETED_DIR: &str = ".deleted";
pub(crate) const USAGE_PARSER_VERSION: u32 = 1;
event_version!(1, pub(crate));
pub(crate) const METADATA_PARSER_VERSION: u32 = 1;

pub(crate) struct HermesAdapter;

impl SourceAdapter for HermesAdapter {
    fn id(&self) -> &str {
        SOURCE_ID
    }

    fn label(&self) -> &str {
        LABEL
    }

    fn usage_parser_version(&self) -> Option<u32> {
        Some(USAGE_PARSER_VERSION)
    }

    fn resume_command(&self, source_id: &str) -> Option<ResumeCommand> {
        if source_id.is_empty() || source_id.starts_with(['-', '@']) {
            return None;
        }
        Some(ResumeCommand::new("hermes", &["--resume", source_id]))
    }

    fn resume_command_for_session(
        &self,
        source_id: &str,
        source_file_path: Option<&str>,
    ) -> Option<ResumeCommand> {
        if source_id.is_empty() || source_id.starts_with(['-', '@']) {
            return None;
        }
        if let Some(profile) =
            source_file_path.and_then(|path| profile_name_from_db_path(Path::new(path)))
        {
            return Some(ResumeCommand::new("hermes", &["-p", &profile, "--resume", source_id]));
        }
        self.resume_command(source_id)
    }

    fn start_command(&self, prompt: String) -> Option<ResumeCommand> {
        let args = if prompt.starts_with('-') {
            vec!["chat".to_string(), format!("--query={prompt}")]
        } else {
            vec!["chat".to_string(), "-q".to_string(), prompt]
        };
        Some(ResumeCommand { program: "hermes".to_string(), args })
    }

    fn scan(
        &self,
        context: &AdapterSyncContext,
        ScanSettings { since_ts, include_events, force }: ScanSettings,
    ) -> anyhow::Result<SyncScanOutput> {
        let db_paths = hermes_db_paths();
        if db_paths.is_empty() {
            return Ok(SyncScanOutput::default());
        }
        Ok(scan_db_paths(
            &db_paths,
            context,
            ScanSettings { since_ts, include_events, force: force || context.is_force() },
        ))
    }
}

pub(crate) fn hermes_db_paths() -> Vec<PathBuf> {
    let env_home = crate::adapters::paths::env_path_dir("HERMES_HOME");
    let suffix = std::env::var("HERMES_DATA_DIR_SUFFIX").unwrap_or_default();
    let local_appdata = std::env::var("LOCALAPPDATA")
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .map(PathBuf::from);
    discover_db_paths(
        env_home.as_deref(),
        crate::dirs::home_dir().as_deref(),
        local_appdata.as_deref(),
        &suffix,
    )
}

fn discover_db_paths(
    env_home: Option<&Path>,
    home_dir: Option<&Path>,
    local_appdata: Option<&Path>,
    suffix: &str,
) -> Vec<PathBuf> {
    let raw = if let Some(explicit) = env_home {
        if is_named_profile_dir(explicit) {
            let db = explicit.join(DB_FILENAME);
            if db.is_file() { vec![db] } else { Vec::new() }
        } else {
            discover_root_dbs(explicit)
        }
    } else if let Some(root) = default_hermes_root(home_dir, local_appdata, suffix) {
        discover_root_dbs(&root)
    } else {
        Vec::new()
    };
    dedupe_paths(raw)
}

fn default_hermes_root(
    home_dir: Option<&Path>,
    local_appdata: Option<&Path>,
    suffix: &str,
) -> Option<PathBuf> {
    if cfg!(windows) {
        let base = local_appdata
            .map(Path::to_path_buf)
            .or_else(|| home_dir.map(|home| home.join("AppData").join("Local")))?;
        Some(base.join(format!("hermes{suffix}")))
    } else {
        Some(home_dir?.join(format!(".hermes{suffix}")))
    }
}

fn discover_root_dbs(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let default_db = root.join(DB_FILENAME);
    if default_db.is_file() {
        out.push(default_db);
    }
    let profiles_dir = root.join(PROFILES_DIR);
    let deleted_dir = profiles_dir.join(DELETED_DIR);
    let Ok(entries) = fs::read_dir(&profiles_dir) else {
        return out;
    };
    let mut profile_dbs = Vec::new();
    for entry in entries.filter_map(Result::ok) {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if name == "default"
            || name.starts_with('.')
            || !is_valid_profile_name(name)
            || deleted_dir.join(name).exists()
        {
            continue;
        }
        let profile_path = entry.path();
        if !profile_path.is_dir() {
            continue;
        }
        let db = profile_path.join(DB_FILENAME);
        if db.is_file() {
            profile_dbs.push((name.to_string(), db));
        }
    }
    profile_dbs.sort_by(|left, right| left.0.cmp(&right.0));
    out.extend(profile_dbs.into_iter().map(|(_, path)| path));
    out
}

fn dedupe_paths(paths: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for path in paths {
        let key = fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
        if seen.insert(key) {
            out.push(path);
        }
    }
    out
}

fn is_named_profile_dir(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|value| value.to_str()) else {
        return false;
    };
    let Some(parent_name) =
        path.parent().and_then(Path::file_name).and_then(|value| value.to_str())
    else {
        return false;
    };
    parent_name == PROFILES_DIR && name != "default" && is_valid_profile_name(name)
}

fn profile_name_from_db_path(db_path: &Path) -> Option<String> {
    if db_path.file_name().and_then(|value| value.to_str()) != Some(DB_FILENAME) {
        return None;
    }
    let profile_dir = db_path.parent()?;
    if !is_named_profile_dir(profile_dir) {
        return None;
    }
    profile_dir.file_name()?.to_str().map(str::to_string)
}

fn is_valid_profile_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    if bytes.is_empty() || bytes.len() > 64 {
        return false;
    }
    let first = bytes[0];
    if !(first.is_ascii_lowercase() || first.is_ascii_digit()) {
        return false;
    }
    bytes[1..].iter().all(|byte| {
        byte.is_ascii_lowercase() || byte.is_ascii_digit() || *byte == b'_' || *byte == b'-'
    })
}

fn effective_db_mtime_ms(db_path: &Path) -> Option<i64> {
    let mut wal = db_path.as_os_str().to_os_string();
    wal.push("-wal");
    let wal_path = PathBuf::from(wal);
    [Some(db_path), wal_path.is_file().then_some(wal_path.as_path())]
        .into_iter()
        .flatten()
        .filter_map(file_scan::stat_mtime_ms)
        .max()
}

fn scan_db_paths(
    db_paths: &[PathBuf],
    context: &AdapterSyncContext,
    settings: ScanSettings,
) -> SyncScanOutput {
    let mut total_scan = SyncScanResult::default();
    let mut live_ids = HashSet::new();
    let mut inventoried_dbs = Vec::new();
    let mut issues = Vec::new();
    let mut seen_ids = HashSet::new();

    let mut skipped_by_cutoff = false;
    for db_path in db_paths {
        if !db_path.is_file() {
            debug!("Hermes DB not found at {}, skipping", db_path.display());
            continue;
        }
        let db_mtime = effective_db_mtime_ms(db_path);
        if !settings.force
            && context.target_source_id().is_none()
            && let (Some(cutoff), Some(mtime)) = (settings.since_ts, db_mtime)
            && mtime < cutoff
        {
            skipped_by_cutoff = true;
            continue;
        }
        match scan_single_db(db_path, context, settings, &mut seen_ids) {
            Ok(Some((scan, db_live_ids))) => {
                total_scan.absorb(scan);
                live_ids.extend(db_live_ids);
                inventoried_dbs.push(canonical_key(db_path));
            }
            Ok(None) => {
                super::scan_cache::incomplete_read();
                issues.push(InventoryIssue {
                    path: db_path.clone(),
                    category: io::ErrorKind::InvalidData,
                });
            }
            Err(error) => {
                super::scan_cache::incomplete_read();
                warn!("failed to scan Hermes database {}: {error:#}", db_path.display());
                issues
                    .push(InventoryIssue { path: db_path.clone(), category: io::ErrorKind::Other });
            }
        }
    }

    let reconcile = if !issues.is_empty() {
        Some(ReconcilePlan::PartialInventory(issues))
    } else if inventoried_dbs.is_empty() || skipped_by_cutoff {
        None
    } else {
        let imported = context.imported_source_ids();
        let inventoried: HashSet<PathBuf> = inventoried_dbs.into_iter().collect();
        let mut stale = HashSet::new();
        for indexed in context.session_paths() {
            if !live_ids.contains(&indexed.source_id)
                && !imported.contains(&indexed.source_id)
                && indexed
                    .source_file_path
                    .as_deref()
                    .is_some_and(|path| inventoried.contains(&canonical_key(Path::new(path))))
            {
                stale.insert(indexed.source_id.clone());
            }
        }
        Some(ReconcilePlan::ExactTombstones(stale))
    };

    SyncScanOutput { scan: total_scan, reconcile }
}

fn canonical_key(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

fn scan_single_db(
    db_path: &Path,
    context: &AdapterSyncContext,
    settings: ScanSettings,
    seen_ids: &mut HashSet<String>,
) -> anyhow::Result<Option<(SyncScanResult, HashSet<String>)>> {
    let conn = crate::adapters::open_readonly_sqlite(db_path)?;
    let snapshot = conn.unchecked_transaction()?;
    if !crate::adapters::sqlite_has_table(&snapshot, "sessions")?
        || !crate::adapters::sqlite_has_table(&snapshot, "messages")?
    {
        return Ok(None);
    }
    let schema = schema::inspect_schema(&snapshot)?;
    let live_ids = parse::load_live_session_ids(&snapshot, &schema)?;
    let effective_settings = ScanSettings {
        since_ts: if settings.force { None } else { settings.since_ts },
        ..settings
    };
    let scan = scan_snapshot(&snapshot, db_path, &schema, context, effective_settings, seen_ids)?;
    snapshot.commit()?;
    Ok(Some((scan, live_ids)))
}

fn scan_snapshot(
    conn: &Connection,
    db_path: &Path,
    schema: &schema::HermesSchema,
    context: &AdapterSyncContext,
    settings: ScanSettings,
    seen_ids: &mut HashSet<String>,
) -> anyhow::Result<SyncScanResult> {
    let (mut rows, filtered_sessions) =
        parse::load_session_rows(conn, schema, settings.since_ts, context.target_source_id())?;
    let mut stats = crate::adapters::SyncScanStats {
        candidates: u32::try_from(rows.len()).unwrap_or(u32::MAX),
        filtered_sessions,
        ..Default::default()
    };

    rows.retain(|row| {
        if seen_ids.insert(row.id.clone()) {
            true
        } else {
            stats.filtered_sessions = stats.filtered_sessions.saturating_add(1);
            false
        }
    });

    if rows.is_empty() {
        return Ok(SyncScanResult { stats, ..Default::default() });
    }

    let row_ids: Vec<String> = rows.iter().map(|row| row.id.clone()).collect();
    let counts = parse::load_visible_message_counts(conn, schema, &row_ids)?;
    let existing = context.session_meta();
    let usage_state = context.usage_state();
    let event_state = context.event_state();
    let metadata_state = context.metadata_state();

    let mut candidates = Vec::new();
    for row in rows {
        let updated_at = row.effective_updated_at();
        if !settings.force
            && let Some(old) = existing.get(&row.id)
        {
            let message_count = counts.get(&row.id).copied().unwrap_or(0);
            if updated_at == old.updated_at
                && message_count == old.message_count
                && crate::adapters::sync_state::session_state_is_current(
                    USAGE_PARSER_VERSION,
                    EVENT_PARSER_VERSION,
                    usage_state.get(&row.id).copied(),
                    event_state.get(&row.id).copied(),
                    updated_at,
                    settings.include_events,
                )
                && crate::adapters::sync_state::parser_state_is_current(
                    METADATA_PARSER_VERSION,
                    metadata_state.get(&row.id).copied(),
                    updated_at,
                )
            {
                stats.skipped_sessions = stats.skipped_sessions.saturating_add(1);
                continue;
            }
        }
        candidates.push(row);
    }

    let sessions =
        parse::build_raw_sessions(conn, db_path, schema, candidates, settings.include_events)?;
    stats.parsed = u32::try_from(sessions.len()).unwrap_or(u32::MAX);
    Ok(SyncScanResult { sessions, stats, observations: Vec::new() })
}
