use super::*;
use crate::types::Role;
use crate::types::test_support::{message, session};
use ratatui::{Terminal, backend::TestBackend};

#[test]
fn loading_view_is_clean_and_can_be_left_without_exporting_empty_content() {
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
    app.results = vec![SearchResult { session: target, snippet: None }];
    app.viewing.messages = vec![message("old", Role::User, "stale content", 0)];
    app.enter_viewing(&store);
    assert!(matches!(app.mode, AppMode::Viewing));
    assert!(app.viewing.loading);
    let mut terminal = Terminal::new(TestBackend::new(80, 20)).unwrap();
    terminal.draw(|frame| crate::tui::ui::render(frame, &app)).unwrap();
    let buffer = terminal.backend().buffer();
    let text: String = buffer.content.iter().map(ratatui::buffer::Cell::symbol).collect();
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

#[test]
fn preview_dispatch_leaves_input_responsive_while_worker_waits() {
    let store = Store::open_in_memory().unwrap();
    let mut app = App::new(&store, Vec::new(), AppConfig::default());
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let started = Instant::now();
    app.dispatch_preview(PreviewTarget::SharePicker, move || {
        entered_tx.send(()).unwrap();
        let _released = release_rx.recv_timeout(Duration::from_millis(800));
        Err("render failed".to_string())
    });
    assert!(started.elapsed() < Duration::from_millis(300));
    entered_rx.recv_timeout(Duration::from_secs(2)).unwrap();
    app.poll_preview();
    assert_eq!(app.status_message.as_deref(), Some("Opening preview..."));
    app.handle_key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL), &store);
    assert!(app.should_quit);
    release_tx.send(()).unwrap();
}

fn preview_response_channel(app: &mut App) -> mpsc::Sender<PreviewResponse> {
    let (tx, rx) = mpsc::channel();
    app.preview_rx = Some(rx);
    app.preview_request_id = 2;
    tx
}

#[test]
fn stale_preview_response_cannot_replace_status_or_session_cache() {
    let store = Store::open_in_memory().unwrap();
    let mut app = App::new(&store, Vec::new(), AppConfig::default());
    app.mode = AppMode::Viewing;
    app.viewing.session = Some(session("current"));
    app.status_message = Some("Opening preview...".to_string());
    let tx = preview_response_channel(&mut app);
    for (request_id, session_id) in [(1, "current"), (2, "previous")] {
        tx.send(PreviewResponse {
            request_id,
            target: PreviewTarget::Session { session_id: session_id.into(), generation: 0 },
            elapsed_ms: 12,
            file: Some(Arc::new(tempfile::NamedTempFile::new().unwrap())),
            result: Ok(()),
        })
        .unwrap();
        app.poll_preview();
        assert!(app.viewing.local_preview.is_none());
        if request_id == 1 {
            assert_eq!(app.status_message.as_deref(), Some("Opening preview..."));
        }
    }
}

#[test]
fn preview_file_survives_picker_close_and_session_switch() {
    let store = Store::open_in_memory().unwrap();
    for target in [
        PreviewTarget::SharePicker,
        PreviewTarget::Session { session_id: "a".into(), generation: 0 },
    ] {
        let mut app = App::new(&store, Vec::new(), AppConfig::default());
        app.mode = AppMode::Viewing;
        app.viewing.session = Some(session("a"));
        let tx = preview_response_channel(&mut app);
        let file = Arc::new(tempfile::NamedTempFile::new().unwrap());
        let path = file.path().to_path_buf();
        tx.send(PreviewResponse {
            request_id: 2,
            target,
            elapsed_ms: 10,
            file: Some(file),
            result: Ok(()),
        })
        .unwrap();
        app.poll_preview();
        app.share_picker = None;
        app.viewing.invalidate_preview();
        app.viewing.session = Some(session("b"));
        assert!(path.exists());
        drop(app);
        assert!(!path.exists());
    }
}

#[test]
fn preview_file_survives_navigation_before_worker_response() {
    let store = Store::open_in_memory().unwrap();
    let mut app = App::new(&store, Vec::new(), AppConfig::default());
    let tx = preview_response_channel(&mut app);
    let file = Arc::new(tempfile::NamedTempFile::new().unwrap());
    let path = file.path().to_path_buf();
    app.viewing.clear();
    tx.send(PreviewResponse {
        request_id: 2,
        target: PreviewTarget::Session { session_id: "departed".into(), generation: 0 },
        elapsed_ms: 10,
        file: Some(file),
        result: Ok(()),
    })
    .unwrap();
    app.poll_preview();
    assert!(app.viewing.local_preview.is_none());
    assert!(path.exists());
}

#[test]
fn invalidation_rejects_in_flight_preview_cache() {
    let store = Store::open_in_memory().unwrap();
    let mut app = App::new(&store, Vec::new(), AppConfig::default());
    app.mode = AppMode::Viewing;
    app.viewing.session = Some(session("current"));
    let tx = preview_response_channel(&mut app);
    let target = PreviewTarget::Session { session_id: "current".into(), generation: 0 };
    app.viewing.invalidate_preview();
    tx.send(PreviewResponse {
        request_id: 2,
        target,
        elapsed_ms: 10,
        file: Some(Arc::new(tempfile::NamedTempFile::new().unwrap())),
        result: Ok(()),
    })
    .unwrap();
    app.poll_preview();
    assert!(app.viewing.local_preview.is_none());
    assert!(app.last_opened_preview.is_some());
}

#[test]
fn late_older_preview_keeps_newest_file_alive() {
    let store = Store::open_in_memory().unwrap();
    let mut app = App::new(&store, Vec::new(), AppConfig::default());
    let tx = preview_response_channel(&mut app);
    let newest = Arc::new(tempfile::NamedTempFile::new().unwrap());
    let path = newest.path().to_path_buf();
    tx.send(PreviewResponse {
        request_id: 2,
        target: PreviewTarget::SharePicker,
        elapsed_ms: 10,
        file: Some(newest),
        result: Ok(()),
    })
    .unwrap();
    app.poll_preview();
    tx.send(PreviewResponse {
        request_id: 1,
        target: PreviewTarget::SharePicker,
        elapsed_ms: 20,
        file: Some(Arc::new(tempfile::NamedTempFile::new().unwrap())),
        result: Ok(()),
    })
    .unwrap();
    app.poll_preview();
    assert!(path.exists());
}
