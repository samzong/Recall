use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use unicode_width::UnicodeWidthStr;

use crate::tui::app::App;
use crate::tui::icon_graphics::{ICON_CELL_WIDTH, IconSlot};
use crate::tui::source_brand::{IconMode, source_brand_color};
use crate::tui::theme::THEME;

use super::truncate_to_width;

pub(super) struct SourceLabel {
    pub(super) text: String,
    pub(super) has_icon: bool,
}

fn place_icon(app: &App, slots: &mut Vec<IconSlot>, row: Rect, column: usize, id: &str) -> bool {
    if row.height > 0
        && column + ICON_CELL_WIDTH as usize <= row.width as usize
        && let Some(bitmap) = app.icon_mode.bitmap(id)
    {
        slots.push(IconSlot::new(row.x + super::terminal_size(column), row.y, bitmap));
        return true;
    }
    false
}

impl SourceLabel {
    pub(super) fn trailing(
        app: &App,
        slots: &mut Vec<IconSlot>,
        row: Rect,
        id: &str,
        caption: &str,
    ) -> String {
        let icon_column = (row.width as usize).saturating_sub(ICON_CELL_WIDTH as usize);
        if icon_column >= 3 && place_icon(app, slots, row, icon_column, id) {
            truncate_to_width(caption, icon_column - 2)
        } else {
            format!("{}:{caption}", app.source_label_for(id))
        }
    }

    pub(super) fn leading(
        app: &App,
        slots: &mut Vec<IconSlot>,
        row: Rect,
        column: usize,
        id: &str,
        caption: &str,
        fallback: &str,
    ) -> Self {
        let available = (row.width as usize).saturating_sub(column);
        let padding = ICON_CELL_WIDTH as usize + usize::from(!caption.is_empty());
        if padding + caption.width() <= available && place_icon(app, slots, row, column, id) {
            Self { text: format!("{:padding$}{caption}", ""), has_icon: true }
        } else {
            Self { text: fallback.to_string(), has_icon: false }
        }
    }
}

pub(super) fn push_source_filter(
    line: &mut Line<'static>,
    app: &App,
    slots: &mut Vec<IconSlot>,
    row: Rect,
    chip: Style,
    show_labels: bool,
) {
    let ids = app.active_explicit_sources();
    let icon_width = ids.len().min(2) * (ICON_CELL_WIDTH as usize + 1);
    if ids.is_empty()
        || app.icon_mode == IconMode::Off
        || (show_labels
            && (app.icon_mode == IconMode::Fallback
                || line.width() + app.source_filter_label().width() + 2 + icon_width
                    > row.width as usize))
    {
        line.push_span(Span::styled(format!("[{}]", app.source_filter_label()), chip));
        return;
    }
    line.push_span(Span::styled("[", chip));
    for (i, id) in ids.iter().take(2).enumerate() {
        if i > 0 {
            let separator =
                if show_labels || app.icon_mode == IconMode::Fallback { ", " } else { " " };
            line.push_span(Span::styled(separator, chip));
        }
        let label = app.source_label_for(id);
        let caption = if show_labels { label } else { "" };
        let source = SourceLabel::leading(app, slots, row, line.width(), id, caption, label);
        let style =
            if show_labels || source.has_icon { chip } else { chip.fg(source_brand_color(id)) };
        line.push_span(Span::styled(source.text, style));
    }
    if ids.len() > 2 {
        line.push_span(Span::styled(format!(", +{}", ids.len() - 2), chip));
    }
    line.push_span(Span::styled("]", chip));
}

pub(super) fn source_row(
    app: &App,
    slots: &mut Vec<IconSlot>,
    row: Rect,
    marker: &str,
    id: &str,
    label: &str,
) -> Line<'static> {
    let prefix = format!(" {marker} ");
    let available = (row.width as usize).saturating_sub(prefix.width());
    let padding = ICON_CELL_WIDTH as usize + 1;
    if padding + id.width() <= available && place_icon(app, slots, row, prefix.width(), id) {
        let prefix = Span::styled(
            format!("{prefix}{:padding$}", ""),
            Style::default().fg(THEME.text).bg(THEME.popup_bg),
        );
        Line::from(vec![prefix, Span::raw(id.to_string())])
    } else if label.width() + id.width() + 3 <= available {
        Line::from(format!("{prefix}{label} ({id})"))
    } else if id.width() <= available {
        Line::from(format!("{prefix}{id}"))
    } else {
        Line::from(format!("{prefix}{label}"))
    }
}
