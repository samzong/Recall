use super::SessionWrite;
use anyhow::Result;
use rusqlite::OptionalExtension;

use super::super::event_store::replace_session_events;
use super::super::store::{SessionTopologyWrite, Store};
use super::super::topology_store::replace_parent_links_tx;
use crate::db::{skill_audit_store, usage_store};
use crate::types::{Message, RawSessionEvent, RawUsageEvent, Session};

impl Store {
    pub(crate) fn confirm_imports_tx<'a>(
        tx: &rusqlite::Transaction<'_>,
        source: &str,
        ids: impl IntoIterator<Item = &'a str>,
    ) -> Result<()> {
        let mut ids = ids.into_iter().peekable();
        if ids.peek().is_none() {
            return Ok(());
        }
        for source_id in ids {
            tx.execute(
                "UPDATE sessions SET is_import = 0 WHERE id =
                 (SELECT session_id FROM native_bindings WHERE source = ?1 AND source_id = ?2)",
                rusqlite::params![source, source_id],
            )?;
            tx.execute(
                "UPDATE native_bindings SET confirmed = 1 WHERE source = ?1 AND source_id = ?2",
                rusqlite::params![source, source_id],
            )?;
        }
        usage_store::flush_dirty_usage_tx(tx)
    }

    pub(crate) fn update_session_fields(
        &self,
        source: &str,
        source_id: &str,
        custom_title: Option<&str>,
        summary: Option<&str>,
        duration_minutes: Option<u32>,
        source_file_path: Option<&str>,
    ) -> Result<bool> {
        let n = self.conn.execute(
            "UPDATE sessions
                SET custom_title = COALESCE(?3, custom_title),
                    summary = COALESCE(?4, summary),
                    duration_minutes = COALESCE(?5, duration_minutes),
                    source_file_path = COALESCE(?6, source_file_path),
                    title = CASE
                        WHEN ?3 IS NOT NULL AND ?3 != '' THEN ?3
                        ELSE title
                    END
              WHERE id = (SELECT session_id FROM native_bindings WHERE source = ?1 AND source_id = ?2)",
            rusqlite::params![
                source,
                source_id,
                custom_title,
                summary,
                duration_minutes,
                source_file_path,
            ],
        )?;
        Ok(n > 0)
    }

    pub(crate) fn update_session_directory_and_repo(
        &self,
        source: &str,
        source_id: &str,
        directory: &str,
        repo_remote: Option<&str>,
        repo_slug: Option<&str>,
        repo_name: Option<&str>,
    ) -> Result<bool> {
        let n = self.conn.execute(
            "UPDATE sessions
                SET directory = ?3,
                    repo_remote = ?4,
                    repo_slug = ?5,
                    repo_name = ?6
              WHERE id = (SELECT session_id FROM native_bindings WHERE source = ?1 AND source_id = ?2)",
            rusqlite::params![source, source_id, directory, repo_remote, repo_slug, repo_name],
        )?;
        Ok(n > 0)
    }

    #[cfg(test)]
    pub(crate) fn insert_session(&self, session: &Session) -> Result<()> {
        let tx = rusqlite::Transaction::new_unchecked(
            &self.conn,
            rusqlite::TransactionBehavior::Immediate,
        )?;
        tx.execute(
            "INSERT INTO sessions (id, source, source_id, title, directory, repo_remote, repo_slug, repo_name, started_at, updated_at, message_count, entrypoint, custom_title, summary, duration_minutes, source_file_path, is_import)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)",
            rusqlite::params![
                session.id,
                session.source,
                session.source_id,
                session.title,
                session.directory,
                session.repo_remote,
                session.repo_slug,
                session.repo_name,
                session.started_at,
                session.updated_at,
                session.message_count,
                session.entrypoint,
                session.custom_title,
                session.summary,
                session.duration_minutes,
                session.source_file_path,
                session.is_import,
            ],
        )?;
        bind_native_tx(&tx, session)?;
        tx.commit()?;
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn insert_messages(&self, messages: &[Message]) -> Result<()> {
        let tx = rusqlite::Transaction::new_unchecked(
            &self.conn,
            rusqlite::TransactionBehavior::Immediate,
        )?;
        insert_messages_tx(&tx, messages)?;
        tx.commit()?;
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn persist_session_with_usage(
        &self,
        session: &Session,
        messages: &[Message],
        usage_events: &[RawUsageEvent],
        usage_parser_version: Option<u32>,
    ) -> Result<()> {
        self.persist_session_with_usage_and_events(
            session,
            messages,
            usage_events,
            usage_parser_version,
            &[],
            None,
        )
    }

    #[cfg(test)]
    pub(crate) fn persist_session_with_usage_and_events(
        &self,
        session: &Session,
        messages: &[Message],
        usage_events: &[RawUsageEvent],
        usage_parser_version: Option<u32>,
        session_events: &[RawSessionEvent],
        event_parser_version: Option<u32>,
    ) -> Result<()> {
        self.persist_session_with_usage_and_events_with_topology(
            session,
            messages,
            usage_events,
            usage_parser_version,
            session_events,
            event_parser_version,
            &SessionTopologyWrite::none(),
        )
    }

    #[expect(clippy::too_many_arguments, reason = "Keep existing session callers compatible")]
    pub(crate) fn persist_session_with_usage_and_events_with_topology(
        &self,
        session: &Session,
        messages: &[Message],
        usage_events: &[RawUsageEvent],
        usage_parser_version: Option<u32>,
        session_events: &[RawSessionEvent],
        event_parser_version: Option<u32>,
        topology: &SessionTopologyWrite<'_>,
    ) -> Result<()> {
        let tx = rusqlite::Transaction::new_unchecked(
            &self.conn,
            rusqlite::TransactionBehavior::Immediate,
        )?;
        persist_session_with_usage_and_events_tx(
            &tx,
            session,
            messages,
            (usage_events, usage_parser_version),
            (session_events, event_parser_version),
            topology,
        )?;
        bind_native_tx(&tx, session)?;
        usage_store::replace_codex_excluded_usage_tx(
            &tx,
            &session.source,
            &session.source_id,
            usage_events,
            &[],
            usage_parser_version,
        )?;
        usage_store::flush_dirty_usage_tx(&tx)?;
        skill_audit_store::flush_dirty_skill_tx(&tx)?;
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn replace_native_session(&self, data: &SessionWrite) -> Result<()> {
        let session = &data.session;
        let tx = rusqlite::Transaction::new_unchecked(
            &self.conn,
            rusqlite::TransactionBehavior::Immediate,
        )?;
        let old_id: Option<String> = tx
            .query_row(
                "SELECT session_id FROM native_bindings WHERE source = ?1 AND source_id = ?2",
                rusqlite::params![session.source, session.source_id],
                |row| row.get(0),
            )
            .optional()?;
        if old_id.as_deref().is_some_and(|id| id != session.id) {
            delete_session_data_tx(&tx, &session.source, &session.source_id)?;
        }
        data.replace_contents(&tx)?;
        bind_native_tx(&tx, session)?;
        data.replace_exclusions(&tx)?;
        usage_store::flush_dirty_usage_tx(&tx)?;
        skill_audit_store::flush_dirty_skill_tx(&tx)?;
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn delete_session_data(&self, source: &str, source_id: &str) -> Result<()> {
        let tx = rusqlite::Transaction::new_unchecked(
            &self.conn,
            rusqlite::TransactionBehavior::Immediate,
        )?;
        delete_session_data_tx(&tx, source, source_id)?;
        usage_store::flush_dirty_usage_tx(&tx)?;
        skill_audit_store::flush_dirty_skill_tx(&tx)?;
        tx.commit()?;
        Ok(())
    }
}

fn delete_session_data_tx(
    tx: &rusqlite::Transaction<'_>,
    source: &str,
    source_id: &str,
) -> Result<()> {
    let session_ids: Vec<String> = {
        let mut stmt = tx.prepare(
            "SELECT session_id FROM native_bindings WHERE source = ?1 AND source_id = ?2",
        )?;
        stmt.query_map(rusqlite::params![source, source_id], |row| row.get(0))?
            .collect::<std::result::Result<Vec<_>, _>>()?
    };
    for sid in session_ids {
        tx.execute("DELETE FROM native_bindings WHERE session_id = ?1", [&sid])?;
        let replicated: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM session_sync WHERE session_id = ?1)",
            [&sid],
            |row| row.get(0),
        )?;
        if replicated {
            tx.execute("UPDATE sessions SET is_import = 1 WHERE id = ?1", [&sid])?;
            continue;
        }
        tx.execute("DELETE FROM sessions WHERE id = ?1", [&sid])?;
    }
    Ok(())
}

impl SessionWrite {
    #[cfg(test)]
    pub(crate) fn for_test(session: &Session) -> Self {
        Self {
            session: session.clone(),
            source_updated_at: session.updated_at,
            ..Default::default()
        }
    }

    pub(super) fn replace_contents(&self, tx: &rusqlite::Transaction<'_>) -> Result<()> {
        let id = &self.session.id;
        let messages = changed_messages(tx, id, &self.messages)?;
        if self.event_parser_version.is_none() {
            tx.execute("DELETE FROM event_session_state WHERE session_id = ?1", [id])?;
        }
        if self.usage_parser_version.is_none() && !self.usage_events.is_empty() {
            tx.execute("DELETE FROM usage_session_state WHERE session_id = ?1", [id])?;
        }
        persist_session_data_tx(
            tx,
            &self.session,
            messages,
            &self.usage_events,
            self.usage_parser_version,
            &SessionTopologyWrite {
                thread_role: self.topology.thread_role,
                parents: &self.topology.parents,
                parser_version: self.metadata_parser_version,
            },
        )?;
        super::super::event_store::write_session_events(
            tx,
            id,
            (&self.session.source, &self.session.source_id),
            &self.events,
            self.event_parser_version,
            self.session.updated_at,
            self.rollout.as_ref(),
        )?;
        if self.usage_parser_version.is_some() {
            usage_store::update_source_timestamp_tx(tx, id, self.source_updated_at)?;
        }
        if self.event_parser_version.is_some() {
            crate::db::event_store::update_source_timestamp_tx(tx, id, self.source_updated_at)?;
        }
        Ok(())
    }

    pub(super) fn replace_exclusions(&self, tx: &rusqlite::Transaction<'_>) -> Result<()> {
        usage_store::replace_codex_excluded_usage_tx(
            tx,
            &self.session.source,
            &self.session.source_id,
            &self.usage_events,
            &self.excluded_codex_usage,
            self.usage_parser_version,
        )
    }

    pub(crate) fn save_git_head(&self, store: &Store) -> Result<()> {
        if self.git_branch.is_some() || self.head_commit.is_some() {
            store.set_git_head(
                &self.session.id,
                self.git_branch.as_deref(),
                self.head_commit.as_deref(),
            )?;
        }
        Ok(())
    }
}

pub(super) fn bind_native_tx(tx: &rusqlite::Transaction<'_>, session: &Session) -> Result<()> {
    tx.execute(
        "INSERT INTO native_bindings(source, source_id, session_id, confirmed)
         VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT(source, source_id) DO UPDATE SET
             confirmed = MAX(native_bindings.confirmed, excluded.confirmed)
         WHERE native_bindings.session_id = excluded.session_id AND native_bindings.confirmed < excluded.confirmed",
        rusqlite::params![session.source, session.source_id, session.id, !session.is_import],
    )?;
    let bound: String = tx.query_row(
        "SELECT session_id FROM native_bindings WHERE source = ?1 AND source_id = ?2",
        rusqlite::params![session.source, session.source_id],
        |row| row.get(0),
    )?;
    anyhow::ensure!(bound == session.id, "native session is already bound to another local UUID");
    Ok(())
}

pub(in super::super) fn clear_session_contents_tx(
    tx: &rusqlite::Transaction<'_>,
    session_id: &str,
) -> Result<()> {
    for table in [
        "messages",
        "usage_events",
        "usage_session_state",
        "session_events",
        "event_session_state",
        "session_parent_links",
    ] {
        tx.execute(&format!("DELETE FROM {table} WHERE session_id = ?1"), [session_id])?;
    }
    Ok(())
}

pub(in super::super) fn persist_session_with_usage_and_events_tx(
    tx: &rusqlite::Transaction<'_>,
    session: &Session,
    messages: &[Message],
    (usage_events, usage_parser_version): (&[RawUsageEvent], Option<u32>),
    (session_events, event_parser_version): (&[RawSessionEvent], Option<u32>),
    topology: &SessionTopologyWrite<'_>,
) -> Result<()> {
    persist_session_data_tx(tx, session, messages, usage_events, usage_parser_version, topology)?;
    replace_session_events(
        tx,
        &session.id,
        &session.source,
        &session.source_id,
        session_events,
        event_parser_version,
        session.updated_at,
    )?;

    Ok(())
}

fn persist_session_data_tx<'a>(
    tx: &rusqlite::Transaction<'_>,
    session: &Session,
    messages: impl IntoIterator<Item = &'a Message>,
    usage_events: &[RawUsageEvent],
    usage_parser_version: Option<u32>,
    topology: &SessionTopologyWrite<'_>,
) -> Result<()> {
    tx.execute(
        "INSERT INTO sessions (id, source, source_id, title, directory, repo_remote, repo_slug, repo_name, started_at, updated_at, message_count, entrypoint, custom_title, summary, duration_minutes, source_file_path, is_import, thread_role, metadata_parser_version)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19)
         ON CONFLICT(id) DO UPDATE SET
             source = excluded.source, source_id = excluded.source_id, title = excluded.title,
             directory = excluded.directory, repo_remote = excluded.repo_remote,
             repo_slug = excluded.repo_slug, repo_name = excluded.repo_name,
             started_at = excluded.started_at, updated_at = excluded.updated_at,
             message_count = excluded.message_count, entrypoint = excluded.entrypoint,
             custom_title = excluded.custom_title, summary = excluded.summary,
             duration_minutes = excluded.duration_minutes, source_file_path = excluded.source_file_path,
             is_import = excluded.is_import, thread_role = excluded.thread_role,
             metadata_parser_version = excluded.metadata_parser_version",
        rusqlite::params![
            session.id,
            session.source,
            session.source_id,
            session.title,
            session.directory,
            session.repo_remote,
            session.repo_slug,
            session.repo_name,
            session.started_at,
            session.updated_at,
            session.message_count,
            session.entrypoint,
            session.custom_title,
            session.summary,
            session.duration_minutes,
            session.source_file_path,
            session.is_import,
            topology.thread_role.map(crate::types::ThreadRole::as_str),
            topology.parser_version,
        ],
    )?;

    replace_parent_links_tx(tx, &session.id, topology.parents)?;

    insert_messages_tx(tx, messages)?;

    if usage_parser_version.is_some() || !usage_events.is_empty() {
        usage_store::replace_usage_events(
            tx,
            &session.id,
            (&session.source, &session.source_id),
            usage_events,
            usage_parser_version,
            session.updated_at,
            usage_store::UsageConflict::Update,
        )?;
    }

    Ok(())
}

fn changed_messages<'a>(
    tx: &rusqlite::Transaction<'_>,
    session_id: &str,
    messages: &'a [Message],
) -> Result<impl Iterator<Item = &'a Message> + use<'a>> {
    let mut stmt = tx.prepare(
        "SELECT id, seq, role, timestamp, content, trigram_indexed, response_id, model, truncated, original_bytes, is_compaction
         FROM messages WHERE session_id = ?1",
    )?;
    let mut rows = stmt.query([session_id])?;
    let mut retained = vec![false; messages.len()];
    let mut removed = Vec::new();
    while let Some(row) = rows.next()? {
        let seq = row.get::<_, i64>(1)?;
        if let Ok(index) = usize::try_from(seq)
            && let Some(message) = messages.get(index)
            && i64::from(message.seq) == seq
            && !retained[index]
            && row.get_ref(2)?.as_str()? == message.role.as_str()
            && row.get::<_, Option<i64>>(3)? == message.timestamp
            && row.get_ref(4)?.as_str()? == message.content
            && row.get::<_, Option<bool>>(5)?
                == Some(crate::utils::text_needs_trigram(&message.content))
            && row.get::<_, Option<String>>(6)? == message.response_id
            && row.get::<_, Option<String>>(7)? == message.model
            && row.get::<_, bool>(8)? == message.truncated
            && row.get::<_, Option<u64>>(9)? == message.original_bytes
            && row.get::<_, bool>(10)? == message.is_compaction
        {
            retained[index] = true;
        } else {
            removed.push(row.get::<_, i64>(0)?);
        }
    }
    let mut delete = tx.prepare("DELETE FROM messages WHERE id = ?1")?;
    for id in removed {
        delete.execute([id])?;
    }
    Ok(messages.iter().zip(retained).filter_map(|(message, same)| (!same).then_some(message)))
}

fn insert_messages_tx<'a>(
    tx: &rusqlite::Transaction<'_>,
    messages: impl IntoIterator<Item = &'a Message>,
) -> Result<()> {
    let mut stmt = tx.prepare(
        "INSERT INTO messages (session_id, role, content, timestamp, seq, trigram_indexed, response_id, model, truncated, original_bytes, is_compaction)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
    )?;
    for msg in messages {
        let indexed = crate::utils::text_needs_trigram(&msg.content);
        let parameters = rusqlite::params![
            msg.session_id,
            msg.role.as_str(),
            msg.content,
            msg.timestamp,
            msg.seq,
            indexed,
            msg.response_id,
            msg.model,
            msg.truncated,
            msg.original_bytes,
            msg.is_compaction,
        ];
        stmt.execute(parameters)?;
        super::super::short_index::insert(
            tx,
            tx.last_insert_rowid(),
            &msg.session_id,
            msg.seq,
            &msg.content,
        )?;
    }
    Ok(())
}
