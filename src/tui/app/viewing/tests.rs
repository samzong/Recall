use super::*;
use crate::types::Role;
use crate::types::test_support::{message, session};
use ratatui::{Terminal, backend::TestBackend};

#[test]
fn loading_view_is_clean_and_can_be_left_without_exporting_empty_content() {
    crate::db::schema::register_sqlite_vec();
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open_at(&dir.path().join("recall.db")).unwrap();
    let target = session("loading");
    store
        .persist_session_with_usage(
            &target,
            &[message("loading", Role::User, "transcript", 0)],
            &[],
            Some(1),
        )
        .unwrap();
    let mut app = App::new(&store, Vec::new(), AppConfig::default());
    app.results =
        vec![SearchResult { session: target, match_source: MatchSource::Fts, snippet: None }];
    app.viewing.messages = vec![message("old", Role::User, "stale content", 0)];
    app.enter_viewing(&store);
    assert!(matches!(app.mode, AppMode::Viewing));
    assert!(app.viewing.loading);
    let mut terminal = Terminal::new(TestBackend::new(80, 20)).unwrap();
    terminal.draw(|frame| crate::tui::ui::render(frame, &app)).unwrap();
    let buffer = terminal.backend().buffer();
    let text: String = buffer.content.iter().map(|cell| cell.symbol()).collect();
    assert!(text.contains("Loading session..."));
    assert!(!text.contains("stale content"));
    app.handle_key(KeyEvent::new(KeyCode::Char('e'), KeyModifiers::NONE), &store);
    assert!(matches!(app.mode, AppMode::Viewing));
    app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE), &store);
    assert!(matches!(app.mode, AppMode::Search));
    for _ in 0..20 {
        app.poll_viewing(&store);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(app.viewing.session.is_none());
    assert!(app.viewing.messages.is_empty());
}
