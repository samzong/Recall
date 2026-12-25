mod inventory;
mod target;
#[cfg(test)]
mod tests;
use inventory::{inputs, inventory_stamp};
pub(super) use target::Target;

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Result, ensure};
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};

use super::SyncJob;
use crate::adapters;
use crate::project_scope::ProjectScope;

use adapters::scan_cache::{Stamp, stamp};

#[derive(Serialize, Deserialize, PartialEq, Eq)]
enum Input {
    File(PathBuf),
    Tree(PathBuf, usize),
    Brain(PathBuf),
}

#[derive(Serialize, Deserialize)]
struct Inventory {
    executable: Stamp,
    roots: Vec<Input>,
    host: Option<crate::host::Host>,
    files: Vec<(PathBuf, Option<Stamp>)>,
    missing_repos: Vec<String>,
    candidates: u32,
    skipped: u32,
    filtered: u32,
}

pub(super) struct Snapshot {
    inventory: Inventory,
    version: i64,
    failures: u64,
    pub(super) hit: Option<(u32, u32, u32)>,
    changed: HashSet<PathBuf>,
    pub(super) delta: Option<std::sync::Arc<adapters::scan_cache::ScanPlan>>,
}

pub(super) fn data_version(conn: &Connection) -> rusqlite::Result<i64> {
    conn.query_row("PRAGMA data_version", [], |row| row.get(0))
}

pub(super) struct Checked {
    pub(super) elapsed: std::time::Duration,
    version: i64,
    previous: Inventory,
    changed: HashSet<PathBuf>,
    needs_backfill: bool,
    #[cfg(target_os = "macos")]
    event_id: u64,
}

impl Checked {
    fn check(
        blob: &[u8],
        version: i64,
        mut targets: BTreeMap<PathBuf, Option<Stamp>>,
    ) -> Result<Self> {
        let started = std::time::Instant::now();
        let mut previous: Inventory = serde_json::from_slice(blob)?;
        if !targets.is_empty() {
            for (path, last) in &mut previous.files {
                if let Some(current) = targets.remove(path) {
                    *last = current;
                }
            }
        }
        ensure!(!previous.files.is_empty());
        #[cfg(target_os = "macos")]
        let event_id = super::scan_cache::current_event_id();
        let (changed, needs_backfill) = std::thread::scope(|scope| -> Result<_> {
            let files = std::thread::Builder::new().spawn_scoped(scope, || previous.changes())?;
            let candidates: Vec<_> = previous
                .missing_repos
                .iter()
                .map(|d| d.trim())
                .filter(|dir| crate::repo_identity::may_have_repo(dir))
                .collect();
            let mut workers = Vec::new();
            for chunk in candidates.chunks(candidates.len().div_ceil(4).max(1)) {
                let chunk = chunk.to_vec();
                workers.push(std::thread::Builder::new().spawn_scoped(scope, move || {
                    chunk.iter().any(|dir| match crate::repo_identity::origin_identity(dir) {
                        Ok(None) => false,
                        Ok(Some(_)) => !matches!(crate::repo_identity::git_toplevel(dir), Ok(None)),
                        Err(_) => true,
                    })
                })?);
            }
            let mut backfill = false;
            for worker in workers {
                backfill |= worker.join().unwrap_or(true);
            }
            Ok((
                files
                    .join()
                    .map_err(|_| anyhow::anyhow!("inventory worker panicked"))??
                    .into_iter()
                    .map(Path::to_owned)
                    .collect(),
                backfill,
            ))
        })?;
        Ok(Self {
            elapsed: started.elapsed(),
            version,
            previous,
            changed,
            needs_backfill,
            #[cfg(target_os = "macos")]
            event_id,
        })
    }
}

impl SyncJob {
    fn can_cache(&self) -> bool {
        self.options.target_session.is_none()
            && !self.options.usage_only
            && self.since_ts.is_none()
            && self.path_excluder.is_none()
            && matches!(self.options.scope, ProjectScope::Global)
    }

    pub(super) fn check_inventories(
        &mut self,
        available: &[Box<dyn adapters::SourceAdapter>],
    ) -> Result<()> {
        if self.options.force || !self.can_cache() {
            return Ok(());
        }
        let conn = &self.store.conn;
        let version = data_version(conn)?;
        let selected: HashSet<_> =
            available.iter().filter(|a| self.is_selected(a.as_ref())).map(|a| a.id()).collect();
        let mut statement = conn.prepare("SELECT source,inventory FROM sync_snapshots")?;
        std::thread::scope(|scope| -> Result<()> {
            let mut workers = Vec::new();
            let mut rows = statement.query([])?;
            while let Some(row) = rows.next()? {
                let source: String = row.get(0)?;
                if !selected.contains(source.as_str()) {
                    continue;
                }
                let blob: Vec<u8> = row.get(1)?;
                let mut targets = BTreeMap::new();
                if source == "codex" {
                    let mut query = conn.prepare(
                        "SELECT files FROM sync_targets WHERE source='codex' AND files IS NOT NULL",
                    )?;
                    for files in query.query_map([], |r| r.get::<_, Vec<u8>>(0))? {
                        if let Ok(files) =
                            serde_json::from_slice::<BTreeMap<PathBuf, Option<Stamp>>>(&files?)
                        {
                            targets.extend(files);
                        }
                    }
                }
                workers.push((
                    source,
                    std::thread::Builder::new()
                        .spawn_scoped(scope, move || Checked::check(&blob, version, targets))?,
                ));
            }
            for (source, worker) in workers {
                if let Ok(Ok(check)) = worker.join() {
                    self.checked.insert(source, check);
                }
            }
            Ok(())
        })?;
        Ok(())
    }

    pub(super) fn snapshot(&mut self, source: &str) -> Option<Snapshot> {
        if !self.can_cache() {
            return None;
        }
        let roots = inputs(source)?;
        self.check_snapshot(source, roots)
            .map_err(|err| tracing::debug!(source, "scan snapshot unavailable: {err}"))
            .ok()
    }

    fn check_snapshot(&mut self, source: &str, roots: Vec<Input>) -> Result<Snapshot> {
        let conn = &self.store.conn;
        let version = data_version(conn)?;
        let executable = stamp(&std::env::current_exe()?)?
            .ok_or_else(|| anyhow::anyhow!("executable not found"))?;
        let mut changed = HashSet::new();
        let failures = adapters::scan_cache::incomplete_reads();
        let mut prior = None;
        if let Some(check) = self.checked.remove(source) {
            ensure!(check.version == version);
            let mut previous = check.previous;
            if previous.roots == roots {
                changed = check.changed;
                let clean: bool = conn.query_row(
                    "SELECT clean FROM sync_snapshots WHERE source=?1",
                    [source],
                    |r| r.get(0),
                )?;
                if (changed.is_empty() || source == "codex")
                    && clean
                    && previous.host == self.host
                    && previous.executable == executable
                    && !check.needs_backfill
                    && version == data_version(conn)?
                {
                    if changed.is_empty() {
                        return Ok(Snapshot {
                            hit: Some((previous.candidates, previous.skipped, previous.filtered)),
                            inventory: previous,
                            version,
                            failures,
                            changed,
                            delta: None,
                        });
                    }
                    if let Some(delta) = previous.codex_delta(&mut changed, conn) {
                        #[cfg(target_os = "macos")]
                        let delta = {
                            let mut plan = delta;
                            for root in &mut plan.roots {
                                root.since_id = check.event_id;
                            }
                            plan
                        };
                        return Ok(Snapshot {
                            inventory: previous,
                            version,
                            failures,
                            hit: None,
                            changed,
                            delta: Some(std::sync::Arc::new(delta)),
                        });
                    }
                }
                if clean
                    && source != "codex"
                    && !changed.is_empty()
                    && previous.executable == executable
                    && previous.host == self.host
                    && changed.iter().all(|p| fs::symlink_metadata(p).is_ok_and(|m| m.is_file()))
                {
                    for (path, expected) in &mut previous.files {
                        if changed.contains(path) {
                            *expected = inventory_stamp(path)?;
                        }
                    }
                    return Ok(Snapshot {
                        inventory: previous,
                        version,
                        failures,
                        hit: None,
                        changed,
                        delta: None,
                    });
                }
                prior = Some(previous);
            }
        }
        let mut inventory = Inventory {
            executable,
            roots,
            host: self.host.clone(),
            files: Vec::new(),
            missing_repos: Vec::new(),
            candidates: 0,
            skipped: 0,
            filtered: 0,
        };
        inventory.collect(source)?;
        if let Some(previous) = prior {
            let prior: std::collections::HashMap<_, _> = previous.files.into_iter().collect();
            changed.extend(
                inventory
                    .files
                    .iter()
                    .filter(|(p, s)| prior.get(p).and_then(Option::as_ref) != s.as_ref())
                    .map(|(p, _)| p.clone()),
            );
        }
        let mut targets =
            conn.prepare("SELECT files FROM sync_targets WHERE source=?1 AND files IS NOT NULL")?;
        for row in targets.query_map([source], |r| r.get::<_, Vec<u8>>(0))? {
            let Ok(files) =
                serde_json::from_slice::<std::collections::BTreeMap<PathBuf, Option<Stamp>>>(&row?)
            else {
                continue;
            };
            for (path, last) in files {
                if stamp(&path)? == last {
                    changed.remove(&path);
                } else {
                    changed.insert(path);
                }
            }
        }
        ensure!(inventory.files.iter().any(|(_, s)| s.is_some()));
        Ok(Snapshot { inventory, version, failures, hit: None, changed, delta: None })
    }
}

impl Snapshot {
    pub(super) fn skipped_delta(&self, plan: &adapters::scan_cache::ScanPlan) -> (u32, u32) {
        let scanned = u32::try_from(plan.changed_sources.len()).unwrap_or(u32::MAX);
        (
            self.inventory.candidates.saturating_sub(scanned),
            self.inventory.skipped.saturating_sub(scanned),
        )
    }

    pub(super) fn apply_changes(&self, source: &str, context: &mut adapters::AdapterSyncContext) {
        for path in &self.changed {
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else { continue };
            let parent = path.parent().and_then(|p| p.file_name()).and_then(|s| s.to_str());
            match source {
                "codex" => context.changed_ids.extend(adapters::codex::scan_source_ids(path)),
                "cursor" if name.starts_with("store.db") || name == "meta.json" => {
                    context.changed_ids.extend(parent.map(String::from));
                }
                "cursor" if name.starts_with("state.vscdb") => context.refresh_global = true,
                "grok"
                    if matches!(name, "updates.jsonl" | "summary.json" | "chat_history.jsonl") =>
                {
                    context.changed_ids.extend(parent.map(String::from));
                }
                "antigravity" | "antigravity-cli" => {
                    if matches!(name, "transcript_full.jsonl" | "transcript.jsonl") {
                        if let Some(id) = path
                            .ancestors()
                            .nth(3)
                            .and_then(Path::file_name)
                            .and_then(|n| n.to_str())
                        {
                            context.changed_ids.insert(id.to_string());
                        }
                    } else if name == "last_conversations.json" {
                        context
                            .changed_ids
                            .extend(adapters::antigravity::last_conversation_ids(path));
                    } else if let Some((id, _)) = name.split_once('.') {
                        context.changed_ids.insert(id.to_string());
                    }
                }
                "claude-code" if name == "sessions-index.json" => {
                    if let Some(dir) = path.parent() {
                        let ids: Vec<_> = context
                            .session_paths()
                            .filter(|s| {
                                s.source_file_path
                                    .as_deref()
                                    .is_some_and(|p| Path::new(p).starts_with(dir))
                            })
                            .map(|s| s.source_id.clone())
                            .collect();
                        context.changed_ids.extend(ids);
                    }
                }
                "claude-code"
                    if parent == Some("sessions")
                        && path.extension().is_some_and(|ext| ext == "json") =>
                {
                    if let Ok(bytes) = fs::read(path)
                        && let Ok(value) = serde_json::from_slice::<serde_json::Value>(&bytes)
                        && let Some(id) = value["sessionId"].as_str()
                    {
                        context.changed_ids.insert(id.to_owned());
                    }
                }
                "claude-code" if name.ends_with(".meta.json") => {
                    context.changed_ids.insert(name.trim_end_matches(".meta.json").to_string());
                }
                _ => (),
            }
        }
        context.changed_paths.clone_from(&self.changed);
    }

    pub(super) fn save(
        mut self,
        conn: &Connection,
        source: &str,
        candidates: u32,
        skipped: u32,
        filtered: u32,
        additions: Option<&super::ExistingState>,
    ) -> Result<()> {
        let stable = if self.delta.is_some() {
            self.inventory
                .files
                .iter()
                .filter(|(path, _)| self.changed.contains(path))
                .all(|(path, expected)| inventory_stamp(path).is_ok_and(|now| now == *expected))
        } else {
            self.inventory.stabilize(source)?
        };
        let incomplete = self.failures != adapters::scan_cache::incomplete_reads();
        if incomplete || !stable {
            if !incomplete && self.delta.is_none() {
                let blob = serde_json::to_vec(&self.inventory)?;
                let tx = rusqlite::Transaction::new_unchecked(
                    conn,
                    rusqlite::TransactionBehavior::Immediate,
                )?;
                if data_version(&tx)? == self.version {
                    tx.execute(
                        "INSERT INTO sync_snapshots (source,clean,inventory) VALUES (?1,0,?2)
                         ON CONFLICT(source) DO UPDATE SET clean=0, inventory=excluded.inventory",
                        params![source, blob],
                    )?;
                } else {
                    tx.execute(
                        "UPDATE sync_snapshots SET clean=0 WHERE source=?1 AND clean=1",
                        [source],
                    )?;
                }
                tx.commit()?;
            } else {
                conn.execute(
                    "UPDATE sync_snapshots SET clean=0 WHERE source=?1 AND clean=1",
                    [source],
                )?;
            }
            return Ok(());
        }
        self.inventory.candidates = candidates;
        self.inventory.skipped = skipped;
        self.inventory.filtered = filtered;
        if let Some(added) = additions {
            let dirs = &mut self.inventory.missing_repos;
            for path in added.paths.values() {
                if let Some(dir) = &path.directory
                    && (path.repo_remote.is_none()
                        || path.repo_slug.is_none()
                        || path.repo_name.is_none())
                    && !dirs.contains(dir)
                {
                    dirs.push(dir.clone());
                }
            }
        } else {
            self.inventory.missing_repos = conn.prepare(
            "SELECT DISTINCT s.directory FROM native_bindings n JOIN sessions s ON s.id=n.session_id
             WHERE n.source=?1 AND s.directory IS NOT NULL AND
             (s.repo_remote IS NULL OR s.repo_slug IS NULL OR s.repo_name IS NULL)")?
             .query_map([source],|r|r.get(0))?.collect::<rusqlite::Result<_>>()?;
        }
        let blob = serde_json::to_vec(&self.inventory)?;
        let tx =
            rusqlite::Transaction::new_unchecked(conn, rusqlite::TransactionBehavior::Immediate)?;
        if data_version(&tx)? == self.version {
            #[cfg(target_os = "macos")]
            if let Some(delta) = &self.delta {
                for root in &delta.roots {
                    tx.execute(
                        "UPDATE scan_roots SET fsevents_since_id=?3
                         WHERE source=?1 AND root_path=?2 AND fsevents_since_id>0 AND fsevents_since_id<?3",
                        params![source, root.path.to_string_lossy(), root.since_id],
                    )?;
                }
            }
            tx.execute("DELETE FROM sync_targets WHERE source=?1", [source])?;
            tx.execute("INSERT INTO sync_snapshots (source,clean,inventory) VALUES (?1,1,?2) ON CONFLICT(source) DO UPDATE SET clean=1, inventory=excluded.inventory",params![source,blob])?;
        }
        tx.commit()?;
        Ok(())
    }
}
