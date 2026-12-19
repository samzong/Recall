use anyhow::Result;

use super::{ExistingState, SyncJob, path_matches_scope};
use crate::adapters;
use crate::project_scope::ProjectScope;
use crate::repo_identity::RepoIdentity;

impl SyncJob {
    pub(super) fn apply_source_observations(
        &mut self,
        source_id: &str,
        observations: Vec<adapters::SourceObservation>,
        existing: &mut ExistingState,
    ) -> Result<()> {
        let mut host_state = self
            .host
            .as_ref()
            .filter(|_| !observations.is_empty())
            .map(|host| crate::host::HostObservationState::load(&self.store.conn, source_id, host))
            .transpose()?;
        let mut changes = Vec::new();
        let mut observed_paths = std::collections::HashMap::new();
        let mut confirmed_imports = std::collections::HashSet::new();
        for observation in &observations {
            let Some(stored) = existing.paths.get(&observation.source_id) else {
                continue;
            };
            if !path_matches_scope(&self.options.scope, stored, &mut self.repo_cache)? {
                continue;
            }
            let current_path = observed_paths
                .get(observation.source_id.as_str())
                .unwrap_or(&stored.source_file_path);
            let source_file_path = observation
                .source_file_path
                .as_ref()
                .filter(|path| current_path.as_ref() != Some(path));
            let clear_import = existing.imported_ids.contains(&observation.source_id)
                && !confirmed_imports.contains(observation.source_id.as_str());
            let observed_path = if observation.source_file_path.is_some() {
                &observation.source_file_path
            } else {
                current_path
            };
            let location = match (&self.host, &host_state) {
                (Some(host), Some(state)) => state.changed_location(
                    host,
                    &observation.source_id,
                    &stored.directory,
                    observed_path,
                    clear_import,
                )?,
                _ => None,
            };
            if source_file_path.is_some() || clear_import || location.is_some() {
                if let Some(state) = host_state.as_mut() {
                    state.record(&observation.source_id, location.as_ref(), clear_import);
                }
                if let Some(path) = source_file_path {
                    observed_paths.insert(observation.source_id.as_str(), Some(path.clone()));
                }
                if clear_import {
                    confirmed_imports.insert(observation.source_id.as_str());
                }
                changes.push((observation, source_file_path.cloned(), clear_import, location));
            }
        }
        for batch in changes.chunks(1_000) {
            let tx = rusqlite::Transaction::new_unchecked(
                &self.store.conn,
                rusqlite::TransactionBehavior::Immediate,
            )?;
            for (observation, source_file_path, clear_import, location) in batch {
                if let Some(path) = source_file_path {
                    tx.execute(
                        "UPDATE sessions SET source_file_path = ?3 WHERE id =
                         (SELECT session_id FROM native_bindings WHERE source = ?1 AND source_id = ?2)",
                        rusqlite::params![source_id, observation.source_id, path],
                    )?;
                }
                if *clear_import {
                    tx.execute(
                        "UPDATE sessions SET is_import = 0 WHERE id =
                         (SELECT session_id FROM native_bindings WHERE source = ?1 AND source_id = ?2)",
                        rusqlite::params![source_id, observation.source_id],
                    )?;
                    tx.execute(
                        "UPDATE native_bindings SET confirmed = 1 WHERE source = ?1 AND source_id = ?2",
                        rusqlite::params![source_id, observation.source_id],
                    )?;
                }
                if let Some((session_id, location)) = location {
                    crate::host::merge_location(&tx, session_id, location)?;
                }
            }
            tx.commit()?;
            for (observation, source_file_path, clear_import, _) in batch {
                if let Some(path) = source_file_path
                    && let Some(stored) = existing.paths.get_mut(&observation.source_id)
                {
                    stored.source_file_path = Some(path.clone());
                }
                if *clear_import {
                    existing.imported_ids.remove(&observation.source_id);
                }
            }
        }
        Ok(())
    }

    pub(super) fn reconcile_source(
        &mut self,
        source_id: &str,
        label: &str,
        reconcile: Option<adapters::ReconcilePlan>,
        existing: &mut ExistingState,
    ) -> Result<()> {
        if !matches!(self.options.scope, ProjectScope::Global) || self.options.usage_only {
            return Ok(());
        }
        let Some(reconcile) = reconcile else {
            return Ok(());
        };
        match reconcile {
            adapters::ReconcilePlan::PartialInventory(issues) => {
                self.report_incomplete_inventory(label, "partial", &issues);
            }
            adapters::ReconcilePlan::UnavailableInventory(issues) => {
                self.report_incomplete_inventory(label, "unavailable", &issues);
            }
            adapters::ReconcilePlan::CompleteLiveSet(live) => {
                let stale = existing
                    .meta
                    .keys()
                    .filter(|id| !live.contains(*id) && !existing.imported_ids.contains(*id))
                    .cloned()
                    .collect::<Vec<_>>();
                for source_id_to_delete in stale {
                    self.store.delete_session_data(source_id, &source_id_to_delete)?;
                    existing.remove(&source_id_to_delete);
                }
            }
            adapters::ReconcilePlan::ExactTombstones(source_ids) => {
                for source_id_to_delete in source_ids {
                    if existing.remove(&source_id_to_delete) {
                        self.store.delete_session_data(source_id, &source_id_to_delete)?;
                    }
                }
            }
        }
        Ok(())
    }

    pub(super) fn report_incomplete_inventory(
        &self,
        label: &str,
        state: &str,
        issues: &[adapters::InventoryIssue],
    ) {
        if !self.options.emit {
            return;
        }
        if let Some(issue) = issues.first() {
            eprintln!(
                "Reconciliation skipped for {label}: inventory {state} at {} ({:?}; {} issue(s)).",
                issue.path.display(),
                issue.category,
                issues.len()
            );
        } else {
            eprintln!("Reconciliation skipped for {label}: inventory {state}.");
        }
    }

    pub(super) fn load_adapter_sync_context<'a>(
        &self,
        source_id: &str,
    ) -> Result<adapters::AdapterSyncContext<'a>> {
        let context = adapters::AdapterSyncContext::new(
            source_id.to_string(),
            self.store.session_meta_map(source_id)?,
            self.store
                .session_paths_for_source(source_id)?
                .into_iter()
                .map(|path| (path.source_id.clone(), path))
                .collect(),
            self.store.imported_source_ids(source_id)?,
            self.store.usage_state_meta_map(source_id)?,
            self.store.event_state_meta_map(source_id)?,
            self.store.metadata_state_meta_map(source_id)?,
        )
        .with_usage_only(self.options.usage_only)
        .with_force(self.options.force);
        Ok(match self.options.target_session.as_deref() {
            Some(target) => context.restricted_to(target),
            None => context,
        })
    }

    pub(super) fn prepare_existing_state(
        &mut self,
        source_id: &str,
        context: adapters::AdapterSyncContext,
    ) -> Result<ExistingState> {
        let (existing, repo_backfill) = self.resolve_existing_state_parts(context.into_parts())?;
        self.write_repo_backfill(source_id, repo_backfill, &existing)?;
        Ok(existing)
    }

    pub(super) fn write_repo_backfill(
        &self,
        source_id: &str,
        repo_backfill: Vec<(String, RepoIdentity)>,
        existing: &ExistingState,
    ) -> Result<()> {
        for (session_id, repo) in repo_backfill {
            let unchanged = existing.paths.get(&session_id).is_some_and(|path| {
                path.repo_remote.as_deref() == Some(repo.remote.as_str())
                    && path.repo_slug.as_deref() == Some(repo.slug.as_str())
                    && path.repo_name.as_deref() == Some(repo.name.as_str())
            });
            if unchanged {
                self.store.update_session_repo_identity(source_id, &session_id, &repo)?;
            }
        }
        Ok(())
    }

    pub(super) fn resolve_existing_state_parts(
        &mut self,
        parts: adapters::AdapterSyncContextParts,
    ) -> Result<(ExistingState, Vec<(String, RepoIdentity)>)> {
        let adapters::AdapterSyncContextParts {
            session_meta: meta,
            session_paths: mut paths,
            imported_ids,
            usage_state: usage_meta,
            event_state: event_meta,
            metadata_state: metadata_meta,
        } = parts;
        let backfill_identity = !self.options.usage_only
            && self.event_backfill.is_none()
            && matches!(self.options.scope, ProjectScope::Global);
        let mut repo_backfill = Vec::new();
        let missing: Vec<_> = paths
            .values_mut()
            .filter(|path| {
                backfill_identity
                    && path.directory.is_some()
                    && (path.repo_remote.is_none()
                        || path.repo_slug.is_none()
                        || path.repo_name.is_none())
            })
            .collect();
        self.repo_cache
            .preload_directories(missing.iter().filter_map(|path| path.directory.as_deref()))?;
        for path in missing {
            if let Some(repo) = self.repo_cache.resolve(path.directory.as_deref())? {
                path.repo_remote = Some(repo.remote.clone());
                path.repo_slug = Some(repo.slug.clone());
                path.repo_name = Some(repo.name.clone());
                repo_backfill.push((path.source_id.clone(), repo));
            }
        }
        let existing =
            ExistingState { meta, paths, imported_ids, usage_meta, event_meta, metadata_meta };
        Ok((existing, repo_backfill))
    }
}
