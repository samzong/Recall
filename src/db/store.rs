#[path = "scan_cache.rs"]
mod scan_cache;
#[cfg(test)]
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use anyhow::Result;
use rusqlite::{Connection, OpenFlags};

use crate::types::{ParentLink, Session, ThreadRole};

pub(crate) const SESSION_COLUMNS: &str = "id, source, source_id, title, directory, repo_remote, repo_slug, repo_name, started_at, updated_at, message_count, entrypoint, custom_title, summary, duration_minutes, source_file_path, is_import";

pub(crate) fn session_from_row(
    row: &rusqlite::Row<'_>,
    conn: &Connection,
) -> rusqlite::Result<Session> {
    let mut session = session_base_from_row(row)?;
    session.locations = crate::host::locations(conn, &session.id)?;
    session.alternative_versions = super::remote_store::alternative_versions(conn, &session.id)?;
    Ok(session)
}

pub(crate) fn session_base_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Session> {
    Ok(Session {
        id: row.get(0)?,
        source: row.get(1)?,
        source_id: row.get(2)?,
        title: row.get(3)?,
        directory: row.get(4)?,
        repo_remote: row.get(5)?,
        repo_slug: row.get(6)?,
        repo_name: row.get(7)?,
        started_at: row.get(8)?,
        updated_at: row.get(9)?,
        message_count: row.get(10)?,
        entrypoint: row.get(11)?,
        custom_title: row.get(12)?,
        summary: row.get(13)?,
        duration_minutes: row.get(14)?,
        source_file_path: row.get(15)?,
        is_import: row.get(16)?,
        locations: Vec::new(),
        alternative_versions: 0,
    })
}

pub(crate) fn hydrate_sessions(
    conn: &Connection,
    sessions: &mut [Session],
) -> rusqlite::Result<()> {
    let ids: Vec<&str> = sessions
        .iter()
        .map(|session| session.id.as_str())
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect();
    let locations = crate::host::locations_batch(conn, &ids)?;
    let alternatives = super::remote_store::alternative_versions_batch(conn, &ids)?;
    for session in sessions {
        session.locations = locations.get(&session.id).cloned().unwrap_or_default();
        session.alternative_versions = alternatives.get(&session.id).copied().unwrap_or(0);
    }
    Ok(())
}

#[derive(PartialEq, Eq)]
pub(crate) struct ReadVersion {
    data: i64,
    changes: u64,
}

impl ReadVersion {
    pub(crate) fn read(store: &Store) -> Result<Self> {
        Ok(Self {
            data: store.conn.query_row("PRAGMA data_version", [], |row| row.get(0))?,
            changes: store.conn.total_changes(),
        })
    }

    pub(in crate::db) fn unchanged(&self, store: &Store) -> Result<bool> {
        Ok(*self == Self::read(store)?)
    }
}

pub(crate) struct Store {
    pub(crate) conn: Connection,
    maintenance_cursor: std::cell::Cell<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ProjectDirectory {
    pub(crate) directory: String,
    pub(crate) sessions: u64,
    pub(crate) last_seen: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SessionPath {
    pub(crate) source_id: String,
    pub(crate) directory: Option<String>,
    pub(crate) source_file_path: Option<String>,
    pub(crate) repo_remote: Option<String>,
    pub(crate) repo_slug: Option<String>,
    pub(crate) repo_name: Option<String>,
}

#[derive(Debug, Clone)]
pub(crate) struct IndexedSessionMeta {
    pub(crate) id: String,
    pub(crate) directory: Option<String>,
    pub(crate) custom_title: Option<String>,
    pub(crate) started_at: i64,
    pub(crate) updated_at: Option<i64>,
    pub(crate) message_count: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SessionListSort {
    Newest,
    Oldest,
    Updated,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct ParserStateMeta {
    pub(crate) parser_version: u32,
    pub(crate) source_updated_at: Option<i64>,
}

/// `parser_version: None` leaves topology and the version unset (import path).
pub(crate) struct SessionTopologyWrite<'a> {
    pub(crate) thread_role: Option<ThreadRole>,
    pub(crate) parents: &'a [ParentLink],
    pub(crate) parser_version: Option<u32>,
}

impl SessionTopologyWrite<'_> {
    #[cfg(any(test, feature = "bench"))]
    pub(crate) fn none() -> SessionTopologyWrite<'static> {
        SessionTopologyWrite { thread_role: None, parents: &[], parser_version: None }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct SkillAuditEventRow {
    pub(crate) session_id: String,
    pub(crate) timestamp: Option<i64>,
    pub(crate) name: Option<String>,
    pub(crate) target: Option<String>,
    pub(crate) attrs_json: Option<String>,
}

const COMPACT_MIN_FREE_BYTES: u64 = 1 << 30;

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct CompactionPlan {
    pub(crate) reclaimable_bytes: u64,
    pub(crate) required_disk_bytes: u64,
}

pub(crate) fn compaction_plan_from_pages(
    page_size: u64,
    page_count: u64,
    freelist: u64,
) -> Option<CompactionPlan> {
    let reclaimable_bytes = freelist * page_size;
    if reclaimable_bytes < COMPACT_MIN_FREE_BYTES || freelist * 4 < page_count {
        return None;
    }
    Some(CompactionPlan { reclaimable_bytes, required_disk_bytes: page_count * page_size })
}

impl Store {
    #[cfg(test)]
    pub(super) fn parser_state_map(
        &self,
        sql: &str,
        source: &str,
    ) -> Result<HashMap<String, ParserStateMeta>> {
        let mut stmt = self.conn.prepare(sql)?;
        let rows = stmt.query_map([source], |row| {
            Ok((
                row.get(0)?,
                ParserStateMeta { parser_version: row.get(1)?, source_updated_at: row.get(2)? },
            ))
        })?;
        rows.collect::<rusqlite::Result<_>>().map_err(Into::into)
    }

    fn pragma_u64(&self, name: &str) -> Result<u64> {
        Ok(self.conn.query_row(&format!("PRAGMA {name}"), [], |row| row.get::<_, u64>(0))?)
    }

    pub(crate) fn compaction_plan(&self) -> Result<Option<CompactionPlan>> {
        let active_jobs: bool = self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM background_job_state WHERE phase != 'done' OR job = 'event_payload_compression')",
            [],
            |row| row.get(0),
        )?;
        if active_jobs {
            return Ok(None);
        }
        let page_size = self.pragma_u64("page_size")?;
        let page_count = self.pragma_u64("page_count")?;
        let freelist = self.pragma_u64("freelist_count")?;
        Ok(compaction_plan_from_pages(page_size, page_count, freelist))
    }

    pub(crate) fn vacuum(&self) -> Result<()> {
        self.conn.execute_batch("VACUUM;")?;
        Ok(())
    }

    pub(crate) fn default_db_path() -> Result<PathBuf> {
        let data_dir = crate::dirs::data_dir()
            .ok_or_else(|| anyhow::anyhow!("cannot determine data directory"))?
            .join("recall");
        Ok(data_dir.join("recall.db"))
    }

    pub(crate) fn background_maintenance_pending(&self) -> Result<bool> {
        Ok(self.short_index_backfill_pending()?
            || self.trigram_backfill_pending()?
            || self.usage_index_backfill_pending()?
            || self.skill_usage_backfill_pending()?
            || self.revision_compression_pending()?
            || self.event_payload_compression_pending()?
            || self.sync_projection_pending()?)
    }

    fn run_pending_index_maintenance_step_locked(&self) -> Result<bool> {
        if self.backfill_usage_index_batch()? {
            return Ok(true);
        }
        if self.backfill_skill_usage_batch()? {
            return Ok(true);
        }
        if self.backfill_trigram_batch()? {
            return Ok(true);
        }
        if self.trigram_backfill_pending()? {
            self.finish_trigram_backfill()?;
            return Ok(true);
        }
        self.backfill_revision_compression_batch()
    }

    pub(crate) fn run_pending_maintenance_step_locked(&self) -> Result<bool> {
        let start = self.maintenance_cursor.get() % 4;
        for offset in 0..4 {
            let slot = (start + offset) % 4;
            let progressed = match slot {
                0 => self.backfill_sync_projection_batch()?,
                1 => self.backfill_short_index_batch()?,
                2 => self.run_pending_index_maintenance_step_locked()?,
                _ => self.backfill_event_payload_compression_batch()?,
            };
            if progressed {
                self.maintenance_cursor.set((slot + 1) % 4);
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub(crate) fn run_bounded_maintenance_locked(&self, budget: std::time::Duration) -> Result<()> {
        let started = std::time::Instant::now();
        while self.run_pending_maintenance_step_locked()? {
            if started.elapsed() >= budget {
                break;
            }
        }
        Ok(())
    }

    pub(crate) fn run_bounded_sync_projection(&self, budget: std::time::Duration) -> Result<()> {
        let started = std::time::Instant::now();
        while self.backfill_sync_projection_batch()? {
            if started.elapsed() >= budget {
                break;
            }
        }
        Ok(())
    }

    pub(crate) fn checkpoint_wal_truncate(&self) {
        let _checkpoint = self.conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);");
    }

    pub(crate) fn run_pending_maintenance_locked(&self) -> Result<()> {
        if !self.background_maintenance_pending()? {
            return Ok(());
        }
        let mut did_maintenance = false;
        while self.run_pending_index_maintenance_step_locked()? {
            did_maintenance = true;
        }
        did_maintenance |= self.backfill_short_index_batch()?;
        did_maintenance |= self.backfill_event_payload_compression_batch()?;
        did_maintenance |= self.backfill_sync_projection_batch()?;
        if did_maintenance {
            self.checkpoint_wal_truncate();
        }
        Ok(())
    }

    pub(crate) fn open() -> Result<Self> {
        Self::open_at(&Self::default_db_path()?)
    }

    pub(crate) fn open_for_read() -> Result<Self> {
        Self::open_for_read_at(&Self::default_db_path()?)
    }

    pub(crate) fn open_for_read_at(path: &Path) -> Result<Self> {
        if !path.try_exists()? {
            return Self::open_at(path);
        }
        match Self::open_read_only_at(path) {
            Ok(store) => Ok(store),
            Err(error) if error.to_string().contains("requires_index_upgrade") => {
                Self::open_at(path)
            }
            Err(error) => Err(error),
        }
    }

    pub(crate) fn open_event_preview_at(path: &Path) -> Result<Self> {
        if !path.try_exists()? {
            return Self::open_in_memory();
        }
        let store = Self::open_read_only_at(path)?;
        let version: i64 = store.conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
        if version < crate::db::schema::SCHEMA_VERSION {
            anyhow::bail!(
                "requires_index_upgrade: run recall sync to upgrade the index before previewing event backfill"
            );
        }
        Ok(store)
    }

    pub(crate) fn from_connection(conn: Connection) -> Self {
        Self { conn, maintenance_cursor: std::cell::Cell::new(0) }
    }

    pub(crate) fn open_read_only_at(path: &Path) -> Result<Self> {
        let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        crate::db::schema::ensure_supported_version(&conn)?;
        let version: i64 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
        anyhow::ensure!(
            version >= crate::db::schema::SCHEMA_VERSION,
            "requires_index_upgrade: upgrade this index with current Recall before opening it read-only (run recall info for the default index)"
        );
        conn.execute_batch(
            "PRAGMA query_only=ON;
             PRAGMA foreign_keys=ON;",
        )?;
        crate::db::search::register_search_functions(&conn)?;
        Ok(Self::from_connection(conn))
    }

    pub(crate) fn open_in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory()?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        conn.execute_batch("PRAGMA foreign_keys=ON;")?;
        crate::db::schema::init(&conn)?;
        crate::db::search::register_search_functions(&conn)?;
        Ok(Self::from_connection(conn))
    }

    pub(crate) fn open_at(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(path)?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        crate::db::schema::ensure_supported_version(&conn)?;
        conn.execute_batch(
            "PRAGMA journal_mode=WAL;
             PRAGMA journal_size_limit=67108864;
             PRAGMA foreign_keys=ON;",
        )?;
        backup_before_remote_migration(&conn, path)?;
        crate::db::schema::init(&conn)?;
        crate::db::search::register_search_functions(&conn)?;
        Ok(Self::from_connection(conn))
    }
}

fn backup_before_remote_migration(conn: &Connection, path: &Path) -> Result<Option<PathBuf>> {
    let version: i64 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    if !(1..17).contains(&version) {
        return Ok(None);
    }
    let parent = path.parent().ok_or_else(|| anyhow::anyhow!("database path has no parent"))?;
    let file = tempfile::Builder::new()
        .prefix("recall-before-remote-")
        .suffix(".db")
        .tempfile_in(parent)?;
    conn.backup(rusqlite::MAIN_DB, file.path(), None::<fn(rusqlite::backup::Progress)>)?;
    file.as_file().sync_all()?;
    let (_, backup) = file.keep()?;
    #[cfg(unix)]
    std::fs::File::open(parent)?.sync_all()?;
    eprintln!("Index backup before remote migration: {}", backup.display());
    Ok(Some(backup))
}

#[cfg(test)]
mod exclusion_tests {
    use super::*;
    use crate::types::Session;

    fn sess(id: &str, dir: Option<&str>) -> Session {
        Session {
            source: "claude-code".to_string(),
            source_id: format!("src-{id}"),
            title: "t".to_string(),
            directory: dir.map(String::from),
            updated_at: Some(1),
            ..crate::types::test_support::session(id)
        }
    }

    #[test]
    fn list_recent_sessions_orders_by_latest_activity() {
        let store = Store::open_in_memory().unwrap();
        let mut older_started_recently_active = sess("a", None);
        older_started_recently_active.started_at = 100;
        older_started_recently_active.updated_at = Some(1000);
        let mut newer_started_stale = sess("b", None);
        newer_started_stale.started_at = 900;
        newer_started_stale.updated_at = Some(900);
        store.insert_session(&newer_started_stale).unwrap();
        store.insert_session(&older_started_recently_active).unwrap();

        let sessions = store.list_recent_sessions(10).unwrap();

        assert_eq!(sessions[0].source_id, "src-a");
        assert_eq!(sessions[1].source_id, "src-b");
    }

    #[test]
    fn update_session_fields_does_not_clear_metadata() {
        let store = Store::open_in_memory().unwrap();
        let mut session = sess("a", None);
        session.custom_title = Some("Keep title".to_string());
        session.summary = Some("Keep summary".to_string());
        session.duration_minutes = Some(9);
        store.insert_session(&session).unwrap();

        store
            .update_session_fields(
                "claude-code",
                "src-a",
                None,
                None,
                None,
                Some("/home/u/observer-sessions/session.jsonl"),
            )
            .unwrap();

        let paths = store.session_paths_for_source("claude-code").unwrap();
        assert_eq!(
            paths[0].source_file_path.as_deref(),
            Some("/home/u/observer-sessions/session.jsonl")
        );
        let sessions = store.list_sessions_by_ids(&["a".to_string()]).unwrap();
        assert_eq!(sessions[0].custom_title.as_deref(), Some("Keep title"));
        assert_eq!(sessions[0].summary.as_deref(), Some("Keep summary"));
        assert_eq!(sessions[0].duration_minutes, Some(9));
    }

    #[test]
    fn open_read_only_at_opens_path_with_uri_characters() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(if cfg!(windows) { "recall#%20.db" } else { "recall?.db" });
        {
            let store = Store::open_at(&path).unwrap();
            store.insert_session(&sess("a", None)).unwrap();
        }
        let before = std::fs::read(&path).unwrap();
        let store = Store::open_event_preview_at(&path).unwrap();
        let loaded = store.get_session_by_id("a").unwrap().unwrap();
        assert_eq!(loaded.title, "t");
        assert!(store.insert_session(&sess("b", None)).is_err());
        drop(store);
        assert_eq!(std::fs::read(&path).unwrap(), before);
        let legacy = dir.path().join("legacy.db");
        rusqlite::Connection::open(&legacy)
            .unwrap()
            .execute_batch("PRAGMA user_version=1; CREATE TABLE sessions(id TEXT);")
            .unwrap();
        let before = std::fs::read(&legacy).unwrap();
        assert!(Store::open_event_preview_at(&legacy).is_err());
        assert_eq!(std::fs::read(&legacy).unwrap(), before);
        let absent = dir.path().join("absent.db");
        assert!(
            Store::open_event_preview_at(&absent)
                .unwrap()
                .list_sessions_by_ids(&[])
                .unwrap()
                .is_empty()
        );
        assert!(!absent.exists());
    }

    #[test]
    fn compaction_plan_triggers_at_twenty_five_percent_when_at_least_one_gib() {
        let page_size = 4096;
        let one_gib_pages = COMPACT_MIN_FREE_BYTES / page_size;
        assert_eq!(
            compaction_plan_from_pages(page_size, one_gib_pages * 4, one_gib_pages - 1),
            None
        );
        assert_eq!(
            compaction_plan_from_pages(page_size, one_gib_pages * 4 + 4, one_gib_pages),
            None
        );
        let plan = compaction_plan_from_pages(page_size, one_gib_pages * 4, one_gib_pages).unwrap();
        assert_eq!(plan.reclaimable_bytes, COMPACT_MIN_FREE_BYTES);
        assert_eq!(plan.required_disk_bytes, COMPACT_MIN_FREE_BYTES * 4);
    }
}

#[cfg(test)]
mod hydration_tests;
