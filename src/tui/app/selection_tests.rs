use ratatui::{Terminal, backend::TestBackend};

use super::*;
use crate::types::{SearchResult, Session};

fn sample_result(id: &str, source: &str, title: &str, message_count: u32) -> SearchResult {
    SearchResult {
        session: Session {
            id: id.to_string(),
            source: source.to_string(),
            source_id: format!("src-{id}"),
            title: title.to_string(),
            directory: Some("/tmp/repo".to_string()),
            repo_remote: None,
            repo_slug: None,
            repo_name: None,
            started_at: 1_700_000_000_000,
            updated_at: None,
            message_count,
            entrypoint: None,
            custom_title: None,
            summary: None,
            duration_minutes: None,
            source_file_path: None,
            is_import: false,
            locations: Vec::new(),
            alternative_versions: 0,
        },
        snippet: None,
    }
}

fn team_result(id: &str, title: &str) -> SearchResult {
    let mut result = sample_result(id, "codex", title, 2);
    result.session.locations.push(crate::host::Location {
        host: crate::host::Host { id: "team".into(), name: "team:alice".into(), revision: 0 },
        directory: None,
        source_file_path: None,
        observed_at: 0,
    });
    result
}

fn test_app_and_store() -> (App, Store) {
    let store = Store::open_in_memory().unwrap();
    let app = App::new(
        &store,
        vec![("claude-code".into(), "CC".into()), ("codex".into(), "CDX".into())],
        AppConfig::default(),
    );
    (app, store)
}

fn render_text(app: &App, width: u16, height: u16) -> String {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal.draw(|frame| crate::tui::ui::render(frame, app)).unwrap();
    (0..height)
        .map(|y| {
            (0..width).map(|x| terminal.backend().buffer()[(x, y)].symbol()).collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn default_search_preserves_space_typing_and_hides_checkboxes_when_empty() {
    let (mut app, store) = test_app_and_store();
    app.results = vec![sample_result("s1", "claude-code", "Design remote sync", 2)];

    let before = render_text(&app, 90, 14);
    assert!(!before.contains("[ ]"));
    assert!(!before.contains("[✓]"));

    app.handle_search_key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE), &store);
    app.handle_search_key(KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE), &store);
    app.handle_search_key(KeyEvent::new(KeyCode::Char('b'), KeyModifiers::NONE), &store);
    assert_eq!(app.query, "a b");

    app.handle_search_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE), &store);
    assert_eq!(app.selection.len(), 1);
    app.handle_search_key(KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE), &store);
    app.handle_search_key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::NONE), &store);
    assert_eq!(app.query, "a b c");
}

#[test]
fn cross_search_selection_preserves_order_and_layered_esc() {
    let (mut app, store) = test_app_and_store();
    let first = sample_result("s1", "claude-code", "Design sync", 2);
    app.results = vec![first, sample_result("s2", "codex", "Implement sync", 3)];
    app.query = "sync".to_string();
    app.cursor_pos = app.query.len();

    app.handle_search_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE), &store);
    assert_eq!(app.selection.len(), 1);
    assert_eq!(app.selected_index, 1);

    app.handle_search_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE), &store);
    assert!(app.query.is_empty());
    assert_eq!(app.selection.len(), 1);
    assert!(!app.should_quit);

    let third = sample_result("s3", "codex", "Review sync", 4);
    app.results = vec![third, sample_result("s2", "codex", "Implement sync", 3)];
    app.selected_index = 0;
    app.handle_search_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE), &store);
    let ids: Vec<&str> = app.selection.sessions().iter().map(|s| s.id.as_str()).collect();
    assert_eq!(ids, vec!["s1", "s3"]);

    app.handle_search_key(KeyEvent::new(KeyCode::BackTab, KeyModifiers::SHIFT), &store);
    assert_eq!(app.selected_index, 0);
    assert_eq!(app.selection.len(), 3);

    app.viewing.session = Some(sample_result("s4", "claude-code", "Viewing tab", 1).session);
    app.mode = AppMode::Viewing;
    app.handle_viewing_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE), &store);
    assert!(app.selection.contains("s4"));
    app.handle_viewing_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE), &store);
    assert!(!app.selection.contains("s4"));

    app.mode = AppMode::Search;
    app.handle_search_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE), &store);
    assert!(app.selection.is_empty());
    assert!(!app.should_quit);

    app.handle_search_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE), &store);
    assert!(app.should_quit);
}

#[test]
fn ctrl_a_toggles_only_listed_results_skips_team_and_preserves_out_of_list_selection() {
    let (mut app, store) = test_app_and_store();
    let kept = sample_result("outside", "claude-code", "Selected earlier", 2);
    app.selection.toggle(kept.session);

    app.results = vec![
        sample_result("l1", "codex", "Listed one", 2),
        team_result("team-1", "Team remote"),
        sample_result("l2", "codex", "Listed two", 2),
    ];

    app.handle_search_key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL), &store);
    let ids: Vec<&str> = app.selection.sessions().iter().map(|s| s.id.as_str()).collect();
    assert_eq!(ids, vec!["outside", "l1", "l2"]);
    assert!(app.status_message.as_deref().unwrap().contains("2 listed results"));

    app.handle_search_key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL), &store);
    let ids: Vec<&str> = app.selection.sessions().iter().map(|s| s.id.as_str()).collect();
    assert_eq!(ids, vec!["outside"]);
    assert!(app.status_message.as_deref().unwrap().contains("Unselected 2 listed results"));

    app.selected_index = 1;
    app.handle_search_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE), &store);
    assert!(!app.selection.contains("team-1"));
    assert!(app.status_message.as_deref().unwrap().contains("Team remote sessions"));

    app.selection.clear();
    app.results = vec![sample_result("solo", "codex", "Single listed", 1)];
    app.handle_search_key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL), &store);
    assert_eq!(app.status_message.as_deref(), Some("Selected 1 listed result (1 total selected)"));
    app.handle_search_key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL), &store);
    assert_eq!(
        app.status_message.as_deref(),
        Some("Unselected 1 listed result (0 total selected)")
    );
}

#[test]
fn selected_sessions_modal_renders_and_dispatches_actions_and_guards_share_cap() {
    let (mut app, store) = test_app_and_store();
    let first = sample_result("s1", "claude-code", "中文长标题测试多选宽度预算不能裁切时间列", 2);
    let second = sample_result("s2", "codex", "Implement batch actions", 3);
    store.insert_session(&first.session).unwrap();
    store.insert_session(&second.session).unwrap();
    app.results = vec![first, second];

    app.handle_search_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE), &store);
    app.handle_search_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE), &store);

    let search_screen = render_text(&app, 84, 14);
    assert!(search_screen.contains("2 selected"));
    assert!(search_screen.contains("[✓]"));
    assert!(search_screen.contains("actions (2)"));

    app.handle_search_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), &store);
    assert!(matches!(app.mode, AppMode::SelectedSessions));
    let modal_screen = render_text(&app, 88, 18);
    assert!(modal_screen.contains("2 sessions selected"));
    assert!(modal_screen.contains("[e] export"));
    assert!(modal_screen.contains("[s] share"));

    app.handle_selected_sessions_key(KeyEvent::new(KeyCode::Char('e'), KeyModifiers::NONE), &store);
    assert!(matches!(app.mode, AppMode::ExportInput));
    assert_eq!(app.export.origin, ExportOrigin::SelectedSessions);
    assert_eq!(app.export.sessions.len(), 2);
    app.handle_export_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE), &store);
    assert!(matches!(app.mode, AppMode::SelectedSessions));

    app.handle_selected_sessions_key(KeyEvent::new(KeyCode::Char('o'), KeyModifiers::NONE), &store);
    assert!(matches!(app.mode, AppMode::Viewing));
    assert_eq!(app.viewing.session.as_ref().unwrap().id, "s1");
    assert_eq!(app.selection.len(), 2);

    app.mode = AppMode::SelectedSessions;
    app.handle_selected_sessions_key(KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE), &store);
    assert_eq!(app.selection.len(), 1);
    assert_eq!(app.selection.sessions()[0].id, "s2");

    app.handle_selected_sessions_key(KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE), &store);
    assert!(app.selection.is_empty());
    assert!(matches!(app.mode, AppMode::Search));

    for idx in 0..=MAX_BUNDLE_SESSIONS {
        let session =
            sample_result(&format!("cap-{idx}"), "codex", &format!("Cap {idx}"), 1).session;
        store.insert_session(&session).unwrap();
        app.selection.toggle(session);
    }
    app.open_selected_sessions_menu();
    let cap_modal = render_text(&app, 96, 18);
    assert!(cap_modal.contains(&format!("(max {MAX_BUNDLE_SESSIONS})")));
    app.handle_selected_sessions_key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::NONE), &store);
    assert!(
        app.status_message
            .as_deref()
            .unwrap()
            .contains(&format!("at most {MAX_BUNDLE_SESSIONS} non-empty sessions"))
    );
    assert!(matches!(app.mode, AppMode::SelectedSessions));

    app.share_popup = Some(SharePopup {
        url: Some("https://example.com/bundle".into()),
        message: "Shared 2 sessions".into(),
        is_error: false,
        origin: ResumeOrigin::Search,
    });
    app.mode = AppMode::ShareResult;
    let share_screen = render_text(&app, 96, 18);
    assert!(share_screen.contains("https://example.com/bundle"));
    app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE), &store);
    assert!(matches!(app.mode, AppMode::Search));

    app.open_selected_sessions_menu();
    app.handle_selected_sessions_key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE), &store);
    assert!(app.selection.is_empty());
    assert!(matches!(app.mode, AppMode::Search));
}

#[test]
fn tab_scrolls_result_viewport_and_selected_modal_supports_wheel_preview_and_status_line() {
    let (mut app, store) = test_app_and_store();
    app.terminal_area = ratatui::layout::Rect::new(0, 0, 90, 12);
    app.results = (0..12)
        .map(|i| {
            let result = sample_result(&format!("s{i}"), "codex", &format!("Session {i}"), 1);
            store.insert_session(&result.session).unwrap();
            result
        })
        .collect();

    for _ in 0..8 {
        app.handle_search_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE), &store);
    }
    assert_eq!(app.selected_index, 8);
    assert!(app.result_scroll_offset > 0);
    let scrolled_down = app.result_scroll_offset;

    for _ in 0..8 {
        app.handle_search_key(KeyEvent::new(KeyCode::BackTab, KeyModifiers::SHIFT), &store);
    }
    assert_eq!(app.selected_index, 0);
    assert!(app.result_scroll_offset < scrolled_down);

    app.selection.clear();
    for i in 0..10 {
        app.selection.toggle(app.results[i].session.clone());
    }
    app.open_selected_sessions_menu();
    assert_eq!(app.selection.menu_cursor(), 0);
    app.handle_scroll_down(&store);
    assert_eq!(app.selection.menu_cursor(), 1);
    app.handle_scroll_up(&store);
    assert_eq!(app.selection.menu_cursor(), 0);

    app.status_message = Some("Status line visible".to_string());
    let screen_22 = render_text(&app, 90, 22);
    let last_line = screen_22.lines().last().unwrap_or("");
    assert!(last_line.contains("Status line visible"), "last_line: {last_line}");

    app.handle_selected_sessions_key(KeyEvent::new(KeyCode::Char('v'), KeyModifiers::NONE), &store);
    assert!(matches!(app.mode, AppMode::SelectedSessions));

    for i in 0..10 {
        store.delete_session_data("codex", &format!("src-s{i}")).unwrap();
    }
    app.selected_index = app.results.len() - 1;
    app.result_scroll_offset = app.results.len() - 1;
    app.handle_selected_sessions_key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::NONE), &store);
    assert!(matches!(app.mode, AppMode::Search));
    assert!(app.selection.is_empty());
    assert_eq!(app.results.len(), 2);
    assert!(app.selected_index < app.results.len());
    assert!(app.result_scroll_offset < app.results.len());
    assert_eq!(app.status_message.as_deref(), Some("All selected sessions are already missing"));
}
