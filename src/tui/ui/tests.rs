use super::*;
use ratatui::Terminal;
use ratatui::backend::TestBackend;

use crate::config::AppConfig;
use crate::db::store::Store;
use crate::tui::share_state::AppMode;
use crate::tui::share_state::SharePopup;
use crate::tui::viewing_state::SanitizedLine;
use crate::types::{Message, Role, SearchResult, Session};

fn test_app() -> App {
    let store = Store::open_in_memory().unwrap();
    App::new(&store, vec![("codex".to_string(), "CDX".to_string())], AppConfig::default())
}

fn numbered_session_result(n: usize) -> SearchResult {
    SearchResult {
        session: Session {
            source: "codex".to_string(),
            source_id: format!("source{n}"),
            title: format!("Session {n}"),
            message_count: 1,
            ..crate::types::test_support::session(&format!("session{n}"))
        },
        snippet: None,
    }
}

pub(in crate::tui) fn render_to_text(app: &App, width: u16, height: u16) -> String {
    let backend = TestBackend::new(width, height);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal.draw(|f| render(f, app)).unwrap();
    (0..height)
        .map(|y| buffer_row(terminal.backend().buffer(), y, width))
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn render_viewing_shows_subagent_hint_and_picker() {
    let mut app = test_app();
    app.viewing.session = Some(numbered_session_result(1).session);
    app.viewing.children =
        vec![numbered_session_result(2).session, numbered_session_result(3).session];
    app.viewing.messages = vec![Message {
        session_id: "session1".to_string(),
        role: Role::User,
        content: "hello".to_string(),
        timestamp: None,
        seq: 0,
        ..Default::default()
    }];

    app.mode = AppMode::Viewing;
    let viewing = render_to_text(&app, 80, 12);
    assert!(viewing.contains("▾ 2 subs"), "header hints at subagents:\n{viewing}");

    app.mode = AppMode::Subagents;
    let picker = render_to_text(&app, 80, 12);
    assert!(picker.contains("Subagents (2)"), "picker title:\n{picker}");
    assert!(picker.contains("Session 2"));
    assert!(picker.contains("Session 3"));
}

#[test]
fn render_subagents_picker_scrolls_selection_into_view() {
    let mut app = test_app();
    app.viewing.session = Some(numbered_session_result(1).session);
    app.viewing.children = (1..=20).map(|n| numbered_session_result(n).session).collect();
    app.viewing.child_selected = 19;
    app.mode = AppMode::Subagents;

    let picker = render_to_text(&app, 80, 12);

    assert!(picker.contains("Session 20"), "selected last row is visible:\n{picker}");
    assert!(picker.contains("Session 16"), "window keeps rows near the selection:\n{picker}");
    assert!(!picker.contains("Session 15"), "rows above the window are hidden:\n{picker}");
}

#[test]
fn render_share_result_popup_shows_share_url() {
    let mut app = test_app();
    app.mode = AppMode::ShareResult;
    app.results = vec![SearchResult {
        session: Session {
            title: "Test session".into(),
            directory: None,
            updated_at: None,
            duration_minutes: None,
            is_import: false,
            ..numbered_session_result(1).session
        },
        snippet: None,
    }];
    app.viewing.messages = vec![Message {
        session_id: "session1".to_string(),
        role: Role::User,
        content: "hello".to_string(),
        timestamp: None,
        seq: 0,
        ..Default::default()
    }];
    app.viewing.lines =
        vec![vec![SanitizedLine { text: "hello".to_string(), lower: "hello".to_string() }]];
    app.share_popup = Some(SharePopup {
        url: Some("https://recall-share.pages.dev/source1".to_string()),
        message: "Session shared".to_string(),
        is_error: false,
        origin: ResumeOrigin::Viewing,
    });

    let rendered = render_to_text(&app, 100, 18);

    assert!(rendered.contains("https://recall-share.pages.dev/source1"));
}

#[test]
fn render_handoff_target_picker_fits_short_terminal() {
    let mut app = test_app();
    app.mode = AppMode::HandoffTarget;
    app.handoff_targets = (0..17)
        .map(|index| crate::handoff::HandoffTarget {
            id: format!("t{index}"),
            label: format!("Target{index}"),
        })
        .collect();
    app.handoff_target_selected = 16;

    let rendered = render_to_text(&app, 90, 18);

    assert!(rendered.contains("Target16 (t16)"));
    assert!(!rendered.contains("Target0 (t0)"));
}

#[test]
fn usage_charts_render_today_daily_weekly_and_metric_toggles() {
    use std::collections::BTreeMap;

    use jiff::{ToSpan, ZonedDateTime};

    use crate::db::search::TimeRange;
    use crate::tui::usage_state::UsageTab;
    use crate::usage::{PeriodUsage, TokenTotals, UsageReport, UsageSummary};

    let now = ZonedDateTime::now();
    let today = now.date();
    let two_days_ago = today - 2.days();
    let iso_now = today.iso_week_date();
    let iso_prev = (today - 2.weeks()).iso_week_date();
    let mut hourly_today_tokens = [0i64; 24];
    let mut hourly_today_sessions = [0usize; 24];
    hourly_today_tokens[9] = 1_500;
    hourly_today_tokens[15] = 3_000;
    hourly_today_sessions[9] = 2;
    hourly_today_sessions[15] = 5;

    let mut daily_all_sessions = BTreeMap::new();
    daily_all_sessions.insert(two_days_ago.strftime("%Y-%m-%d").to_string(), 3);
    daily_all_sessions.insert(today.strftime("%Y-%m-%d").to_string(), 7);

    let week_prev = format!("{}-W{:02}", iso_prev.year(), iso_prev.week());
    let week_now = format!("{}-W{:02}", iso_now.year(), iso_now.week());
    let mut weekly_all_sessions = BTreeMap::new();
    weekly_all_sessions.insert(week_prev.clone(), 4);
    weekly_all_sessions.insert(week_now.clone(), 9);

    let report = UsageReport {
        scope: None,
        summary: UsageSummary {
            events: 10,
            sessions: 10,
            sources: 1,
            models: 1,
            token_source_events: BTreeMap::new(),
            tokens: TokenTotals { total_tokens: 4_500, ..TokenTotals::default() },
        },
        by_source: Vec::new(),
        by_model: Vec::new(),
        daily: vec![
            PeriodUsage {
                period: two_days_ago.strftime("%Y-%m-%d").to_string(),
                sessions: 3,
                events: 3,
                tokens: TokenTotals { total_tokens: 1_500, ..TokenTotals::default() },
            },
            PeriodUsage {
                period: today.strftime("%Y-%m-%d").to_string(),
                sessions: 7,
                events: 7,
                tokens: TokenTotals { total_tokens: 3_000, ..TokenTotals::default() },
            },
        ],
        weekly: vec![
            PeriodUsage {
                period: week_prev,
                sessions: 4,
                events: 4,
                tokens: TokenTotals { total_tokens: 1_500, ..TokenTotals::default() },
            },
            PeriodUsage {
                period: week_now,
                sessions: 9,
                events: 9,
                tokens: TokenTotals { total_tokens: 3_000, ..TokenTotals::default() },
            },
        ],
        monthly: Vec::new(),
        hourly_today_tokens,
        hourly_today_sessions,
        daily_all_sessions,
        weekly_all_sessions,
    };

    let mut app = test_app();
    app.mode = AppMode::Usage;
    app.usage.tab = UsageTab::Tokens;
    app.usage.year_report = Some(report.clone());
    app.usage.report = Some(report);

    app.usage.time_filter = TimeRange::Today;
    let today_tokens = render_to_text(&app, 100, 26);
    assert!(today_tokens.contains("Token Activity Map"));
    assert!(today_tokens.contains("Tokens Over Time (today)"));
    assert!(!today_tokens.contains("(24h)"));
    assert!(today_tokens.chars().any(|c| "▁▂▃▄▅▆▇█".contains(c)));

    app.usage.toggle_chart_metric();
    let today_sessions = render_to_text(&app, 100, 26);
    assert!(today_sessions.contains("Session Activity Map"));
    assert!(today_sessions.contains("Sessions Over Time (today)"));

    app.usage.time_filter = TimeRange::Week;
    let week_daily = render_to_text(&app, 100, 26);
    assert!(week_daily.contains("Sessions Over Time (daily)"));

    app.usage.toggle_granularity();
    let week_weekly = render_to_text(&app, 100, 26);
    assert!(week_weekly.contains("Sessions Over Time (weekly)"));

    let narrow = render_to_text(&app, 55, 22);
    assert!(narrow.contains("Recall Usage"));
}

#[test]
fn share_picker_defaults_toggles_and_renders_counts() {
    use crate::db::store::SessionTopologyWrite;
    use crate::share::PublishBundleResult;
    use crate::types::{ParentLink, ParentRelation, ThreadRole};
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    let store = Store::open_in_memory().unwrap();
    let mut root = numbered_session_result(1).session;
    root.id = "root-1".into();
    root.source_id = "root-src".into();
    root.title = "Primary Thread".into();
    root.message_count = 1;

    let mut child_non_empty = numbered_session_result(2).session;
    child_non_empty.id = "child-1".into();
    child_non_empty.source_id = "child-src-1".into();
    child_non_empty.title = "NonEmpty Subagent".into();
    child_non_empty.message_count = 1;

    let mut child_empty = numbered_session_result(3).session;
    child_empty.id = "child-2".into();
    child_empty.source_id = "child-src-2".into();
    child_empty.title = "Empty Subagent".into();
    child_empty.message_count = 0;

    store
        .persist_session_with_usage_and_events_with_topology(
            &root,
            &[Message {
                session_id: "root-1".into(),
                role: Role::User,
                content: "hi".into(),
                timestamp: None,
                seq: 0,
                ..Default::default()
            }],
            &[],
            None,
            &[],
            None,
            &SessionTopologyWrite {
                thread_role: Some(ThreadRole::Primary),
                parents: &[],
                parser_version: Some(1),
            },
        )
        .unwrap();
    store
        .persist_session_with_usage_and_events_with_topology(
            &child_non_empty,
            &[Message {
                session_id: "child-1".into(),
                role: Role::User,
                content: "sub".into(),
                timestamp: None,
                seq: 0,
                ..Default::default()
            }],
            &[],
            None,
            &[],
            None,
            &SessionTopologyWrite {
                thread_role: Some(ThreadRole::Subagent),
                parents: &[ParentLink {
                    relation: ParentRelation::Spawn,
                    source: "codex".into(),
                    source_id: "root-src".into(),
                    parent_action_id: None,
                }],
                parser_version: Some(1),
            },
        )
        .unwrap();
    store
        .persist_session_with_usage_and_events_with_topology(
            &child_empty,
            &[],
            &[],
            None,
            &[],
            None,
            &SessionTopologyWrite {
                thread_role: Some(ThreadRole::Subagent),
                parents: &[ParentLink {
                    relation: ParentRelation::Spawn,
                    source: "codex".into(),
                    source_id: "root-src".into(),
                    parent_action_id: None,
                }],
                parser_version: Some(1),
            },
        )
        .unwrap();

    let mut app =
        App::new(&store, vec![("codex".to_string(), "CDX".to_string())], AppConfig::default());
    app.viewing.load(child_non_empty.clone(), &store);
    app.mode = AppMode::Viewing;

    app.handle_key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::NONE), &store);
    assert!(matches!(app.mode, AppMode::SharePicker));
    let picker = app.share_picker.as_ref().unwrap();
    assert_eq!(picker.items.len(), 3);
    assert!(picker.items[0].is_root && picker.items[0].checked);
    assert!(picker.items[1].checked);
    assert!(!picker.items[2].checked);

    let rendered = render_to_text(&app, 100, 14);
    assert!(rendered.contains("Share sessions (2/3)"));
    assert!(rendered.contains("[x] Primary Thread"));
    assert!(rendered.contains("0 msgs"));

    app.handle_key(KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE), &store);
    assert!(app.share_picker.as_ref().unwrap().items[0].checked);

    app.handle_key(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE), &store);
    app.handle_key(KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE), &store);
    assert!(!app.share_picker.as_ref().unwrap().items[1].checked);

    app.handle_key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE), &store);
    assert!(app.share_picker.as_ref().unwrap().items[1].checked);
    assert!(!app.share_picker.as_ref().unwrap().items[2].checked);

    app.handle_key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE), &store);
    assert!(app.share_picker.as_ref().unwrap().items[0].checked);
    assert!(!app.share_picker.as_ref().unwrap().items[1].checked);
    assert!(!app.share_picker.as_ref().unwrap().items[2].checked);

    app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE), &store);
    assert!(matches!(app.mode, AppMode::Viewing));
    assert!(app.share_picker.is_none());

    let (tx, rx) = std::sync::mpsc::channel();
    app.share_request_id = 5;
    app.share_publish_rx = Some(rx);
    tx.send(crate::tui::share_state::SharePublishResponse {
        request_id: 4,
        result: Ok(PublishBundleResult {
            url: "https://stale.example".into(),
            session_count: 1,
            bundle_diff: None,
        }),
    })
    .unwrap();
    app.poll_share_publish();
    assert!(app.share_popup.is_none());
}

fn buffer_row(buffer: &ratatui::buffer::Buffer, y: u16, width: u16) -> String {
    let mut row = String::new();
    for x in 0..width {
        row.push_str(buffer[(x, y)].symbol());
    }
    row
}

#[test]
fn graphics_mode_renders_icon_slots_and_omits_session_list_abbreviations() {
    use crate::tui::source_brand::{GraphicsProtocol, IconMode};

    let mut app = test_app();
    app.results = vec![numbered_session_result(1)];
    app.filters.active.sources = vec!["codex".to_string()];
    app.icon_mode = IconMode::Graphics(GraphicsProtocol::Kitty);

    let backend = TestBackend::new(100, 24);
    let mut terminal = Terminal::new(backend).unwrap();
    let mut slots = Vec::new();
    terminal.draw(|f| render_with_icons(f, &app, &mut slots)).unwrap();

    // Expect 1 icon in active filter bar + 1 icon in session list.
    assert_eq!(slots.len(), 2);
    let rendered = (0..24)
        .map(|y| buffer_row(terminal.backend().buffer(), y, 100))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(!rendered.contains("CDX"), "graphics mode should omit abbreviation in list/filter");
    assert!(rendered.contains("Session 1"));

    // Narrow window must still keep layout intact without panicking or hiding timestamps.
    let narrow_backend = TestBackend::new(28, 12);
    let mut narrow_term = Terminal::new(narrow_backend).unwrap();
    let mut narrow_slots = Vec::new();
    narrow_term.draw(|f| render_with_icons(f, &app, &mut narrow_slots)).unwrap();
    assert!(!narrow_slots.is_empty());

    // Fallback & Off modes emit zero icon slots and render readable abbreviations.
    for mode in [IconMode::Fallback, IconMode::Off] {
        app.icon_mode = mode;
        let fb_backend = TestBackend::new(100, 24);
        let mut fb_term = Terminal::new(fb_backend).unwrap();
        let mut fb_slots = Vec::new();
        fb_term.draw(|f| render_with_icons(f, &app, &mut fb_slots)).unwrap();
        assert!(fb_slots.is_empty());
        let fb_rendered = (0..24)
            .map(|y| buffer_row(fb_term.backend().buffer(), y, 100))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(fb_rendered.contains("CDX"));
    }
}

#[test]
fn handoff_target_picker_renders_agent_icons_and_text_fallback() {
    use crate::tui::source_brand::{GraphicsProtocol, IconMode};

    let mut app = test_app();
    app.mode = AppMode::HandoffTarget;
    app.handoff_targets = vec![
        crate::handoff::HandoffTarget { id: "codex".to_string(), label: "Codex".to_string() },
        crate::handoff::HandoffTarget {
            id: "claude-code".to_string(),
            label: "Claude Code".to_string(),
        },
    ];
    app.icon_mode = IconMode::Graphics(GraphicsProtocol::Kitty);

    let mut terminal = Terminal::new(TestBackend::new(80, 20)).unwrap();
    let mut slots = Vec::new();
    terminal.draw(|f| render_with_icons(f, &app, &mut slots)).unwrap();

    assert_eq!(slots.len(), 2);
    assert_eq!(slots[0].x, slots[1].x);
    assert_eq!(slots[0].y + 1, slots[1].y);
    let rendered = (0..20)
        .map(|y| buffer_row(terminal.backend().buffer(), y, 80))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(rendered.contains("codex"));
    assert!(rendered.contains("claude-code"));
    assert!(!rendered.contains("Codex (codex)"));

    for mode in [IconMode::Fallback, IconMode::Off] {
        app.icon_mode = mode;
        let mut fb_term = Terminal::new(TestBackend::new(80, 20)).unwrap();
        let mut fb_slots = Vec::new();
        fb_term.draw(|f| render_with_icons(f, &app, &mut fb_slots)).unwrap();
        assert!(fb_slots.is_empty());
        let fb_rendered = (0..20)
            .map(|y| buffer_row(fb_term.backend().buffer(), y, 80))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(fb_rendered.contains("Codex (codex)"));
        assert!(fb_rendered.contains("Claude Code (claude-code)"));
    }
}

#[test]
fn selected_sessions_popup_renders_agent_icons_and_text_fallback() {
    use crate::tui::source_brand::{GraphicsProtocol, IconMode};

    let mut app = test_app();
    let first = numbered_session_result(1);
    let mut second = numbered_session_result(2);
    second.session.source = "claude-code".to_string();
    app.selection.toggle(first.session.clone());
    app.selection.toggle(second.session.clone());
    app.results = vec![first, second];
    app.mode = AppMode::SelectedSessions;
    app.icon_mode = IconMode::Graphics(GraphicsProtocol::Kitty);

    let mut terminal = Terminal::new(TestBackend::new(90, 24)).unwrap();
    let mut slots = Vec::new();
    terminal.draw(|f| render_with_icons(f, &app, &mut slots)).unwrap();

    let popup_x = (90u16 - 82) / 2;
    let popup_y = (23u16 - 9) / 2;
    let popup_slots: Vec<_> =
        slots.iter().filter(|slot| slot.x > popup_x && slot.y > popup_y).collect();
    assert_eq!(popup_slots.len(), 2);
    assert_eq!(popup_slots[0].x, popup_slots[1].x);
    assert_eq!(popup_slots[0].y + 1, popup_slots[1].y);
    let rendered = (0..24)
        .map(|y| buffer_row(terminal.backend().buffer(), y, 90))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(rendered.contains("Session 1"));
    assert!(rendered.contains("Session 2"));
    assert!(!rendered.contains("[CDX]"));

    for mode in [IconMode::Fallback, IconMode::Off] {
        app.icon_mode = mode;
        let mut fb_term = Terminal::new(TestBackend::new(90, 24)).unwrap();
        let mut fb_slots = Vec::new();
        fb_term.draw(|f| render_with_icons(f, &app, &mut fb_slots)).unwrap();
        assert!(fb_slots.is_empty());
        let fb_rendered = (0..24)
            .map(|y| buffer_row(fb_term.backend().buffer(), y, 90))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(fb_rendered.contains("1. [CDX] Session 1"));
    }
}

#[test]
fn clear_popup_area_neutralizes_straddling_cjk_border_cells() {
    use ratatui::layout::Rect;
    use ratatui::widgets::{Block, Borders};

    let mut terminal = Terminal::new(TestBackend::new(20, 6)).unwrap();
    terminal
        .draw(|f| {
            // Write double-width CJK characters starting at x=3 (straddling popup.x=4)
            // and x=13 (straddling popup.right()=14).
            let buf = f.buffer_mut();
            buf.set_string(3, 2, "中", ratatui::style::Style::default());
            buf.set_string(13, 2, "文", ratatui::style::Style::default());

            let popup = Rect::new(4, 1, 10, 4);
            super::clear_popup_area(f, popup);
            f.render_widget(Block::default().borders(Borders::ALL), popup);
        })
        .unwrap();

    let buf = terminal.backend().buffer();
    // Straddling left CJK cell at x=3 must be neutralized to a single-width space.
    assert_eq!(buf[(3, 2)].symbol(), " ");
    // Left and right popup borders must remain intact.
    assert_eq!(buf[(4, 2)].symbol(), "│");
    assert_eq!(buf[(13, 2)].symbol(), "│");
    // Trailing continuation cell at x=14 must not remain empty.
    assert_eq!(buf[(14, 2)].symbol(), " ");
}
