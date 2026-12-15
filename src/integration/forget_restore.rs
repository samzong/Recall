use crate::adapters::{RawMessage, RawSession, ResumeCommand, SourceAdapter};
use crate::config::{AppConfig, SyncWindow};
use crate::db::session_store::ForgetTarget;
use crate::db::store::{SessionTopologyWrite, Store};
use crate::project_scope::ProjectScope;
use crate::sync::{SyncJob, SyncRunOptions};
use crate::types::Role;

struct FakeAdapter {
    ids: Vec<&'static str>,
    started_at: i64,
}

impl SourceAdapter for FakeAdapter {
    fn id(&self) -> &'static str {
        "codex"
    }

    fn label(&self) -> &'static str {
        "Codex"
    }

    fn scan(&self) -> anyhow::Result<Vec<RawSession>> {
        Ok(self
            .ids
            .iter()
            .map(|id| {
                RawSession::search_only(
                    (*id).to_string(),
                    Some("/tmp/demo".into()),
                    self.started_at,
                    Some(self.started_at + 1000),
                    None,
                    vec![RawMessage {
                        role: Role::User,
                        content: format!("hello {id}"),
                        timestamp: Some(self.started_at),
                    }],
                )
            })
            .collect())
    }

    fn resume_command(&self, _source_id: &str) -> Option<ResumeCommand> {
        None
    }
}

#[test]
fn sync_skips_forgotten_native_session_across_force_and_usage_only() {
    let store = Store::open_in_memory().unwrap();
    let adapters: Vec<Box<dyn SourceAdapter>> = vec![Box::new(FakeAdapter {
        ids: vec!["keep-src", "drop-src"],
        started_at: 1_700_000_000_000,
    })];
    let config = AppConfig { sync_window: SyncWindow::All, ..AppConfig::default() };

    let store = SyncJob::run_for_test(
        SyncRunOptions {
            force: false,
            verbose: false,
            emit: false,
            usage_only: false,
            backfill_events: false,
            sources: Some(vec!["codex".into()]),
            scope: ProjectScope::Global,
            target_session: None,
        },
        store,
        config.clone(),
        &adapters,
    )
    .unwrap();
    assert!(store.get_session_by_source_id("codex", "keep-src").unwrap().is_some());
    assert!(store.get_session_by_source_id("codex", "drop-src").unwrap().is_some());

    store
        .forget_sessions(&[ForgetTarget::SourcePair {
            source: "codex".into(),
            source_id: "drop-src".into(),
        }])
        .unwrap();
    assert!(store.get_session_by_source_id("codex", "drop-src").unwrap().is_none());

    let store = SyncJob::run_for_test(
        SyncRunOptions {
            force: true,
            verbose: false,
            emit: false,
            usage_only: false,
            backfill_events: false,
            sources: Some(vec!["codex".into()]),
            scope: ProjectScope::Global,
            target_session: None,
        },
        store,
        config.clone(),
        &adapters,
    )
    .unwrap();
    assert!(store.get_session_by_source_id("codex", "keep-src").unwrap().is_some());
    assert!(store.get_session_by_source_id("codex", "drop-src").unwrap().is_none());

    let store = SyncJob::run_for_test(
        SyncRunOptions {
            force: true,
            verbose: false,
            emit: false,
            usage_only: true,
            backfill_events: false,
            sources: Some(vec!["codex".into()]),
            scope: ProjectScope::Global,
            target_session: None,
        },
        store,
        config,
        &adapters,
    )
    .unwrap();
    assert!(store.get_session_by_source_id("codex", "keep-src").unwrap().is_some());
    assert!(store.get_session_by_source_id("codex", "drop-src").unwrap().is_none());
}

#[test]
fn controlled_native_restore_bypasses_sync_window_and_preserves_retraction() {
    let store = Store::open_in_memory().unwrap();
    let old_ts = 1_577_836_800_000_i64;
    let session = crate::types::Session {
        id: "old-native-uuid".into(),
        source: "codex".into(),
        source_id: "old-native-src".into(),
        title: "Old Native".into(),
        message_count: 1,
        started_at: old_ts,
        updated_at: Some(old_ts + 5000),
        is_import: false,
        ..crate::types::test_support::session("old-native-uuid")
    };
    store
        .persist_session_with_usage(
            &session,
            &[crate::types::test_support::message("old-native-uuid", Role::User, "old msg", 0)],
            &[],
            None,
        )
        .unwrap();
    store
        .conn
        .execute("UPDATE sessions SET team_retracted = 1 WHERE id = 'old-native-uuid'", [])
        .unwrap();

    store.forget_sessions(&[ForgetTarget::Id("old-native-uuid".into())]).unwrap();
    assert!(store.is_native_session_ignored("codex", "old-native-src").unwrap());
    assert!(store.get_session_by_id("old-native-uuid").unwrap().is_none());

    let identity =
        store.read_restore_identity("codex", "old-native-src", None, None).unwrap().unwrap();
    assert_eq!(identity.original_session_id.as_deref(), Some("old-native-uuid"));
    assert!(identity.team_retracted);

    let restored = crate::types::Session {
        id: "old-native-uuid".into(),
        source: "codex".into(),
        source_id: "old-native-src".into(),
        title: "Old Native".into(),
        message_count: 1,
        started_at: old_ts,
        updated_at: Some(old_ts + 5000),
        is_import: false,
        ..crate::types::test_support::session("old-native-uuid")
    };
    store
        .restore_controlled_session(
            &restored,
            &[crate::types::test_support::message("old-native-uuid", Role::User, "old msg", 0)],
            &[],
            &[],
            None,
            &[],
            None,
            &SessionTopologyWrite { thread_role: None, parents: &[], parser_version: None },
            Some(old_ts + 5000),
            identity.team_retracted,
            identity.primary_sync_id.as_deref(),
            &identity.sync_ids,
            None,
            true,
            true,
        )
        .unwrap();

    assert!(store.has_native_binding("old-native-uuid").unwrap());
    assert!(!store.is_native_session_ignored("codex", "old-native-src").unwrap());
    let retracted: i64 = store
        .conn
        .query_row("SELECT team_retracted FROM sessions WHERE id = 'old-native-uuid'", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(retracted, 1);
}
