use std::collections::HashSet;

use super::{
    AdapterRun, BackfillPlan, EventBackfillReport, ExistingState, SyncJob, SyncStats,
    path_matches_scope, paths_match_excluded,
};
use crate::adapters;
use crate::db::store::{ParserStateMeta, SessionTopologyWrite};
use crate::sync_progress::format_elapsed;
use anyhow::{Context, Result};

impl SyncJob {
    fn backfill_report(&mut self) -> Result<&mut EventBackfillReport> {
        self.event_backfill.as_mut().context("event backfill is not active")
    }

    pub(super) fn sync_event_backfill_adapter(
        &mut self,
        adapter: &dyn adapters::SourceAdapter,
    ) -> Result<()> {
        let source = adapter.id();
        if !self.options.includes_source(source) {
            return Ok(());
        }
        if !self.config.is_source_enabled(source) {
            self.backfill_report()?.disabled.push(source.to_string());
            return Ok(());
        }
        if !adapters::source_supports_event_backfill(source) {
            self.backfill_report()?.unsupported_sources.push(source.to_string());
            return Ok(());
        }
        let context = self.load_adapter_sync_context(source)?;
        let mut paths = Vec::new();
        for path in context.session_paths() {
            if path_matches_scope(&self.options.scope, path, &mut self.repo_cache)?
                && !self.path_excluder.as_ref().is_some_and(|matcher| {
                    paths_match_excluded(
                        path.directory.as_deref(),
                        path.source_file_path.as_deref(),
                        matcher,
                    )
                })
            {
                paths.push(path);
            }
        }
        let scan = self.scan_sessions(adapter, adapter.label(), &context)?;
        let report = self.backfill_report()?;
        let Some(scan) = scan else {
            report.unavailable.push(source.to_string());
            report.unknown_original = report
                .unknown_original
                .checked_add(u32::try_from(paths.len())?)
                .ok_or_else(|| anyhow::anyhow!("too many unknown sessions"))?;
            return Ok(());
        };
        report.record_scan(source, &scan, paths);
        let mut existing = self.prepare_existing_state(source, context)?;
        for raw in scan.scan.sessions {
            if let Err(error) =
                self.process_raw_session(source, raw, &mut existing, &mut HashSet::new())
            {
                self.backfill_report()?.failed_writes += 1;
                if self.options.emit {
                    self.progress.eprintln(&format!("Event backfill failed for {source}: {error}"));
                }
            }
        }
        Ok(())
    }

    fn validate_event_anchors(
        &self,
        raw: &mut adapters::RawSession,
        existing: &ExistingState,
    ) -> Result<()> {
        if let Some(session) = existing.meta.get(&raw.source_id) {
            let stored = self.store.get_messages(&session.id)?;
            if stored.len() == raw.messages.len()
                && stored.iter().zip(&raw.messages).enumerate().all(|(index, (stored, parsed))| {
                    usize::try_from(stored.seq) == Ok(index)
                        && stored.role == parsed.role
                        && stored.content == parsed.content
                        && stored.timestamp == parsed.timestamp
                })
            {
                return Ok(());
            }
        }
        for event in &mut raw.events {
            event.message_seq = None;
        }
        for event in &mut raw.usage_events {
            event.message_seq = None;
        }
        Ok(())
    }

    pub(super) fn apply_backfill(
        &mut self,
        source_id: &str,
        raw: &mut adapters::RawSession,
        plan: BackfillPlan,
        existing: &mut ExistingState,
    ) -> Result<()> {
        if (plan.usage && raw.usage_events.iter().any(|event| event.message_seq.is_some()))
            || (plan.events && raw.events.iter().any(|event| event.message_seq.is_some()))
        {
            self.validate_event_anchors(raw, existing)?;
        }
        let id = raw.source_id.as_str();
        let source_updated_at = raw.source_updated_at();
        let mut reprocessed = false;
        let state = |parser_version| ParserStateMeta { parser_version, source_updated_at };
        if plan.usage
            && let Some(parser_version) = raw.usage_parser_version
            && self.store.persist_usage_events_for_existing_session_with_exclusions(
                source_id,
                id,
                &raw.usage_events,
                &raw.excluded_codex_usage,
                parser_version,
                source_updated_at,
            )?
        {
            existing.usage_meta.insert(id.to_string(), state(parser_version));
            reprocessed = true;
        }
        if plan.events
            && let Some(parser_version) = raw.event_parser_version
        {
            let invalidate_metadata = self.event_backfill.is_some() || self.options.usage_only;
            super::persist::clean_events(&mut raw.events);
            if self.store.persist_session_events_for_existing_session_with_metadata_invalidation(
                source_id,
                id,
                &raw.events,
                parser_version,
                source_updated_at,
                invalidate_metadata,
            )? {
                existing.event_meta.insert(id.to_string(), state(parser_version));
                reprocessed = true;
                if invalidate_metadata {
                    existing.metadata_meta.remove(id);
                }
            }
        }
        if plan.metadata
            && let Some(parser_version) = raw.metadata_parser_version
            && self.store.persist_topology_for_existing_session(
                source_id,
                id,
                &SessionTopologyWrite {
                    thread_role: raw.thread_role,
                    parents: &raw.parent_links,
                    parser_version: Some(parser_version),
                },
            )?
        {
            existing.metadata_meta.insert(id.to_string(), state(parser_version));
            reprocessed = true;
        }
        if self.event_backfill.is_none() {
            self.update_backfilled_fields(source_id, raw)?;
        }
        if reprocessed {
            self.stats.reprocessed_sessions += 1;
        }
        Ok(())
    }

    fn update_backfilled_fields(&self, source_id: &str, raw: &adapters::RawSession) -> Result<()> {
        if raw.custom_title.is_some() || raw.summary.is_some() || raw.duration_minutes.is_some() {
            use crate::ephemeral::strip_ephemeral_no_ingest;
            self.store.update_session_fields(
                source_id,
                &raw.source_id,
                raw.custom_title.as_deref().map(strip_ephemeral_no_ingest).as_deref(),
                raw.summary.as_deref().map(strip_ephemeral_no_ingest).as_deref(),
                raw.duration_minutes,
                None,
            )?;
        }
        Ok(())
    }

    fn report_adapter_breakdown(&self) {
        let runs = &self.adapter_runs;
        if runs.is_empty() {
            return;
        }

        println!();
        println!(
            "{:<6} {:>10} {:>14} {:>8} {:>8} {:>9} {:>8}",
            "Source", "candidates", "pre-parse rej", "parsed", "scoped", "touched", "ms"
        );
        for run in runs {
            println!(
                "{:<6} {:>10} {:>14} {:>8} {:>8} {:>9} {:>8}",
                run.label,
                run.scan.candidates,
                run.scan.rejected_before_parse,
                run.scan.parsed,
                run.out_of_scope,
                run.touched,
                run.elapsed_ms
            );
        }
        let total = |f: fn(&AdapterRun) -> u32| runs.iter().map(f).sum::<u32>();
        println!(
            "{:<6} {:>10} {:>14} {:>8} {:>8} {:>9} {:>8}",
            "total",
            total(|run| run.scan.candidates),
            total(|run| run.scan.rejected_before_parse),
            total(|run| run.scan.parsed),
            total(|run| run.out_of_scope),
            total(|run| run.touched),
            self.started.elapsed().as_millis()
        );
    }

    pub(super) fn report_progress(&self) -> Result<()> {
        if self.options.emit && self.scan_errors > 0 {
            println!(
                "Source scans failed: {}. Results cover readable sources only.",
                self.scan_errors
            );
        }
        if let Some(report) = &self.event_backfill {
            return report.finish(&self.stats, self.options.emit);
        }

        if self.options.verbose {
            self.report_verbose();
        } else if self.options.emit {
            let stats = &self.stats;
            let touched = self.stats.touched();
            let elapsed = format_elapsed(self.started.elapsed().as_millis());
            if self.options.force {
                println!(
                    "Reprocessed {touched} sessions, {} messages in {elapsed}",
                    stats.total_messages
                );
            } else if touched == 0 && self.scan_errors > 0 {
                println!("No changes indexed ({elapsed}).");
            } else if touched == 0 {
                println!("Up to date ({elapsed}).");
            } else {
                let backfill = match stats.reprocessed_sessions {
                    0 => String::new(),
                    n => format!("{n} backfilled, "),
                };
                println!(
                    "{} new, {} updated, {backfill}{} messages in {elapsed}",
                    stats.new_sessions, stats.updated_sessions, stats.total_messages
                );
            }
        }
        Ok(())
    }

    fn report_verbose(&self) {
        let stats = &self.stats;
        println!();
        if self.options.force {
            print!(
                "Force sync: {} new, {} updated, {} reprocessed, {} messages",
                stats.new_sessions,
                stats.updated_sessions,
                stats.reprocessed_sessions,
                stats.total_messages
            );
        } else {
            print!(
                "Sync: {} new, {} updated, {} unchanged, {} messages",
                stats.new_sessions, stats.updated_sessions, stats.skipped, stats.total_messages
            );
        }
        for (count, label) in [
            (stats.filtered_out, "outside configured time scope"),
            (stats.out_of_scope, "outside project scope"),
            (stats.excluded_out, "excluded by excluded_paths"),
        ] {
            if count > 0 {
                print!(", {count} {label}");
            }
        }
        println!();
        self.report_adapter_breakdown();
        println!(
            "Settings: sources [{}], time scope [{}]",
            self.labels
                .iter()
                .filter(|(id, _)| self.config.is_source_enabled(id))
                .map(|(_, label)| label.as_str())
                .collect::<Vec<_>>()
                .join(", "),
            self.config.sync_window.label()
        );
    }
}

impl EventBackfillReport {
    fn record_scan(
        &mut self,
        source: &str,
        scan: &adapters::SyncScanOutput,
        paths: Vec<&crate::db::store::SessionPath>,
    ) {
        let observed = scan
            .scan
            .sessions
            .iter()
            .map(|raw| raw.source_id.as_str())
            .chain(scan.scan.observations.iter().map(|observation| observation.source_id.as_str()))
            .collect::<HashSet<_>>();
        for path in paths {
            if observed.contains(path.source_id.as_str()) {
                continue;
            }
            let missing_record = matches!(&scan.reconcile, Some(adapters::ReconcilePlan::CompleteLiveSet(live)) if !live.contains(&path.source_id));
            let missing_path = path
                .source_file_path
                .as_deref()
                .is_some_and(|path| matches!(std::path::Path::new(path).try_exists(), Ok(false)));
            if missing_record || missing_path {
                self.missing_original += 1;
            } else {
                self.unknown_original += 1;
            }
        }
        self.scanned += scan.scan.stats.parsed;
        self.unstable += scan.scan.stats.unstable_sessions;
        if matches!(
            scan.reconcile,
            Some(
                adapters::ReconcilePlan::PartialInventory(_)
                    | adapters::ReconcilePlan::UnavailableInventory(_)
            )
        ) {
            self.unavailable.push(source.to_string());
        }
    }

    fn finish(&self, stats: &SyncStats, emit: bool) -> Result<()> {
        if emit {
            println!(
                "Event backfill {}: scanned={}, new={}, updated={}, unchanged={}, excluded={}, out_of_scope={}, no_events={}, unsupported_sessions={}, missing_original={}, unknown_original={}, unstable={}, failed_writes={}, parse_failures=unknown",
                if self.dry_run { "preview" } else { "finished" },
                self.scanned,
                stats.new_sessions,
                stats.reprocessed_sessions,
                stats.skipped,
                stats.excluded_out,
                stats.out_of_scope,
                self.no_events,
                self.unsupported_sessions,
                self.missing_original,
                self.unknown_original,
                self.unstable,
                self.failed_writes
            );
            for (label, sources) in [
                ("disabled", &self.disabled),
                ("unsupported", &self.unsupported_sources),
                ("unavailable", &self.unavailable),
            ] {
                if !sources.is_empty() {
                    println!("{label}: {}", sources.join(", "));
                }
            }
        }
        anyhow::ensure!(
            self.failed_writes == 0,
            "event backfill could not persist {} sessions",
            self.failed_writes
        );
        Ok(())
    }
}
