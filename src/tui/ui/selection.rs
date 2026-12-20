use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph};
use unicode_width::UnicodeWidthStr;

use crate::share::MAX_BUNDLE_SESSIONS;
use crate::tui::app::App;
use crate::tui::icon_graphics::{IconSlot, clip_icon_slots};
use crate::tui::theme::THEME;

use super::truncate_to_width;

pub(super) fn selection_badge_title(app: &App) -> Option<Line<'static>> {
    (!app.selection.is_empty()).then(|| {
        Line::from(Span::styled(
            format!(" {} selected ", app.selection.len()),
            Style::default().fg(THEME.accent).add_modifier(Modifier::BOLD),
        ))
        .right_aligned()
    })
}

pub(super) fn selection_checkbox(
    app: &App,
    session_id: &str,
    selected: bool,
    selected_text_style: Style,
    muted_style: Style,
) -> (usize, Option<Span<'static>>) {
    if app.selection.is_empty() {
        return (0, None);
    }
    let span = if app.selection.contains(session_id) {
        Span::styled(
            "[✓] ",
            if selected {
                selected_text_style
            } else {
                Style::default().fg(THEME.accent).add_modifier(Modifier::BOLD)
            },
        )
    } else {
        Span::styled("[ ] ", muted_style)
    };
    (4, Some(span))
}

pub(super) fn render_selected_sessions_popup(
    f: &mut Frame,
    app: &App,
    icon_slots: &mut Vec<IconSlot>,
) {
    let area = f.area();
    let available_height = area.height.saturating_sub(1);
    if area.width == 0 || available_height == 0 {
        return;
    }

    let sessions = app.selection.sessions();
    let count = sessions.len();
    let width = area.width.min(82);
    let desired_height = super::terminal_size(count.saturating_add(7).clamp(8, 22));
    let max_height = area.height.saturating_sub(2).max(1);
    let height = desired_height.min(max_height);
    let x = area.x + (area.width.saturating_sub(width)) / 2;
    let y = area.y + (available_height.saturating_sub(height)) / 2;
    let popup = Rect::new(x, y, width, height);
    clip_icon_slots(icon_slots, popup);

    let title = if count == 1 {
        " 1 session selected ".to_string()
    } else {
        format!(" {count} sessions selected ")
    };
    let block = Block::default()
        .title(title)
        .borders(Borders::ALL)
        .border_style(Style::default().fg(THEME.accent))
        .style(Style::default().bg(THEME.popup_bg));

    let inner = block.inner(popup);
    let inner_width = inner.width as usize;
    let inner_height = inner.height as usize;

    let footer_rows = usize::from(inner_height >= 4) * 3;
    let list_rows = inner_height.saturating_sub(footer_rows);
    let cursor = app.selection.menu_cursor().min(count.saturating_sub(1));
    let start = if list_rows == 0 || cursor < list_rows { 0 } else { cursor + 1 - list_rows };
    let end = (start + list_rows).min(count);

    let mut lines = Vec::with_capacity(inner_height);
    for (offset, session) in sessions[start..end].iter().enumerate() {
        let index = start + offset;
        let is_selected = index == cursor;
        let row_style = if is_selected {
            Style::default()
                .bg(THEME.selected_bg)
                .fg(THEME.selected_fg)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(THEME.text)
        };
        let source_label = app.source_label_for(&session.source);
        let title_text = crate::utils::display_session_title(&session.title);
        let index_prefix = format!(" {}. ", index + 1);
        let fallback_badge = format!("[{source_label}]");
        let row = inner.rows().nth(lines.len()).unwrap_or_default();
        let source = super::source::SourceLabel::leading(
            app,
            icon_slots,
            row,
            index_prefix.width(),
            &session.source,
            "",
            &fallback_badge,
        );
        if source.has_icon {
            let icon_prefix = format!("{index_prefix}{}", source.text);
            let icon_prefix_w = icon_prefix.width();
            let prefix_style = Style::default().fg(THEME.text).bg(THEME.popup_bg);
            if inner_width <= icon_prefix_w + 1 {
                lines.push(Line::from(Span::styled(
                    truncate_to_width(&icon_prefix, inner_width),
                    prefix_style,
                )));
            } else {
                let title = truncate_to_width(&title_text, inner_width - icon_prefix_w - 1);
                lines.push(Line::from(vec![
                    Span::styled(format!("{icon_prefix} "), prefix_style),
                    Span::styled(title, row_style),
                ]));
            }
        } else {
            let prefix = format!("{index_prefix}{fallback_badge} ");
            let prefix_w = UnicodeWidthStr::width(prefix.as_str());
            let row_text = if inner_width <= prefix_w {
                truncate_to_width(&prefix, inner_width)
            } else {
                format!("{prefix}{}", truncate_to_width(&title_text, inner_width - prefix_w))
            };
            lines.push(Line::from(Span::styled(row_text, row_style)));
        }
    }

    while lines.len() < list_rows {
        lines.push(Line::from(""));
    }

    if footer_rows > 0 {
        let non_empty = app.selection.non_empty_count();
        let share_disabled = non_empty == 0 || non_empty > MAX_BUNDLE_SESSIONS;
        let active_key = Style::default().fg(THEME.accent).add_modifier(Modifier::BOLD);
        let active_label = Style::default().fg(THEME.text);
        let muted = Style::default().fg(THEME.text_muted);
        let share_key_style = if share_disabled { muted } else { active_key };
        let share_label_style = if share_disabled { muted } else { active_label };
        let share_suffix = if non_empty > MAX_BUNDLE_SESSIONS {
            format!(" (max {MAX_BUNDLE_SESSIONS})  ")
        } else {
            "  ".to_string()
        };

        lines.push(Line::from(""));
        lines.push(Line::from(vec![
            Span::styled(" [e] ", active_key),
            Span::styled("export  ", active_label),
            Span::styled("[s] ", share_key_style),
            Span::styled(format!("share{share_suffix}"), share_label_style),
            Span::styled("[v] ", share_key_style),
            Span::styled("preview  ", share_label_style),
            Span::styled("[c] ", active_key),
            Span::styled("copy refs  ", active_label),
            Span::styled("[f] ", active_key),
            Span::styled("forget  ", active_label),
            Span::styled("[o] ", active_key),
            Span::styled("open", active_label),
        ]));
        lines.push(Line::from(vec![
            Span::styled(" [Space] ", active_key),
            Span::styled("remove  ", muted),
            Span::styled("[x] ", active_key),
            Span::styled("clear all  ", muted),
            Span::styled("[Esc] ", active_key),
            Span::styled("back", muted),
        ]));
    }

    let widget = Paragraph::new(lines).block(block);
    f.render_widget(Clear, popup);
    f.render_widget(widget, popup);
}
