use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph, Wrap};

use crate::tui::app::App;
use crate::tui::icon_graphics::{ICON_CELL_WIDTH, IconSlot, clip_icon_slots};
use crate::tui::search_state::PanelFocus;
use crate::tui::share_state::PendingCommandAction;
use crate::tui::source_brand::source_icon_bitmap;
use crate::tui::theme::THEME;

use unicode_width::UnicodeWidthStr;

pub(super) fn render_export_input(f: &mut Frame, app: &App, icon_slots: &mut Vec<IconSlot>) {
    let area = f.area();
    let popup_height = 3u16.min(area.height);
    let y = area.y + area.height.saturating_sub(popup_height + 1);
    let popup_area = Rect::new(area.x, y, area.width, popup_height);
    clip_icon_slots(icon_slots, popup_area);

    let block = Block::default()
        .title(" Export to (Tab .md/.jsonl, Enter confirm, Esc cancel) ")
        .borders(Borders::ALL)
        .border_style(Style::default().fg(THEME.accent))
        .style(Style::default().bg(THEME.popup_bg));

    let input = Paragraph::new(app.export.path.as_str())
        .style(Style::default().fg(THEME.text).bg(THEME.popup_bg))
        .block(block);

    f.render_widget(Clear, popup_area);
    f.render_widget(input, popup_area);

    if popup_area.width > 2 && popup_area.height > 2 {
        let cursor_offset = UnicodeWidthStr::width(&app.export.path[..app.export.cursor])
            .min(popup_area.width.saturating_sub(2) as usize) as u16;
        let cursor_x = (popup_area.x + 1 + cursor_offset).min(popup_area.right().saturating_sub(2));
        f.set_cursor_position((cursor_x, y + 1));
    }
}

pub(super) fn render_settings(f: &mut Frame, app: &App, icon_slots: &mut Vec<IconSlot>) {
    let area = f.area();
    let width = area.width.min(70);
    let height = app
        .all_sources
        .len()
        .saturating_add(7)
        .min(area.height.saturating_sub(2).max(6) as usize)
        .min(area.height as usize) as u16;
    let x = area.x + (area.width.saturating_sub(width)) / 2;
    let y = area.y + (area.height.saturating_sub(height)) / 2;
    let popup = Rect::new(x, y, width, height);
    clip_icon_slots(icon_slots, popup);

    let block = Block::default()
        .title(" Settings (Enter/Space toggle, Esc close) ")
        .borders(Borders::ALL)
        .border_style(Style::default().fg(THEME.accent))
        .style(Style::default().bg(THEME.popup_bg));

    let mut lines = Vec::new();
    let selected_style = Style::default().bg(THEME.selected_bg).fg(THEME.selected_fg);
    let normal_style = Style::default().fg(THEME.text);
    let use_source_icons = app.icon_mode.graphics_protocol().is_some();

    lines.push(Line::from(vec![
        Span::styled(" Time Scope: ", Style::default().fg(THEME.text_muted)),
        Span::styled(
            app.config.sync_window.label(),
            if app.settings_selected == 0 { selected_style } else { normal_style },
        ),
    ]));
    lines.push(Line::from(""));

    let visible_lines = height.saturating_sub(2) as usize;
    let selected_line = app.settings_selected + usize::from(app.settings_selected >= 1);
    let scroll = selected_line.saturating_sub(visible_lines.saturating_sub(1)) as u16;

    for (index, (source_id, label)) in app.all_sources.iter().enumerate() {
        let enabled = app.config.is_source_enabled(source_id);
        let prefix = if enabled { "[x]" } else { "[ ]" };
        let style = if app.settings_selected == index + 1 { selected_style } else { normal_style };
        let bitmap = if use_source_icons { source_icon_bitmap(source_id) } else { None };
        let text = if let Some(bitmap) = bitmap {
            let line_idx = index + 2;
            let scroll_usize = scroll as usize;
            if line_idx >= scroll_usize && line_idx < scroll_usize.saturating_add(visible_lines) {
                let icon_x = popup.x.saturating_add(6);
                let icon_y = popup.y.saturating_add(1 + (line_idx - scroll_usize) as u16);
                if icon_x.saturating_add(ICON_CELL_WIDTH) < popup.right()
                    && icon_y < popup.bottom().saturating_sub(1)
                {
                    icon_slots.push(IconSlot::new(icon_x, icon_y, bitmap));
                }
            }
            format!(" {prefix}    {label} ({source_id})")
        } else {
            format!(" {prefix} {label} ({source_id})")
        };
        lines.push(Line::from(Span::styled(text, style)));
    }

    let widget = Paragraph::new(lines).block(block).wrap(Wrap { trim: false }).scroll((scroll, 0));
    f.render_widget(Clear, popup);
    f.render_widget(widget, popup);
}

pub(super) fn render_share_result(f: &mut Frame, app: &App, icon_slots: &mut Vec<IconSlot>) {
    let Some(popup) = app.share_popup.as_ref() else {
        return;
    };

    let area = f.area();
    let width = area.width.clamp(46, 88).min(area.width);
    let height = (if popup.url.is_some() { 9u16 } else { 8 }).min(area.height);
    let x = area.x + (area.width.saturating_sub(width)) / 2;
    let y = area.y + (area.height.saturating_sub(height)) / 2;
    let rect = Rect::new(x, y, width, height);
    clip_icon_slots(icon_slots, rect);

    let border = if popup.is_error { THEME.error } else { THEME.success };
    let title = if popup.is_error { " Share failed " } else { " Session shared " };
    let block = Block::default()
        .title(title)
        .borders(Borders::ALL)
        .border_style(Style::default().fg(border))
        .style(Style::default().bg(THEME.popup_bg));

    let mut lines = vec![
        Line::from(""),
        Line::from(Span::styled(
            popup.message.clone(),
            if popup.is_error {
                Style::default().fg(THEME.error)
            } else {
                Style::default().fg(THEME.success).add_modifier(Modifier::BOLD)
            },
        )),
    ];
    if let Some(url) = popup.url.as_ref() {
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled(url.clone(), Style::default().fg(THEME.highlight))));
        lines.push(Line::from(""));
        lines.push(Line::from(vec![
            Span::styled(" [O] ", Style::default().fg(THEME.accent).add_modifier(Modifier::BOLD)),
            Span::styled("open   ", Style::default().fg(THEME.text)),
            Span::styled(" [C] ", Style::default().fg(THEME.accent).add_modifier(Modifier::BOLD)),
            Span::styled("copy URL   ", Style::default().fg(THEME.text)),
            Span::styled(
                "[Enter/Esc] ",
                Style::default().fg(THEME.accent).add_modifier(Modifier::BOLD),
            ),
            Span::styled("close", Style::default().fg(THEME.text)),
        ]));
    } else if popup.is_error {
        lines.push(Line::from(""));
        lines.push(Line::from(vec![
            Span::styled(
                " [Enter/Esc] ",
                Style::default().fg(THEME.accent).add_modifier(Modifier::BOLD),
            ),
            Span::styled("close", Style::default().fg(THEME.text)),
        ]));
    } else {
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled(
            " Publishing with Wrangler...",
            Style::default().fg(THEME.text_muted),
        )));
    }

    let widget = Paragraph::new(lines).block(block).wrap(Wrap { trim: false });
    f.render_widget(Clear, rect);
    f.render_widget(widget, rect);
}

pub(super) fn render_confirm_resume(f: &mut Frame, app: &App, icon_slots: &mut Vec<IconSlot>) {
    let Some(pending) = app.pending_resume.as_ref() else {
        return;
    };

    let area = f.area();
    let width = area.width.clamp(40, 76).min(area.width);
    let height = 9u16.min(area.height);
    let x = area.x + (area.width.saturating_sub(width)) / 2;
    let y = area.y + (area.height.saturating_sub(height)) / 2;
    let popup = Rect::new(x, y, width, height);
    clip_icon_slots(icon_slots, popup);

    let block_title = match pending.action {
        PendingCommandAction::Resume => " Resume session ",
        PendingCommandAction::OpenApp => " Open in app ",
        PendingCommandAction::Handoff => " Handoff session ",
    };
    let confirm_label = match pending.action {
        PendingCommandAction::Resume => "confirm & exec     ",
        PendingCommandAction::OpenApp => "confirm & open     ",
        PendingCommandAction::Handoff => "confirm & handoff  ",
    };

    let block = Block::default()
        .title(block_title)
        .borders(Borders::ALL)
        .border_style(Style::default().fg(THEME.accent))
        .style(Style::default().bg(THEME.popup_bg));

    let title: String =
        pending.session_title.chars().take(width.saturating_sub(10) as usize).collect();
    let command_text: String =
        pending.command.display().chars().take(width.saturating_sub(14) as usize).collect();
    let cwd_text: String = pending
        .cwd
        .as_deref()
        .unwrap_or("-")
        .chars()
        .rev()
        .take(width.saturating_sub(10) as usize)
        .collect::<String>()
        .chars()
        .rev()
        .collect();

    let lines = vec![
        Line::from(""),
        Line::from(vec![
            Span::styled(
                match pending.action {
                    PendingCommandAction::Handoff => " Target:  ",
                    _ => " Source:  ",
                },
                Style::default().fg(THEME.text_muted),
            ),
            Span::styled(
                pending.source_label.clone(),
                Style::default().fg(THEME.source).add_modifier(Modifier::BOLD),
            ),
            Span::raw("   "),
            Span::styled(title, Style::default().fg(THEME.text)),
        ]),
        Line::from(vec![
            Span::styled(" Cwd:     ", Style::default().fg(THEME.text_muted)),
            Span::styled(cwd_text, Style::default().fg(THEME.text)),
        ]),
        Line::from(vec![
            Span::styled(" Command: ", Style::default().fg(THEME.text_muted)),
            Span::styled(
                command_text,
                Style::default().fg(THEME.highlight).add_modifier(Modifier::BOLD),
            ),
        ]),
        Line::from(""),
        Line::from(vec![
            Span::styled("  [Y] ", Style::default().fg(THEME.accent).add_modifier(Modifier::BOLD)),
            Span::styled(confirm_label, Style::default().fg(THEME.text)),
            Span::styled("[N] ", Style::default().fg(THEME.accent).add_modifier(Modifier::BOLD)),
            Span::styled("cancel", Style::default().fg(THEME.text)),
        ]),
    ];

    let widget = Paragraph::new(lines).block(block).wrap(Wrap { trim: false });
    f.render_widget(Clear, popup);
    f.render_widget(widget, popup);
}

pub(super) fn render_status_bar(f: &mut Frame, app: &App, area: Rect) {
    let stats_span = Span::styled(
        format!(" [{} sessions, {} messages]", app.total_sessions, app.total_messages),
        Style::default().fg(THEME.text_muted),
    );

    let line = if app.sync_requested || app.sync_in_flight {
        if let Some(ref msg) = app.status_message {
            Line::from(vec![
                Span::styled(format!(" Syncing... {msg}"), Style::default().fg(THEME.info)),
                stats_span,
            ])
        } else {
            Line::from(vec![
                Span::styled(" Syncing...", Style::default().fg(THEME.info)),
                stats_span,
            ])
        }
    } else if let Some(ref msg) = app.status_message {
        Line::from(vec![
            Span::styled(format!(" {msg}"), Style::default().fg(THEME.success)),
            stats_span,
        ])
    } else {
        match app.panel_focus {
            PanelFocus::SessionList if !app.selection.is_empty() => Line::from(vec![
                Span::styled(" Tab", Style::default().fg(THEME.accent)),
                Span::styled(" toggle  ", Style::default().fg(THEME.text_muted)),
                Span::styled("Ctrl+A", Style::default().fg(THEME.accent)),
                Span::styled(" all listed  ", Style::default().fg(THEME.text_muted)),
                Span::styled("Enter", Style::default().fg(THEME.accent)),
                Span::styled(
                    format!(" actions ({})  ", app.selection.len()),
                    Style::default().fg(THEME.text_muted),
                ),
                Span::styled("Ctrl+D", Style::default().fg(THEME.accent)),
                Span::styled(" forget  ", Style::default().fg(THEME.text_muted)),
                Span::styled("Esc", Style::default().fg(THEME.accent)),
                Span::styled(" clear", Style::default().fg(THEME.text_muted)),
                stats_span,
            ]),
            PanelFocus::SessionList => {
                let mut spans = vec![
                    Span::styled(" ↑/↓", Style::default().fg(THEME.accent)),
                    Span::styled(" sessions  ", Style::default().fg(THEME.text_muted)),
                    Span::styled("Tab", Style::default().fg(THEME.accent)),
                    Span::styled(" select  ", Style::default().fg(THEME.text_muted)),
                    Span::styled("→", Style::default().fg(THEME.accent)),
                    Span::styled(" preview  ", Style::default().fg(THEME.text_muted)),
                    Span::styled("Enter", Style::default().fg(THEME.accent)),
                    Span::styled(" detail  ", Style::default().fg(THEME.text_muted)),
                    Span::styled("Ctrl+F", Style::default().fg(THEME.accent)),
                    Span::styled(" filter  ", Style::default().fg(THEME.text_muted)),
                    Span::styled("Ctrl+S", Style::default().fg(THEME.accent)),
                    Span::styled(" sync  ", Style::default().fg(THEME.text_muted)),
                    Span::styled("Ctrl+R", Style::default().fg(THEME.accent)),
                    Span::styled(" resume  ", Style::default().fg(THEME.text_muted)),
                    Span::styled("Ctrl+O", Style::default().fg(THEME.accent)),
                    Span::styled(" app  ", Style::default().fg(THEME.text_muted)),
                    Span::styled("Ctrl+D", Style::default().fg(THEME.accent)),
                    Span::styled(" forget  ", Style::default().fg(THEME.text_muted)),
                    Span::styled("Ctrl+P", Style::default().fg(THEME.accent)),
                    Span::styled(" settings  ", Style::default().fg(THEME.text_muted)),
                    Span::styled("Esc", Style::default().fg(THEME.accent)),
                    Span::styled(" clear  ", Style::default().fg(THEME.text_muted)),
                ];
                if app.query.is_empty() {
                    spans.push(Span::styled("q", Style::default().fg(THEME.accent)));
                    spans.push(Span::styled(" quit", Style::default().fg(THEME.text_muted)));
                }
                spans.push(stats_span);
                Line::from(spans)
            }
            PanelFocus::Preview => Line::from(vec![
                Span::styled(" ↑/↓", Style::default().fg(THEME.accent)),
                Span::styled(" messages  ", Style::default().fg(THEME.text_muted)),
                Span::styled("←", Style::default().fg(THEME.accent)),
                Span::styled(" sessions  ", Style::default().fg(THEME.text_muted)),
                Span::styled("Enter", Style::default().fg(THEME.accent)),
                Span::styled(" detail  ", Style::default().fg(THEME.text_muted)),
                Span::styled("v", Style::default().fg(THEME.accent)),
                Span::styled(" preview  ", Style::default().fg(THEME.text_muted)),
                Span::styled("y", Style::default().fg(THEME.accent)),
                Span::styled(" ref  ", Style::default().fg(THEME.text_muted)),
                Span::styled("Ctrl+D", Style::default().fg(THEME.accent)),
                Span::styled(" forget  ", Style::default().fg(THEME.text_muted)),
                Span::styled("Esc", Style::default().fg(THEME.accent)),
                Span::styled(" back", Style::default().fg(THEME.text_muted)),
                stats_span,
            ]),
        }
    };
    f.render_widget(Paragraph::new(line), area);
}

#[cfg(test)]
mod bounds_tests {
    use super::*;
    use crate::adapters::ResumeCommand;
    use crate::config::AppConfig;
    use crate::db::store::Store;
    use crate::tui::share_state::{
        ForgetOrigin, PendingForget, PendingForgetItem, PendingResume, ResumeOrigin, SharePopup,
    };
    use ratatui::{Terminal, backend::TestBackend};

    #[test]
    fn popup_bounds_at_tiny_terminal_sizes() {
        let store = Store::open_in_memory().unwrap();
        let mut app = App::new(&store, Vec::new(), AppConfig::default());
        app.share_popup = Some(SharePopup {
            url: Some("https://example.com".into()),
            message: "Shared".into(),
            is_error: false,
            origin: ResumeOrigin::Viewing,
        });
        app.selection.toggle(crate::types::test_support::session("s1"));
        app.pending_resume = Some(PendingResume {
            native_session_id: None,
            command: ResumeCommand::new("recall", &[]),
            action: PendingCommandAction::Resume,
            source_label: "Codex".into(),
            session_title: "Session".into(),
            cwd: None,
            origin: ResumeOrigin::Search,
        });
        app.pending_forget = Some(PendingForget {
            items: vec![PendingForgetItem {
                session_id: "s1".into(),
                source: "codex".into(),
                source_id: "src1".into(),
                source_label: "CDX".into(),
                title: "Session".into(),
                native_ignored: true,
                sync_id: None,
            }],
            origin: ForgetOrigin::Search,
        });
        let renderers: [fn(&mut Frame, &App, &mut Vec<IconSlot>); 6] = [
            render_export_input,
            render_settings,
            render_share_result,
            render_confirm_resume,
            crate::tui::ui::forget::render_confirm_forget,
            crate::tui::ui::selection::render_selected_sessions_popup,
        ];
        let mut failures = Vec::new();
        for (index, render) in renderers.into_iter().enumerate() {
            for (width, height) in [(0, 0), (1, 1), (5, 3), (12, 4), (80, 24)] {
                if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
                    terminal
                        .draw(|frame| {
                            let mut slots = Vec::new();
                            render(frame, &app, &mut slots);
                        })
                        .unwrap();
                    if width > 0 && height > 0 {
                        let cursor = terminal.get_cursor_position().unwrap();
                        assert!(cursor.x < width && cursor.y < height);
                    }
                }))
                .is_err()
                {
                    failures.push((index, width, height));
                }
            }
        }
        assert!(failures.is_empty(), "popup render failures: {failures:?}");
    }
}
