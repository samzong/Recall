use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, List, ListItem, Paragraph, Wrap};
use unicode_width::UnicodeWidthStr;

use crate::tui::app::App;
use crate::tui::icon_graphics::{ICON_CELL_WIDTH, IconSlot, clip_icon_slots};
use crate::tui::layout::search_layout;
use crate::tui::search_state::{FilterFocus, PanelFocus};
use crate::tui::source_brand::{IconMode, source_brand_color, source_icon_bitmap};
use crate::tui::text_layout::wrap_visual_rows;
use crate::tui::theme::THEME;
use crate::types::Role;

use super::popups::render_status_bar;
use super::{render_vertical_scrollbar, row_visible, truncate_label, truncate_to_width};

pub(super) fn render_search(f: &mut Frame, app: &App, icon_slots: &mut Vec<IconSlot>) {
    let layout = search_layout(f.area());

    render_search_box(f, app, layout.search_box);
    render_filters(f, app, layout.filters, icon_slots);
    render_result_list(f, app, layout.list, icon_slots);
    render_preview(f, app, layout.preview);
    render_status_bar(f, app, layout.status);
}

pub(super) fn render_search_box(f: &mut Frame, app: &App, area: Rect) {
    let mut block = Block::default()
        .title(" Recall ")
        .borders(Borders::ALL)
        .border_style(Style::default().fg(THEME.border_focus));
    if let Some(badge) = super::selection::selection_badge_title(app) {
        block = block.title_top(badge);
    }

    let line = if app.query.is_empty() {
        if let Some(feedback) = app.search_feedback.as_deref() {
            Line::from(Span::styled(feedback.to_string(), Style::default().fg(THEME.accent)))
        } else {
            Line::from(Span::styled("Type to search...", Style::default().fg(THEME.text_muted)))
        }
    } else if let Some(feedback) = app.search_feedback.as_deref() {
        Line::from(vec![
            Span::styled(app.query.clone(), Style::default().fg(THEME.text)),
            Span::styled(format!("  {feedback}"), Style::default().fg(THEME.accent)),
        ])
    } else {
        Line::from(Span::styled(app.query.clone(), Style::default().fg(THEME.text)))
    };

    let input = Paragraph::new(line).block(block);
    f.render_widget(input, area);

    if app.panel_focus == PanelFocus::SessionList {
        let cursor_x = area.x + 1 + UnicodeWidthStr::width(&app.query[..app.cursor_pos]) as u16;
        f.set_cursor_position((cursor_x, area.y + 1));
    }
}

pub(super) fn render_filters(f: &mut Frame, app: &App, area: Rect, icon_slots: &mut Vec<IconSlot>) {
    let source_label = app.source_filter_label();
    let project_label = truncate_label(&app.project_filter_label(), 20);
    let time_label = app.time_filter_label();
    let sort_label = app.sort_label();

    let explicit_sources = app.active_explicit_sources();
    let mut source_spans = Vec::new();
    let use_graphics_filter = app.icon_mode.graphics_protocol().is_some()
        && !explicit_sources.is_empty()
        && explicit_sources.iter().take(2).all(|id| source_icon_bitmap(id).is_some());

    if use_graphics_filter {
        // " S:[" is 4 columns wide from area.x.
        let mut cursor_x = area.x.saturating_add(4);
        source_spans.push(Span::styled(
            "[",
            Style::default().fg(THEME.accent).add_modifier(Modifier::BOLD),
        ));
        for (idx, id) in explicit_sources.iter().take(2).enumerate() {
            if idx > 0 {
                source_spans.push(Span::styled(
                    " ",
                    Style::default().fg(THEME.accent).add_modifier(Modifier::BOLD),
                ));
                cursor_x = cursor_x.saturating_add(1);
            }
            if let Some(bitmap) = source_icon_bitmap(id)
                && cursor_x.saturating_add(ICON_CELL_WIDTH) <= area.right()
                && area.height > 0
            {
                icon_slots.push(IconSlot::new(cursor_x, area.y, bitmap));
            }
            source_spans.push(Span::raw("  "));
            cursor_x = cursor_x.saturating_add(ICON_CELL_WIDTH);
        }
        if explicit_sources.len() > 2 {
            source_spans.push(Span::styled(
                format!(" +{}", explicit_sources.len() - 2),
                Style::default().fg(THEME.accent).add_modifier(Modifier::BOLD),
            ));
        }
        source_spans.push(Span::styled(
            "]",
            Style::default().fg(THEME.accent).add_modifier(Modifier::BOLD),
        ));
    } else {
        let filter_fg = if app.icon_mode == IconMode::Fallback && explicit_sources.len() == 1 {
            source_brand_color(&explicit_sources[0])
        } else {
            THEME.accent
        };
        source_spans.push(Span::styled(
            format!("[{source_label}]"),
            Style::default().fg(filter_fg).add_modifier(Modifier::BOLD),
        ));
    }

    let mut spans = vec![Span::styled(" S:", Style::default().fg(THEME.text_muted))];
    spans.extend(source_spans);
    spans.extend([
        Span::styled("  P:", Style::default().fg(THEME.text_muted)),
        Span::styled(
            format!("[{project_label}]"),
            Style::default().fg(THEME.accent).add_modifier(Modifier::BOLD),
        ),
        Span::styled("  T:", Style::default().fg(THEME.text_muted)),
        Span::styled(
            format!("[{time_label}]"),
            Style::default().fg(THEME.accent).add_modifier(Modifier::BOLD),
        ),
        Span::styled("  Sort:", Style::default().fg(THEME.text_muted)),
        Span::styled(
            format!("[{sort_label}]"),
            Style::default().fg(THEME.accent).add_modifier(Modifier::BOLD),
        ),
        Span::styled("  Ctrl+F", Style::default().fg(THEME.text_muted)),
    ]);

    f.render_widget(Paragraph::new(Line::from(spans)), area);
}

pub(super) fn render_filter_picker(f: &mut Frame, app: &App, icon_slots: &mut Vec<IconSlot>) {
    if app.filters.editing.is_some() {
        super::pickers::render_filter_picker(f, app, icon_slots);
    } else {
        render_filter_overview(f, app, icon_slots);
    }
}

pub(super) fn render_filter_overview(f: &mut Frame, app: &App, icon_slots: &mut Vec<IconSlot>) {
    let area = f.area();
    let width = area.width.min(68);
    let available_height = area.height.saturating_sub(2);
    let height = if available_height == 0 { 1 } else { available_height.min(9) };
    let x = area.x + (area.width.saturating_sub(width)) / 2;
    let y = area.y + (area.height.saturating_sub(height)) / 2;
    let popup = Rect::new(x, y, width, height);
    clip_icon_slots(icon_slots, popup);

    let block = Block::default()
        .title(" Filters ")
        .borders(Borders::ALL)
        .border_style(Style::default().fg(THEME.border_focus));

    let mut lines = vec![Line::from("")];
    lines.push(filter_overview_line(
        "Source",
        &app.draft_source_filter_label(),
        "Enter",
        app.filters.focus == FilterFocus::Source,
    ));
    lines.push(filter_overview_line(
        "Project",
        &app.draft_project_filter_label(),
        "Enter",
        app.filters.focus == FilterFocus::Project,
    ));
    lines.push(filter_overview_line(
        "Time Range",
        app.draft_time_filter_label(),
        "←/→",
        app.filters.focus == FilterFocus::Time,
    ));
    lines.push(filter_overview_line(
        "Query Sort",
        app.draft_sort_label(),
        "←/→",
        app.filters.focus == FilterFocus::Sort,
    ));
    lines.push(Line::from(""));
    lines.push(Line::from(vec![
        Span::styled(" ↑/↓", Style::default().fg(THEME.accent)),
        Span::styled(" nav  ", Style::default().fg(THEME.text_muted)),
        Span::styled("←/→", Style::default().fg(THEME.accent)),
        Span::styled(" adjust  ", Style::default().fg(THEME.text_muted)),
        Span::styled("Enter", Style::default().fg(THEME.accent)),
        Span::styled(" edit  ", Style::default().fg(THEME.text_muted)),
        Span::styled("c", Style::default().fg(THEME.accent)),
        Span::styled(" clear  ", Style::default().fg(THEME.text_muted)),
        Span::styled("Esc", Style::default().fg(THEME.accent)),
        Span::styled(" apply", Style::default().fg(THEME.text_muted)),
    ]));

    let widget = Paragraph::new(lines).block(block).wrap(Wrap { trim: false });
    f.render_widget(Clear, popup);
    f.render_widget(widget, popup);
}

fn filter_overview_line(
    label: &'static str,
    value: &str,
    hint: &'static str,
    selected: bool,
) -> Line<'static> {
    let style = if selected {
        Style::default().bg(THEME.selected_bg).fg(THEME.selected_fg).add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(THEME.text)
    };
    Line::from(Span::styled(
        format!(" {label:<12} {:<22} {hint}", truncate_label(value, 22)),
        style,
    ))
}
pub(super) fn render_result_list(
    f: &mut Frame,
    app: &App,
    area: Rect,
    icon_slots: &mut Vec<IconSlot>,
) {
    let focused = app.panel_focus == PanelFocus::SessionList;
    let border_color = if focused { THEME.border_focus } else { THEME.border_idle };
    let title = if app.results.is_empty() {
        " Sessions (0) ".to_string()
    } else {
        format!(" Sessions [{}/{}] ", app.selected_index + 1, app.results.len())
    };
    let block = Block::default()
        .title(title)
        .borders(Borders::ALL)
        .border_style(Style::default().fg(border_color));

    if app.results.is_empty() {
        let msg = "No results";
        let p = Paragraph::new(msg).style(Style::default().fg(THEME.text_muted)).block(block);
        f.render_widget(p, area);
        return;
    }

    let list_inner = block.inner(area);
    let visible_rows = list_inner.height as usize;
    let inner_width = list_inner.width as usize;
    let start = app.result_list_start(visible_rows);
    let end = (start + visible_rows).min(app.results.len());

    let items: Vec<ListItem> = app.results[start..end]
        .iter()
        .enumerate()
        .map(|(offset, result)| {
            let i = start + offset;
            let s = &result.session;
            let age = crate::utils::format_age(s.started_at);
            let source_label = app.source_label_for(&s.source);
            let icon_bitmap = if app.icon_mode.graphics_protocol().is_some() {
                source_icon_bitmap(&s.source)
            } else {
                None
            };
            let selected = i == app.selected_index;
            let active_selected = focused && selected;
            let passive_selected = selected && !focused;
            let selected_text_style = if active_selected {
                Style::default().fg(THEME.selected_fg)
            } else if passive_selected {
                Style::default().fg(THEME.border_focus).add_modifier(Modifier::BOLD)
            } else {
                Style::default()
            };

            let age_text = format!("  {age}");
            let age_w = UnicodeWidthStr::width(age_text.as_str());
            let muted_style =
                if selected { selected_text_style } else { Style::default().fg(THEME.text_muted) };

            let (check_w, check_span) = super::selection::selection_checkbox(
                app,
                &s.id,
                selected,
                selected_text_style,
                muted_style,
            );

            let line = if inner_width <= age_w + check_w {
                Line::from(Span::styled(truncate_to_width(&age, inner_width), muted_style))
            } else {
                let budget = inner_width - age_w - check_w;
                let source_color = match app.icon_mode {
                    IconMode::Off => THEME.source,
                    IconMode::Fallback | IconMode::Graphics(_) => source_brand_color(&s.source),
                };
                let source_style =
                    if selected { selected_text_style } else { Style::default().fg(source_color) };
                let title_style =
                    if selected { selected_text_style } else { Style::default().fg(THEME.text) };
                let source_w = if icon_bitmap.is_some() {
                    ICON_CELL_WIDTH as usize
                } else {
                    UnicodeWidthStr::width(source_label)
                };
                let row_y = list_inner.y + offset as u16;
                let icon_x = list_inner.x + check_w as u16;

                if source_w + 1 >= budget {
                    let mut spans = Vec::with_capacity(3);
                    if let Some(span) = check_span {
                        spans.push(span);
                    }
                    if let Some(bitmap) = icon_bitmap
                        && budget >= ICON_CELL_WIDTH as usize
                    {
                        icon_slots.push(IconSlot::new(icon_x, row_y, bitmap));
                        spans.push(Span::raw("  "));
                    } else {
                        spans.push(Span::styled(
                            truncate_to_width(source_label, budget),
                            source_style,
                        ));
                    }
                    spans.push(Span::styled(age_text, muted_style));
                    Line::from(spans)
                } else {
                    let host_label = truncate_to_width(&crate::host::label(&s.locations), 18);
                    let location_raw = if s.alternative_versions > 0 {
                        format!("[{host_label}] +{} versions ", s.alternative_versions)
                    } else {
                        format!("[{host_label}] ")
                    };
                    let rem_after_source = budget - (source_w + 1);
                    let loc_w = UnicodeWidthStr::width(location_raw.as_str());
                    let (location_text, title_text) = if loc_w >= rem_after_source {
                        (truncate_to_width(&location_raw, rem_after_source), String::new())
                    } else {
                        let title_budget = rem_after_source - loc_w;
                        (
                            location_raw,
                            truncate_to_width(
                                &crate::utils::normalize_single_line_title(&s.title),
                                title_budget,
                            ),
                        )
                    };
                    let mut spans = Vec::with_capacity(6);
                    if let Some(span) = check_span {
                        spans.push(span);
                    }
                    if let Some(bitmap) = icon_bitmap {
                        icon_slots.push(IconSlot::new(icon_x, row_y, bitmap));
                        spans.push(Span::raw("  "));
                    } else {
                        spans.push(Span::styled(source_label.to_string(), source_style));
                    }
                    spans.push(Span::raw(" "));
                    spans.push(Span::styled(location_text, muted_style));
                    if !title_text.is_empty() {
                        spans.push(Span::styled(title_text, title_style));
                    }
                    spans.push(Span::styled(age_text, muted_style));
                    Line::from(spans)
                }
            };

            ListItem::new(line).style(if active_selected {
                Style::default().bg(THEME.selected_bg).add_modifier(Modifier::BOLD)
            } else {
                Style::default()
            })
        })
        .collect();

    let list = List::new(items).block(block);
    f.render_widget(list, area);
    if focused && app.selected_index >= start && app.selected_index < end {
        let row_y = list_inner.y + (app.selected_index - start) as u16;
        f.buffer_mut().set_style(
            Rect::new(list_inner.x, row_y, list_inner.width, 1),
            Style::default().bg(THEME.selected_bg).add_modifier(Modifier::BOLD),
        );
    }
    render_vertical_scrollbar(f, area, app.results.len(), visible_rows, start);
}

pub(super) fn render_preview(f: &mut Frame, app: &App, area: Rect) {
    let focused = app.panel_focus == PanelFocus::Preview;
    let border_color = if focused { THEME.border_focus } else { THEME.border_idle };

    let title = if let Some(result) = app.results.get(app.selected_index) {
        let dir = result.session.directory.as_deref().unwrap_or("-");
        let short_dir: String =
            dir.chars().rev().take(30).collect::<String>().chars().rev().collect();
        if focused {
            let pos = app.preview_selected_msg + 1;
            let total = app.preview_messages.len();
            format!(" Preview [{pos}/{total}] — {short_dir} ")
        } else {
            format!(" Preview — {short_dir} ")
        }
    } else {
        " Preview ".to_string()
    };

    let block = Block::default()
        .title(title)
        .borders(Borders::ALL)
        .border_style(Style::default().fg(border_color));

    if app.preview_messages.is_empty() {
        let p =
            Paragraph::new("No messages").style(Style::default().fg(THEME.text_muted)).block(block);
        f.render_widget(p, area);
        return;
    }

    let inner = block.inner(area);
    let inner_width = inner.width as usize;
    let pane = app.preview_pane(inner_width);
    let viewport_start = pane.scroll_start(
        app.preview_scroll_offset,
        app.preview_selected_msg,
        inner.height as usize,
    );
    let viewport_end = viewport_start + inner.height as usize;
    let mut visual_row = 0usize;
    let mut lines: Vec<Line> = Vec::new();
    for (i, msg) in app.preview_messages.iter().enumerate() {
        let selected = focused && i == app.preview_selected_msg;
        let (prefix, color) = match msg.role {
            Role::User => ("User: ", THEME.user),
            Role::Assistant => ("Asst: ", THEME.assistant),
        };

        let time_str = crate::utils::format_message_time(msg.timestamp);
        let header_bg = if selected && row_visible(visual_row, viewport_start, viewport_end) {
            THEME.message_highlight
        } else {
            THEME.background
        };
        let mut header = vec![Span::styled(
            prefix,
            Style::default().fg(color).bg(header_bg).add_modifier(Modifier::BOLD),
        )];
        if !time_str.is_empty() {
            header
                .push(Span::styled(time_str, Style::default().fg(THEME.text_muted).bg(header_bg)));
        }
        lines.push(Line::from(header));
        visual_row += 1;

        let text: String = msg.content.chars().take(300).collect();
        for line in text.lines().take(6) {
            let line = crate::utils::sanitize_line(line);
            let line = format!("  {line}");
            for row in wrap_visual_rows(&line, inner_width) {
                let body_bg = if selected && row_visible(visual_row, viewport_start, viewport_end) {
                    THEME.message_highlight
                } else {
                    THEME.background
                };
                lines.push(Line::from(Span::styled(
                    row,
                    Style::default().fg(THEME.text).bg(body_bg),
                )));
                visual_row += 1;
            }
        }
        lines.push(Line::from(""));
        visual_row += 1;
    }

    let p = Paragraph::new(lines).block(block).scroll((viewport_start as u16, 0));
    f.render_widget(p, area);
    render_vertical_scrollbar(f, area, pane.total_rows(), inner.height as usize, viewport_start);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::AppConfig;
    use crate::db::store::Store;
    use crate::types::{SearchResult, Session};
    use ratatui::{Terminal, backend::TestBackend};

    #[test]
    fn result_list_preserves_age_suffix_for_long_cjk_titles() {
        let store = Store::open_in_memory().unwrap();
        let mut app = App::new(
            &store,
            vec![("antigravity".to_string(), "Antigravity".to_string())],
            AppConfig::default(),
        );
        let started_at = chrono::Utc::now().timestamp_millis() - 26 * 3600 * 1000;
        let long_cjk =
            "这是一个非常长的中文提示词用于复现会话列表右侧时间被截断的问题\n第二行".repeat(2);
        app.results = vec![
            SearchResult {
                session: Session {
                    id: "s1".to_string(),
                    source: "antigravity".to_string(),
                    source_id: "src1".to_string(),
                    title: long_cjk.clone(),
                    directory: None,
                    repo_remote: None,
                    repo_slug: None,
                    repo_name: None,
                    started_at,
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
                },
                snippet: None,
            },
            SearchResult {
                session: Session {
                    id: "s2".to_string(),
                    source: "antigravity".to_string(),
                    source_id: "src2".to_string(),
                    title: long_cjk,
                    directory: None,
                    repo_remote: None,
                    repo_slug: None,
                    repo_name: None,
                    started_at,
                    updated_at: None,
                    message_count: 1,
                    entrypoint: None,
                    custom_title: None,
                    summary: None,
                    duration_minutes: None,
                    source_file_path: None,
                    is_import: false,
                    locations: vec![crate::host::Location {
                        host: crate::host::Host {
                            id: "host-1".to_string(),
                            name: "macbook-workstation-dev".to_string(),
                            revision: 1,
                        },
                        directory: None,
                        source_file_path: None,
                        observed_at: 0,
                    }],
                    alternative_versions: 2,
                },
                snippet: None,
            },
        ];

        for width in [80u16, 120, 160] {
            let mut terminal = Terminal::new(TestBackend::new(width, 12)).unwrap();
            terminal.draw(|f| render_search(f, &app, &mut Vec::new())).unwrap();
            let area = terminal.backend().buffer().area;
            let list_inner = search_layout(area).list_inner();
            for row_offset in 0..2u16 {
                let row: String = (list_inner.x..list_inner.right())
                    .map(|x| terminal.backend().buffer()[(x, list_inner.y + row_offset)].symbol())
                    .collect();
                assert!(
                    row.trim_end().ends_with("  1d"),
                    "width {width} row {row_offset} clipped age suffix in row: {row:?}"
                );
            }
        }
    }
}
