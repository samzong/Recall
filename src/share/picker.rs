use std::io::{self, Write as _};

use anyhow::{Result, bail};
use crossterm::cursor::{Hide, MoveToColumn, MoveUp, Show};
use crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, read};
use crossterm::execute;
use crossterm::terminal::{Clear, ClearType, disable_raw_mode, enable_raw_mode};

use super::inventory::{SharePage, display_width, pad_width, share_title, truncate_width};

const MAX_VISIBLE: usize = 10;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PickerAction {
    Continue,
    Confirm,
    Cancel,
}

struct RawModeGuard;

impl RawModeGuard {
    fn enter() -> Result<Self> {
        enable_raw_mode()?;
        let guard = Self;
        execute!(io::stderr(), Hide)?;
        Ok(guard)
    }
}

impl Drop for RawModeGuard {
    fn drop(&mut self) {
        let _shown = execute!(io::stderr(), Show);
        let _disabled = disable_raw_mode();
    }
}

pub(super) fn pick_share_page(pages: &[SharePage]) -> Result<SharePage> {
    if pages.is_empty() {
        bail!("no published shares");
    }
    let _guard = RawModeGuard::enter()?;
    let mut stderr = io::stderr();
    let (mut selected, mut offset, mut rendered_lines) = (0usize, 0usize, 0u16);

    loop {
        clear_rendered(&mut stderr, rendered_lines)?;
        let width = crossterm::terminal::size()
            .ok()
            .map(|(w, _)| usize::from(w))
            .filter(|w| *w >= 20)
            .unwrap_or(80);
        let lines = render_picker_lines(pages, selected, offset, width);
        for line in &lines {
            write!(stderr, "{line}\r\n")?;
        }
        stderr.flush()?;
        rendered_lines = u16::try_from(lines.len()).unwrap_or(u16::MAX);

        let Event::Key(key) = read()? else {
            continue;
        };
        match handle_picker_key(&mut selected, pages.len(), key) {
            PickerAction::Continue => {
                if selected < offset {
                    offset = selected;
                } else if selected >= offset.saturating_add(MAX_VISIBLE) {
                    offset = selected.saturating_sub(MAX_VISIBLE - 1);
                }
            }
            PickerAction::Confirm => {
                clear_rendered(&mut stderr, rendered_lines)?;
                return Ok(pages[selected].clone());
            }
            PickerAction::Cancel => {
                clear_rendered(&mut stderr, rendered_lines)?;
                bail!("unpublish cancelled");
            }
        }
    }
}

fn clear_rendered(stderr: &mut impl io::Write, rendered_lines: u16) -> io::Result<()> {
    if rendered_lines > 0 {
        execute!(stderr, MoveUp(rendered_lines), MoveToColumn(0), Clear(ClearType::FromCursorDown))
    } else {
        Ok(())
    }
}

fn handle_picker_key(selected: &mut usize, len: usize, key: KeyEvent) -> PickerAction {
    if key.kind != KeyEventKind::Press {
        return PickerAction::Continue;
    }
    match key.code {
        KeyCode::Up | KeyCode::Char('k') => {
            *selected = if *selected == 0 { len.saturating_sub(1) } else { *selected - 1 };
            PickerAction::Continue
        }
        KeyCode::Down | KeyCode::Char('j') => {
            *selected = if *selected + 1 >= len { 0 } else { *selected + 1 };
            PickerAction::Continue
        }
        KeyCode::Enter => PickerAction::Confirm,
        KeyCode::Esc | KeyCode::Char('q') => PickerAction::Cancel,
        KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => PickerAction::Cancel,
        _ => PickerAction::Continue,
    }
}

fn render_picker_lines(
    pages: &[SharePage],
    selected: usize,
    offset: usize,
    width: usize,
) -> Vec<String> {
    let max_line = width.saturating_sub(1).max(20);
    let end = offset.saturating_add(MAX_VISIBLE).min(pages.len());
    let visible = &pages[offset..end];
    let id_width = visible.iter().map(|p| display_width(&p.share_id)).max().unwrap_or(0);
    let source_width = visible
        .iter()
        .map(|p| display_width(p.source.as_deref().unwrap_or("-")))
        .max()
        .unwrap_or(1);

    let mut lines = vec![truncate_width(
        "Select a share to unpublish (Up/Down move, Enter select, Esc cancel):",
        max_line,
    )];
    for (idx, page) in visible.iter().enumerate() {
        let marker = if offset + idx == selected { "> " } else { "  " };
        let source = page.source.as_deref().unwrap_or("-");
        let raw = format!(
            "{marker}{}  {}  {}",
            pad_width(&page.share_id, id_width),
            pad_width(source, source_width),
            share_title(page)
        );
        lines.push(truncate_width(&raw, max_line));
    }
    if pages.len() > MAX_VISIBLE {
        lines.push(truncate_width(
            &format!("  Showing {}-{} of {}", offset + 1, end, pages.len()),
            max_line,
        ));
    }
    lines
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    #[test]
    fn picker_navigation_and_rendering_work() {
        let mut selected = 0;
        let press = |code| KeyEvent::new(code, KeyModifiers::NONE);
        assert_eq!(handle_picker_key(&mut selected, 2, press(KeyCode::Up)), PickerAction::Continue);
        assert_eq!(selected, 1);
        assert_eq!(
            handle_picker_key(&mut selected, 2, press(KeyCode::Enter)),
            PickerAction::Confirm
        );
        assert_eq!(handle_picker_key(&mut selected, 2, press(KeyCode::Esc)), PickerAction::Cancel);
        let mut release = press(KeyCode::Down);
        release.kind = KeyEventKind::Release;
        assert_eq!(handle_picker_key(&mut selected, 2, release), PickerAction::Continue);
        assert_eq!(selected, 1);

        let page = |id: &str, title: &str, source: Option<&str>| SharePage {
            share_id: id.to_string(),
            url: format!("https://recall-share.pages.dev/{id}"),
            title: Some(title.to_string()),
            source: source.map(str::to_string),
            session_count: None,
            file_path: PathBuf::from(format!("/tmp/{id}.html")),
            html_bytes: 10,
        };
        let lines = render_picker_lines(
            &[page("id-1", "First share", Some("Codex")), page("id-2", "Second share", None)],
            1,
            0,
            50,
        );
        assert_eq!(lines.len(), 3);
        assert!(lines[1].starts_with("  id-1") && lines[2].starts_with("> id-2"));
        assert!(lines.iter().all(|line| display_width(line) <= 49));
    }
}
