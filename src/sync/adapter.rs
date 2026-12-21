use std::collections::HashSet;

use anyhow::Result;
use tracing::info;

use super::SyncJob;
use super::scope::delete_excluded_sessions_for_source;
#[cfg(unix)]
use super::snapshot;
use crate::adapters;
#[cfg(unix)]
use crate::project_scope::ProjectScope;
use crate::repo_identity::RepoIdentityCache;

impl SyncJob {
    fn rollout_cache(
        &self,
        context: &adapters::AdapterSyncContext,
    ) -> Result<adapters::codex::RolloutCache> {
        use rusqlite::OptionalExtension;
        let mut cache = adapters::codex::RolloutCache::default();
        #[cfg(unix)]
        if let Some(files) = &context.target_files
            && !files.previous.is_empty()
            && files.previous.iter().all(|(path, old)| {
                adapters::scan_cache::stamp(path).is_ok_and(|current| current == *old)
            })
        {
            return Ok(cache);
        }
        let mut load = self.store.conn.prepare(
            "SELECT rollout FROM event_prefixes WHERE session_id=?1 AND rollout IS NOT NULL
             AND NOT EXISTS(SELECT 1 FROM skill_dirty_sessions WHERE session_id=?1)",
        )?;
        let mut evidence=self.store.conn.prepare(
            "SELECT DISTINCT f.evidence_json FROM session_events e JOIN event_files f ON f.event_id=e.id
             WHERE e.session_id=?1")?;
        for (id, meta) in context.session_meta() {
            if context.imported_source_ids().contains(id) {
                continue;
            }
            let Some(blob) = load.query_row([&meta.id], |r| r.get::<_, Vec<u8>>(0)).optional()?
            else {
                continue;
            };
            let files = evidence
                .query_map([&meta.id], |row| row.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            let files_current = Box::new(move || {
                let mut repos = RepoIdentityCache::default();
                files.iter().all(|json| {
                    let Ok(file) = serde_json::from_str::<crate::types::FileEvidence>(json) else {
                        return false;
                    };
                    repos
                        .resolve_file(&file.path, file.cwd.as_deref())
                        .is_ok_and(|current| current == file.target)
                })
            });
            cache
                .previous
                .insert(id.clone(), adapters::codex::CachedRollout { blob, files_current });
        }
        Ok(cache)
    }

    pub(super) fn sync_adapter(
        &mut self,
        adapter: &dyn adapters::SourceAdapter,
        on_source: &mut Option<&mut dyn FnMut(&str)>,
    ) -> Result<()> {
        if self.event_backfill.is_some() {
            return self.sync_event_backfill_adapter(adapter);
        }
        let source_id = adapter.id();
        let label = adapter.label();

        if !self.passes_filters(adapter) {
            return Ok(());
        }

        if !self.config.is_source_enabled(source_id) {
            if self.options.verbose {
                println!("Skipping {label} (filtered)");
            }
            return Ok(());
        }

        if let Some(on_source) = on_source.as_mut() {
            on_source(source_id);
        }

        self.progress.begin_source(label);
        let started = std::time::Instant::now();
        #[cfg(unix)]
        let started = self
            .checked
            .get(source_id)
            .and_then(|checks| started.checked_sub(checks.elapsed))
            .unwrap_or(started);
        let touched_before = self.stats.touched();
        let out_of_scope_before = self.stats.out_of_scope;

        let single_session = self.options.target_session.is_some();
        if !single_session {
            self.store.purge_ignored_native_sessions_for_source(source_id)?;
        }
        let mut purged_excluded_ids = HashSet::new();
        if !single_session && let Some(matcher) = &self.path_excluder {
            let n = delete_excluded_sessions_for_source(
                &self.store,
                source_id,
                matcher,
                &self.options.scope,
                self.options.target_session.as_deref(),
                &mut purged_excluded_ids,
            )?;
            self.stats.excluded_out += n;
        }

        #[cfg(unix)]
        let snapshot = self.snapshot(source_id);
        #[cfg(unix)]
        if let Some((candidates, skipped, filtered)) = snapshot.as_ref().and_then(|s| s.hit) {
            self.scan_settings(label);
            if self.options.verbose {
                println!("  Found 0 sessions");
            }
            let scan = adapters::SyncScanStats {
                candidates,
                skipped_sessions: skipped,
                filtered_sessions: filtered,
                rejected_before_parse: candidates,
                ..Default::default()
            };
            self.stats.skipped += skipped;
            self.stats.filtered_out += filtered;
            self.record_source_run(label, started, touched_before, out_of_scope_before, 0, scan);
            return Ok(());
        }
        #[cfg(unix)]
        let delta = snapshot
            .as_ref()
            .and_then(|s| s.delta.as_ref().map(|plan| (plan.clone(), s.skipped_delta(plan))));
        #[cfg(not(unix))]
        let delta: Option<(std::sync::Arc<adapters::scan_cache::ScanPlan>, (u32, u32))> = None;
        #[cfg(unix)]
        let target_version = if single_session
            && source_id == "codex"
            && self.path_excluder.is_none()
            && !self.options.usage_only
            && !self.options.force
            && matches!(self.options.scope, ProjectScope::Global)
        {
            Some(snapshot::data_version(&self.store.conn)?)
        } else {
            None
        };
        let (scan_plan, mut context) = if let Some((plan, _)) = &delta {
            (Some(plan.clone()), self.load_context_for(source_id, Some(&plan.changed_sources))?)
        } else {
            (self.prepare_scan_plan(source_id)?, self.load_adapter_sync_context(source_id)?)
        };
        #[cfg(unix)]
        let target = snapshot::Target::load(self, &mut context, target_version)?;
        if let Some(plan) = &scan_plan {
            context = context.with_scan_plan(plan.clone());
        }
        #[cfg(unix)]
        if let Some(snapshot) = &snapshot {
            snapshot.apply_changes(source_id, &mut context);
        }
        if source_id == "codex"
            && !self.options.force
            && !self.options.usage_only
            && (single_session || delta.is_some())
        {
            context.rollout_cache = Some(std::rc::Rc::new(self.rollout_cache(&context)?));
        }
        let rollouts = context.rollout_cache.clone();
        let (mut existing, repo_backfill) =
            self.resolve_existing_state_parts(context.clone_parts())?;
        #[cfg(unix)]
        let additions_only = delta.is_some() && existing.meta.is_empty();
        let settings = self.scan_settings(label);
        let mut streamed = 0;
        let mut sink_error = None;
        let scan = {
            let mut sink = |raw| {
                if sink_error.is_some() {
                    anyhow::bail!("{label} sync stopped after a write failure");
                }
                self.progress.indexing(label, streamed, None);
                let rollout = rollouts.as_ref().and_then(|c| c.pending.take());
                match self.process_parsed_session(
                    source_id,
                    raw,
                    &mut existing,
                    &mut purged_excluded_ids,
                    rollout,
                ) {
                    Ok(()) => {
                        streamed += 1;
                        Ok(())
                    }
                    Err(error) => {
                        sink_error = Some(error);
                        anyhow::bail!("{label} sync stopped after a write failure")
                    }
                }
            };
            adapter.scan(&context.with_session_sink(&mut sink), settings)
        };
        if let Some(error) = sink_error {
            return Err(error);
        }
        let Some(scan_result) = self.finish_scan(label, scan, streamed)? else {
            if streamed > 0 {
                self.record_source_run(
                    label,
                    started,
                    touched_before,
                    out_of_scope_before,
                    streamed,
                    Default::default(),
                );
            }
            return Ok(());
        };
        let adapters::SyncScanOutput {
            scan: adapters::SyncScanResult { sessions: raw_sessions, stats: scan, observations },
            reconcile,
        } = scan_result;

        let mut scan = scan;
        if let Some((_, (candidates, skipped))) = &delta {
            scan.candidates += candidates;
            scan.rejected_before_parse += candidates;
            scan.skipped_sessions += skipped;
            self.stats.skipped += skipped;
        }
        let found = streamed + raw_sessions.len();
        for (done, raw) in (streamed..).zip(raw_sessions) {
            self.progress.indexing(label, done, Some(found));
            self.process_raw_session(source_id, raw, &mut existing, &mut purged_excluded_ids)?;
        }
        self.write_repo_backfill(source_id, repo_backfill, &existing)?;
        self.apply_source_observations(source_id, &observations, &mut existing)?;
        if let Some(matcher) = &self.path_excluder {
            let n = delete_excluded_sessions_for_source(
                &self.store,
                source_id,
                matcher,
                &self.options.scope,
                self.options.target_session.as_deref(),
                &mut purged_excluded_ids,
            )?;
            self.stats.excluded_out += n;
        }
        for source_id in &purged_excluded_ids {
            existing.remove(source_id);
        }
        #[cfg(unix)]
        let complete = scan.unstable_sessions == 0
            && !matches!(
                reconcile,
                Some(
                    adapters::ReconcilePlan::PartialInventory(_)
                        | adapters::ReconcilePlan::UnavailableInventory(_)
                )
            )
            && scan_plan
                .as_ref()
                .is_none_or(|plan| plan.dirty_sources.lock().is_ok_and(|s| s.is_empty()));
        #[cfg(unix)]
        if complete
            && let (Some(target), Some(id)) = (target, self.options.target_session.as_deref())
            && let Err(err) = target.save(&self.store.conn, source_id, id, found == 1)
        {
            tracing::debug!(source_id, "could not save session signature: {err}");
        }
        if !single_session && delta.is_none() {
            self.reconcile_source(source_id, label, reconcile, &mut existing)?;
        }

        if let Some(plan) = scan_plan
            && plan.issues.is_empty()
        {
            if delta.is_none() {
                self.store.save_scan_plan(source_id, &plan)?;
            } else {
                self.store.update_scan_files(source_id, &plan)?;
            }
        }
        #[cfg(unix)]
        if complete
            && let Some(snapshot) = snapshot
            && let Err(err) = snapshot.save(
                &self.store.conn,
                source_id,
                scan.candidates,
                scan.skipped_sessions.saturating_add(u32::try_from(found)?),
                scan.filtered_sessions,
                additions_only.then_some(&existing),
            )
        {
            tracing::debug!(source_id, "could not save scan snapshot: {err}");
        }
        self.record_source_run(label, started, touched_before, out_of_scope_before, found, scan);
        info!("{label} done");
        Ok(())
    }
}
