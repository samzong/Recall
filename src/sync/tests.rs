use super::scope::delete_excluded_sessions_for_source;
use super::{
    BackfillPlan, ExistingSessionAction, SyncJob, SyncRunOptions, decide_existing_session_action,
    raw_session_metadata_changed,
};
use crate::adapters::file_scan::{self, FileScanEntry};
use crate::adapters::{
    AdapterSyncContext, InventoryIssue, RawMessage, RawSession, ReconcilePlan, ResumeCommand,
    ScanSettings, SourceAdapter, SourceObservation, SyncScanOutput, SyncScanResult,
};
use crate::config::AppConfig;
use crate::db::{
    search::RepoFilter,
    store::{SessionPath, Store},
};
use crate::project_scope::ProjectScope;
use crate::types::{Message, Role, Session};
use std::collections::HashSet;
use std::path::PathBuf;

struct StaticAdapter {
    updated_at: i64,
    messages: &'static [&'static str],
    source_file_path: Option<&'static str>,
    optimized: bool,
}

struct FailingAdapter;

struct ReconcileAdapter {
    plan: ReconcilePlan,
    include_session: bool,
}

struct ObservationAdapter {
    directory: Option<&'static str>,
    include_session: bool,
    failing_path: Option<PathBuf>,
}

impl SourceAdapter for FailingAdapter {
    fn id(&self) -> &str {
        "test"
    }

    fn label(&self) -> &str {
        "Test"
    }

    fn scan(&self, _: &AdapterSyncContext, _: ScanSettings) -> anyhow::Result<SyncScanOutput> {
        anyhow::bail!("injected scan failure")
    }

    fn resume_command(&self, _source_id: &str) -> Option<ResumeCommand> {
        None
    }
}

impl SourceAdapter for ReconcileAdapter {
    fn id(&self) -> &str {
        "test"
    }

    fn label(&self) -> &str {
        "Test"
    }

    fn scan(&self, _: &AdapterSyncContext, _: ScanSettings) -> anyhow::Result<SyncScanOutput> {
        let sessions = if self.include_session {
            vec![RawSession::search_only(
                "new",
                None,
                1_000,
                Some(2_000),
                None,
                vec![RawMessage {
                    role: Role::User,
                    content: "new".to_string(),
                    timestamp: Some(2_000),
                    ..Default::default()
                }],
            )]
        } else {
            Vec::new()
        };
        let mut output = SyncScanOutput::from_sessions(sessions);
        output.reconcile = Some(self.plan.clone());
        Ok(output)
    }

    fn resume_command(&self, _source_id: &str) -> Option<ResumeCommand> {
        None
    }
}

impl SourceAdapter for ObservationAdapter {
    fn id(&self) -> &str {
        "test"
    }

    fn label(&self) -> &str {
        "Test"
    }

    fn scan(
        &self,
        context: &AdapterSyncContext,
        settings: ScanSettings,
    ) -> anyhow::Result<SyncScanOutput> {
        if let Some(path) = &self.failing_path {
            let entry = FileScanEntry {
                session_id: "observed".to_string(),
                stat_target: path.clone(),
                directory: None,
            };
            let scan = file_scan::run_file_scan_with_options(
                context,
                settings.since_ts,
                Default::default(),
                vec![entry],
                |_, _| anyhow::bail!("injected parse failure"),
            )?;
            return Ok(scan.into());
        }
        let sessions = if self.include_session {
            vec![RawSession::search_only(
                "new",
                self.directory.map(str::to_string),
                1_000,
                Some(2_000),
                None,
                vec![RawMessage {
                    role: Role::User,
                    content: "new".to_string(),
                    timestamp: Some(2_000),
                    ..Default::default()
                }],
            )]
        } else {
            Vec::new()
        };
        Ok(SyncScanResult {
            sessions,
            observations: vec![SourceObservation {
                source_id: "observed".to_string(),
                source_file_path: Some("/tmp/observed.jsonl".to_string()),
            }],
            ..Default::default()
        }
        .into())
    }

    fn resume_command(&self, _source_id: &str) -> Option<ResumeCommand> {
        None
    }
}

impl SourceAdapter for StaticAdapter {
    fn id(&self) -> &str {
        "test"
    }

    fn label(&self) -> &str {
        "Test"
    }

    fn scan(
        &self,
        _: &AdapterSyncContext,
        settings: ScanSettings,
    ) -> anyhow::Result<SyncScanOutput> {
        let messages = self
            .messages
            .iter()
            .enumerate()
            .map(|(seq, content)| RawMessage {
                role: Role::User,
                content: (*content).to_string(),
                timestamp: Some(self.updated_at + i64::try_from(seq).unwrap()),
                ..Default::default()
            })
            .collect();
        let mut raw =
            RawSession::search_only("raw1", None, 1_000, Some(self.updated_at), None, messages);
        raw.source_file_path = self.source_file_path.map(str::to_string);
        let sessions = vec![raw];
        if !self.optimized || settings.force {
            return Ok(SyncScanOutput::from_sessions(sessions));
        }
        Ok(SyncScanResult { sessions, ..Default::default() }.into())
    }

    fn resume_command(&self, _source_id: &str) -> Option<ResumeCommand> {
        None
    }
}

struct StreamingAdapter {
    dir: PathBuf,
    fail_second: bool,
}

impl SourceAdapter for StreamingAdapter {
    fn id(&self) -> &str {
        "test"
    }

    fn label(&self) -> &str {
        "Test"
    }

    fn scan(
        &self,
        context: &AdapterSyncContext,
        settings: ScanSettings,
    ) -> anyhow::Result<SyncScanOutput> {
        let entries = ["a", "b"].map(|id| {
            let stat_target = self.dir.join(id);
            std::fs::write(&stat_target, id).unwrap();
            FileScanEntry { session_id: id.to_string(), stat_target, directory: None }
        });
        let scan = file_scan::run_file_scan_with_options(
            context,
            settings.since_ts,
            file_scan::FileScanOptions { stream_sessions: true, ..Default::default() },
            entries,
            |entry, mtime_ms| {
                if self.fail_second && entry.session_id == "b" {
                    anyhow::bail!("injected parse failure");
                }
                Ok(Some(RawSession::search_only(
                    &entry.session_id,
                    None,
                    1_000,
                    Some(mtime_ms),
                    None,
                    vec![RawMessage {
                        role: Role::User,
                        content: entry.session_id.clone(),
                        timestamp: Some(mtime_ms),
                        ..Default::default()
                    }],
                )))
            },
        )?;
        assert!(scan.sessions.is_empty());
        Ok(SyncScanOutput {
            scan,
            reconcile: Some(ReconcilePlan::CompleteLiveSet(HashSet::from([
                "a".to_string(),
                "b".to_string(),
            ]))),
        })
    }

    fn resume_command(&self, _source_id: &str) -> Option<ResumeCommand> {
        None
    }
}

fn matcher(pattern: &str) -> globset::GlobSet {
    let mut builder = globset::GlobSetBuilder::new();
    builder.add(globset::Glob::new(pattern).unwrap());
    builder.build().unwrap()
}

fn session(id: &str, source: &str, source_id: &str) -> Session {
    Session {
        source: source.to_string(),
        source_id: source_id.to_string(),
        title: "t".to_string(),
        updated_at: Some(1),
        ..crate::types::test_support::session(id)
    }
}

fn single_session_job(adapters: &[Box<dyn SourceAdapter>], target: &str) -> SyncJob {
    let mut job = global_job(adapters);
    job.config.sync_window = crate::config::SyncWindow::Today;
    SyncJob::new(
        SyncRunOptions { target_session: Some(target.to_string()), ..job.options },
        job.store,
        job.config,
        adapters,
    )
    .unwrap()
}

fn global_job(adapters: &[Box<dyn SourceAdapter>]) -> SyncJob {
    SyncJob::new(
        SyncRunOptions::new(ProjectScope::Global),
        Store::open_in_memory().unwrap(),
        AppConfig::default(),
        adapters,
    )
    .unwrap()
}

#[test]
fn usage_only_never_refreshes_existing_session() {
    let mut options = SyncRunOptions::new(ProjectScope::Global);
    options.usage_only = true;
    for usage in [true, false] {
        let plan = BackfillPlan { usage, events: true, metadata: true };
        let expected = if usage {
            ExistingSessionAction::BackfillOnly(BackfillPlan {
                usage,
                events: false,
                metadata: false,
            })
        } else {
            ExistingSessionAction::Skip
        };
        assert_eq!(decide_existing_session_action(&options, true, plan), expected);
    }
}

#[test]
fn usage_only_can_backfill_events_without_refresh() {
    let mut options = SyncRunOptions::new(ProjectScope::Global);
    options.usage_only = true;
    options.backfill_events = true;
    for usage in [false, true] {
        let plan = BackfillPlan { usage, events: true, metadata: false };
        assert_eq!(
            decide_existing_session_action(&options, true, plan),
            ExistingSessionAction::BackfillOnly(plan)
        );
    }
    for (old_texts, expected_anchor) in [
        (vec!["question", "tool payload", "answer"], None),
        (vec!["question", "different answer"], None),
        (vec!["question", "answer"], Some(1)),
    ] {
        for backfill_events in [false, true] {
            let mut job = global_job(&[]);
            job.options.usage_only = true;
            job.options.backfill_events = backfill_events;
            let mut old = session("anchor-test", "test", "raw1");
            old.message_count = u32::try_from(old_texts.len()).unwrap();
            job.store.insert_session(&old).unwrap();
            job.store
                .insert_messages(
                    &old_texts
                        .iter()
                        .enumerate()
                        .map(|(index, text)| Message {
                            session_id: old.id.clone(),
                            role: if index == 0 { Role::User } else { Role::Assistant },
                            content: text.to_string(),
                            timestamp: Some(1),
                            seq: u32::try_from(index).unwrap(),
                            ..Default::default()
                        })
                        .collect::<Vec<_>>(),
                )
                .unwrap();
            let make_raw = || {
                let event = crate::adapters::events::tool_call_event(
                    crate::adapters::events::EventContext {
                        event_seq: 0,
                        timestamp: Some(1),
                        source_path: Some("native.jsonl".to_string()),
                        source_event_id: Some("native-record".to_string()),
                        message_seq: Some(1),
                        parser_version: 2,
                    },
                    "Edit".to_string(),
                    Some(&serde_json::json!({"file_path": "a.rs"})),
                );
                let usage = crate::types::RawUsageEvent {
                    message_seq: Some(1),
                    timestamp: 1,
                    model: "model".to_string(),
                    provider: "provider".to_string(),
                    input_tokens: 10,
                    output_tokens: 2,
                    token_source: crate::types::TokenSource::Observed,
                    parser_version: 2,
                    source_path: Some("native.jsonl".to_string()),
                    ..crate::types::test_support::usage_event("usage-1")
                };
                let mut raw = RawSession::search_only(
                    "raw1",
                    None,
                    0,
                    Some(1),
                    None,
                    vec![
                        RawMessage {
                            role: Role::User,
                            content: "question".to_string(),
                            timestamp: Some(1),
                            ..Default::default()
                        },
                        RawMessage {
                            role: Role::Assistant,
                            content: "answer".to_string(),
                            timestamp: Some(1),
                            ..Default::default()
                        },
                    ],
                )
                .with_usage(vec![usage], 2)
                .with_events(vec![event], 2);
                raw.metadata_parser_version = Some(1);
                raw.refresh_session_on_metadata_backfill = true;
                raw
            };
            let context = job.load_adapter_sync_context("test").unwrap();
            let mut existing = job.prepare_existing_state("test", context).unwrap();
            job.process_raw_session("test", make_raw(), &mut existing, &mut HashSet::new())
                .unwrap();
            assert_eq!(
                job.store
                    .get_messages(&old.id)
                    .unwrap()
                    .iter()
                    .map(|message| message.content.as_str())
                    .collect::<Vec<_>>(),
                old_texts
            );
            assert_eq!(
                job.store.list_usage_events_for_session(&old.id).unwrap()[0].message_seq,
                expected_anchor
            );
            let events = job.store.list_session_events_for_session(&old.id).unwrap();
            if backfill_events {
                assert_eq!(events[0].message_seq, expected_anchor);
                assert_eq!(events[0].source_event_id.as_deref(), Some("native-record"));
            } else {
                assert!(events.is_empty());
            }
            job.options.usage_only = false;
            job.process_raw_session("test", make_raw(), &mut existing, &mut HashSet::new())
                .unwrap();
            assert_eq!(
                job.store
                    .get_messages(&old.id)
                    .unwrap()
                    .iter()
                    .map(|message| message.content.as_str())
                    .collect::<Vec<_>>(),
                vec!["question", "answer"]
            );
            assert_eq!(
                job.store.list_session_events_for_session(&old.id).unwrap()[0].message_seq,
                Some(1)
            );
            assert_eq!(
                job.store.list_usage_events_for_session(&old.id).unwrap()[0].message_seq,
                Some(1)
            );
        }
    }
}

#[test]
fn event_backfill_rolls_back_when_metadata_invalidation_fails() {
    for usage_only in [false, true] {
        let mut job = global_job(&[]);
        job.store.insert_session(&session("atomic", "test", "atomic")).unwrap();
        job.store
            .conn
            .execute_batch(
                "UPDATE sessions SET metadata_parser_version = 1;
             CREATE TRIGGER fail_meta_invalidation
             BEFORE UPDATE OF metadata_parser_version ON sessions
             WHEN NEW.metadata_parser_version IS NULL
             BEGIN SELECT RAISE(ABORT, 'injected metadata invalidation failure'); END;",
            )
            .unwrap();
        job.options.usage_only = usage_only;
        if !usage_only {
            job.event_backfill = Some(super::EventBackfillReport::default());
        }
        let context = job.load_adapter_sync_context("test").unwrap();
        let mut existing = job.prepare_existing_state("test", context).unwrap();
        let mut raw = RawSession::search_only("atomic", None, 0, Some(1), None, Vec::new())
            .with_events(vec![crate::types::test_support::session_event("file_write")], 2);
        let plan = BackfillPlan { usage: false, events: true, metadata: false };
        assert!(job.apply_backfill("test", &mut raw, plan, &mut existing).is_err());
        assert!(job.store.event_state_meta_map("test").unwrap().is_empty());
        assert!(job.store.list_session_events_for_session("atomic").unwrap().is_empty());
        assert!(existing.event_meta.is_empty());
        assert!(existing.metadata_meta.contains_key("atomic"));
        assert!(job.store.metadata_state_meta_map("test").unwrap().contains_key("atomic"));
        job.store.conn.execute_batch("DROP TRIGGER fail_meta_invalidation").unwrap();
        job.apply_backfill("test", &mut raw, plan, &mut existing).unwrap();
        assert_eq!(job.store.event_state_meta_map("test").unwrap()["atomic"].parser_version, 2);
        assert_eq!(job.store.list_session_events_for_session("atomic").unwrap().len(), 1);
        assert_eq!(existing.event_meta["atomic"].parser_version, 2);
        assert!(existing.metadata_meta.is_empty());
        assert!(job.store.metadata_state_meta_map("test").unwrap().is_empty());
    }
}

#[test]
fn event_maintenance_preserves_discussions_and_is_resumable() {
    struct HistoryAdapter;
    impl SourceAdapter for HistoryAdapter {
        fn id(&self) -> &str {
            "claude-code"
        }
        fn label(&self) -> &str {
            "Claude Code"
        }
        fn scan(
            &self,
            _: &AdapterSyncContext,
            settings: ScanSettings,
        ) -> anyhow::Result<SyncScanOutput> {
            assert_eq!(settings.since_ts, None);
            assert!(settings.include_events);
            let sessions: Vec<_> = ["existing", "new", "excluded"]
                .into_iter()
                .map(|id| {
                    let mut raw = RawSession::search_only(
                        id,
                        Some(format!("/work/{id}")),
                        0,
                        Some(1),
                        None,
                        vec![RawMessage {
                            role: Role::User,
                            content: "native discussion".to_string(),
                            timestamp: Some(1),
                            ..Default::default()
                        }],
                    );
                    raw.custom_title = Some("native title".to_string());
                    raw.thread_role = Some(crate::types::ThreadRole::Subagent);
                    raw.parent_links = vec![crate::types::ParentLink {
                        relation: crate::types::ParentRelation::Spawn,
                        source: "claude-code".into(),
                        source_id: "parent".into(),
                        parent_action_id: None,
                    }];
                    raw.metadata_parser_version = Some(1);
                    raw.source_file_path = Some(format!("/native/{id}"));
                    raw.with_events(
                        vec![crate::adapters::events::tool_call_event(
                            crate::adapters::events::EventContext {
                                event_seq: 0,
                                timestamp: Some(1),
                                source_path: Some(format!("/native/{id}")),
                                source_event_id: Some("record".to_string()),
                                message_seq: Some(0),
                                parser_version: 2,
                            },
                            "Edit".to_string(),
                            Some(&serde_json::json!({"file_path":"a.rs"})),
                        )],
                        2,
                    )
                })
                .collect();
            Ok(SyncScanOutput {
                reconcile: Some(ReconcilePlan::CompleteLiveSet(
                    sessions.iter().map(|raw| raw.source_id.clone()).collect(),
                )),
                scan: SyncScanResult {
                    sessions,
                    stats: crate::adapters::SyncScanStats { parsed: 3, ..Default::default() },
                    observations: Vec::new(),
                },
            })
        }

        fn resume_command(&self, _: &str) -> Option<ResumeCommand> {
            None
        }
    }

    let adapters: Vec<Box<dyn SourceAdapter>> = vec![Box::new(HistoryAdapter)];
    let mut job = global_job(&adapters);
    job.options.usage_only = true;
    job.options.backfill_events = true;
    job.since_ts = None;
    job.path_excluder = Some(matcher("/work/excluded"));
    for id in ["existing", "missing", "excluded"] {
        let mut old = session(id, "claude-code", id);
        old.directory = Some(format!("/work/{id}"));
        old.source_file_path = Some(format!("/old/{id}"));
        old.is_import = true;
        old.message_count = 1;
        job.store.insert_session(&old).unwrap();
        job.store
            .insert_messages(&[Message {
                session_id: id.to_string(),
                role: Role::User,
                content: "stored discussion".to_string(),
                timestamp: Some(1),
                seq: 0,
                ..Default::default()
            }])
            .unwrap();
    }
    let usage = crate::types::RawUsageEvent {
        message_seq: Some(0),
        timestamp: 1,
        model: "model".to_string(),
        provider: "provider".to_string(),
        input_tokens: 10,
        output_tokens: 2,
        token_source: crate::types::TokenSource::Observed,
        ..crate::types::test_support::usage_event("usage")
    };
    job.store
        .persist_usage_events_for_existing_session("claude-code", "existing", &[usage], 1, Some(1))
        .unwrap();
    job.event_backfill = Some(super::EventBackfillReport { dry_run: true, ..Default::default() });
    job.run_with(&adapters, None).unwrap();
    assert_eq!(
        (job.stats.new_sessions, job.stats.reprocessed_sessions, job.stats.excluded_out),
        (1, 1, 1)
    );
    assert_eq!(job.event_backfill.as_ref().unwrap().missing_original, 1);
    assert!(job.store.list_session_events_for_session("existing").unwrap().is_empty());
    assert!(!job.store.session_meta_map("claude-code").unwrap().contains_key("new"));
    job.stats = Default::default();
    job.event_backfill = Some(super::EventBackfillReport::default());
    job.run_with(&adapters, None).unwrap();
    assert_eq!(
        (job.stats.new_sessions, job.stats.reprocessed_sessions, job.stats.excluded_out),
        (1, 1, 1)
    );
    for id in ["existing", "missing", "excluded"] {
        let stored = job.store.get_session_by_id(id).unwrap().unwrap();
        assert!(stored.is_import);
        assert_eq!(stored.title, "t");
        assert_eq!(stored.source_file_path.as_deref(), Some(format!("/old/{id}").as_str()));
        assert_eq!(job.store.get_messages(id).unwrap()[0].content, "stored discussion");
    }
    let events = job.store.list_session_events_for_session("existing").unwrap();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].message_seq, None);
    assert_eq!(job.store.list_usage_events_for_session("existing").unwrap()[0].input_tokens, 10);
    let new_id = job.store.session_meta_map("claude-code").unwrap()["new"].id.clone();
    assert_eq!(job.store.get_messages(&new_id).unwrap()[0].content, "native discussion");
    assert_eq!(job.store.list_session_events_for_session(&new_id).unwrap()[0].message_seq, Some(0));
    assert!(job.store.list_usage_events_for_session(&new_id).unwrap().is_empty());
    let role: String = job
        .store
        .conn
        .query_row("SELECT thread_role FROM sessions WHERE id = ?1", [&new_id], |row| row.get(0))
        .unwrap();
    assert_eq!(role, "subagent");
    let links = job.store.session_topology(&new_id).unwrap();
    assert_eq!(links.parents.len(), 1);
    assert_eq!(links.parents[0].source_id, "parent");
    job.stats = Default::default();
    job.event_backfill = Some(super::EventBackfillReport::default());
    job.run_with(&adapters, None).unwrap();
    assert_eq!(
        (job.stats.new_sessions, job.stats.reprocessed_sessions, job.stats.skipped),
        (0, 0, 2)
    );
    assert_eq!(job.store.list_session_events_for_session("existing").unwrap().len(), 1);
}

#[test]
fn full_sync_backfills_metadata_only_when_topology_parser_advances() {
    let mut options = SyncRunOptions::new(ProjectScope::Global);
    let plan = BackfillPlan { usage: false, events: false, metadata: true };
    assert_eq!(
        decide_existing_session_action(&options, false, plan),
        ExistingSessionAction::BackfillOnly(plan)
    );
    options.usage_only = true;
    assert_eq!(decide_existing_session_action(&options, false, plan), ExistingSessionAction::Skip);
}

struct TwoProjectAdapter;

impl SourceAdapter for TwoProjectAdapter {
    fn id(&self) -> &str {
        "test"
    }

    fn label(&self) -> &str {
        "Test"
    }

    fn scan(&self, _: &AdapterSyncContext, _: ScanSettings) -> anyhow::Result<SyncScanOutput> {
        let message = |content: &str| RawMessage {
            role: Role::User,
            content: content.to_string(),
            timestamp: Some(1_000),
            ..Default::default()
        };
        Ok(SyncScanOutput::from_sessions(vec![
            RawSession::search_only(
                "inside",
                Some("/repo/root/nested".to_string()),
                1_000,
                Some(2_000),
                None,
                vec![message("inside")],
            ),
            RawSession::search_only(
                "outside",
                Some("/elsewhere".to_string()),
                1_000,
                Some(2_000),
                None,
                vec![message("outside")],
            ),
        ]))
    }

    fn resume_command(&self, _source_id: &str) -> Option<ResumeCommand> {
        None
    }
}

fn scoped_job(scope: ProjectScope) -> (SyncJob, Vec<Box<dyn SourceAdapter>>) {
    let adapters: Vec<Box<dyn SourceAdapter>> = vec![Box::new(TwoProjectAdapter)];
    let job = SyncJob::new(
        SyncRunOptions::new(scope),
        Store::open_in_memory().unwrap(),
        AppConfig::default(),
        &adapters,
    )
    .unwrap();
    (job, adapters)
}

fn synced_source_ids(job: &SyncJob) -> Vec<String> {
    let mut ids = job
        .store
        .session_paths_for_source("test")
        .unwrap()
        .into_iter()
        .map(|path| path.source_id)
        .collect::<Vec<_>>();
    ids.sort();
    ids
}

#[test]
fn scoped_sync_writes_only_sessions_inside_the_scope() {
    let (mut job, adapters) = scoped_job(ProjectScope::Directory("/repo/root".to_string()));

    job.run_with(&adapters, None).unwrap();

    assert_eq!(synced_source_ids(&job), vec!["inside".to_string()]);
    assert_eq!(job.stats.out_of_scope, 1);
}

#[test]
fn scoped_sync_leaves_sessions_outside_the_scope_untouched() {
    let (mut job, adapters) = scoped_job(ProjectScope::Directory("/repo/root".to_string()));
    let mut existing = session("s-outside", "test", "outside");
    existing.directory = Some("/elsewhere".to_string());
    existing.message_count = 7;
    job.store.insert_session(&existing).unwrap();

    job.run_with(&adapters, None).unwrap();

    assert_eq!(job.store.session_meta("test", "outside").unwrap(), Some((Some(1), 7)));
}

#[test]
fn repo_identity_backfill_waits_for_successful_scan() {
    let repo = tempfile::tempdir().unwrap();
    for args in [
        &["init", "-q"][..],
        &["remote", "add", "origin", "https://github.com/acme/widget.git"][..],
    ] {
        assert!(
            std::process::Command::new("git")
                .args(args)
                .current_dir(repo.path())
                .status()
                .unwrap()
                .success()
        );
    }
    let directory = repo.path().to_str().unwrap().to_string();
    let repo_slug = |job: &SyncJob| {
        job.store.session_paths_for_source("test").unwrap().pop().unwrap().repo_slug
    };

    let failing: Vec<Box<dyn SourceAdapter>> = vec![Box::new(FailingAdapter)];
    let mut job = global_job(&failing);
    let mut stored = session("stale", "test", "stale");
    stored.directory = Some(directory);
    job.store.insert_session(&stored).unwrap();

    job.run_with(&failing, None).unwrap();
    assert_eq!(repo_slug(&job), None);

    let succeeding: Vec<Box<dyn SourceAdapter>> = vec![Box::new(ReconcileAdapter {
        plan: ReconcilePlan::PartialInventory(Vec::new()),
        include_session: false,
    })];
    job.run_with(&succeeding, None).unwrap();
    assert!(repo_slug(&job).is_some());
}

#[test]
fn failed_file_parse_does_not_apply_source_observation() {
    let file = tempfile::NamedTempFile::new().unwrap();
    let adapters: Vec<Box<dyn SourceAdapter>> = vec![Box::new(ObservationAdapter {
        directory: None,
        include_session: false,
        failing_path: Some(file.path().to_path_buf()),
    })];
    let mut job = global_job(&adapters);
    let mut imported = session("imported", "test", "observed");
    imported.is_import = true;
    job.store.insert_session(&imported).unwrap();

    job.run_with(&adapters, None).unwrap();

    let stored = job.store.list_recent_sessions(10).unwrap().pop().unwrap();
    assert!(stored.is_import);
    assert!(stored.source_file_path.is_none());
}

#[test]
fn successful_skipped_observation_updates_path_and_clears_import_marker() {
    let adapters: Vec<Box<dyn SourceAdapter>> = vec![Box::new(ObservationAdapter {
        directory: None,
        include_session: false,
        failing_path: None,
    })];
    let mut job = global_job(&adapters);
    let mut imported = session("imported", "test", "observed");
    imported.is_import = true;
    job.store.insert_session(&imported).unwrap();

    job.run_with(&adapters, None).unwrap();

    let stored = job.store.list_recent_sessions(10).unwrap().pop().unwrap();
    assert!(!stored.is_import);
    assert_eq!(stored.source_file_path.as_deref(), Some("/tmp/observed.jsonl"));
}

#[test]
fn scoped_observation_without_directory_uses_stored_session_scope() {
    let scopes = [
        ProjectScope::Directory("/repo/root".to_string()),
        ProjectScope::Repository {
            filter: RepoFilter::Name("unmatched".to_string()),
            local_root: Some("/repo/root".to_string()),
        },
    ];
    for scope in scopes {
        let adapters: Vec<Box<dyn SourceAdapter>> = vec![Box::new(ObservationAdapter {
            directory: None,
            include_session: false,
            failing_path: None,
        })];
        let (mut job, _) = scoped_job(scope);
        let mut imported = session("imported", "test", "observed");
        imported.directory = Some("/repo/root/project".to_string());
        imported.is_import = true;
        job.store.insert_session(&imported).unwrap();

        job.run_with(&adapters, None).unwrap();

        let stored = job.store.list_recent_sessions(10).unwrap().pop().unwrap();
        assert!(!stored.is_import);
        assert_eq!(stored.source_file_path.as_deref(), Some("/tmp/observed.jsonl"));
    }
}

#[test]
fn skipped_observation_applies_path_exclusion_after_success() {
    let adapters: Vec<Box<dyn SourceAdapter>> = vec![Box::new(ObservationAdapter {
        directory: None,
        include_session: false,
        failing_path: None,
    })];
    let config =
        AppConfig { excluded_paths: vec!["**/observed.jsonl".to_string()], ..Default::default() };
    let mut job = SyncJob::new(
        SyncRunOptions::new(ProjectScope::Global),
        Store::open_in_memory().unwrap(),
        config,
        &adapters,
    )
    .unwrap();
    job.store.insert_session(&session("existing", "test", "observed")).unwrap();

    job.run_with(&adapters, None).unwrap();

    assert!(job.store.session_meta("test", "observed").unwrap().is_none());
}

#[test]
fn out_of_scope_observation_does_not_update_existing_session() {
    let adapters: Vec<Box<dyn SourceAdapter>> = vec![Box::new(ObservationAdapter {
        directory: Some("/elsewhere"),
        include_session: false,
        failing_path: None,
    })];
    let (mut job, _) = scoped_job(ProjectScope::Directory("/repo/root".to_string()));
    let mut imported = session("imported", "test", "observed");
    imported.directory = Some("/elsewhere".to_string());
    imported.is_import = true;
    job.store.insert_session(&imported).unwrap();

    job.run_with(&adapters, None).unwrap();

    let stored = job.store.list_recent_sessions(10).unwrap().pop().unwrap();
    assert!(stored.is_import);
    assert!(stored.source_file_path.is_none());
}

#[test]
fn session_processing_failure_does_not_apply_source_observation() {
    let adapters: Vec<Box<dyn SourceAdapter>> = vec![Box::new(ObservationAdapter {
        directory: None,
        include_session: true,
        failing_path: None,
    })];
    let mut job = global_job(&adapters);
    let mut imported = session("imported", "test", "observed");
    imported.is_import = true;
    job.store.insert_session(&imported).unwrap();
    job.store.conn.execute("DROP TABLE messages", []).unwrap();

    assert!(job.run_with(&adapters, None).is_err());

    let stored = job.store.list_recent_sessions(10).unwrap().pop().unwrap();
    assert!(stored.is_import);
    assert!(stored.source_file_path.is_none());
}

#[test]
fn complete_live_set_deletes_only_stale_sessions() {
    for force in [false, true] {
        let adapters: Vec<Box<dyn SourceAdapter>> = vec![Box::new(ReconcileAdapter {
            plan: ReconcilePlan::CompleteLiveSet(HashSet::from(["keep".to_string()])),
            include_session: false,
        })];
        let (mut job, _) = scoped_job(ProjectScope::Global);
        job.options.force = force;
        job.store.insert_session(&session("keep", "test", "keep")).unwrap();
        job.store.insert_session(&session("stale", "test", "stale")).unwrap();

        job.run_with(&adapters, None).unwrap();

        assert!(job.store.session_meta("test", "keep").unwrap().is_some());
        assert!(job.store.session_meta("test", "stale").unwrap().is_none());
    }
}

#[test]
fn complete_exact_tombstone_deletes_owned_session() {
    let adapters: Vec<Box<dyn SourceAdapter>> = vec![Box::new(ReconcileAdapter {
        plan: ReconcilePlan::ExactTombstones(HashSet::from(["subagent".to_string()])),
        include_session: false,
    })];
    let (mut job, _) = scoped_job(ProjectScope::Global);
    job.store.insert_session(&session("subagent", "test", "subagent")).unwrap();

    job.run_with(&adapters, None).unwrap();

    assert!(job.store.session_meta("test", "subagent").unwrap().is_none());
}

#[test]
fn partial_inventory_preserves_existing_sessions() {
    let adapters: Vec<Box<dyn SourceAdapter>> = vec![Box::new(ReconcileAdapter {
        plan: ReconcilePlan::PartialInventory(vec![InventoryIssue {
            path: "/unreadable".into(),
            category: std::io::ErrorKind::PermissionDenied,
        }]),
        include_session: false,
    })];
    let (mut job, _) = scoped_job(ProjectScope::Global);
    job.store.insert_session(&session("stale", "test", "stale")).unwrap();

    job.run_with(&adapters, None).unwrap();

    assert!(job.store.session_meta("test", "stale").unwrap().is_some());
}

#[test]
fn scoped_sync_cannot_apply_complete_reconcile_plan() {
    let adapters: Vec<Box<dyn SourceAdapter>> = vec![Box::new(ReconcileAdapter {
        plan: ReconcilePlan::CompleteLiveSet(HashSet::new()),
        include_session: false,
    })];
    let (mut job, _) = scoped_job(ProjectScope::Directory("/repo/root".to_string()));
    let mut existing = session("stale", "test", "stale");
    existing.directory = Some("/repo/root".to_string());
    job.store.insert_session(&existing).unwrap();

    job.run_with(&adapters, None).unwrap();

    assert!(job.store.session_meta("test", "stale").unwrap().is_some());
}

#[test]
fn streamed_sessions_are_indexed_before_reconcile() {
    let dir = tempfile::tempdir().unwrap();
    let adapters: Vec<Box<dyn SourceAdapter>> =
        vec![Box::new(StreamingAdapter { dir: dir.path().to_path_buf(), fail_second: false })];
    let (mut job, _) = scoped_job(ProjectScope::Global);
    job.store.insert_session(&session("stale", "test", "stale")).unwrap();

    job.run_with(&adapters, None).unwrap();

    assert!(job.store.session_meta("test", "a").unwrap().is_some());
    assert!(job.store.session_meta("test", "b").unwrap().is_some());
    assert!(job.store.session_meta("test", "stale").unwrap().is_none());
}

#[test]
fn scan_failure_after_streamed_session_skips_reconcile() {
    let dir = tempfile::tempdir().unwrap();
    let adapters: Vec<Box<dyn SourceAdapter>> =
        vec![Box::new(StreamingAdapter { dir: dir.path().to_path_buf(), fail_second: true })];
    let (mut job, _) = scoped_job(ProjectScope::Global);
    job.store.insert_session(&session("stale", "test", "stale")).unwrap();

    job.run_with(&adapters, None).unwrap();

    assert!(job.store.session_meta("test", "a").unwrap().is_some());
    assert!(job.store.session_meta("test", "stale").unwrap().is_some());
    assert_eq!(job.adapter_runs.iter().map(|run| run.touched).collect::<Vec<_>>(), [1]);
}

#[test]
fn streamed_session_write_failure_fails_sync() {
    let dir = tempfile::tempdir().unwrap();
    let adapters: Vec<Box<dyn SourceAdapter>> =
        vec![Box::new(StreamingAdapter { dir: dir.path().to_path_buf(), fail_second: false })];
    let (mut job, _) = scoped_job(ProjectScope::Global);
    job.store.insert_session(&session("stale", "test", "stale")).unwrap();
    job.store.conn.execute("DROP TABLE messages", []).unwrap();

    assert!(job.run_with(&adapters, None).is_err());
    assert!(job.store.session_meta("test", "stale").unwrap().is_some());
}

#[test]
fn session_processing_failure_does_not_apply_reconcile_plan() {
    let adapters: Vec<Box<dyn SourceAdapter>> = vec![Box::new(ReconcileAdapter {
        plan: ReconcilePlan::CompleteLiveSet(HashSet::new()),
        include_session: true,
    })];
    let (mut job, _) = scoped_job(ProjectScope::Global);
    job.store.insert_session(&session("stale", "test", "stale")).unwrap();
    job.store.conn.execute("DROP TABLE messages", []).unwrap();

    assert!(job.run_with(&adapters, None).is_err());
    assert!(job.store.session_meta("test", "stale").unwrap().is_some());
}

#[test]
fn repository_scope_falls_back_to_local_root_when_identity_is_unknown() {
    let (mut job, adapters) = scoped_job(ProjectScope::Repository {
        filter: crate::db::search::RepoFilter::Remote("github.com/samzong/Recall".to_string()),
        local_root: Some("/repo/root".to_string()),
    });

    job.run_with(&adapters, None).unwrap();

    assert_eq!(synced_source_ids(&job), vec!["inside".to_string()]);
}

#[test]
fn sync_job_refresh_preserves_session_id_and_replaces_indexed_content() {
    let initial: Vec<Box<dyn SourceAdapter>> = vec![Box::new(StaticAdapter {
        updated_at: 2_000,
        messages: &["old content"],
        source_file_path: None,
        optimized: false,
    })];
    let mut job = global_job(&initial);

    job.run_with(&initial, None).unwrap();
    let original = job.store.list_recent_sessions(1).unwrap().pop().unwrap();

    let updated: Vec<Box<dyn SourceAdapter>> = vec![Box::new(StaticAdapter {
        updated_at: 3_000,
        messages: &["new content"],
        source_file_path: None,
        optimized: false,
    })];
    job.run_with(&updated, None).unwrap();

    let refreshed = job.store.list_recent_sessions(1).unwrap().pop().unwrap();
    assert_eq!(refreshed.id, original.id);
    assert_eq!(job.store.get_messages(&refreshed.id).unwrap()[0].content, "new content");
}

#[test]
fn imported_session_takeover_preserves_session_id_and_replaces_content() {
    let adapters: Vec<Box<dyn SourceAdapter>> = vec![Box::new(StaticAdapter {
        updated_at: 3_000,
        messages: &["sourceownedtoken"],
        source_file_path: None,
        optimized: false,
    })];
    let mut job = global_job(&adapters);
    let mut imported = session("imported-id", "test", "raw1");
    imported.updated_at = Some(2_000);
    imported.message_count = 1;
    imported.is_import = true;
    job.store.insert_session(&imported).unwrap();
    job.store
        .insert_messages(&[Message {
            session_id: imported.id.clone(),
            role: Role::User,
            content: "importeduniquetoken".to_string(),
            timestamp: Some(2_000),
            seq: 0,
            ..Default::default()
        }])
        .unwrap();

    job.run_with(&adapters, None).unwrap();

    let refreshed = job.store.list_recent_sessions(1).unwrap().pop().unwrap();
    assert_eq!(refreshed.id, "imported-id");
    assert!(!refreshed.is_import);
    assert_eq!(job.store.get_messages(&refreshed.id).unwrap()[0].content, "sourceownedtoken");
}

#[test]
fn source_path_backfill_runs_after_scope_and_before_time_filter() {
    let adapters: Vec<Box<dyn SourceAdapter>> = vec![Box::new(StaticAdapter {
        updated_at: 2_000,
        messages: &[],
        source_file_path: Some("/tmp/session.jsonl"),
        optimized: true,
    })];
    let mut config = AppConfig::default();
    config.sync_window = crate::config::SyncWindow::Today;
    let mut global_job = SyncJob::new(
        SyncRunOptions::new(ProjectScope::Global),
        Store::open_in_memory().unwrap(),
        config,
        &adapters,
    )
    .unwrap();
    global_job.store.insert_session(&session("global", "test", "raw1")).unwrap();

    global_job.run_with(&adapters, None).unwrap();

    assert_eq!(
        global_job.store.session_paths_for_source("test").unwrap()[0].source_file_path.as_deref(),
        Some("/tmp/session.jsonl")
    );

    let mut scoped_job = SyncJob::new(
        SyncRunOptions::new(ProjectScope::Directory("/repo/root".to_string())),
        Store::open_in_memory().unwrap(),
        AppConfig::default(),
        &adapters,
    )
    .unwrap();
    scoped_job.store.insert_session(&session("scoped", "test", "raw1")).unwrap();

    scoped_job.run_with(&adapters, None).unwrap();

    assert_eq!(
        scoped_job.store.session_paths_for_source("test").unwrap()[0].source_file_path,
        None
    );
}

#[test]
fn delete_excluded_sessions_for_source_uses_persisted_source_file_path() {
    let matcher = matcher("**/observer-sessions");
    let store = Store::open_in_memory().unwrap();
    store.insert_session(&session("id-1", "claude-code", "s1")).unwrap();
    store
        .update_session_fields(
            "claude-code",
            "s1",
            None,
            None,
            None,
            Some("/tmp/observer-sessions/session.jsonl"),
        )
        .unwrap();

    let mut deleted = HashSet::new();
    let count = delete_excluded_sessions_for_source(
        &store,
        "claude-code",
        &matcher,
        &ProjectScope::Global,
        None,
        &mut deleted,
    )
    .unwrap();

    assert_eq!(count, 1);
    assert!(deleted.contains("s1"));
    assert!(store.session_paths_for_source("claude-code").unwrap().is_empty());
}

#[test]
fn excluded_source_file_path_blocks_fresh_and_force_sync() {
    for force in [false, true] {
        let adapters: Vec<Box<dyn SourceAdapter>> = vec![Box::new(StaticAdapter {
            updated_at: 2_000,
            messages: &[],
            source_file_path: Some("/tmp/private-sessions/session.jsonl"),
            optimized: true,
        })];
        let config = AppConfig {
            excluded_paths: vec!["**/private-sessions".to_string()],
            ..Default::default()
        };
        let mut job = SyncJob::new(
            SyncRunOptions { force, ..SyncRunOptions::new(ProjectScope::Global) },
            Store::open_in_memory().unwrap(),
            config,
            &adapters,
        )
        .unwrap();

        job.run_with(&adapters, None).unwrap();

        assert!(job.store.session_paths_for_source("test").unwrap().is_empty());
        assert_eq!(job.stats.excluded_out, 1);
    }
}

#[test]
fn single_session_sync_writes_only_its_target() {
    let adapters: Vec<Box<dyn SourceAdapter>> = vec![Box::new(ReconcileAdapter {
        plan: ReconcilePlan::CompleteLiveSet(HashSet::from(["new".to_string()])),
        include_session: true,
    })];
    for target in ["new", "kept"] {
        let mut job = single_session_job(&adapters, target);
        job.store.insert_session(&session("kept", "test", "kept")).unwrap();
        job.store.insert_session(&session("existing", "test", "new")).unwrap();
        job.run_with(&adapters, None).unwrap();
        let indexed = job.store.session_meta_map("test").unwrap();
        assert_eq!(indexed["kept"].message_count, 0);
        assert_eq!(indexed["new"].message_count, u32::from(target == "new"));
    }
}

#[test]
fn single_session_scan_failure_preserves_existing_session() {
    let temp = tempfile::tempdir().unwrap();
    for adapter in [
        Box::new(FailingAdapter) as Box<dyn SourceAdapter>,
        Box::new(ObservationAdapter {
            directory: None,
            include_session: false,
            failing_path: Some(temp.path().join("missing.jsonl")),
        }),
    ] {
        let adapters = vec![adapter];
        let mut job = single_session_job(&adapters, "observed");
        let mut existing = session("retained", "test", "observed");
        existing.source_file_path =
            Some(temp.path().join("missing.jsonl").to_string_lossy().into());
        job.path_excluder = Some(matcher(existing.source_file_path.as_deref().unwrap()));
        job.store.insert_session(&existing).unwrap();
        assert!(job.run_with(&adapters, None).is_err());
        assert_eq!(
            job.store.get_native_session("test", "observed").unwrap().unwrap().id,
            "retained"
        );
    }
}

#[test]
fn full_sync_treats_new_session_metadata_as_changed() {
    let raw = RawSession::search_only(
        "raw1",
        Some("/Users/x/git/samzong/Recall".to_string()),
        0,
        Some(1),
        None,
        vec![],
    );
    let missing = SessionPath {
        source_id: "raw1".to_string(),
        directory: None,
        source_file_path: None,
        repo_remote: None,
        repo_slug: None,
        repo_name: None,
    };
    let same = SessionPath {
        source_id: "raw1".to_string(),
        directory: Some("/Users/x/git/samzong/Recall".to_string()),
        source_file_path: None,
        repo_remote: Some("github.com/samzong/Recall".to_string()),
        repo_slug: None,
        repo_name: None,
    };
    assert!(raw_session_metadata_changed(&raw, None, &missing));
    assert!(!raw_session_metadata_changed(&raw, None, &same));

    let mut raw_with_path = RawSession::search_only("raw1", None, 0, Some(1), None, vec![]);
    raw_with_path.source_file_path = Some("/tmp/session.jsonl".to_string());
    assert!(raw_session_metadata_changed(&raw_with_path, None, &missing));
}

#[test]
fn source_progress_skips_adapters_without_usage_during_usage_sync() {
    let (mut job, adapters) = scoped_job(ProjectScope::Global);
    job.options.usage_only = true;
    let mut seen = Vec::new();
    job.run_with(&adapters, Some(&mut |label| seen.push(label.to_string()))).unwrap();
    assert!(seen.is_empty());
}

#[test]
fn usage_only_backfills_missing_directory_for_project_usage() {
    let mut job = global_job(&[]);
    job.options.usage_only = true;
    let mut existing_session = session("s-cli-1", "antigravity-cli", "cid-1");
    existing_session.directory = None;
    existing_session.source_file_path = Some("/tmp/transcript.jsonl".to_string());
    existing_session.message_count = 2;
    job.store.insert_session(&existing_session).unwrap();

    let context = job.load_adapter_sync_context("antigravity-cli").unwrap();
    let mut existing = job.prepare_existing_state("antigravity-cli", context).unwrap();

    let mut ev = crate::types::RawUsageEvent::observed("response:r1".into(), 0, 1000, 1);
    ev.model = "gemini-4-carbon".into();
    ev.provider = "google".into();
    ev.input_tokens = 250;
    ev.output_tokens = 50;

    let mut raw = RawSession::search_only(
        "cid-1",
        Some("/Users/x/git/samzong/Recall".to_string()),
        1000,
        Some(2000),
        None,
        vec![],
    )
    .with_usage(vec![ev], 1);
    raw.source_file_path = Some("/tmp/transcript.jsonl".to_string());

    job.process_raw_session("antigravity-cli", raw, &mut existing, &mut HashSet::new()).unwrap();

    let report = crate::usage::build_project_usage_report(
        &job.store,
        Some(&["antigravity-cli".to_string()]),
        crate::db::search::TimeRange::All,
    )
    .unwrap();
    assert_eq!(report.projects.len(), 1);
    assert_eq!(report.projects[0].tokens.total_tokens, 300);
    assert!(report.projects[0].project != "unattributed");
    assert_eq!(existing.paths["cid-1"].directory.as_deref(), Some("/Users/x/git/samzong/Recall"));
}

#[test]
fn independent_scan_timestamp_survives_full_and_partial_syncs() {
    fn raw(updated_at: i64, detected_at: i64, metadata: bool) -> RawSession {
        let event = crate::adapters::events::tool_call_event(
            crate::adapters::events::EventContext {
                event_seq: 0,
                timestamp: Some(updated_at),
                source_path: None,
                source_event_id: Some("event".into()),
                message_seq: None,
                parser_version: 1,
            },
            "Read".into(),
            None,
        );
        let mut raw = RawSession::search_only(
            "session",
            None,
            1,
            Some(updated_at),
            None,
            vec![RawMessage {
                role: Role::User,
                content: "hello".into(),
                timestamp: Some(updated_at),
                ..Default::default()
            }],
        )
        .with_usage(Vec::new(), 1)
        .with_events(vec![event], 1);
        raw.source_updated_at = Some(detected_at);
        raw.metadata_parser_version = metadata.then_some(1);
        if !metadata {
            raw.usage_parser_version = None;
        }
        raw.refresh_session_on_metadata_backfill = true;
        raw
    }
    fn scan(context: &AdapterSyncContext, detected_at: i64, metadata: bool) -> SyncScanResult {
        file_scan::run_file_scan_with_options_and_mtime(
            context,
            None,
            file_scan::FileScanOptions {
                usage_parser_version: metadata.then_some(1),
                event_parser_version: Some(1),
                metadata_parser_version: metadata.then_some(1),
                stream_sessions: false,
            },
            [FileScanEntry {
                session_id: "session".into(),
                stat_target: PathBuf::from("unused"),
                directory: None,
            }],
            |_| Some(detected_at),
            |_, _| Ok(Some(raw(if metadata { 20 } else { detected_at }, detected_at, metadata))),
        )
        .unwrap()
    }
    for (mode, metadata) in [(0, true), (1, true), (2, true), (2, false)] {
        let (old_updated_at, new_updated_at) = if metadata { (10, 20) } else { (100, 200) };
        let mut job = global_job(&[]);
        let context = job.load_adapter_sync_context("test").unwrap();
        let mut existing = job.prepare_existing_state("test", context).unwrap();
        job.process_raw_session(
            "test",
            raw(old_updated_at, 100, metadata),
            &mut existing,
            &mut HashSet::new(),
        )
        .unwrap();
        let stored = job.store.get_session_by_source_id("test", "session").unwrap().unwrap();
        assert_eq!(stored.updated_at, Some(old_updated_at));
        let steady = scan(&job.load_adapter_sync_context("test").unwrap(), 100, metadata);
        assert!(steady.sessions.is_empty());
        assert_eq!(steady.stats.skipped_sessions, 1);
        job.options.usage_only = mode < 2;
        job.options.backfill_events = mode == 1;
        if mode == 2 {
            job.event_backfill = Some(super::EventBackfillReport::default());
        }
        job.process_raw_session(
            "test",
            raw(new_updated_at, 200, metadata),
            &mut existing,
            &mut HashSet::new(),
        )
        .unwrap();
        assert_eq!(
            job.store.get_session_by_source_id("test", "session").unwrap().unwrap().updated_at,
            Some(old_updated_at)
        );
        let context = job.load_adapter_sync_context("test").unwrap();
        if metadata {
            assert_eq!(
                context.usage_state()["session"].source_updated_at,
                Some(if mode == 2 { 100 } else { 200 })
            );
        }
        let full_context = context.with_usage_only(false);
        let full = scan(&full_context, 200, metadata);
        assert_eq!(full.sessions.len(), 1);
        assert_eq!(full.stats.skipped_sessions, 0);
        job.options.usage_only = false;
        job.options.backfill_events = false;
        job.event_backfill = None;
        let mut existing = job.prepare_existing_state("test", full_context).unwrap();
        job.process_raw_session(
            "test",
            full.sessions.into_iter().next().unwrap(),
            &mut existing,
            &mut HashSet::new(),
        )
        .unwrap();
        assert_eq!(
            job.store.get_session_by_source_id("test", "session").unwrap().unwrap().updated_at,
            Some(new_updated_at)
        );
        let context = job.load_adapter_sync_context("test").unwrap();
        if metadata {
            assert_eq!(context.usage_state()["session"].source_updated_at, Some(200));
        }
        assert_eq!(context.event_state()["session"].source_updated_at, Some(200));
        let steady = scan(&context, 200, metadata);
        assert!(steady.sessions.is_empty());
        assert_eq!(steady.stats.skipped_sessions, 1);
    }
}

std::thread_local! {
    static OBSERVATION_TRANSACTIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[expect(unsafe_code, reason = "Count transactions with the SQLite trace API")]
fn trace_observation_transactions(conn: &rusqlite::Connection) {
    unsafe extern "C" fn trace(
        _: std::ffi::c_uint,
        _: *mut std::ffi::c_void,
        _: *mut std::ffi::c_void,
        sql: *mut std::ffi::c_void,
    ) -> std::ffi::c_int {
        if sql.is_null() {
            return 0;
        }
        let sql = unsafe { std::ffi::CStr::from_ptr(sql.cast()) };
        if sql.to_bytes().starts_with(b"BEGIN IMMEDIATE") {
            let _access =
                OBSERVATION_TRANSACTIONS.try_with(|count| count.set(count.get().saturating_add(1)));
        }
        0
    }
    OBSERVATION_TRANSACTIONS.with(|count| count.set(0));
    let status = unsafe {
        rusqlite::ffi::sqlite3_trace_v2(
            conn.handle(),
            rusqlite::ffi::SQLITE_TRACE_STMT,
            Some(trace),
            std::ptr::null_mut(),
        )
    };
    assert_eq!(status, rusqlite::ffi::SQLITE_OK);
}

fn observation_count() -> usize {
    OBSERVATION_TRANSACTIONS.with(std::cell::Cell::get)
}

#[test]
fn observation_diff_preserves_binding_and_host_semantics() {
    let mut job = global_job(&[]);
    let host = crate::host::Host {
        id: uuid::Uuid::new_v4().to_string(),
        name: "test host".to_string(),
        revision: 1,
    };
    job.host = Some(host.clone());
    for id in ["confirmed", "unconfirmed", "imported", "missing"] {
        let mut raw = session(id, "test", id);
        raw.directory = Some("/repo".into());
        raw.source_file_path = Some(format!("/{id}.jsonl"));
        raw.is_import = id == "imported";
        job.store.insert_session(&raw).unwrap();
    }
    job.store
        .conn
        .execute("UPDATE native_bindings SET confirmed = 0 WHERE source_id = 'unconfirmed'", [])
        .unwrap();
    job.store.conn.execute("DELETE FROM native_bindings WHERE source_id = 'missing'", []).unwrap();
    host.observe(&job.store.conn, "test", "confirmed").unwrap();
    let before = crate::host::locations(&job.store.conn, "confirmed").unwrap()[0].clone();
    let context = job.load_adapter_sync_context("test").unwrap();
    let mut existing = job.prepare_existing_state("test", context).unwrap();
    let observations = || {
        ["confirmed", "unconfirmed", "imported", "missing"]
            .into_iter()
            .map(|id| SourceObservation {
                source_id: id.to_string(),
                source_file_path: Some(format!("/{id}.jsonl")),
            })
            .collect::<Vec<_>>()
    };
    job.apply_source_observations("test", &observations(), &mut existing).unwrap();
    assert!(crate::host::locations(&job.store.conn, "unconfirmed").unwrap().is_empty());
    assert!(crate::host::locations(&job.store.conn, "missing").unwrap().is_empty());
    assert_eq!(crate::host::locations(&job.store.conn, "imported").unwrap().len(), 1);
    assert!(!job.store.get_native_session("test", "imported").unwrap().unwrap().is_import);
    trace_observation_transactions(&job.store.conn);
    let changes = job.store.conn.total_changes();
    job.apply_source_observations("test", &observations(), &mut existing).unwrap();
    assert_eq!(observation_count(), 0);
    assert_eq!(job.store.conn.total_changes(), changes);
    assert_eq!(crate::host::locations(&job.store.conn, "confirmed").unwrap()[0], before);
    job.host.as_mut().unwrap().revision = 2;
    job.host.as_mut().unwrap().name = "renamed host".into();
    job.apply_source_observations("test", &observations(), &mut existing).unwrap();
    let renamed = crate::host::locations(&job.store.conn, "confirmed").unwrap()[0].clone();
    assert_eq!(renamed.observed_at, before.observed_at);
    assert_eq!(renamed.host.revision, 2);
    assert_eq!(renamed.host.name, "renamed host");
    job.host = Some(host);
    job.apply_source_observations("test", &observations(), &mut existing).unwrap();
    assert_eq!(crate::host::locations(&job.store.conn, "confirmed").unwrap()[0], renamed);
    job.host.as_mut().unwrap().name.clear();
    assert!(job.apply_source_observations("test", &observations(), &mut existing).is_err());
}

#[test]
#[ignore = "Requires an isolated directory in RECALL_W1A_SCRATCH"]
fn observation_diff_scale_probe() {
    let root = std::env::var_os("RECALL_W1A_SCRATCH").expect("isolated scratch is required");
    let root = std::path::Path::new(&root);
    let path = root.join("observations.db");
    let count = 359_000;
    let mut job = global_job(&[]);
    job.store = Store::open_at(&path).unwrap();
    let host = crate::host::Host {
        id: "8cdf621d-80d8-46a9-b68a-652a90e5775a".into(),
        name: "scale host".into(),
        revision: 1,
    };
    job.host = Some(host.clone());
    job.store.conn.execute_batch(&format!(
        "BEGIN IMMEDIATE;
         WITH RECURSIVE ids(i) AS (SELECT 0 UNION ALL SELECT i + 1 FROM ids WHERE i + 1 < {count})
         INSERT INTO sessions(id, source, source_id, title, directory, source_file_path, started_at)
         SELECT CAST(i AS TEXT), 'test', CAST(i AS TEXT), 'scale', '/repo', '/' || i || '.jsonl', 1 FROM ids;
         INSERT INTO native_bindings SELECT 'test', source_id, id, 1 FROM sessions;
         INSERT INTO hosts VALUES ('{host_id}', 'scale host', 1);
         INSERT INTO session_locations SELECT id, '{host_id}', directory, source_file_path, 100 FROM sessions;
         DELETE FROM sync_pending_snapshots;
         DELETE FROM sync_pending_heads;
         COMMIT;
         PRAGMA wal_checkpoint(TRUNCATE);", host_id = host.id
    )).unwrap();
    let observations = || {
        (0..count)
            .map(|id| SourceObservation {
                source_id: id.to_string(),
                source_file_path: Some(format!("/{id}.jsonl")),
            })
            .collect::<Vec<_>>()
    };
    trace_observation_transactions(&job.store.conn);
    let started = std::time::Instant::now();
    for id in 0..count {
        host.observe(&job.store.conn, "test", &id.to_string()).unwrap();
    }
    let baseline_seconds = started.elapsed().as_secs_f64();
    assert_eq!(observation_count(), count);
    let context = job.load_adapter_sync_context("test").unwrap();
    let mut existing = job.prepare_existing_state("test", context).unwrap();
    let input = observations();
    job.store.conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)").unwrap();
    let wal = path.with_extension("db-wal");
    let wal_bytes = || std::fs::metadata(&wal).map_or(0, |meta| meta.len());
    let before_wal = wal_bytes();
    let before_changes = job.store.conn.total_changes();
    trace_observation_transactions(&job.store.conn);
    let started = std::time::Instant::now();
    job.apply_source_observations("test", &input, &mut existing).unwrap();
    let unchanged_seconds = started.elapsed().as_secs_f64();
    assert_eq!(observation_count(), 0);
    assert_eq!(wal_bytes(), before_wal);
    assert_eq!(job.store.conn.total_changes(), before_changes);
    let pending: i64 = job
        .store
        .conn
        .query_row("SELECT COUNT(*) FROM sync_pending_snapshots", [], |row| row.get(0))
        .unwrap();
    assert_eq!(pending, 0);
    assert!(baseline_seconds / unchanged_seconds >= 5.0);
    let mut changed = observations();
    for id in [1, 179_500, 358_999] {
        changed[id].source_file_path = Some(format!("/moved/{id}.jsonl"));
    }
    trace_observation_transactions(&job.store.conn);
    job.apply_source_observations("test", &changed, &mut existing).unwrap();
    assert_eq!(observation_count(), 1);
    let persisted: i64 = job.store.conn.query_row(
        "SELECT COUNT(*) FROM sessions s JOIN session_locations l ON l.session_id = s.id
         WHERE s.id IN ('1', '179500', '358999') AND s.source_file_path = '/moved/' || s.id || '.jsonl'
           AND l.source_file_path = s.source_file_path AND l.directory = '/repo' AND l.observed_at > 100",
        [], |row| row.get(0),
    ).unwrap();
    assert_eq!(persisted, 3);
    let pending: Vec<String> = job
        .store
        .conn
        .prepare("SELECT session_id FROM sync_pending_snapshots ORDER BY session_id")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert_eq!(pending, ["1", "179500", "358999"]);
    let unchanged_timestamps: i64 = job
        .store
        .conn
        .query_row("SELECT COUNT(*) FROM session_locations WHERE observed_at = 100", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(unchanged_timestamps, i64::try_from(count).unwrap() - 3);
    println!(
        "{}",
        serde_json::json!({
            "bindings": count, "baseline_transactions": count, "baseline_seconds": baseline_seconds,
            "unchanged_transactions": 0, "unchanged_seconds": unchanged_seconds,
            "speedup": baseline_seconds / unchanged_seconds, "wal_growth": 0, "unchanged_pending": 0,
            "changed_transactions": 1, "changed_locations": persisted, "pending_ids": pending,
            "database": path, "pid": std::process::id(), "os": std::env::consts::OS,
        })
    );
}

#[test]
fn observation_diff_preserves_repeated_observation_order() {
    let mut job = global_job(&[]);
    let host = crate::host::Host {
        id: uuid::Uuid::new_v4().to_string(),
        name: "test host".into(),
        revision: 1,
    };
    job.host = Some(host.clone());
    let mut raw = session("repeated", "test", "repeated");
    raw.source_file_path = Some("/original.jsonl".into());
    job.store.insert_session(&raw).unwrap();
    host.observe(&job.store.conn, "test", "repeated").unwrap();
    let context = job.load_adapter_sync_context("test").unwrap();
    let mut existing = job.prepare_existing_state("test", context).unwrap();
    let observations = ["/moved.jsonl", "/original.jsonl"]
        .map(|path| SourceObservation {
            source_id: "repeated".into(),
            source_file_path: Some(path.into()),
        })
        .into_iter()
        .collect::<Vec<_>>();
    job.apply_source_observations("test", &observations, &mut existing).unwrap();
    let stored = job.store.get_native_session("test", "repeated").unwrap().unwrap();
    assert_eq!(stored.source_file_path.as_deref(), Some("/original.jsonl"));
    let locations = crate::host::locations(&job.store.conn, "repeated").unwrap();
    assert_eq!(locations[0].source_file_path, stored.source_file_path);
}

#[test]
fn codex_scan_cache_seeds_with_empty_and_dirty_files_and_retries_dirty() {
    let root = tempfile::tempdir().unwrap();
    let sessions = root.path().join("sessions/2026/12/08");
    std::fs::create_dir_all(&sessions).unwrap();
    let fixture = include_bytes!("../../tests/fixtures/codex-archive.jsonl");
    let clean_id = "019b0000-0000-7000-8000-000000000001";
    let empty_id = "019b0000-0000-7000-8000-000000000002";
    let dirty_id = "019b0000-0000-7000-8000-000000000003";
    let clean_path = sessions.join(format!("rollout-2026-12-08T01-00-00-{clean_id}.jsonl"));
    let empty_path = sessions.join(format!("rollout-2026-12-08T01-00-00-{empty_id}.jsonl"));
    let dirty_path = sessions.join(format!("rollout-2026-12-08T01-00-00-{dirty_id}.jsonl.zst"));
    std::fs::write(&clean_path, fixture).unwrap();
    std::fs::write(
        &empty_path,
        format!(
            r#"{{"timestamp":"2026-12-08T01:00:00Z","type":"session_meta","payload":{{"id":"{empty_id}","cwd":"/tmp"}}}}"#
        ),
    )
    .unwrap();
    std::fs::write(&dirty_path, b"invalid zstd").unwrap();

    let mut job = global_job(&[]);
    let initial_ctx = job.load_adapter_sync_context("codex").unwrap();
    let (mut existing, _) = job.resolve_existing_state_parts(initial_ctx.clone_parts()).unwrap();
    let mut purged = HashSet::new();
    let initial_scan = crate::adapters::codex::scan_rollouts_for_sync(
        root.path(),
        crate::adapters::codex::RolloutDialect::Codex,
        &initial_ctx,
        None,
        true,
    )
    .unwrap();
    assert_eq!(initial_scan.sessions.len(), 1);
    for raw in initial_scan.sessions {
        job.process_raw_session("codex", raw, &mut existing, &mut purged).unwrap();
    }

    let plan1 = job.prepare_scan_plan_for_dir("codex", root.path()).unwrap().unwrap();
    assert!(plan1.changed_sources.is_empty());
    let ctx1 = job.load_adapter_sync_context("codex").unwrap().with_scan_plan(plan1.clone());
    let scan1 = crate::adapters::codex::scan_rollouts_for_sync(
        root.path(),
        crate::adapters::codex::RolloutDialect::Codex,
        &ctx1,
        None,
        true,
    )
    .unwrap();
    assert_eq!(scan1.stats.skipped_sessions, 1);
    assert!(scan1.sessions.is_empty());
    assert!(plan1.issues.is_empty());
    job.store.save_scan_plan("codex", &plan1).unwrap();

    let roots_count: i64 =
        job.store.conn.query_row("SELECT COUNT(*) FROM scan_roots", [], |r| r.get(0)).unwrap();
    let files_count: i64 =
        job.store.conn.query_row("SELECT COUNT(*) FROM scan_files", [], |r| r.get(0)).unwrap();
    let dirty_paths: Vec<String> = job
        .store
        .conn
        .prepare("SELECT rel_or_abs_path FROM scan_files WHERE mtime_ns < 0")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert_eq!(roots_count, 1);
    assert_eq!(files_count, 3);
    assert_eq!(dirty_paths.len(), 1);
    assert!(dirty_paths[0].ends_with(&format!("rollout-2026-12-08T01-00-00-{dirty_id}.jsonl.zst")));

    std::fs::write(&dirty_path, zstd::stream::encode_all(&fixture[..], 0).unwrap()).unwrap();
    let plan2 = job.prepare_scan_plan_for_dir("codex", root.path()).unwrap().unwrap();
    assert!(plan2.changed_sources.contains(dirty_id));
    let ctx2 = job.load_adapter_sync_context("codex").unwrap().with_scan_plan(plan2.clone());
    let scan2 = crate::adapters::codex::scan_rollouts_for_sync(
        root.path(),
        crate::adapters::codex::RolloutDialect::Codex,
        &ctx2,
        None,
        true,
    )
    .unwrap();
    assert_eq!(scan2.stats.skipped_sessions, 1);
    assert_eq!(scan2.sessions.len(), 1);
    assert_eq!(scan2.sessions[0].source_id, dirty_id);
    job.store.save_scan_plan("codex", &plan2).unwrap();
    let remaining_dirty: i64 = job
        .store
        .conn
        .query_row("SELECT COUNT(*) FROM scan_files WHERE mtime_ns < 0", [], |r| r.get(0))
        .unwrap();
    assert_eq!(remaining_dirty, 0);

    job.store
        .conn
        .execute(
            "UPDATE scan_files SET mtime_ns = -1, size = 0, ino = 0 WHERE rel_or_abs_path LIKE ?1",
            [format!("%{dirty_id}.jsonl.zst")],
        )
        .unwrap();
    std::fs::remove_file(&dirty_path).unwrap();
    let plan3 = job.prepare_scan_plan_for_dir("codex", root.path()).unwrap().unwrap();
    assert!(plan3.issues.is_empty());
    assert!(plan3.changed_sources.contains(dirty_id));
}

#[test]
fn scan_cache_rolls_back_stale_root_deletion_and_retries_on_the_same_connection() {
    let base = tempfile::tempdir().unwrap();
    let sessions = base.path().join("sessions");
    let archive = base.path().join("archived_sessions");
    std::fs::create_dir(&sessions).unwrap();
    std::fs::create_dir(&archive).unwrap();
    let job = global_job(&[]);
    let initial = job.prepare_scan_plan_for_dir("codex", base.path()).unwrap().unwrap();
    let store = &job.store;
    store.save_scan_plan("codex", &initial).unwrap();

    let archive = archive.canonicalize().unwrap();
    let sessions = sessions.canonicalize().unwrap();
    let mut next = crate::adapters::scan_cache::ScanPlan::default();
    let mut live = store.scan_root("codex", &sessions).unwrap().unwrap();
    let previous = live.last_full_scan_ms;
    live.last_full_scan_ms += 1;
    next.roots.push(live);
    store
        .conn
        .execute_batch(
            "CREATE TRIGGER abort_update BEFORE UPDATE ON scan_roots
         BEGIN SELECT RAISE(ABORT, 'injected scan_roots update failure'); END;",
        )
        .unwrap();
    let error = store.save_scan_plan("codex", &next).unwrap_err();
    assert!(error.to_string().contains("injected scan_roots update failure"), "{error}");
    assert!(store.conn.is_autocommit());
    assert!(store.scan_root("codex", &archive).unwrap().is_some(), "lost stale root");
    let timestamp = || store.scan_root("codex", &sessions).unwrap().unwrap().last_full_scan_ms;
    assert_eq!(timestamp(), previous);

    store.conn.execute_batch("DROP TRIGGER abort_update").unwrap();
    store.save_scan_plan("codex", &next).unwrap();
    assert!(store.scan_root("codex", &archive).unwrap().is_none());
    assert_eq!(timestamp(), previous + 1);
}
