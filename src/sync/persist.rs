use std::collections::HashSet;

use anyhow::Result;

use super::{
    BackfillPlan, ExistingSessionAction, ExistingState, SyncJob, SyncRunOptions,
    paths_match_excluded,
};
use crate::adapters;
#[cfg(any(test, feature = "bench"))]
use crate::config::AppConfig;
use crate::db::session_store::SessionWrite;
#[cfg(any(test, feature = "bench"))]
use crate::db::store::Store;
use crate::db::store::{ParserStateMeta, SessionPath};
#[cfg(any(test, feature = "bench"))]
use crate::project_scope::ProjectScope;
use crate::project_scope::SessionScopeFields;
use crate::repo_identity::{RepoIdentity, RepoIdentityCache};
use crate::types::{Message, RawSessionEvent, Role, Session, SessionTopology};
use crate::utils;

impl SyncJob {
    pub(super) fn process_raw_session(
        &mut self,
        source_id: &str,
        raw: adapters::RawSession,
        existing: &mut ExistingState,
        purged_excluded_ids: &mut HashSet<String>,
    ) -> Result<()> {
        self.process_parsed_session(source_id, raw, existing, purged_excluded_ids, None)
    }

    pub(super) fn process_parsed_session(
        &mut self,
        source_id: &str,
        mut raw: adapters::RawSession,
        existing: &mut ExistingState,
        purged_excluded_ids: &mut HashSet<String>,
        rollout: Option<adapters::codex::RolloutUpdate>,
    ) -> Result<()> {
        let raw_source_id = raw.source_id.as_str();
        if self.options.target_session.as_deref().is_some_and(|target| target != raw_source_id) {
            return Ok(());
        }
        if self.is_ignored_native(source_id, raw_source_id)? {
            if self.event_backfill.is_none() && existing.remove(raw_source_id) {
                self.store.purge_ignored_native_sessions_for_source(source_id)?;
            }
            self.stats.skipped += 1;
            return Ok(());
        }

        let directory = raw.directory.as_deref();
        let repo_identity = self.repo_cache.resolve(directory)?;
        if !self.options.scope.matches(SessionScopeFields::new(directory, repo_identity.as_ref())) {
            self.stats.out_of_scope += 1;
            return Ok(());
        }

        if let Some(matcher) = &self.path_excluder
            && paths_match_excluded(directory, raw.source_file_path.as_deref(), matcher)
        {
            if self.event_backfill.is_none() && existing.remove(raw_source_id) {
                self.store.purge_excluded_session_data(source_id, raw_source_id)?;
            }
            if purged_excluded_ids.insert(raw.source_id) {
                self.stats.excluded_out += 1;
            }
            return Ok(());
        }

        if self.event_backfill.is_none() {
            self.update_known_path(source_id, &raw, repo_identity.as_ref(), existing)?;
        }
        if self.since_ts.is_some_and(|cutoff| raw.updated_at.unwrap_or(raw.started_at) < cutoff) {
            self.stats.filtered_out += 1;
            return Ok(());
        }
        resolve_files(&mut self.repo_cache, &mut raw.events)?;
        if self.handle_event_backfill(source_id, &mut raw, existing)? {
            return Ok(());
        }
        self.persist_session(source_id, raw, repo_identity, existing, rollout)
    }

    fn persist_session(
        &mut self,
        source_id: &str,
        mut raw: adapters::RawSession,
        repo_identity: Option<RepoIdentity>,
        existing: &mut ExistingState,
        rollout: Option<adapters::codex::RolloutUpdate>,
    ) -> Result<()> {
        let Some(uuid) =
            self.session_to_write(source_id, &mut raw, repo_identity.as_ref(), existing)?
        else {
            return Ok(());
        };
        if self.options.usage_only && !self.options.backfill_events {
            raw.events = Vec::new();
            raw.event_parser_version = None;
        }
        let old = existing.paths.get(&raw.source_id);
        let mut data = SessionWrite::from_native(source_id, uuid, raw, repo_identity, old)?;
        data.rollout = rollout;
        self.store.replace_native_session(&data)?;
        data.resolve_git_head(&mut self.repo_cache)?;
        data.save_git_head(&self.store)?;
        if let Some(host) = &self.host {
            host.observe(&self.store.conn, source_id, &data.session.source_id)?;
        }
        self.stats.total_messages += data.session.message_count;
        existing.record_replaced(data);
        Ok(())
    }

    fn update_known_path(
        &self,
        source: &str,
        raw: &adapters::RawSession,
        repo: Option<&RepoIdentity>,
        existing: &mut ExistingState,
    ) -> Result<()> {
        let id = &raw.source_id;
        let Some(stored) = existing.paths.get_mut(id) else { return Ok(()) };
        if let Some(path) = raw.source_file_path.as_deref()
            && stored.source_file_path.as_deref() != Some(path)
        {
            self.store.update_session_fields(source, id, None, None, None, Some(path))?;
            stored.source_file_path = Some(path.to_string());
        }
        if self.options.usage_only
            && let Some(directory) = raw.directory.as_deref()
            && raw_session_metadata_changed(raw, repo, stored)
        {
            let fields = SessionScopeFields::new(Some(directory), repo);
            self.store.update_session_directory_and_repo(
                source,
                id,
                directory,
                fields.repo_remote,
                fields.repo_slug,
                fields.repo_name,
            )?;
            stored.directory = Some(directory.to_string());
            stored.repo_remote = fields.repo_remote.map(str::to_string);
            stored.repo_slug = fields.repo_slug.map(str::to_string);
            stored.repo_name = fields.repo_name.map(str::to_string);
            if let Some(meta) = existing.meta.get_mut(id) {
                meta.directory.clone_from(&stored.directory);
            }
        }
        Ok(())
    }

    fn handle_event_backfill(
        &mut self,
        source: &str,
        raw: &mut adapters::RawSession,
        existing: &mut ExistingState,
    ) -> Result<bool> {
        let Some(report) = &mut self.event_backfill else { return Ok(false) };
        let Some(version) = raw.event_parser_version else {
            report.unsupported_sessions += 1;
            return Ok(true);
        };
        if raw.events.is_empty() {
            report.no_events += 1;
            return Ok(true);
        }
        if !existing.meta.contains_key(&raw.source_id) {
            if !report.dry_run {
                return Ok(false);
            }
            self.stats.new_sessions += 1;
            return Ok(true);
        }
        if !self.options.force
            && adapters::sync_state::parser_state_is_current(
                version,
                existing.event_meta.get(&raw.source_id).copied(),
                raw.source_updated_at(),
            )
        {
            self.stats.skipped += 1;
        } else if report.dry_run {
            self.stats.reprocessed_sessions += 1;
        } else {
            self.apply_backfill(
                source,
                raw,
                BackfillPlan { usage: false, events: true, metadata: false },
                existing,
            )?;
        }
        Ok(true)
    }

    fn session_to_write(
        &mut self,
        source: &str,
        raw: &mut adapters::RawSession,
        repo: Option<&RepoIdentity>,
        existing: &mut ExistingState,
    ) -> Result<Option<String>> {
        let id = &raw.source_id;
        let Some(old) = existing.meta.get(id) else {
            self.stats.new_sessions += 1;
            return Ok(Some(uuid::Uuid::new_v4().to_string()));
        };
        let was_imported = existing.imported_ids.remove(id);
        let needs = |version: Option<u32>, state: Option<&ParserStateMeta>| {
            version.is_some_and(|v| {
                !adapters::sync_state::parser_state_is_current(
                    v,
                    state.copied(),
                    raw.source_updated_at(),
                )
            })
        };
        let plan = BackfillPlan {
            usage: needs(raw.usage_parser_version, existing.usage_meta.get(id)),
            events: needs(raw.event_parser_version, existing.event_meta.get(id)),
            metadata: needs(raw.metadata_parser_version, existing.metadata_meta.get(id)),
        };
        let changed = raw.refresh_session_metadata
            || old.message_count != u32::try_from(raw.messages.len())?
            || existing.paths.get(id).is_some_and(|p| raw_session_metadata_changed(raw, repo, p))
            || (raw.updated_at.is_some() && raw.updated_at != old.updated_at)
            || (raw.refresh_session_on_metadata_backfill && plan.metadata);
        match decide_existing_session_action(&self.options, changed, plan) {
            ExistingSessionAction::RefreshSession => {
                existing.usage_meta.remove(id);
                existing.event_meta.remove(id);
                existing.metadata_meta.remove(id);
                if changed {
                    self.stats.updated_sessions += 1;
                } else {
                    self.stats.reprocessed_sessions += 1;
                }
                return Ok(Some(old.id.clone()));
            }
            ExistingSessionAction::Skip => self.stats.skipped += 1,
            ExistingSessionAction::BackfillOnly(plan) => {
                self.apply_backfill(source, raw, plan, existing)?;
            }
        }
        if was_imported {
            self.store.clear_import_marker(source, &raw.source_id)?;
        }
        if let Some(host) = &self.host {
            host.observe(&self.store.conn, source, &raw.source_id)?;
        }
        Ok(None)
    }
}

#[cfg(any(test, feature = "bench"))]
pub(crate) fn persist_raw_session_for_conformance(
    store: Store,
    source: &str,
    raw: adapters::RawSession,
) -> Result<Store> {
    let mut job =
        SyncJob::new(SyncRunOptions::new(ProjectScope::Global), store, AppConfig::default(), &[])?;
    let context = job.load_adapter_sync_context(source)?;
    let mut existing = job.prepare_existing_state(source, context)?;
    job.process_raw_session(source, raw, &mut existing, &mut HashSet::new())?;
    Ok(job.store)
}

pub(super) fn decide_existing_session_action(
    options: &SyncRunOptions,
    content_changed: bool,
    mut plan: BackfillPlan,
) -> ExistingSessionAction {
    if options.usage_only {
        plan.events &= options.backfill_events;
        plan.metadata = false;
    } else if content_changed || options.force {
        return ExistingSessionAction::RefreshSession;
    }
    if plan.usage || plan.events || plan.metadata {
        ExistingSessionAction::BackfillOnly(plan)
    } else {
        ExistingSessionAction::Skip
    }
}

pub(super) fn raw_session_metadata_changed(
    raw: &adapters::RawSession,
    repo_identity: Option<&RepoIdentity>,
    old: &SessionPath,
) -> bool {
    let repo_changed = repo_identity.is_some_and(|repo| {
        old.repo_remote.as_deref() != Some(repo.remote.as_str())
            || old.repo_slug.as_deref() != Some(repo.slug.as_str())
            || old.repo_name.as_deref() != Some(repo.name.as_str())
    });
    raw.directory.as_deref().is_some_and(|directory| old.directory.as_deref() != Some(directory))
        || raw
            .source_file_path
            .as_deref()
            .is_some_and(|path| old.source_file_path.as_deref() != Some(path))
        || repo_changed
}

fn generate_title(messages: &[adapters::RawMessage]) -> String {
    let user_contents: Vec<&str> =
        messages.iter().filter(|m| m.role == Role::User).map(|m| m.content.as_str()).collect();
    utils::title_from_user_messages(&user_contents)
}

fn clean(text: String) -> String {
    match crate::ephemeral::strip_ephemeral_no_ingest(&text) {
        std::borrow::Cow::Borrowed(_) => text,
        std::borrow::Cow::Owned(value) => value,
    }
}

pub(super) fn clean_events(events: &mut [RawSessionEvent]) {
    for event in events {
        event.target = event.target.take().map(clean);
        event.summary = event.summary.take().map(clean);
        event.error_message = event.error_message.take().map(clean);
    }
}

pub(super) fn resolve_files(
    cache: &mut RepoIdentityCache,
    events: &mut [RawSessionEvent],
) -> Result<()> {
    for file in events.iter_mut().flat_map(|event| &mut event.files) {
        let cwd = file.cwd.as_deref();
        file.target = if cfg!(windows)
            && file.kind == crate::types::FileEvidenceKind::Command
            && cwd
                .is_some_and(|dir| dir.starts_with('/') && !std::path::Path::new(dir).is_absolute())
        {
            None
        } else {
            cache.resolve_file(&file.path, cwd)?
        };
    }
    Ok(())
}

impl SessionWrite {
    pub(super) fn from_native(
        source_id: &str,
        session_uuid: String,
        mut raw: adapters::RawSession,
        repo: Option<RepoIdentity>,
        old: Option<&SessionPath>,
    ) -> Result<Self> {
        let source_updated_at = raw.source_updated_at();
        let (repo_remote, repo_slug, repo_name) = match repo {
            Some(repo) => (Some(repo.remote), Some(repo.slug), Some(repo.name)),
            None => old.filter(|p| p.directory == raw.directory).map_or_default(|p| {
                (p.repo_remote.clone(), p.repo_slug.clone(), p.repo_name.clone())
            }),
        };
        for message in &mut raw.messages {
            message.content = clean(std::mem::take(&mut message.content));
        }
        clean_events(&mut raw.events);
        let custom_title = raw.custom_title.map(clean);
        let title = custom_title
            .as_ref()
            .filter(|t| !t.trim().is_empty())
            .cloned()
            .unwrap_or_else(|| generate_title(&raw.messages));
        let session = Session {
            id: session_uuid,
            source: source_id.to_string(),
            source_id: raw.source_id,
            title,
            directory: raw.directory,
            repo_remote,
            repo_slug,
            repo_name,
            started_at: raw.started_at,
            updated_at: raw.updated_at,
            message_count: u32::try_from(raw.messages.len())?,
            entrypoint: raw.entrypoint,
            custom_title,
            summary: raw.summary.map(clean),
            duration_minutes: raw.duration_minutes,
            source_file_path: raw.source_file_path,
            is_import: false,
            locations: Vec::new(),
            alternative_versions: 0,
        };

        let messages: Vec<Message> = raw
            .messages
            .into_iter()
            .zip(0..session.message_count)
            .map(|(m, seq)| Message {
                session_id: session.id.clone(),
                role: m.role,
                content: m.content,
                timestamp: m.timestamp,
                seq,
                response_id: m.response_id,
                model: m.model,
                truncated: m.truncated,
                original_bytes: m.original_bytes,
                is_compaction: m.is_compaction,
            })
            .collect();

        Ok(Self {
            session,
            messages,
            usage_events: raw.usage_events,
            excluded_codex_usage: raw.excluded_codex_usage,
            usage_parser_version: raw.usage_parser_version,
            events: raw.events,
            event_parser_version: raw.event_parser_version,
            topology: SessionTopology { thread_role: raw.thread_role, parents: raw.parent_links },
            metadata_parser_version: raw.metadata_parser_version,
            source_updated_at,
            rollout: None,
            git_branch: None,
            head_commit: None,
        })
    }

    pub(super) fn resolve_git_head(&mut self, cache: &mut RepoIdentityCache) -> Result<()> {
        let session = &self.session;
        let now = super::git_head::current_unix_ms();
        if super::git_head::session_is_live_for_git_head(
            session.started_at,
            session.updated_at,
            now,
        ) {
            let head = cache.resolve_git_head(session.directory.as_deref())?;
            let (branch, commit) = super::git_head::select_live_git_head(
                session.started_at,
                session.updated_at,
                now,
                &head,
            );
            self.git_branch = branch.map(str::to_string);
            self.head_commit = commit.map(str::to_string);
        }
        Ok(())
    }
}
