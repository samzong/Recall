use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};
use unicode_width::UnicodeWidthStr;

use crate::tui::app::App;
use crate::tui::layout::viewing_layout;
use crate::tui::text_layout::wrap_spans_to_lines;
use crate::tui::theme::THEME;
use crate::tui::viewing_state::SanitizedLine;
use crate::types::Role;

use super::{
    format_compact, highlight_spans, line_with_background, render_vertical_scrollbar, row_visible,
    truncate_label,
};

/// Compact parent-lineage segment for the viewing header title. Empty when the
/// session has no recorded parents. Long lists are truncated by the block title.
fn lineage_suffix(app: &App) -> String {
    let Some(lineage) = app.viewing.lineage.as_ref() else {
        return String::new();
    };
    if lineage.parents.is_empty() {
        return String::new();
    }
    let parents = lineage
        .parents
        .iter()
        .map(|parent| {
            let short_id: String = parent.source_id.chars().take(8).collect();
            let marker = if parent.indexed { "" } else { " (ext)" };
            format!("{} {}/{short_id}{marker}", parent.relation.as_str(), parent.source)
        })
        .collect::<Vec<_>>()
        .join(", ");
    format!(" · parents: {parents}")
}

pub(super) fn render_viewing(f: &mut Frame, app: &App) {
    let layout = viewing_layout(f.area());
    if app.viewing.loading || app.viewing.load_error.is_some() {
        let text = app
            .viewing
            .load_error
            .as_ref()
            .map(|error| format!("Session load failed: {error}"))
            .unwrap_or_else(|| "Loading session...".to_string());
        let block = Block::default().title(" Conversation ").borders(Borders::ALL);
        f.render_widget(Paragraph::new(text).block(block), layout.content);
        f.render_widget(Paragraph::new(" Esc/q back"), layout.help);
        return;
    }

    let session_info = app
        .viewing
        .session
        .as_ref()
        .map(|s| {
            let dir = s.directory.as_deref().unwrap_or("");
            let count = app.viewing.messages.len();
            let pos = app.viewing.selected_msg + 1;
            let role = app
                .viewing
                .lineage
                .as_ref()
                .and_then(|lineage| lineage.role)
                .map(|role| format!(" [{}]", role.as_str()))
                .unwrap_or_default();
            let subs = if app.viewing.children.is_empty() {
                String::new()
            } else {
                format!("  ▾ {} subs", app.viewing.children.len())
            };
            let versions = if s.alternative_versions > 0 {
                format!(" +{} versions", s.alternative_versions)
            } else {
                String::new()
            };
            format!(
                " [{}] {}{role}{versions} — {dir} [{pos}/{count}]{}{subs} ",
                crate::host::label(&s.locations),
                s.title,
                lineage_suffix(app)
            )
        })
        .unwrap_or_else(|| " Conversation ".to_string());

    let mut block = Block::default()
        .title(session_info)
        .borders(Borders::ALL)
        .border_style(Style::default().fg(THEME.border_focus));
    if app
        .viewing
        .summary
        .as_ref()
        .and_then(|summary| summary.usage.as_ref())
        .is_some_and(|usage| usage.as_ref().is_ok_and(|usage| usage.shared_with_other_session))
    {
        block = block
            .title_bottom(" Shared usage counts once across sessions. Copies can show 0 tokens. ");
    }
    f.render_widget(block, layout.content);

    let inner_width = layout.messages.width as usize;
    let pane = app.viewing.pane(inner_width);
    let viewport_start = pane.scroll_start(
        app.viewing.scroll_offset,
        app.viewing.selected_msg,
        layout.messages.height as usize,
    );
    let viewport_end = viewport_start + layout.messages.height as usize;
    let mut visual_row = 0usize;
    let mut lines: Vec<Line> = Vec::new();
    let needles = app.viewing.search_terms();

    for (i, msg) in app.viewing.messages.iter().enumerate() {
        let selected = i == app.viewing.selected_msg;
        let (prefix, color) = match msg.role {
            Role::User => ("User", THEME.user),
            Role::Assistant => ("Assistant", THEME.assistant),
        };

        let time_str = crate::utils::format_message_time(msg.timestamp);
        let header_bg = if selected && row_visible(visual_row, viewport_start, viewport_end) {
            THEME.message_highlight
        } else {
            THEME.background
        };
        let mut header = vec![Span::styled(
            format!("── {prefix} ──"),
            Style::default().fg(color).bg(header_bg).add_modifier(Modifier::BOLD),
        )];
        if !time_str.is_empty() {
            header.push(Span::styled(
                format!("  {time_str}"),
                Style::default().fg(THEME.text_muted).bg(header_bg),
            ));
        }
        lines.push(Line::from(header));
        visual_row += 1;

        let empty: Vec<SanitizedLine> = Vec::new();
        let cached_lines = app.viewing.lines.get(i).unwrap_or(&empty);
        for sl in cached_lines {
            let body_style = Style::default().fg(THEME.text);
            let spans = highlight_spans(&sl.text, &sl.lower, &needles, body_style);
            for line in wrap_spans_to_lines(spans, inner_width) {
                let body_bg = if selected && row_visible(visual_row, viewport_start, viewport_end) {
                    THEME.message_highlight
                } else {
                    THEME.background
                };
                lines.push(line_with_background(line, body_bg));
                visual_row += 1;
            }
        }
        lines.push(Line::from(""));
        visual_row += 1;
    }

    render_viewing_summary(f, app, layout.summary);
    let scroll = super::terminal_size(viewport_start);
    let visible_lines = lines
        .into_iter()
        .skip(scroll as usize)
        .take(layout.messages.height as usize)
        .collect::<Vec<_>>();
    let p = Paragraph::new(visible_lines);
    f.render_widget(p, layout.messages);
    render_vertical_scrollbar(
        f,
        layout.scrollbar_area(),
        pane.total_rows(),
        layout.messages.height as usize,
        viewport_start,
    );

    let mut help_spans = vec![
        Span::styled(" ↑/↓", Style::default().fg(THEME.accent)),
        Span::styled(" messages  ", Style::default().fg(THEME.text_muted)),
        Span::styled("/", Style::default().fg(THEME.accent)),
        Span::styled(" find  ", Style::default().fg(THEME.text_muted)),
        Span::styled("n/N", Style::default().fg(THEME.accent)),
        Span::styled(" next/prev  ", Style::default().fg(THEME.text_muted)),
        Span::styled("c", Style::default().fg(THEME.accent)),
        Span::styled(" copy  ", Style::default().fg(THEME.text_muted)),
        Span::styled("y", Style::default().fg(THEME.accent)),
        Span::styled(" ref  ", Style::default().fg(THEME.text_muted)),
        Span::styled("Tab", Style::default().fg(THEME.accent)),
        Span::styled(" select  ", Style::default().fg(THEME.text_muted)),
        Span::styled("e", Style::default().fg(THEME.accent)),
        Span::styled(" export  ", Style::default().fg(THEME.text_muted)),
        Span::styled("s", Style::default().fg(THEME.accent)),
        Span::styled(" share  ", Style::default().fg(THEME.text_muted)),
        Span::styled("v", Style::default().fg(THEME.accent)),
        Span::styled(" preview  ", Style::default().fg(THEME.text_muted)),
        Span::styled("h", Style::default().fg(THEME.accent)),
        Span::styled(" handoff  ", Style::default().fg(THEME.text_muted)),
    ];
    if !app.viewing.children.is_empty() {
        help_spans.push(Span::styled("a", Style::default().fg(THEME.accent)));
        help_spans.push(Span::styled(" subs  ", Style::default().fg(THEME.text_muted)));
    }
    help_spans.extend([
        Span::styled("Ctrl+S", Style::default().fg(THEME.accent)),
        Span::styled(" sync  ", Style::default().fg(THEME.text_muted)),
        Span::styled("Ctrl+R", Style::default().fg(THEME.accent)),
        Span::styled(" resume  ", Style::default().fg(THEME.text_muted)),
        Span::styled("Ctrl+O", Style::default().fg(THEME.accent)),
        Span::styled(" app  ", Style::default().fg(THEME.text_muted)),
        Span::styled("Ctrl+D", Style::default().fg(THEME.accent)),
        Span::styled(" forget  ", Style::default().fg(THEME.text_muted)),
        Span::styled("Esc/q", Style::default().fg(THEME.accent)),
        Span::styled(" back", Style::default().fg(THEME.text_muted)),
    ]);

    let status_line = if let Some(ref input) = app.viewing.search_input {
        Line::from(vec![
            Span::styled(" /", Style::default().fg(THEME.accent).add_modifier(Modifier::BOLD)),
            Span::styled(input.clone(), Style::default().fg(THEME.text)),
        ])
    } else if app.sync_requested || app.sync_in_flight {
        if let Some(ref msg) = app.status_message {
            Line::from(vec![Span::styled(
                format!(" Syncing... {msg}"),
                Style::default().fg(THEME.info),
            )])
        } else {
            Line::from(vec![Span::styled(" Syncing...", Style::default().fg(THEME.info))])
        }
    } else if let Some(ref msg) = app.status_message {
        Line::from(vec![Span::styled(format!(" {msg}"), Style::default().fg(THEME.success))])
    } else if let Some(ref note) = app.viewing.search_status {
        Line::from(vec![Span::styled(
            format!(" {note}: \"{}\"", app.viewing.search_query),
            Style::default().fg(THEME.error),
        )])
    } else if !app.viewing.search_query.is_empty() {
        let matches = &app.viewing.matches;
        let total = matches.len();
        let current_pos =
            matches.iter().position(|&i| i == app.viewing.selected_msg).map(|n| n + 1).unwrap_or(0);
        let mut spans = help_spans.clone();
        spans.push(Span::styled(
            format!("  [{current_pos}/{total} \"{}\"]", app.viewing.search_query),
            Style::default().fg(THEME.accent),
        ));
        Line::from(spans)
    } else {
        Line::from(help_spans)
    };

    if let Some(ref input) = app.viewing.search_input {
        let cursor_byte = app.viewing.search_cursor.min(input.len());
        let cursor_x = layout
            .help
            .x
            .saturating_add(2)
            .saturating_add(super::terminal_size(UnicodeWidthStr::width(&input[..cursor_byte])))
            .min(layout.help.right().saturating_sub(1));
        f.set_cursor_position((cursor_x, layout.help.y));
    }

    f.render_widget(Paragraph::new(status_line), layout.help);
}
pub(super) fn render_viewing_summary(f: &mut Frame, app: &App, area: Rect) {
    let text = viewing_summary_text(app, area.width as usize);
    let line = Line::from(Span::styled(text, Style::default().fg(THEME.summary)));
    f.render_widget(Paragraph::new(line), area);
}

fn viewing_summary_text(app: &App, width: usize) -> String {
    let Some(summary) = app.viewing.summary.as_ref() else {
        return fit_summary_text(vec![" tokens - | time - | user msgs -".to_string()], width);
    };

    let duration = format_duration_minutes(summary.duration_minutes);
    let user_messages = format!("{}/{}", summary.user_messages, summary.total_messages);

    if summary.usage_events == 0 {
        return fit_summary_text(
            vec![
                format!(" tokens - | time {duration} | user msgs {user_messages}"),
                format!(" tok - | {duration} | user {user_messages}"),
            ],
            width,
        );
    }

    let usage = match &summary.usage {
        Some(Ok(usage)) => usage,
        Some(Err(_)) => return fit_summary_text(vec![" tokens unavailable".to_string()], width),
        None => return fit_summary_text(vec![" tokens loading...".to_string()], width),
    };
    let tokens = &usage.tokens;
    let shared = if usage.shared_with_other_session { " (shared usage counted once)" } else { "" };
    let deduped = if usage.shared_with_other_session { " (deduped)" } else { "" };
    let total = format_compact(tokens.total_tokens);
    let input = format_compact(tokens.input_tokens);
    let output = format_compact(tokens.output_tokens);
    let cache_read = format_compact(tokens.cache_read_tokens);
    let cache_write = format_compact(tokens.cache_write_tokens);
    let reasoning = format_compact(tokens.reasoning_tokens);

    fit_summary_text(
        vec![
            format!(
                " tokens {total}{shared} input {input} output {output} cache r/w {cache_read}/{cache_write} reasoning {reasoning} | time {duration} | user msgs {user_messages}"
            ),
            format!(
                " tok {total}{deduped} in {input} out {output} cache {cache_read}/{cache_write} reason {reasoning} | {duration} | user {user_messages}"
            ),
            format!(" tok {total}{deduped} | time {duration} | user {user_messages}"),
        ],
        width,
    )
}

fn fit_summary_text(variants: Vec<String>, width: usize) -> String {
    if width == 0 {
        return String::new();
    }
    let mut last = String::new();
    for variant in variants {
        if UnicodeWidthStr::width(variant.as_str()) <= width {
            return variant;
        }
        last = variant;
    }
    truncate_label(&last, width)
}

fn format_duration_minutes(minutes: Option<u32>) -> String {
    let Some(minutes) = minutes else {
        return "-".to_string();
    };
    if minutes < 60 {
        return format!("{minutes}m");
    }
    let hours = minutes / 60;
    let remaining = minutes % 60;
    if remaining == 0 { format!("{hours}h") } else { format!("{hours}h{remaining}m") }
}

#[cfg(test)]
mod scroll_tests {
    use super::*;
    use crate::config::AppConfig;
    use crate::db::store::Store;
    use crate::types::Message;
    use ratatui::{Terminal, backend::TestBackend};

    #[test]
    fn viewing_scroll_saturates_beyond_u16_rows() {
        let store = Store::open_in_memory().unwrap();
        let mut app = App::new(&store, Vec::new(), AppConfig::default());
        app.viewing.messages = vec![Message {
            session_id: "long".into(),
            role: Role::User,
            content: String::new(),
            timestamp: None,
            seq: 0,
        }];
        app.viewing.lines = vec![
            (0..65550)
                .map(|index| {
                    let text = if index == 65534 { "boundary" } else { "body" }.to_string();
                    SanitizedLine { lower: text.clone(), text }
                })
                .collect(),
        ];
        app.viewing.scroll_offset = 65536;
        let mut terminal = Terminal::new(TestBackend::new(40, 8)).unwrap();
        terminal.draw(|frame| render_viewing(frame, &app)).unwrap();
        let buffer = terminal.backend().buffer();
        let layout = viewing_layout(buffer.area);
        let first_row: String = (layout.messages.x..layout.messages.right())
            .map(|x| buffer[(x, layout.messages.y)].symbol())
            .collect();
        assert!(first_row.contains("boundary"), "first visible row: {first_row}");
    }
}
