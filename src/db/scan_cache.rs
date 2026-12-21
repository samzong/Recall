use super::Store;
use crate::adapters::scan_cache::{ScanFile, ScanPlan, ScanRoot};
use anyhow::Result;
use rusqlite::{OptionalExtension, params};
use std::path::{Path, PathBuf};

pub(crate) const SCAN_CACHE_VERSION: i64 = 1;

impl Store {
    pub(crate) fn scan_root(&self, source: &str, path: &Path) -> Result<Option<ScanRoot>> {
        let row: Option<(i64,ScanRoot)> = self.conn.query_row("SELECT id,device_uuid,root_ino,parser_signature,fsevents_since_id,last_full_scan_ms FROM scan_roots WHERE source=?1 AND root_path=?2 AND cache_version=?3",params![source,path.to_string_lossy(),SCAN_CACHE_VERSION],|r| Ok((r.get(0)?,ScanRoot {path:path.to_path_buf(),device_uuid:r.get(1)?,ino:r.get(2)?,parser_signature:r.get(3)?,since_id:r.get(4)?,last_full_scan_ms:r.get(5)?,files:Vec::new()}))).optional()?;
        let Some((id, mut root)) = row else { return Ok(None) };
        let mut mappings = std::collections::HashMap::<String, Vec<String>>::new();
        let mut stmt = self
            .conn
            .prepare("SELECT rel_or_abs_path,source_id FROM scan_file_sessions WHERE root_id=?1")?;
        for row in stmt.query_map([id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))? {
            let (path, source_id) = row?;
            mappings.entry(path).or_default().push(source_id);
        }
        let mut stmt = self.conn.prepare(
            "SELECT rel_or_abs_path,parent_dir,mtime_ns,size,ino FROM scan_files WHERE root_id=?1",
        )?;
        root.files = stmt
            .query_map([id], |r| {
                let path: String = r.get(0)?;
                Ok(ScanFile {
                    source_ids: mappings.remove(&path).unwrap_or_default(),
                    path: PathBuf::from(path),
                    parent: PathBuf::from(r.get::<_, String>(1)?),
                    mtime_ns: r.get(2)?,
                    size: r.get(3)?,
                    ino: r.get(4)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(Some(root))
    }

    pub(crate) fn update_scan_files(&self, source: &str, plan: &ScanPlan) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        if !plan.dirty_sources.lock().is_ok_and(|s| s.is_empty()) {
            tx.execute("UPDATE sync_snapshots SET clean=0 WHERE source=?1", [source])?;
        }
        for root in &plan.persisted_roots() {
            let Some(id) = tx
                .query_row(
                    "SELECT id FROM scan_roots WHERE source=?1 AND root_path=?2",
                    params![source, root.path.to_string_lossy()],
                    |row| row.get::<_, i64>(0),
                )
                .optional()?
            else {
                continue;
            };
            let mut upsert = tx.prepare(
                "INSERT INTO scan_files VALUES (?1,?2,?3,?4,?5,?6)
                 ON CONFLICT(root_id,rel_or_abs_path) DO UPDATE SET
                    mtime_ns=excluded.mtime_ns, size=excluded.size, ino=excluded.ino",
            )?;
            let mut bind =
                tx.prepare("INSERT OR IGNORE INTO scan_file_sessions VALUES (?1,?2,?3)")?;
            for file in &root.files {
                let path = file.path.to_string_lossy();
                upsert.execute(params![
                    id,
                    path,
                    file.parent.to_string_lossy(),
                    file.mtime_ns,
                    file.size,
                    file.ino
                ])?;
                for source_id in &file.source_ids {
                    bind.execute(params![id, path, source_id])?;
                }
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn save_scan_plan(&self, source: &str, plan: &ScanPlan) -> Result<()> {
        anyhow::ensure!(plan.issues.is_empty(), "incomplete scan cache inventory");
        let roots = plan.persisted_roots();
        let previous: Vec<ScanRoot> = roots
            .iter()
            .map(|root| self.scan_root(source, &root.path))
            .collect::<Result<Vec<_>>>()?
            .into_iter()
            .flatten()
            .collect();
        let tx = self.conn.unchecked_transaction()?;
        let stale: Vec<(i64, String)> = {
            let mut stmt = tx.prepare("SELECT id,root_path FROM scan_roots WHERE source=?1")?;
            stmt.query_map([source], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<_>>()?
        };
        for (id, path) in stale {
            if !roots.iter().any(|root| root.path.to_str() == Some(path.as_str())) {
                tx.execute("DELETE FROM scan_roots WHERE id=?1", [id])?;
            }
        }
        for root in &roots {
            let old = previous.iter().find(|old| old.path == root.path);
            if old.is_none() {
                tx.execute(
                    "DELETE FROM scan_roots WHERE source=?1 AND root_path=?2",
                    params![source, root.path.to_string_lossy()],
                )?;
            }
            let id:i64=tx.query_row("INSERT INTO scan_roots(source,root_path,device_uuid,root_ino,cache_version,parser_signature,fsevents_since_id,last_full_scan_ms) VALUES (?1,?2,?3,?4,?5,?6,?7,?8) ON CONFLICT(source,root_path) DO UPDATE SET device_uuid=excluded.device_uuid,root_ino=excluded.root_ino,cache_version=excluded.cache_version,parser_signature=excluded.parser_signature,fsevents_since_id=excluded.fsevents_since_id,last_full_scan_ms=excluded.last_full_scan_ms RETURNING id",params![source,root.path.to_string_lossy(),root.device_uuid,root.ino,SCAN_CACHE_VERSION,root.parser_signature,root.since_id,root.last_full_scan_ms],|r|r.get(0))?;
            let files: std::collections::HashMap<_, _> =
                root.files.iter().map(|file| (&file.path, file)).collect();
            let old_files: std::collections::HashMap<_, _> = old
                .map_or_default(|root| root.files.iter().map(|file| (&file.path, file)).collect());
            for path in old_files.keys().filter(|path| !files.contains_key(*path)) {
                tx.execute(
                    "DELETE FROM scan_file_sessions WHERE root_id=?1 AND rel_or_abs_path=?2",
                    params![id, path.to_string_lossy()],
                )?;
                tx.execute(
                    "DELETE FROM scan_files WHERE root_id=?1 AND rel_or_abs_path=?2",
                    params![id, path.to_string_lossy()],
                )?;
            }
            for file in &root.files {
                let old = old_files.get(&file.path);
                if old.is_none_or(|old| {
                    old.mtime_ns != file.mtime_ns
                        || old.size != file.size
                        || old.ino != file.ino
                        || old.parent != file.parent
                }) {
                    tx.execute("INSERT INTO scan_files VALUES (?1,?2,?3,?4,?5,?6) ON CONFLICT(root_id,rel_or_abs_path) DO UPDATE SET parent_dir=excluded.parent_dir,mtime_ns=excluded.mtime_ns,size=excluded.size,ino=excluded.ino",params![id,file.path.to_string_lossy(),file.parent.to_string_lossy(),file.mtime_ns,file.size,file.ino])?;
                }
                if old.is_none_or(|old| {
                    old.source_ids.iter().collect::<std::collections::BTreeSet<_>>()
                        != file.source_ids.iter().collect()
                }) {
                    tx.execute(
                        "DELETE FROM scan_file_sessions WHERE root_id=?1 AND rel_or_abs_path=?2",
                        params![id, file.path.to_string_lossy()],
                    )?;
                    for source_id in &file.source_ids {
                        tx.execute(
                            "INSERT INTO scan_file_sessions VALUES (?1,?2,?3)",
                            params![id, file.path.to_string_lossy(), source_id],
                        )?;
                    }
                }
            }
        }
        tx.commit()?;
        Ok(())
    }
}
