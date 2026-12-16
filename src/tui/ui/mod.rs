mod forget;
mod pickers;
mod popups;
mod search;
mod selection;
mod usage;
mod usage_chart;
mod usage_projects;
mod usage_skills;
mod viewing;

use ratatui::Frame;
use ratatui::layout::{Margin, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::symbols::scrollbar;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Scrollbar, ScrollbarOrientation, ScrollbarState};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::tui::app::App;
use crate::tui::icon_graphics::IconSlot;
use crate::tui::share_state::{AppMode, ForgetOrigin, ResumeOrigin};
use crate::tui::theme::THEME;

fn source_row<'a>(
    app: &App,
    width: u16,
    marker: &str,
    id: &'a str,
    label: &str,
) -> (Line<'a>, Option<&'static crate::tui::agent_icon_data::IconBitmap>) {
    let available = width.saturating_sub(2) as usize;
    if let Some(bitmap) = app.icon_mode.bitmap(id)
        && 8 + id.width() <= available
    {
        let prefix = Span::styled(
            format!(" {marker}    "),
            Style::default().fg(THEME.text).bg(THEME.popup_bg),
        );
        return (Line::from(vec![prefix, Span::raw(id)]), Some(bitmap));
    }
    let text = if 8 + label.width() + id.width() <= available {
        format!(" {marker} {label} ({id})")
    } else if 5 + id.width() <= available {
        format!(" {marker} {id}")
    } else {
        format!(" {marker} {label}")
    };
    (Line::from(text), None)
}

pub(super) fn highlight_spans(
    text: &str,
    hay: &str,
    needles: &[String],
    base: Style,
) -> Vec<Span<'static>> {
    if needles.is_empty() {
        return vec![Span::styled(text.to_string(), base)];
    }
    if hay.len() != text.len() {
        return vec![Span::styled(text.to_string(), base)];
    }
    let mut spans: Vec<Span<'static>> = Vec::new();
    let mut cursor = 0usize;
    let match_style =
        Style::default().fg(THEME.match_fg).bg(THEME.match_bg).add_modifier(Modifier::BOLD);
    while cursor < text.len() {
        let hit = needles
            .iter()
            .filter(|n| !n.is_empty())
            .filter_map(|n| hay[cursor..].find(n.as_str()).map(|rel| (cursor + rel, n.len())))
            .min_by(|a, b| a.0.cmp(&b.0).then(b.1.cmp(&a.1)));
        match hit {
            Some((start, len)) => {
                let end = start + len;
                if !text.is_char_boundary(start) || !text.is_char_boundary(end) {
                    spans.push(Span::styled(text[cursor..].to_string(), base));
                    break;
                }
                if start > cursor {
                    spans.push(Span::styled(text[cursor..start].to_string(), base));
                }
                spans.push(Span::styled(text[start..end].to_string(), match_style));
                cursor = end;
            }
            None => {
                spans.push(Span::styled(text[cursor..].to_string(), base));
                break;
            }
        }
    }
    if spans.is_empty() {
        spans.push(Span::styled(text.to_string(), base));
    }
    spans
}

pub(super) fn row_visible(row: usize, viewport_start: usize, viewport_end: usize) -> bool {
    row >= viewport_start && row < viewport_end
}

pub(super) fn line_with_background(mut line: Line<'static>, bg: Color) -> Line<'static> {
    if bg == Color::Reset {
        return line;
    }

    for span in &mut line.spans {
        if span.style.bg.is_none() {
            span.style.bg = Some(bg);
        }
    }
    line
}

pub(super) fn render_vertical_scrollbar(
    f: &mut Frame,
    area: Rect,
    content_len: usize,
    viewport_len: usize,
    position: usize,
) {
    if viewport_len == 0 || content_len <= viewport_len {
        return;
    }

    let max_position = content_len - viewport_len;
    let mut state = ScrollbarState::new(max_position + 1)
        .viewport_content_length(viewport_len)
        .position(position.min(max_position));
    f.render_stateful_widget(
        Scrollbar::new(ScrollbarOrientation::VerticalRight)
            .symbols(scrollbar::VERTICAL)
            .begin_symbol(None)
            .end_symbol(None)
            .thumb_symbol("▌")
            .track_symbol(Some("▌"))
            .thumb_style(Style::default().fg(THEME.scrollbar_thumb))
            .track_style(Style::default().fg(THEME.scrollbar_track)),
        area.inner(Margin { vertical: 1, horizontal: 0 }),
        &mut state,
    );
}
pub(super) fn truncate_label(label: &str, max_chars: usize) -> String {
    if label.chars().count() <= max_chars {
        return label.to_string();
    }
    if max_chars <= 1 {
        return "…".to_string();
    }
    format!("{}…", label.chars().take(max_chars - 1).collect::<String>())
}

pub(super) fn truncate_to_width(s: &str, max: usize) -> String {
    if UnicodeWidthStr::width(s) <= max {
        return s.to_string();
    }
    if max == 0 {
        return String::new();
    }
    if max == 1 {
        return "…".to_string();
    }
    let mut out = String::new();
    let mut used = 0usize;
    for ch in s.chars() {
        let cw = UnicodeWidthChar::width(ch).unwrap_or(0);
        if used + cw > max - 1 {
            break;
        }
        out.push(ch);
        used += cw;
    }
    out.push('…');
    out
}

pub(super) fn truncate_start(label: &str, max_chars: usize) -> String {
    let char_count = label.chars().count();
    if char_count <= max_chars {
        return label.to_string();
    }
    if max_chars <= 1 {
        return "…".to_string();
    }
    let tail: String = label.chars().skip(char_count - max_chars + 1).collect();
    format!("…{tail}")
}

pub(super) fn format_count(value: usize) -> String {
    format_compact(value as i64)
}

pub(super) fn format_compact(value: i64) -> String {
    let abs = value.abs() as f64;
    if abs >= 1_000_000_000.0 {
        format!("{:.2}B", value as f64 / 1_000_000_000.0)
    } else if abs >= 1_000_000.0 {
        format!("{:.1}M", value as f64 / 1_000_000.0)
    } else if abs >= 1_000.0 {
        format!("{:.1}K", value as f64 / 1_000.0)
    } else {
        value.to_string()
    }
}
#[cfg(test)]
pub(crate) fn render(f: &mut Frame, app: &App) {
    let mut slots = Vec::new();
    render_with_icons(f, app, &mut slots);
}

pub(crate) fn render_with_icons(f: &mut Frame, app: &App, icon_slots: &mut Vec<IconSlot>) {
    match app.mode {
        AppMode::Search => search::render_search(f, app, icon_slots),
        AppMode::SelectedSessions => {
            search::render_search(f, app, icon_slots);
            selection::render_selected_sessions_popup(f, app, icon_slots);
        }
        AppMode::Usage => usage::render_usage_dashboard(f, app),
        AppMode::Viewing => viewing::render_viewing(f, app),
        AppMode::SharePicker => {
            viewing::render_viewing(f, app);
            pickers::render_share_picker(f, app);
        }
        AppMode::ShareResult => {
            match app.share_popup.as_ref().map(|p| p.origin) {
                Some(ResumeOrigin::Search) => search::render_search(f, app, icon_slots),
                _ => viewing::render_viewing(f, app),
            }
            popups::render_share_result(f, app, icon_slots);
        }
        AppMode::Filters => {
            search::render_search(f, app, icon_slots);
            search::render_filter_picker(f, app, icon_slots);
        }
        AppMode::HandoffTarget => {
            viewing::render_viewing(f, app);
            pickers::render_handoff_target_picker(f, app);
        }
        AppMode::Subagents => {
            viewing::render_viewing(f, app);
            pickers::render_subagents_picker(f, app);
        }
        AppMode::ExportInput => {
            match app.export.origin {
                crate::tui::app::ExportOrigin::Viewing => viewing::render_viewing(f, app),
                crate::tui::app::ExportOrigin::SelectedSessions => {
                    search::render_search(f, app, icon_slots);
                    if !app.selection.is_empty() {
                        selection::render_selected_sessions_popup(f, app, icon_slots);
                    }
                }
            }
            popups::render_export_input(f, app, icon_slots);
        }
        AppMode::Settings => {
            search::render_search(f, app, icon_slots);
            popups::render_settings(f, app, icon_slots);
        }
        AppMode::ConfirmResume => {
            match app.pending_resume.as_ref().map(|p| p.origin) {
                Some(ResumeOrigin::Viewing) => viewing::render_viewing(f, app),
                _ => search::render_search(f, app, icon_slots),
            }
            popups::render_confirm_resume(f, app, icon_slots);
        }
        AppMode::ConfirmForget => {
            match app.pending_forget.as_ref().map(|p| p.origin) {
                Some(ForgetOrigin::Viewing) => viewing::render_viewing(f, app),
                Some(ForgetOrigin::SelectedSessions) => {
                    search::render_search(f, app, icon_slots);
                    selection::render_selected_sessions_popup(f, app, icon_slots);
                }
                _ => search::render_search(f, app, icon_slots),
            }
            forget::render_confirm_forget(f, app, icon_slots);
        }
    }
}

#[cfg(test)]
pub(in crate::tui) mod tests;
