use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Result, ensure};
use rusqlite::{Connection, OptionalExtension};
use walkdir::WalkDir;

use super::{Input, Inventory};
use crate::adapters::scan_cache::{Stamp, stamp};
use crate::adapters::{self, paths};
use crate::sync::scan_cache;

fn is_wal_path(path: &Path) -> bool {
    path.file_name().and_then(|s| s.to_str()).is_some_and(|n| n.ends_with("-wal"))
}

pub(super) fn inventory_stamp(path: &Path) -> std::io::Result<Option<Stamp>> {
    let meta = stamp(path)?;
    if is_wal_path(path) && meta.as_ref().is_some_and(Stamp::is_empty) {
        return Ok(None);
    }
    Ok(meta)
}
fn normalize_inventory_path(path: &Path) -> Option<PathBuf> {
    let candidate = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir().ok()?.join(path)
    };
    let mut missing = Vec::new();
    let mut current = candidate.as_path();
    while !current.exists() {
        missing.push(current.file_name()?.to_os_string());
        current = current.parent()?;
    }
    let mut resolved = fs::canonicalize(current).ok()?;
    for component in missing.into_iter().rev() {
        resolved.push(component);
    }
    (resolved.is_absolute() && !resolved.is_symlink()).then_some(resolved)
}

pub(super) fn inputs(source: &str) -> Option<Vec<Input>> {
    use Input::*;
    let home = crate::dirs::home_dir()?;
    let mut inputs = Vec::new();
    let mut sqlite = |path: PathBuf| {
        let path = fs::canonicalize(&path).unwrap_or(path);
        for suffix in ["", "-wal", "-journal"] {
            let mut file = path.as_os_str().to_owned();
            file.push(suffix);
            inputs.push(File(file.into()));
        }
    };
    match source {
        "devin" => sqlite(adapters::devin::sessions_db_path()?),
        "opencode" => adapters::opencode::opencode_db_candidates().into_iter().for_each(sqlite),
        "warp" => adapters::warp::default_db_paths().into_iter().for_each(sqlite),
        "codex" => {
            let base = adapters::codex::resolve_codex_dir().ok()??;
            let base = fs::canonicalize(base).ok()?;
            sqlite(base.join("state_5.sqlite"));
            inputs.extend([
                File(base.join("session_index.jsonl")),
                Tree(
                    fs::canonicalize(base.join("sessions"))
                        .unwrap_or_else(|_| base.join("sessions")),
                    usize::MAX,
                ),
                Tree(
                    fs::canonicalize(base.join("archived_sessions"))
                        .unwrap_or_else(|_| base.join("archived_sessions")),
                    usize::MAX,
                ),
            ]);
        }
        "cursor" => {
            let base = crate::dirs::config_dir()?.join("Cursor/User");
            sqlite(base.join("globalStorage/state.vscdb"));
            inputs.extend([
                Tree(base.join("workspaceStorage"), 2),
                Tree(home.join(".cursor/projects"), usize::MAX),
            ]);
            let mut seen_chats = HashSet::new();
            for dir in adapters::cursor::chats_dir_candidates().ok()? {
                let normalized = normalize_inventory_path(&dir)?;
                if seen_chats.insert(normalized.clone()) {
                    inputs.push(Tree(normalized, 3));
                }
            }
        }
        "pi" => {
            let (roots, missing) = adapters::pi::resolve_pi_session_dirs_for_sync().ok()?;
            inputs.extend(roots.into_iter().chain(missing).map(|dir| Tree(dir, usize::MAX)));
        }
        "rx-agent" => {
            let base = std::env::var_os("RX_HOME")
                .filter(|p| !p.is_empty())
                .map_or_else(|| home.join(".rx"), PathBuf::from);
            inputs.push(Tree(base.join("sessions"), usize::MAX));
        }
        "claude-code" => {
            let mut dirs = vec![home.join(".claude")];
            if let Some(dir) = paths::env_path_dir("CLAUDE_CONFIG_DIR") {
                dirs = vec![dir];
            } else if let Some(dir) = std::env::var_os("XDG_CONFIG_HOME").filter(|p| !p.is_empty())
            {
                dirs.push(PathBuf::from(dir).join("claude-code"));
            }
            for root in dirs {
                for dir in ["projects", "transcripts", "sessions"] {
                    inputs.push(Tree(root.join(dir), usize::MAX));
                }
            }
        }
        "grok" => {
            let base = paths::env_path_dir("GROK_HOME").unwrap_or_else(|| home.join(".grok"));
            inputs.extend([Tree(base.join("sessions"), 3), File(base.join("logs/unified.jsonl"))]);
        }
        "antigravity" | "antigravity-cli" => {
            let dirs: &[&str] = if source == "antigravity" {
                &["antigravity"]
            } else {
                &["antigravity-cli", "antigravity-acp"]
            };
            for dir in dirs {
                let base = home.join(".gemini").join(dir);
                sqlite(base.join("conversation_summaries.db"));
            }
            for dir in dirs {
                let base = home.join(".gemini").join(dir);
                inputs.extend([
                    Brain(base.join("brain")),
                    Tree(base.join("conversations"), 1),
                    File(base.join("history.jsonl")),
                    File(base.join("cache/last_conversations.json")),
                ]);
            }
        }
        _ => return None,
    }
    Some(inputs)
}

fn relevant(source: &str, path: &Path) -> bool {
    let name = path.file_name().and_then(|s| s.to_str()).unwrap_or_default();
    let extension = path.extension().and_then(|s| s.to_str());
    match source {
        "cursor" if name.ends_with("-shm") => false,
        "cursor" => {
            extension == Some("jsonl")
                || name == "meta.json"
                || name.starts_with("state.vscdb")
                || name.starts_with("store.db")
        }
        "grok" => matches!(name, "chat_history.jsonl" | "summary.json" | "updates.jsonl"),
        "rx-agent" | "pi" => extension == Some("jsonl"),
        "claude-code" => matches!(extension, Some("json" | "jsonl")),
        "codex" => !adapters::codex::scan_source_ids(path).is_empty(),
        _ => !name.ends_with("-shm"),
    }
}

fn collect_files(source: &str, roots: &[Input]) -> Result<Vec<(PathBuf, Option<Stamp>)>> {
    let mut files = Vec::new();
    for root in roots {
        let path = match root {
            Input::Tree(path, _) | Input::Brain(path) | Input::File(path) => path,
        };
        ensure!(path.is_absolute() && !path.is_symlink());
        let before = inventory_stamp(path)?;
        let present = before.is_some();
        files.push((path.to_owned(), before));
        if !present {
            continue;
        }
        match root {
            Input::File(_) => (),
            Input::Tree(_, depth) => {
                for entry in WalkDir::new(path).min_depth(1).max_depth(*depth) {
                    let entry = entry?;
                    if entry.path_is_symlink() {
                        ensure!(
                            !relevant(source, entry.path())
                                && matches!(source, "codex" | "pi" | "rx-agent")
                        );
                    }
                    if entry.file_type().is_dir() || relevant(source, entry.path()) {
                        let meta = inventory_stamp(entry.path())?;
                        ensure!(meta.is_some() || is_wal_path(entry.path()));
                        files.push((entry.into_path(), meta));
                    }
                }
            }
            Input::Brain(_) => {
                for entry in fs::read_dir(path)? {
                    let dir = entry?.path();
                    ensure!(!dir.is_symlink());
                    if dir
                        .file_name()
                        .and_then(|s| s.to_str())
                        .is_some_and(|id| uuid::Uuid::try_parse(id).is_ok())
                    {
                        for name in ["transcript.jsonl", "transcript_full.jsonl"] {
                            let file = dir.join(".system_generated/logs").join(name);
                            let meta = inventory_stamp(&file)?;
                            files.push((file, meta));
                        }
                    }
                }
            }
        }
    }
    Ok(files)
}

fn partition_inventory(
    files: &[(PathBuf, Option<Stamp>)],
) -> (HashSet<&Path>, std::collections::HashMap<&Path, &Option<Stamp>>) {
    let mut dirs = HashSet::new();
    let mut entries = std::collections::HashMap::new();
    for (path, meta) in files {
        if meta.as_ref().is_some_and(Stamp::is_dir) {
            dirs.insert(path.as_path());
        } else if meta.is_some() || !is_wal_path(path) {
            entries.insert(path.as_path(), meta);
        }
    }
    (dirs, entries)
}

impl Inventory {
    pub(super) fn collect(&mut self, source: &str) -> Result<()> {
        self.files = collect_files(source, &self.roots)?;
        Ok(())
    }

    pub(super) fn stabilize(&mut self, source: &str) -> Result<bool> {
        let changed: HashSet<PathBuf> = self.changes()?.into_iter().map(Path::to_owned).collect();
        if changed.is_empty() {
            return Ok(true);
        }
        let dirs_only = self.files.iter().all(|(path, expected)| {
            !changed.contains(path) || expected.as_ref().is_some_and(Stamp::is_dir)
        });
        if !dirs_only {
            return Ok(false);
        }
        let Ok(fresh) = collect_files(source, &self.roots) else {
            return Ok(false);
        };
        let (old_dirs, old_files) = partition_inventory(&self.files);
        let (new_dirs, new_files) = partition_inventory(&fresh);
        if old_dirs == new_dirs && old_files == new_files {
            self.files = fresh;
            return Ok(true);
        }
        Ok(false)
    }

    pub(super) fn codex_delta(
        &mut self,
        changed: &mut HashSet<PathBuf>,
        conn: &Connection,
    ) -> Option<adapters::scan_cache::ScanPlan> {
        use adapters::scan_cache::{ScanPlan, ScanRoot};
        let mut plan = ScanPlan::default();
        let mut added = Vec::new();
        let mut refreshed = Vec::new();
        let mut titles_changed = false;
        let known = std::cell::LazyCell::new(|| {
            self.files.iter().map(|(path, _)| path.as_path()).collect::<HashSet<_>>()
        });
        for (index, (path, previous)) in self.files.iter().enumerate() {
            if !changed.contains(path) {
                continue;
            }
            if self.roots.iter().any(|root| matches!(root, Input::File(file) if file == path)) {
                if path.is_symlink() {
                    return None;
                }
                titles_changed = true;
                refreshed.push((index, inventory_stamp(path).ok()?));
                continue;
            }
            let meta = fs::symlink_metadata(path).ok()?;
            if meta.is_file() && !previous.as_ref()?.is_dir() {
                plan.changed_sources.insert(adapters::codex::scan_source_ids(path).pop()?);
                continue;
            }
            if !meta.is_dir() || !previous.as_ref()?.is_dir() {
                return None;
            }
            refreshed.push((index, Some(Stamp::from(&meta))));
            let entries = WalkDir::new(path)
                .min_depth(1)
                .into_iter()
                .filter_entry(|entry| !known.contains(entry.path()));
            for entry in entries {
                let entry = entry.ok()?;
                if entry.path_is_symlink() {
                    return None;
                }
                if !entry.file_type().is_dir() {
                    let Some(id) = adapters::codex::scan_source_ids(entry.path()).pop() else {
                        continue;
                    };
                    plan.changed_sources.insert(id);
                }
                let meta = entry.metadata().ok()?;
                added.push((entry.into_path(), Some(Stamp::from(&meta))));
            }
        }
        drop(known);
        if titles_changed {
            let root = adapters::codex::resolve_codex_dir().ok()??;
            let names = adapters::codex::rollout_titles(
                &root,
                adapters::codex::RolloutDialect::Codex,
                None,
            );
            let tx = conn.unchecked_transaction().ok()?;
            let mut stmt = tx.prepare(
                "SELECT s.custom_title FROM native_bindings n JOIN sessions s ON s.id=n.session_id
                 WHERE n.source='codex' AND n.source_id=?1"
            ).ok()?;
            for (id, title) in &names {
                let current: Option<Option<String>> =
                    stmt.query_row([id], |row| row.get(0)).optional().ok()?;
                if current.is_some_and(|old| old.as_ref() != Some(title)) {
                    plan.changed_sources.insert(id.clone());
                }
            }
            plan.codex_titles = Some(names);
        }
        let mut existing = HashSet::new();
        let mut found = HashSet::new();
        for input in &self.roots {
            let Input::Tree(dir, _) = input else { continue };
            let mut files = Vec::new();
            for (index, (path, _)) in self.files.iter().chain(&added).enumerate() {
                if !path.starts_with(dir) {
                    continue;
                }
                let Some(id) = adapters::codex::scan_source_ids(path).pop() else {
                    continue;
                };
                if !plan.changed_sources.contains(&id) {
                    continue;
                }
                let metadata = fs::symlink_metadata(path).ok()?;
                let file = scan_cache::file_record(path, &metadata).ok()??;
                if index < self.files.len() {
                    existing.insert(id.clone());
                    refreshed.push((index, Some(Stamp::from(&metadata))));
                }
                found.insert(id);
                files.push(file);
            }
            plan.roots.push(ScanRoot { path: dir.clone(), files, ..Default::default() });
        }
        if found != plan.changed_sources {
            return None;
        }
        for (index, current) in refreshed {
            let (path, stamp) = &mut self.files[index];
            changed.insert(path.clone());
            *stamp = current;
        }
        let scanned = u32::try_from(found.len()).ok()?;
        let new_count = scanned.checked_sub(u32::try_from(existing.len()).ok()?)?;
        let mut bound = conn.prepare(
            "SELECT EXISTS(SELECT 1 FROM native_bindings WHERE source='codex' AND source_id=?1)
                 OR EXISTS(SELECT 1 FROM ignored_native_sessions WHERE source='codex' AND source_id=?1)",
        ).ok()?;
        let mut previously_skipped = 0;
        for id in &existing {
            previously_skipped += bound.query_row([id], |row| row.get::<_, u32>(0)).ok()?;
        }
        self.candidates = self.candidates.checked_add(new_count)?;
        self.skipped = self.skipped.checked_add(scanned.checked_sub(previously_skipped)?)?;
        changed.extend(added.iter().map(|(path, _)| path.clone()));
        self.files.extend(added);
        Some(plan)
    }

    pub(super) fn target_rollouts(&self, id: &str) -> Option<adapters::scan_cache::ScanPlan> {
        use adapters::scan_cache::{ScanPlan, ScanRoot};
        if self.roots != inputs("codex")?
            || self.executable != stamp(&std::env::current_exe().ok()?).ok()??
        {
            return None;
        }
        let mut root = ScanRoot::default();
        for (path, previous) in &self.files {
            if previous.is_none()
                && self.roots.iter().any(|root| matches!(root,Input::File(file) if file==path))
            {
                continue;
            }
            if previous.as_ref().is_none_or(Stamp::is_dir) {
                if inventory_stamp(path).ok()?.as_ref() != previous.as_ref() {
                    return None;
                }
            } else if path.file_name()?.to_str()?.contains(id)
                && adapters::codex::scan_source_ids(path).iter().any(|part| part == id)
            {
                let metadata = fs::symlink_metadata(path).ok()?;
                root.files.push(scan_cache::file_record(path, &metadata).ok()??);
            }
        }
        (!root.files.is_empty()).then(|| ScanPlan { roots: vec![root], ..Default::default() })
    }

    pub(super) fn changes(&self) -> Result<Vec<&Path>> {
        let mut changes = Vec::new();
        std::thread::scope(|scope| -> Result<()> {
            let mut workers = Vec::new();
            for chunk in self.files.chunks(1024.max(self.files.len().div_ceil(4))) {
                workers.push(std::thread::Builder::new().spawn_scoped(
                    scope,
                    move || -> Result<_> {
                        let mut changed = Vec::new();
                        for (path, expected) in chunk {
                            if &inventory_stamp(path)? != expected {
                                changed.push(path.as_path());
                            }
                        }
                        Ok(changed)
                    },
                )?);
            }
            for worker in workers {
                changes.extend(
                    worker.join().map_err(|_| anyhow::anyhow!("metadata worker panicked"))??,
                );
            }
            Ok(())
        })?;
        Ok(changes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_inventory_path_resolves_ancestors_for_missing_children() {
        let root = tempfile::tempdir().unwrap();
        let canonical = fs::canonicalize(root.path()).unwrap();
        let missing = root.path().join("missing").join("chats");
        assert_eq!(
            normalize_inventory_path(&missing),
            Some(canonical.join("missing").join("chats"))
        );
        let cwd = fs::canonicalize(std::env::current_dir().unwrap()).unwrap();
        let relative = Path::new("nonexistent-cursor-dir").join("chats");
        assert_eq!(
            normalize_inventory_path(&relative),
            Some(cwd.join("nonexistent-cursor-dir").join("chats"))
        );
    }
}
