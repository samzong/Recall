use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use super::*;
use crate::config::AppConfig;
use crate::db::store::{SessionTopologyWrite, Store};
use crate::project_scope::ProjectScope;
use crate::tui::ui::tests::render_to_text as render_text;
use crate::types::{Message, ParentLink, ParentRelation, Role, Session, ThreadRole};

fn seed_session(store: &Store, id: &str, source_id: &str, title: &str, updated_at: i64) -> Session {
    let mut session = crate::types::test_support::session(id);
    session.source = "codex".to_string();
    session.source_id = source_id.to_string();
    session.title = title.to_string();
    session.started_at = updated_at - 1_000;
    session.updated_at = Some(updated_at);
    session.message_count = 1;
    let message = Message {
        session_id: id.to_string(),
        role: Role::User,
        content: format!("content for {title}"),
        timestamp: Some(updated_at),
        seq: 0,
        ..Default::default()
    };
    store.persist_session_with_usage(&session, &[message], &[], None).unwrap();
    session
}

fn app_for_store(store: &Store) -> App {
    let mut app =
        App::new(store, vec![("codex".to_string(), "CDX".to_string())], AppConfig::default());
    app.filters.active.scope = ProjectScope::Global;
    app.update_scope_metrics(store);
    app.load_recent(store);
    app
}

#[test]
fn search_ctrl_d_and_delete_confirm_forgets_single_session_and_refreshes() {
    let store = Store::open_in_memory().unwrap();
    seed_session(&store, "s1", "src-1", "First Session", 2000);
    seed_session(&store, "s2", "src-2", "Second Session", 3000);
    let mut app = app_for_store(&store);
    assert_eq!(app.results.len(), 2);
    assert_eq!(app.total_sessions, 2);

    app.query = "abc".to_string();
    app.cursor_pos = 3;
    app.handle_key(KeyEvent::new(KeyCode::Delete, KeyModifiers::NONE), &store);
    assert!(matches!(app.mode, AppMode::Search));
    assert!(app.pending_forget.is_none());

    app.query.clear();
    app.cursor_pos = 0;
    app.handle_key(KeyEvent::new(KeyCode::Delete, KeyModifiers::NONE), &store);
    assert!(matches!(app.mode, AppMode::ConfirmForget));
    app.handle_key(KeyEvent::new(KeyCode::Char('n'), KeyModifiers::NONE), &store);
    assert!(matches!(app.mode, AppMode::Search));
    assert!(app.pending_forget.is_none());
    assert_eq!(app.results.len(), 2);

    app.handle_key(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL), &store);
    assert!(matches!(app.mode, AppMode::ConfirmForget));
    let screen = render_text(&app, 90, 24);
    assert!(screen.contains("Forget session"), "screen:\n{screen}");
    assert!(screen.contains("Native agent files stay untouched"), "screen:\n{screen}");
    assert!(screen.contains("recall session unforget --source codex --source-id src-2"));

    app.handle_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE), &store);
    assert!(matches!(app.mode, AppMode::Search));
    assert_eq!(app.results.len(), 1);
    assert_eq!(app.results[0].session.id, "s1");
    assert_eq!(app.total_sessions, 1);
    assert!(store.is_native_session_ignored("codex", "src-2").unwrap());
    assert!(store.get_messages("s2").unwrap().is_empty());
    assert!(app.status_message.as_deref().is_some_and(|msg| msg.contains("Forgot codex src-2")));
}

#[test]
fn multi_select_ctrl_d_and_selected_sessions_f_batch_forget() {
    let store = Store::open_in_memory().unwrap();
    seed_session(&store, "s1", "src-1", "Alpha", 1000);
    seed_session(&store, "s2", "src-2", "Beta", 2000);
    seed_session(&store, "s3", "src-3", "Gamma", 3000);
    let mut app = app_for_store(&store);

    app.handle_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE), &store);
    app.handle_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE), &store);
    assert_eq!(app.selection.len(), 2);

    app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), &store);
    assert!(matches!(app.mode, AppMode::SelectedSessions));
    let modal = render_text(&app, 90, 24);
    assert!(modal.contains("[f] forget"), "modal:\n{modal}");

    app.handle_key(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::NONE), &store);
    assert!(matches!(app.mode, AppMode::ConfirmForget));
    let confirm = render_text(&app, 90, 24);
    assert!(confirm.contains("Forget 2 sessions"), "confirm:\n{confirm}");

    app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE), &store);
    assert!(matches!(app.mode, AppMode::SelectedSessions));
    assert_eq!(app.selection.len(), 2);

    app.handle_key(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL), &store);
    assert!(matches!(app.mode, AppMode::ConfirmForget));
    app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), &store);
    assert!(matches!(app.mode, AppMode::ConfirmForget));
    assert!(!store.is_native_session_ignored("codex", "src-3").unwrap());
    app.handle_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE), &store);

    assert!(matches!(app.mode, AppMode::Search));
    assert!(app.selection.is_empty());
    assert_eq!(app.results.len(), 1);
    assert_eq!(app.results[0].session.id, "s1");
    assert_eq!(app.total_sessions, 1);
    assert!(store.is_native_session_ignored("codex", "src-3").unwrap());
    assert!(store.is_native_session_ignored("codex", "src-2").unwrap());
    assert!(!store.is_native_session_ignored("codex", "src-1").unwrap());
    assert!(app.status_message.as_deref().is_some_and(|msg| msg.contains("Forgot 2 sessions")));
}

#[test]
fn viewing_forget_exits_root_and_pops_subagent_to_parent() {
    let store = Store::open_in_memory().unwrap();
    let parent = seed_session(&store, "parent", "src-parent", "Parent", 3000);
    let mut child = crate::types::test_support::session("child");
    child.source = "codex".to_string();
    child.source_id = "src-child".to_string();
    child.title = "Child".to_string();
    child.started_at = 1000;
    child.updated_at = Some(2000);
    child.message_count = 1;
    let child_msg = Message {
        session_id: "child".to_string(),
        role: Role::User,
        content: "content for Child".to_string(),
        timestamp: Some(2000),
        seq: 0,
        ..Default::default()
    };
    store
        .persist_session_with_usage_and_events_with_topology(
            &child,
            &[child_msg],
            &[],
            None,
            &[],
            None,
            &SessionTopologyWrite {
                thread_role: Some(ThreadRole::Subagent),
                parents: &[ParentLink {
                    relation: ParentRelation::Spawn,
                    source: "codex".to_string(),
                    source_id: "src-parent".to_string(),
                    parent_action_id: None,
                }],
                parser_version: Some(1),
            },
        )
        .unwrap();

    let mut app = app_for_store(&store);
    assert!(app.viewing.load(parent.clone(), &store));
    app.mode = AppMode::Viewing;
    assert_eq!(app.viewing.children.len(), 1);

    app.handle_key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE), &store);
    app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), &store);
    assert!(matches!(app.mode, AppMode::Viewing));
    assert_eq!(app.viewing.session.as_ref().map(|s| s.id.as_str()), Some(child.id.as_str()));

    app.handle_key(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL), &store);
    assert!(matches!(app.mode, AppMode::ConfirmForget));
    app.handle_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE), &store);
    assert!(matches!(app.mode, AppMode::Viewing));
    assert_eq!(app.viewing.session.as_ref().map(|s| s.id.as_str()), Some("parent"));
    assert!(app.viewing.children.is_empty());
    assert!(store.is_native_session_ignored("codex", "src-child").unwrap());

    app.handle_key(KeyEvent::new(KeyCode::Delete, KeyModifiers::NONE), &store);
    assert!(matches!(app.mode, AppMode::ConfirmForget));
    app.handle_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE), &store);
    assert!(matches!(app.mode, AppMode::Search));
    assert!(app.results.is_empty());
    assert!(store.is_native_session_ignored("codex", "src-parent").unwrap());
}

#[test]
fn forget_guards_team_sessions_and_in_flight_sync() {
    let store = Store::open_in_memory().unwrap();
    let local = seed_session(&store, "local", "src-local", "Local", 2000);
    let mut app = app_for_store(&store);

    let mut team = crate::types::test_support::session("team:abc");
    team.source = "codex".to_string();
    team.source_id = "team-src".to_string();
    team.locations.push(crate::host::Location {
        host: crate::host::Host { id: "team".into(), name: "team:alice".into(), revision: 0 },
        directory: None,
        source_file_path: None,
        observed_at: 0,
    });
    app.results.insert(0, SearchResult { session: team, snippet: None });
    app.selected_index = 0;

    app.handle_key(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL), &store);
    assert!(matches!(app.mode, AppMode::Search));
    assert!(app.status_message.as_deref().is_some_and(|msg| msg.contains("Team remote sessions")));

    app.selected_index = 1;
    assert_eq!(app.results[1].session.id, local.id);
    app.sync_in_flight = true;
    app.handle_key(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL), &store);
    assert!(matches!(app.mode, AppMode::ConfirmForget));
    app.handle_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE), &store);
    assert!(matches!(app.mode, AppMode::Search));
    assert!(!store.is_native_session_ignored("codex", "src-local").unwrap());
    assert!(app.status_message.as_deref().is_some_and(|msg| msg.contains("Sync in progress")));
    let syncing_screen = render_text(&app, 100, 24);
    assert!(syncing_screen.contains("Sync in progress"), "screen:\n{syncing_screen}");
}

#[test]
fn confirm_forget_narrow_terminal_and_symlink_db_path_matching() {
    let store = Store::open_in_memory().unwrap();
    seed_session(&store, "s1", "src-narrow-1", "Narrow Pane Session", 2000);
    let mut app = app_for_store(&store);
    app.viewing.preview_session_id = Some("s1".to_string());

    app.handle_key(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL), &store);
    assert!(matches!(app.mode, AppMode::ConfirmForget));
    let narrow = render_text(&app, 60, 24);
    assert!(narrow.contains("[Y]"), "narrow screen:\n{narrow}");
    assert!(narrow.contains("[N]"), "narrow screen:\n{narrow}");

    app.handle_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE), &store);
    assert!(app.viewing.preview_session_id.is_none());

    #[cfg(unix)]
    {
        let dir = tempfile::tempdir().unwrap();
        let real_dir = dir.path().join("real");
        std::fs::create_dir_all(&real_dir).unwrap();
        let db = real_dir.join("recall.db");
        std::fs::write(&db, b"").unwrap();
        let link_dir = dir.path().join("link");
        std::os::unix::fs::symlink(&real_dir, &link_dir).unwrap();
        assert!(super::paths_match_same_file(&db, &link_dir.join("recall.db")));
    }
}

#[test]
fn remote_only_forget_modal_and_status_report_sync_id_and_index_only() {
    let store = Store::open_in_memory().unwrap();
    let mut remote = seed_session(&store, "rem-1", "src-rem-1", "Remote Replica", 3000);
    remote.is_import = true;
    store.conn.execute("DELETE FROM native_bindings WHERE session_id = 'rem-1'", []).unwrap();
    store
        .conn
        .execute("INSERT INTO session_sync(session_id, sync_id) VALUES ('rem-1', 'sync-rem-1')", [])
        .unwrap();

    let mut app = app_for_store(&store);
    app.handle_key(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL), &store);
    assert!(matches!(app.mode, AppMode::ConfirmForget));
    let screen = render_text(&app, 96, 24);
    assert!(
        screen.contains("recall session unforget --sync-id sync-rem-1"),
        "remote modal screen:\n{screen}"
    );
    assert!(
        screen.contains("Removes this remote replica from the local Recall index only."),
        "remote modal screen:\n{screen}"
    );

    app.handle_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE), &store);
    assert!(matches!(app.mode, AppMode::Search));
    assert!(store.is_sync_id_ignored("sync-rem-1").unwrap());
    assert!(!store.is_native_session_ignored("codex", "src-rem-1").unwrap());
    let status = app.status_message.as_deref().unwrap_or("");
    assert!(status.contains("--sync-id sync-rem-1"), "status: {status}");
    assert!(status.contains("index only"), "status: {status}");
}

#[test]
fn batch_forget_prunes_reconciled_missing_sessions_without_aborting_transaction() {
    let store = Store::open_in_memory().unwrap();
    seed_session(&store, "s1", "src-1", "Alpha", 1000);
    seed_session(&store, "s2", "src-2", "Beta", 2000);
    seed_session(&store, "s3", "src-3", "Gamma", 3000);
    let mut app = app_for_store(&store);

    app.handle_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE), &store);
    app.handle_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE), &store);
    assert_eq!(app.selection.len(), 2);

    store.delete_session_data("codex", "src-2").unwrap();

    app.handle_key(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL), &store);
    assert!(matches!(app.mode, AppMode::ConfirmForget));
    app.handle_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE), &store);

    assert!(matches!(app.mode, AppMode::Search));
    assert!(app.selection.is_empty());
    assert!(store.is_native_session_ignored("codex", "src-3").unwrap());
    assert!(!store.is_native_session_ignored("codex", "src-2").unwrap());
    assert_eq!(
        app.status_message.as_deref(),
        Some("Forgot 1 session (1 already missing, native files untouched)")
    );

    app.handle_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE), &store);
    store.delete_session_data("codex", "src-1").unwrap();
    app.handle_key(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL), &store);
    app.handle_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE), &store);
    assert!(app.selection.is_empty());
    assert_eq!(app.status_message.as_deref(), Some("Selected session is already missing"));
}

#[test]
fn confirm_forget_popup_shows_trash_action_only_when_enabled() {
    let store = Store::open_in_memory().unwrap();
    seed_session(&store, "s1", "src-1", "First Session", 2000);
    let mut app = app_for_store(&store);

    app.handle_key(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL), &store);
    assert!(matches!(app.mode, AppMode::ConfirmForget));
    assert!(!app.pending_forget.as_ref().unwrap().can_trash_native);

    let hidden_screen = render_text(&app, 90, 24);
    assert!(!hidden_screen.contains("[T]"), "screen:\n{hidden_screen}");
    // Pressing 't' when trash is unavailable leaves the confirmation popup open.
    app.handle_key(KeyEvent::new(KeyCode::Char('t'), KeyModifiers::NONE), &store);
    assert!(matches!(app.mode, AppMode::ConfirmForget));

    app.pending_forget.as_mut().unwrap().can_trash_native = true;
    let shown_screen = render_text(&app, 90, 24);
    assert!(shown_screen.contains("[T]"), "screen:\n{shown_screen}");
    assert!(shown_screen.contains("trash native"), "screen:\n{shown_screen}");
}
