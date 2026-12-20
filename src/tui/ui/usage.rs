use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};
use unicode_width::UnicodeWidthStr;

use crate::tui::app::App;
use crate::tui::icon_graphics::IconSlot;
use crate::tui::theme::THEME;
use crate::tui::usage_state::UsageTab;
use crate::usage::{TokenTotals, UsageReport};

use super::source::{SourceLabel, push_source_filter};
use super::{format_compact, format_count, truncate_label, truncate_to_width};

pub(super) fn render_usage_dashboard(f: &mut Frame, app: &App, icon_slots: &mut Vec<IconSlot>) {
    match app.usage.tab {
        UsageTab::Tokens => render_tokens_dashboard(f, app, icon_slots),
        UsageTab::Projects => super::usage_projects::render_projects_dashboard(f, app, icon_slots),
        UsageTab::Skills => super::usage_skills::render_skill_audit_dashboard(f, app, icon_slots),
    }
}

pub(super) fn render_tokens_dashboard(f: &mut Frame, app: &App, icon_slots: &mut Vec<IconSlot>) {
    let area = f.area();
    let outer = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(5),
            Constraint::Length(9),
            Constraint::Min(9),
            Constraint::Length(1),
        ])
        .split(area);

    render_usage_header(f, app, outer[0], icon_slots);
    super::usage_chart::render_activity_map(f, app, outer[1]);

    let main = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(64), Constraint::Percentage(36)])
        .split(outer[2]);
    super::usage_chart::render_over_time_chart(f, app, main[0]);
    render_usage_breakdown(f, app, main[1], icon_slots);
    render_usage_status(f, app, outer[3]);
}

pub(super) fn usage_controls(app: &App, inner: Rect, slots: &mut Vec<IconSlot>) -> Line<'static> {
    let chip = Style::default().fg(THEME.accent).add_modifier(Modifier::BOLD);
    let muted = Style::default().fg(THEME.text_muted);
    let mut line = Line::from(vec![
        Span::styled(" range ", muted),
        Span::styled(format!("[{}]", app.usage.time_label()), chip),
        Span::styled(" source ", muted),
    ]);
    let mut tail = Line::default();
    if app.usage.tab != UsageTab::Skills {
        tail.push_span(Span::styled(" metric ", muted));
        tail.push_span(Span::styled(format!("[{}]", app.usage.metric_label()), chip));
    }
    tail.push_span(Span::styled(" tab ", muted));
    tail.push_span(Span::styled(format!("[{}]", app.usage.tab_label()), chip));
    if app.usage.tab != UsageTab::Projects
        && let Some(scope) = app.usage.scope_chip_label()
    {
        tail.push_span(Span::styled(" scope ", muted));
        tail.push_span(Span::styled(format!("[{}]", truncate_label(&scope, 20)), chip));
    }
    if app.sync_in_flight {
        tail.push_span(Span::styled("  syncing...", muted));
    }
    let mut filter_area = inner;
    filter_area.width = inner.width.saturating_sub(super::terminal_size(tail.width()));
    push_source_filter(&mut line, app, slots, filter_area, chip, true);
    line.spans.extend(tail.spans);
    line
}

pub(super) fn render_usage_header(
    f: &mut Frame,
    app: &App,
    area: Rect,
    icon_slots: &mut Vec<IconSlot>,
) {
    let title = match &app.usage.drilldown {
        Some((_, label)) => format!(" Recall Usage · {} ", truncate_label(label, 32)),
        None => " Recall Usage Dashboard ".to_string(),
    };
    let block = Block::default()
        .title(title)
        .borders(Borders::ALL)
        .border_style(Style::default().fg(THEME.border_focus));

    let muted = Style::default().fg(THEME.text_muted);
    let mut lines = vec![usage_controls(app, block.inner(area), icon_slots)];

    if app.usage.is_dashboard_loading() {
        lines.push(Line::from(Span::styled(
            " Loading usage data...",
            Style::default().fg(THEME.accent).add_modifier(Modifier::BOLD),
        )));
        lines.push(Line::from(""));
    } else if let Some(report) = app.usage.report.as_ref() {
        let active_days = report
            .daily
            .iter()
            .filter(|day| day.sessions > 0 || day.events > 0 || day.tokens.total_tokens > 0)
            .count();
        let top_source =
            report.by_source.first().map(|source| source.source.as_str()).unwrap_or("-");
        let top_model = report.by_model.first().map(|model| model.model.as_str()).unwrap_or("-");

        lines.push(Line::from(vec![
            Span::styled(" tokens ", muted),
            Span::styled(
                format_compact(report.summary.tokens.total_tokens),
                Style::default().fg(THEME.success).add_modifier(Modifier::BOLD),
            ),
            Span::styled(" sessions ", muted),
            Span::styled(
                format_count(report.summary.sessions),
                Style::default().fg(THEME.text).add_modifier(Modifier::BOLD),
            ),
            Span::styled(" events ", muted),
            Span::styled(format_count(report.summary.events), Style::default().fg(THEME.text)),
            Span::styled(" active-days ", muted),
            Span::styled(format_count(active_days), Style::default().fg(THEME.text)),
        ]));
        let prefix = Span::styled(" top-source ", muted);
        let model_prefix = Span::styled(" top-model ", muted);
        let model = Span::styled(truncate_label(top_model, 32), Style::default().fg(THEME.text));
        let mut row = block.inner(area).rows().nth(lines.len()).unwrap_or_default();
        row.width =
            row.width.saturating_sub(super::terminal_size(model_prefix.width() + model.width()));
        let source = SourceLabel::leading(
            app,
            icon_slots,
            row,
            prefix.width(),
            top_source,
            top_source,
            &truncate_label(top_source, 18),
        );
        lines.push(Line::from(vec![
            prefix,
            Span::styled(
                source.text,
                Style::default().fg(THEME.highlight).add_modifier(Modifier::BOLD),
            ),
            model_prefix,
            model,
        ]));
    } else if let Some(error) = app.usage.error.as_ref() {
        lines.push(Line::from(Span::styled(error.clone(), Style::default().fg(THEME.error))));
        lines.push(Line::from(""));
    } else {
        lines.push(Line::from(Span::styled("No usage data loaded", muted)));
        lines.push(Line::from(""));
    }

    f.render_widget(Paragraph::new(lines).block(block), area);
}

pub(super) fn render_usage_breakdown(
    f: &mut Frame,
    app: &App,
    area: Rect,
    icon_slots: &mut Vec<IconSlot>,
) {
    let block = Block::default()
        .title(" Breakdown ")
        .borders(Borders::ALL)
        .border_style(Style::default().fg(THEME.accent));

    if app.usage.is_dashboard_loading() {
        f.render_widget(
            Paragraph::new("Loading usage data...")
                .style(Style::default().fg(THEME.accent))
                .block(block),
            area,
        );
        return;
    }

    let Some(report) = app.usage.report.as_ref() else {
        f.render_widget(
            Paragraph::new("No usage data")
                .style(Style::default().fg(THEME.text_muted))
                .block(block),
            area,
        );
        return;
    };

    let inner = block.inner(area);
    f.render_widget(block, area);

    let inner_width = inner.width as usize;
    let source_rows = super::terminal_size(report.by_source.len().max(1).saturating_add(2));
    let token_mix_rows = 7;
    let sections = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(source_rows),
            Constraint::Length(token_mix_rows),
            Constraint::Min(1),
        ])
        .split(inner);

    f.render_widget(
        Paragraph::new(build_usage_source_lines(app, report, sections[0], icon_slots)),
        sections[0],
    );
    f.render_widget(Paragraph::new(build_usage_token_mix_lines(report, inner_width)), sections[1]);

    let model_lines = build_usage_model_lines(app, report, sections[2], icon_slots);
    f.render_widget(Paragraph::new(model_lines), sections[2]);
}

fn build_usage_source_lines(
    app: &App,
    report: &UsageReport,
    area: Rect,
    icon_slots: &mut Vec<IconSlot>,
) -> Vec<Line<'static>> {
    let source_max =
        report.by_source.iter().map(|source| source.tokens.total_tokens).max().unwrap_or(0);
    let mut lines = vec![Line::from(Span::styled(
        format!(" Sources ({})", report.by_source.len()),
        Style::default().fg(THEME.text_muted).add_modifier(Modifier::BOLD),
    ))];

    for (source, row) in report.by_source.iter().zip(area.rows().skip(1)) {
        let label = app.source_label_for(&source.source);
        let label_area =
            Rect { width: super::terminal_size(usage_label_width(area.width as usize)) + 1, ..row };
        let source_label = SourceLabel::leading(
            app,
            icon_slots,
            label_area.intersection(row),
            1,
            &source.source,
            label,
            label,
        );
        lines.push(usage_bar_line(
            &source_label.text,
            source.tokens.total_tokens,
            source_max,
            area.width as usize,
            THEME.highlight,
        ));
    }
    if report.by_source.is_empty() {
        lines.push(Line::from(Span::styled("  -", Style::default().fg(THEME.text_muted))));
    }
    lines.push(Line::from(""));
    lines
}

fn build_usage_token_mix_lines(report: &UsageReport, inner_width: usize) -> Vec<Line<'static>> {
    let mut lines = vec![Line::from(Span::styled(
        " Token Mix",
        Style::default().fg(THEME.text_muted).add_modifier(Modifier::BOLD),
    ))];
    lines.extend(token_mix_lines(&report.summary.tokens, inner_width));
    lines.push(Line::from(""));
    lines
}

fn build_usage_model_lines(
    app: &App,
    report: &UsageReport,
    area: Rect,
    icon_slots: &mut Vec<IconSlot>,
) -> Vec<Line<'static>> {
    let model_max =
        report.by_model.iter().map(|model| model.tokens.total_tokens).max().unwrap_or(0);
    let count = report.by_model.len();
    let max_scroll = (count + 1).saturating_sub(area.height as usize);
    let scroll = (app.usage.breakdown_scroll as usize).min(max_scroll);
    let mut lines = Vec::new();
    if scroll == 0 {
        lines.push(Line::from(Span::styled(
            format!(" Models ({count})"),
            Style::default().fg(THEME.text_muted).add_modifier(Modifier::BOLD),
        )));
    }
    let models = report.by_model.iter().skip(scroll.saturating_sub(1));
    let width = area.width as usize;
    for (model, row) in models.zip(area.rows().skip(lines.len())) {
        let label_area = Rect { width: super::terminal_size(usage_label_width(width)), ..row };
        let label = SourceLabel::trailing(
            app,
            icon_slots,
            label_area.intersection(row),
            &model.source,
            &model.model,
        );
        lines.push(usage_bar_line(
            &label,
            model.tokens.total_tokens,
            model_max,
            width,
            THEME.success,
        ));
    }
    if report.by_model.is_empty() {
        lines.push(Line::from(Span::styled("  -", Style::default().fg(THEME.text_muted))));
    }
    lines
}

pub(super) fn render_usage_status(f: &mut Frame, app: &App, area: Rect) {
    let key = Style::default().fg(THEME.accent);
    let text = Style::default().fg(THEME.text_muted);
    let exit_spans = if app.usage.drilldown.is_some() {
        vec![
            Span::styled("Esc", key),
            Span::styled(" back  ", text),
            Span::styled("q", key),
            Span::styled(" quit", text),
        ]
    } else {
        vec![Span::styled("Esc/q", key), Span::styled(" quit", text)]
    };

    let mut spans = match app.usage.tab {
        UsageTab::Tokens => vec![
            Span::styled("m", key),
            Span::styled(" tab  ", text),
            Span::styled("t", key),
            Span::styled(" time  ", text),
            Span::styled("s", key),
            Span::styled(" source  ", text),
            Span::styled("v", key),
            Span::styled(" metric  ", text),
            Span::styled("g", key),
            Span::styled(" day/week  ", text),
            Span::styled("↑↓", key),
            Span::styled(" breakdown  ", text),
            Span::styled("r", key),
            Span::styled(" reset  ", text),
        ],
        UsageTab::Projects => vec![
            Span::styled("m", key),
            Span::styled(" tab  ", text),
            Span::styled("t", key),
            Span::styled(" time  ", text),
            Span::styled("s", key),
            Span::styled(" source  ", text),
            Span::styled("v", key),
            Span::styled(" metric  ", text),
            Span::styled("↑↓", key),
            Span::styled(" select  ", text),
            Span::styled("Enter", key),
            Span::styled(" drill  ", text),
            Span::styled("r", key),
            Span::styled(" reset  ", text),
        ],
        UsageTab::Skills => vec![
            Span::styled("m", key),
            Span::styled(" tab  ", text),
            Span::styled("t", key),
            Span::styled(" time  ", text),
            Span::styled("s", key),
            Span::styled(" source  ", text),
            Span::styled("↑↓", key),
            Span::styled(" select  ", text),
            Span::styled("Enter", key),
            Span::styled(" sessions  ", text),
            Span::styled("r", key),
            Span::styled(" reset  ", text),
        ],
    };
    spans.extend(exit_spans);
    f.render_widget(Paragraph::new(Line::from(spans)), area);
}

fn usage_label_width(width: usize) -> usize {
    width.saturating_sub(10).clamp(11, 24)
}

fn usage_bar_line(
    label: &str,
    value: i64,
    max_value: i64,
    width: usize,
    color: Color,
) -> Line<'static> {
    let label_width = usage_label_width(width);
    let label = truncate_to_width(label, label_width);
    let padding = label_width.saturating_sub(label.width());
    let value_text = format_compact(value);
    let bar_width = width.saturating_sub(label_width + value_text.len() + 4).max(1);
    let filled = super::scaled_units(value, max_value, bar_width);
    let bar = format!("{}{}", "█".repeat(filled), "░".repeat(bar_width - filled));

    Line::from(vec![
        Span::styled(format!(" {label}{:padding$}", ""), Style::default().fg(THEME.text)),
        Span::styled(bar, Style::default().fg(color)),
        Span::styled(format!(" {value_text}"), Style::default().fg(THEME.text_muted)),
    ])
}

fn token_mix_lines(tokens: &TokenTotals, width: usize) -> Vec<Line<'static>> {
    let max_value = [
        tokens.input_tokens,
        tokens.output_tokens,
        tokens.cache_read_tokens,
        tokens.cache_write_tokens,
        tokens.reasoning_tokens,
    ]
    .into_iter()
    .max()
    .unwrap_or(0);

    [
        ("input", tokens.input_tokens, THEME.token_input),
        ("output", tokens.output_tokens, THEME.token_output),
        ("cache read", tokens.cache_read_tokens, THEME.token_cache_read),
        ("cache write", tokens.cache_write_tokens, THEME.token_cache_write),
        ("reasoning", tokens.reasoning_tokens, THEME.token_reasoning),
    ]
    .into_iter()
    .map(|(label, value, color)| usage_bar_line(label, value, max_value, width, color))
    .collect()
}
