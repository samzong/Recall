use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph, Wrap};
use unicode_width::UnicodeWidthStr;

use crate::tui::app::App;
use crate::tui::icon_graphics::{IconSlot, clip_icon_slots};
use crate::tui::theme::THEME;

use super::truncate_to_width;

const MAX_LISTED_FORGET_ITEMS: usize = 5;

pub(super) fn render_confirm_forget(f: &mut Frame, app: &App, icon_slots: &mut Vec<IconSlot>) {
    let Some(pending) = app.pending_forget.as_ref() else {
        return;
    };
    let area = f.area();
    if area.width == 0 || area.height == 0 {
        return;
    }

    let count = pending.items.len();
    let width = area.width.min(78);
    let inner_width = width.saturating_sub(2) as usize;
    let mut lines = vec![Line::from("")];

    if let [item] = pending.items.as_slice() {
        let prefix = format!(" Source:  {}   ", item.source_label);
        let prefix_w = UnicodeWidthStr::width(prefix.as_str());
        let title_text = truncate_to_width(&item.title, inner_width.saturating_sub(prefix_w));
        let id_text = truncate_to_width(&item.source_id, inner_width.saturating_sub(10));
        let (notice, unforget_cmd) = if item.native_ignored {
            (
                " Removes from the Recall index only. Native agent files stay untouched.",
                format!(
                    "recall session unforget --source {} --source-id {}",
                    item.source, item.source_id
                ),
            )
        } else {
            let cmd = match item.sync_id.as_deref() {
                Some(sync_id) => format!("recall session unforget --sync-id {sync_id}"),
                None => "recall session forget --list, then recall session unforget --sync-id <id>"
                    .to_string(),
            };
            (" Removes this remote replica from the local Recall index only.", cmd)
        };
        let unforget_text = truncate_to_width(&unforget_cmd, inner_width.saturating_sub(12));

        lines.push(Line::from(vec![
            Span::styled(" Source:  ", Style::default().fg(THEME.text_muted)),
            Span::styled(
                item.source_label.clone(),
                Style::default().fg(THEME.source).add_modifier(Modifier::BOLD),
            ),
            Span::raw("   "),
            Span::styled(title_text, Style::default().fg(THEME.text)),
        ]));
        lines.push(Line::from(vec![
            Span::styled(" ID:      ", Style::default().fg(THEME.text_muted)),
            Span::styled(id_text, Style::default().fg(THEME.text)),
        ]));
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled(notice, Style::default().fg(THEME.text))));
        lines.push(Line::from(vec![
            Span::styled(" Re-enable: ", Style::default().fg(THEME.text_muted)),
            Span::styled(unforget_text, Style::default().fg(THEME.highlight)),
        ]));
    } else {
        for (index, item) in pending.items.iter().take(MAX_LISTED_FORGET_ITEMS).enumerate() {
            let prefix = format!(" {}. [{}] ", index + 1, item.source_label);
            let prefix_w = UnicodeWidthStr::width(prefix.as_str());
            let title_text = truncate_to_width(&item.title, inner_width.saturating_sub(prefix_w));
            lines.push(Line::from(vec![
                Span::styled(prefix, Style::default().fg(THEME.source)),
                Span::styled(title_text, Style::default().fg(THEME.text)),
            ]));
        }
        if count > MAX_LISTED_FORGET_ITEMS {
            lines.push(Line::from(Span::styled(
                format!(" ... and {} more", count - MAX_LISTED_FORGET_ITEMS),
                Style::default().fg(THEME.text_muted),
            )));
        }
        let any_native = pending.items.iter().any(|item| item.native_ignored);
        let notice = if any_native {
            " Removes from the Recall index only. Native agent files stay untouched."
        } else {
            " Removes these remote replicas from the local Recall index only."
        };
        let reenable_cmd = if any_native {
            "recall session forget --list, then recall session unforget"
        } else {
            "recall session forget --list, then recall session unforget --sync-id <id>"
        };
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled(notice, Style::default().fg(THEME.text))));
        lines.push(Line::from(vec![
            Span::styled(" Re-enable: ", Style::default().fg(THEME.text_muted)),
            Span::styled(reenable_cmd, Style::default().fg(THEME.highlight)),
        ]));
    }

    let native_count = pending.items.iter().filter(|item| item.native_ignored).count();
    let confirm_label = if pending.can_trash_native {
        if count <= 1 { "forget index  ".to_string() } else { format!("forget {count}  ") }
    } else if count <= 1 {
        "forget from index  ".to_string()
    } else {
        format!("forget {count} sessions  ")
    };
    let mut action_spans = vec![
        Span::styled("  [Y] ", Style::default().fg(THEME.accent).add_modifier(Modifier::BOLD)),
        Span::styled(confirm_label, Style::default().fg(THEME.text)),
    ];
    if pending.can_trash_native {
        let trash_label = if native_count <= 1 {
            "trash native  ".to_string()
        } else {
            format!("trash {native_count} native  ")
        };
        action_spans.push(Span::styled(
            "[T] ",
            Style::default().fg(THEME.accent).add_modifier(Modifier::BOLD),
        ));
        action_spans.push(Span::styled(trash_label, Style::default().fg(THEME.text)));
    }
    action_spans
        .push(Span::styled("[N] ", Style::default().fg(THEME.accent).add_modifier(Modifier::BOLD)));
    action_spans.push(Span::styled("cancel", Style::default().fg(THEME.text)));

    lines.push(Line::from(""));
    lines.push(Line::from(action_spans));

    let visual_rows: usize = lines
        .iter()
        .map(|line| {
            let text: String = line.spans.iter().map(|span| span.content.as_ref()).collect();
            if text.is_empty() || inner_width == 0 {
                1
            } else {
                crate::tui::text_layout::wrap_visual_rows(&text, inner_width).len().max(1)
            }
        })
        .sum();
    let desired_height = super::terminal_size(visual_rows.saturating_add(2));
    let height = desired_height.min(area.height);
    let x = area.x + (area.width.saturating_sub(width)) / 2;
    let y = area.y + (area.height.saturating_sub(height)) / 2;
    let popup = Rect::new(x, y, width, height);
    clip_icon_slots(icon_slots, popup);

    let title = if count <= 1 {
        " Forget session ".to_string()
    } else {
        format!(" Forget {count} sessions ")
    };
    let block = Block::default()
        .title(title)
        .borders(Borders::ALL)
        .border_style(Style::default().fg(THEME.accent))
        .style(Style::default().bg(THEME.popup_bg));
    let widget = Paragraph::new(lines).block(block).wrap(Wrap { trim: false });

    f.render_widget(Clear, popup);
    f.render_widget(widget, popup);
}
