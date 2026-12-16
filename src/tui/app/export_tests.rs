use super::*;
use crate::types::{Role, Session};
use std::fs::File;
use std::io::BufReader;

fn sample_session(id: &str, source: &str, title: &str) -> Session {
    Session {
        id: id.to_string(),
        source: source.to_string(),
        source_id: format!("src-{id}"),
        title: title.to_string(),
        directory: Some("/tmp/project".to_string()),
        repo_remote: None,
        repo_slug: None,
        repo_name: None,
        started_at: 1_700_000_000_000,
        updated_at: None,
        message_count: 1,
        entrypoint: None,
        custom_title: None,
        summary: None,
        duration_minutes: None,
        source_file_path: None,
        is_import: false,
        locations: Vec::new(),
        alternative_versions: 0,
    }
}

fn sample_message(session_id: &str, seq: u32, role: Role, text: &str) -> Message {
    Message {
        session_id: session_id.to_string(),
        role,
        content: text.to_string(),
        timestamp: Some(1_700_000_000_000),
        seq,
    }
}

fn drain_export(app: &mut App) {
    for _ in 0..200 {
        app.poll_export();
        if app.export.rx.is_none() {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("timed out waiting for export worker");
}

#[test]
fn toggle_extension_switches_between_md_and_jsonl() {
    assert_eq!(toggle_export_extension("/tmp/recall-demo.md"), "/tmp/recall-demo.jsonl");
    assert_eq!(toggle_export_extension("/tmp/recall-demo.jsonl"), "/tmp/recall-demo.md");
    assert_eq!(toggle_export_extension("/tmp/recall-demo.txt"), "/tmp/recall-demo.jsonl");
    assert_eq!(toggle_export_extension("/tmp/recall-demo"), "/tmp/recall-demo.jsonl");
    assert_eq!(ExportFormat::from_path("/tmp/a.MD"), ExportFormat::Markdown);
    assert_eq!(ExportFormat::from_path("/tmp/a.JSONL"), ExportFormat::Jsonl);
    assert_eq!(ExportFormat::from_path("/tmp/a.TXT"), ExportFormat::Text);
}

#[test]
fn export_defaults_to_markdown_toggles_with_tab_and_restores_origin() {
    let store = Store::open_in_memory().unwrap();
    let mut app = App::new(&store, vec![("codex".into(), "CDX".into())], AppConfig::default());
    let first = sample_session("s1", "codex", "Sync plan");
    let second = sample_session("s2", "claude-code", "Review sync");

    app.viewing.session = Some(first.clone());
    app.mode = AppMode::Viewing;
    app.start_export();
    assert!(matches!(app.mode, AppMode::ExportInput));
    assert_eq!(app.export.origin, ExportOrigin::Viewing);
    assert!(app.export.path.ends_with(".md"));

    app.handle_export_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE), &store);
    assert!(app.export.path.ends_with(".jsonl"));
    assert_eq!(app.export.cursor, app.export.path.len());

    app.handle_export_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE), &store);
    assert!(app.export.path.ends_with(".md"));

    app.handle_export_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE), &store);
    assert!(matches!(app.mode, AppMode::Viewing));
    assert!(app.export.sessions.is_empty());

    app.mode = AppMode::Search;
    app.start_export_sessions(vec![first, second], ExportOrigin::SelectedSessions);
    assert_eq!(app.export.origin, ExportOrigin::SelectedSessions);
    assert!(app.export.path.contains("recall-2-sessions-"));
    assert!(app.export.path.ends_with(".md"));

    app.handle_export_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE), &store);
    assert!(matches!(app.mode, AppMode::Search));
}

#[test]
fn async_export_writes_md_txt_and_roundtrip_jsonl_from_file_backed_store() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("recall.db");
    let store = Store::open_at(&db_path).unwrap();

    let first = sample_session("s1", "claude-code", "Design | Sync");
    let second = sample_session("s2", "codex", "Implement Sync");
    store.insert_session(&first).unwrap();
    store.insert_session(&second).unwrap();
    store
        .insert_messages(&[
            sample_message("s1", 0, Role::User, "Let us design sync"),
            sample_message("s2", 0, Role::Assistant, "Implemented sync"),
        ])
        .unwrap();

    let mut app = App::new(
        &store,
        vec![("claude-code".into(), "CC".into()), ("codex".into(), "CDX".into())],
        AppConfig::default(),
    );

    let md_path = dir.path().join("bundle.md");
    app.start_export_sessions(vec![first.clone(), second.clone()], ExportOrigin::SelectedSessions);
    app.export.path = md_path.display().to_string();
    app.export.cursor = app.export.path.len();
    app.handle_export_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), &store);
    assert!(matches!(app.mode, AppMode::Search));
    drain_export(&mut app);
    let md = std::fs::read_to_string(&md_path).unwrap();
    assert!(md.contains("# Recall Session Bundle (2 sessions)"));
    assert!(md.contains("Design \\| Sync"));
    assert!(md.contains("Implemented sync"));

    let txt_path = dir.path().join("bundle.txt");
    app.start_export_sessions(vec![first.clone(), second.clone()], ExportOrigin::SelectedSessions);
    app.export.path = txt_path.display().to_string();
    app.export.cursor = app.export.path.len();
    app.handle_export_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), &store);
    drain_export(&mut app);
    let txt = std::fs::read_to_string(&txt_path).unwrap();
    assert!(txt.contains("Session: Design | Sync"));
    assert!(txt.contains("Session: Implement Sync"));

    let jsonl_path = dir.path().join("bundle.jsonl");
    app.start_export_sessions(vec![first, second], ExportOrigin::SelectedSessions);
    app.export.path = jsonl_path.display().to_string();
    app.export.cursor = app.export.path.len();
    app.handle_export_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), &store);
    drain_export(&mut app);
    assert_eq!(
        app.status_message.as_deref(),
        Some(format!("Exported to {}", jsonl_path.display()).as_str())
    );

    let reimport_store = Store::open_in_memory().unwrap();
    let summary = crate::import::import_jsonl(
        &reimport_store,
        false,
        BufReader::new(File::open(&jsonl_path).unwrap()),
    )
    .unwrap();
    assert_eq!(summary.total, 2);
    assert_eq!(summary.imported, 2);
    let id1: String = reimport_store
        .conn
        .query_row(
            "SELECT id FROM sessions WHERE source = ?1 AND source_id = ?2",
            ["claude-code", "src-s1"],
            |row| row.get(0),
        )
        .unwrap();
    let id2: String = reimport_store
        .conn
        .query_row(
            "SELECT id FROM sessions WHERE source = ?1 AND source_id = ?2",
            ["codex", "src-s2"],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(reimport_store.get_messages(&id1).unwrap()[0].content, "Let us design sync");
    assert_eq!(reimport_store.get_messages(&id2).unwrap()[0].content, "Implemented sync");
}

#[test]
fn export_input_renders_over_both_search_and_viewing_origins() {
    use ratatui::{Terminal, backend::TestBackend};

    let store = Store::open_in_memory().unwrap();
    let mut app = App::new(&store, vec![("codex".into(), "CDX".into())], AppConfig::default());
    let session = sample_session("s1", "codex", "Render check");

    for origin in [ExportOrigin::Viewing, ExportOrigin::SelectedSessions] {
        if origin == ExportOrigin::Viewing {
            app.viewing.session = Some(session.clone());
        }
        if origin == ExportOrigin::SelectedSessions {
            app.selection.toggle(session.clone());
        }
        app.start_export_sessions(vec![session.clone()], origin);
        let mut terminal = Terminal::new(TestBackend::new(90, 20)).unwrap();
        terminal.draw(|frame| crate::tui::ui::render(frame, &app)).unwrap();
        let rendered: String =
            terminal.backend().buffer().content().iter().map(|cell| cell.symbol()).collect();
        assert!(rendered.contains("Tab .md/.jsonl"), "missing popup title: {rendered}");
    }
}

#[test]
fn jsonl_export_rejects_team_virtual_sessions() {
    let store = Store::open_in_memory().unwrap();
    let mut app = App::new(&store, vec![("codex".into(), "CDX".into())], AppConfig::default());
    let mut team = sample_session("team-1", "codex", "Remote thread");
    team.locations.push(crate::host::Location {
        host: crate::host::Host { id: "team".into(), name: "team:alice".into(), revision: 0 },
        directory: None,
        source_file_path: None,
        observed_at: 0,
    });

    app.start_export_sessions(vec![team], ExportOrigin::Viewing);
    app.export.path = "/tmp/team.jsonl".to_string();
    app.export.cursor = app.export.path.len();
    app.handle_export_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), &store);

    assert!(app.export.rx.is_none());
    assert!(app.status_message.as_deref().unwrap().contains("cannot be exported as JSONL"));
}

#[test]
fn export_guards_in_flight_job_and_skips_missing_selected_sessions() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("recall.db");
    let store = Store::open_at(&db_path).unwrap();
    let first = sample_session("s1", "codex", "Kept Session");
    let second = sample_session("s2", "codex", "Reconciled Away");
    store.insert_session(&first).unwrap();
    store.insert_session(&second).unwrap();
    store
        .insert_messages(&[
            sample_message("s1", 0, Role::User, "Kept message"),
            sample_message("s2", 0, Role::User, "Vanished message"),
        ])
        .unwrap();

    let mut app = App::new(&store, vec![("codex".into(), "CDX".into())], AppConfig::default());
    let (_tx, rx) = mpsc::channel();
    app.export.rx = Some(rx);
    app.start_export_sessions(vec![first.clone()], ExportOrigin::SelectedSessions);
    assert!(!matches!(app.mode, AppMode::ExportInput));
    assert_eq!(app.status_message.as_deref(), Some("Export already in progress"));
    app.export.rx = None;

    app.results = vec![
        SearchResult { session: first.clone(), snippet: None },
        SearchResult { session: second.clone(), snippet: None },
    ];
    app.selected_index = 1;
    app.result_scroll_offset = 1;
    app.selection.toggle(first.clone());
    app.selection.toggle(second.clone());
    store.delete_session_data("codex", "src-s2").unwrap();

    let md_path = dir.path().join("partial.md");
    app.start_export_sessions(vec![first, second], ExportOrigin::SelectedSessions);
    app.export.path = md_path.display().to_string();
    app.export.cursor = app.export.path.len();
    app.handle_export_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), &store);
    drain_export(&mut app);

    let md = std::fs::read_to_string(&md_path).unwrap();
    assert!(md.contains("Kept message"));
    assert!(!md.contains("Reconciled Away"));
    assert_eq!(app.selection.len(), 1);
    assert_eq!(app.results.len(), 1);
    assert_eq!(app.selected_index, 0);
    assert_eq!(app.result_scroll_offset, 0);
    assert!(app.status_message.as_deref().unwrap().contains("(1 already missing)"));
}
