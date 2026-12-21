use anyhow::Result;
use rusqlite::{Connection, OptionalExtension, params};
use std::path::Path;

use super::{Inventory, data_version};
use crate::adapters;
use crate::adapters::scan_cache::{Stamp, TargetFiles};
use crate::sync::SyncJob;
struct KnownTarget {
    version: i64,
    session_id: String,
    path: crate::db::store::SessionPath,
}

pub(in crate::sync) struct Target {
    known: Option<KnownTarget>,
    files: std::rc::Rc<TargetFiles>,
    failures: u64,
}

impl Target {
    pub(in crate::sync) fn load(
        job: &SyncJob,
        context: &mut adapters::AdapterSyncContext,
        version: Option<i64>,
    ) -> Result<Option<Self>> {
        let conn = &job.store.conn;
        let mut known = None;
        let source = context.source();
        let Some(id) = context.target_source_id() else { return Ok(None) };
        if !matches!(source, "codex" | "claude-code" | "pi" | "rx-agent") {
            return Ok(None);
        }
        let saved: Option<Option<Vec<u8>>> = conn
            .query_row(
                "SELECT files FROM sync_targets WHERE source=?1 AND source_id=?2",
                [source, id],
                |row| row.get(0),
            )
            .optional()?;
        let mut files = TargetFiles::default();
        let mut invalid = false;
        if let Some(saved) = &saved {
            if let Some(previous) = saved.as_deref().and_then(|s| serde_json::from_slice(s).ok()) {
                files.previous = previous;
            } else {
                invalid = true;
            }
        }
        if (source == "codex" || saved.is_none())
            && let Some(path) = context.session_path(id).and_then(|s| s.source_file_path.as_deref())
        {
            let blob: Option<(Vec<u8>, bool)> = conn
                .query_row(
                    "SELECT inventory,clean FROM sync_snapshots WHERE source=?1",
                    [source],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            if let Some((blob, clean)) = blob
                && let Ok(inv) = serde_json::from_slice::<Inventory>(&blob)
            {
                if source == "codex" {
                    files.rollouts = inv.target_rollouts(id);
                    if clean
                        && !invalid
                        && inv.host == job.host
                        && files.rollouts.is_some()
                        && !context.imported_source_ids().contains(id)
                        && let Some(version) = version
                        && let Some(meta) = context.session_meta().get(id)
                        && meta.message_count > 0
                        && let Some(path) = context.session_path(id)
                    {
                        known = Some(KnownTarget {
                            version,
                            session_id: meta.id.clone(),
                            path: path.clone(),
                        });
                    }
                }
                if saved.is_none() {
                    let primary = Path::new(path);
                    let sidecar = primary.with_extension("meta.json");
                    for (p, meta) in inv.files {
                        if p == primary
                            || (source == "codex"
                                && p.file_name()
                                    .and_then(|n| n.to_str())
                                    .is_some_and(|n| n.contains(id))
                                && adapters::codex::scan_source_ids(&p).iter().any(|k| k == id))
                            || (source == "claude-code"
                                && p == sidecar
                                && primary.components().any(|c| c.as_os_str() == "subagents"))
                        {
                            files.previous.insert(p, meta);
                        }
                    }
                }
            }
        }
        if invalid {
            context.changed_ids.insert(id.to_owned());
        }
        let files = std::rc::Rc::new(files);
        context.target_files = Some(files.clone());
        Ok(Some(Self { known, files, failures: adapters::scan_cache::incomplete_reads() }))
    }

    pub(in crate::sync) fn save(
        &self,
        conn: &Connection,
        source: &str,
        id: &str,
        indexed: bool,
    ) -> Result<()> {
        let current = self.files.current.borrow();
        if current.is_empty() || self.failures != adapters::scan_cache::incomplete_reads() {
            return Ok(());
        }
        let invalid = conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM sync_targets WHERE source=?1 AND source_id=?2 AND files IS NULL)",
                [source, id],
                |r| r.get::<_, bool>(0),
            )?;
        if invalid || *current != self.files.previous {
            let tx = rusqlite::Transaction::new_unchecked(
                conn,
                rusqlite::TransactionBehavior::Immediate,
            )?;
            if let Some(old) = &self.known
                && data_version(&tx)? != old.version
            {
                return Ok(());
            }
            tx.execute(
                "INSERT INTO sync_targets (source,source_id,files)
                SELECT source,source_id,?3 FROM native_bindings WHERE source=?1 AND source_id=?2
                ON CONFLICT(source,source_id) DO UPDATE SET files=excluded.files",
                params![source, id, serde_json::to_vec(&*current)?],
            )?;
            if indexed
                && let Some(old) = &self.known
                && let Some(plan) = &self.files.rollouts
                && plan.dirty_sources.lock().is_ok_and(|dirty| dirty.is_empty())
            {
                let mut files = Vec::new();
                for (path, expected) in current.iter() {
                    let Ok(meta) = std::fs::symlink_metadata(path) else { return Ok(()) };
                    if Some(Stamp::from(&meta)) != *expected {
                        return Ok(());
                    }
                    let Ok(Some(file)) = crate::sync::scan_cache::file_record(path, &meta) else {
                        return Ok(());
                    };
                    files.push(file);
                }
                let p = &old.path;
                let restored = tx.execute(
                    "UPDATE sync_snapshots SET clean=1 WHERE source=?1 AND clean=0 AND EXISTS(
                     SELECT 1 FROM native_bindings n JOIN sessions s ON s.id=n.session_id
                     WHERE n.source=?1 AND n.source_id=?2 AND s.id=?3 AND NOT s.is_import
                     AND s.directory IS ?4 AND s.repo_remote IS ?5 AND s.repo_slug IS ?6
                     AND s.repo_name IS ?7 AND s.source_file_path IS ?8)",
                    params![
                        source,
                        id,
                        old.session_id,
                        p.directory,
                        p.repo_remote,
                        p.repo_slug,
                        p.repo_name,
                        p.source_file_path
                    ],
                )?;
                if restored > 0 {
                    for file in files {
                        tx.execute(
                            "UPDATE scan_files SET mtime_ns=?3,size=?4,ino=?5
                             WHERE root_id IN (SELECT id FROM scan_roots WHERE source=?1)
                             AND rel_or_abs_path=?2",
                            params![
                                source,
                                file.path.to_string_lossy(),
                                file.mtime_ns,
                                file.size,
                                file.ino
                            ],
                        )?;
                    }
                }
            }
            tx.commit()?;
        }
        Ok(())
    }
}
