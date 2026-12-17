use std::time::Duration;

use anyhow::Result;
use crossterm::event::{
    self, Event, KeyCode, KeyEvent, KeyEventKind, MouseButton, MouseEvent, MouseEventKind,
};

pub(crate) enum AppEvent {
    Key(KeyEvent),
    MouseDown { column: u16, row: u16 },
    MouseDrag { column: u16, row: u16 },
    MouseUp,
    ScrollUp { column: u16, row: u16 },
    ScrollDown { column: u16, row: u16 },
    Tick,
}

pub(crate) fn poll_event(tick_rate: Duration) -> Result<AppEvent> {
    if event::poll(tick_rate)? {
        match event::read()? {
            Event::Key(key) if key.kind == KeyEventKind::Press => return Ok(AppEvent::Key(key)),
            Event::Mouse(MouseEvent { kind, column, row, .. }) => match kind {
                MouseEventKind::Down(MouseButton::Left) => {
                    return Ok(AppEvent::MouseDown { column, row });
                }
                MouseEventKind::Drag(MouseButton::Left) => {
                    return Ok(AppEvent::MouseDrag { column, row });
                }
                MouseEventKind::Up(MouseButton::Left) => return Ok(AppEvent::MouseUp),
                MouseEventKind::ScrollUp => return Ok(AppEvent::ScrollUp { column, row }),
                MouseEventKind::ScrollDown => return Ok(AppEvent::ScrollDown { column, row }),
                _ => {}
            },
            _ => {}
        }
    }
    Ok(AppEvent::Tick)
}

#[cfg(any(windows, test))]
#[derive(Default)]
pub(crate) struct DeviceAttributes {
    keys: Vec<KeyEvent>,
    parameters: String,
    is_private: bool,
    has_esc: bool,
    cell_size: Option<(u16, u16)>,
}

#[cfg(any(windows, test))]
pub(crate) enum ProbeEvent {
    Pending,
    Reply { sixel: bool, cell_size: Option<(u16, u16)> },
    Input,
}

#[cfg(any(windows, test))]
impl DeviceAttributes {
    pub(crate) fn parse(
        &mut self,
        event: &AppEvent,
        mut replay: impl FnMut(KeyEvent),
    ) -> ProbeEvent {
        let AppEvent::Key(key) = event else {
            self.flush(replay);
            return ProbeEvent::Input;
        };
        match (self.keys.last().map(|k| k.code), key.code) {
            (Some(KeyCode::Esc | KeyCode::Char('\x1b')), KeyCode::Char('[')) => {}
            (Some(KeyCode::Char('[')), KeyCode::Char('?')) => {
                self.is_private = true;
            }
            (
                Some(KeyCode::Char('[' | '?' | '0'..='9' | ';')),
                KeyCode::Char(c @ ('0'..='9' | ';')),
            ) if (self.is_private || self.has_esc) && self.parameters.len() < 96 => {
                self.parameters.push(c)
            }
            (_, KeyCode::Char('t'))
                if self.has_esc && !self.is_private && !self.parameters.is_empty() =>
            {
                if let Some(size) = parse_cell_size(&self.parameters) {
                    self.cell_size = Some(size);
                    self.keys.clear();
                    self.parameters.clear();
                    self.has_esc = false;
                    return ProbeEvent::Pending;
                }
                self.flush(&mut replay);
                return ProbeEvent::Input;
            }
            (_, KeyCode::Char('c')) if self.is_private && !self.parameters.is_empty() => {
                let sixel = self.parameters.split(';').skip(1).any(|p| p == "4");
                return ProbeEvent::Reply { sixel, cell_size: self.cell_size };
            }
            _ => {
                self.flush(&mut replay);
                if matches!(key.code, KeyCode::Esc | KeyCode::Char('\x1b')) {
                    self.has_esc = true;
                } else if cfg!(windows) && matches!(key.code, KeyCode::Char('[')) {
                    self.has_esc = false;
                } else {
                    return ProbeEvent::Input;
                }
            }
        }
        self.keys.push(*key);
        ProbeEvent::Pending
    }

    fn flush(&mut self, replay: impl FnMut(KeyEvent)) {
        self.parameters.clear();
        self.is_private = false;
        self.has_esc = false;
        self.keys.drain(..).for_each(replay);
    }
}

#[cfg(any(windows, test))]
fn parse_cell_size(parameters: &str) -> Option<(u16, u16)> {
    let mut parts = parameters.split(';');
    if parts.next()? != "6" {
        return None;
    }
    let height = parts.next()?.parse::<u16>().ok()?;
    let width = parts.next()?.parse::<u16>().ok()?;
    if parts.next().is_some() || width == 0 || height == 0 {
        return None;
    }
    Some((width, height))
}

pub(crate) fn cursor_prev(text: &str, cursor: usize) -> usize {
    text[..cursor].char_indices().last().map(|(i, _)| i).unwrap_or(0)
}

pub(crate) fn cursor_next(text: &str, cursor: usize) -> usize {
    text[cursor..].char_indices().nth(1).map(|(i, _)| cursor + i).unwrap_or(text.len())
}

pub(crate) fn edit_text(text: &mut String, cursor: &mut usize, key: KeyCode) -> bool {
    match key {
        KeyCode::Char(c) => {
            text.insert(*cursor, c);
            *cursor += c.len_utf8();
        }
        KeyCode::Backspace if *cursor > 0 => {
            let previous = cursor_prev(text, *cursor);
            text.replace_range(previous..*cursor, "");
            *cursor = previous;
        }
        other => {
            *cursor = match other {
                KeyCode::Left => cursor_prev(text, *cursor),
                KeyCode::Right => cursor_next(text, *cursor),
                KeyCode::Home => 0,
                KeyCode::End => text.len(),
                _ => *cursor,
            };
            return false;
        }
    }
    true
}

impl crate::tui::search_state::PickerState {
    pub(crate) fn handle_text_key(&mut self, key: KeyEvent) {
        if (self.typing || matches!(key.code, KeyCode::Char(_)))
            && edit_text(&mut self.query, &mut self.cursor, key.code)
        {
            self.typing = true;
            self.selected = 0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_attributes_preserve_user_keys_and_require_sixel_in_the_feature_list() {
        let key = |ch| KeyEvent::from(KeyCode::Char(ch));
        for (reply, expected, expected_cell) in [
            ("\x1b[6;28;14t\x1b[?61;4;22c", true, Some((14, 28))),
            ("\x1b[?64;14;24c", false, None),
        ] {
            let mut probe = DeviceAttributes::default();
            let mut input = Vec::new();
            let mut result = None;
            for ch in format!("z[x[{reply}").chars() {
                match probe.parse(&AppEvent::Key(key(ch)), |k| input.push(k)) {
                    ProbeEvent::Input => input.push(key(ch)),
                    ProbeEvent::Pending => {}
                    ProbeEvent::Reply { sixel, cell_size } => result = Some((sixel, cell_size)),
                }
            }
            assert_eq!(result, Some((expected, expected_cell)));
            assert_eq!(input, [key('z'), key('['), key('x'), key('[')]);
        }

        // Literal `[6;28;14test` without ESC must never be swallowed as a CSI 16 t reply.
        let mut probe = DeviceAttributes::default();
        let mut input = Vec::new();
        for ch in "[6;28;14test".chars() {
            match probe.parse(&AppEvent::Key(key(ch)), |k| input.push(k)) {
                ProbeEvent::Input => input.push(key(ch)),
                ProbeEvent::Pending => {}
                ProbeEvent::Reply { .. } => panic!("literal search text must not trigger reply"),
            }
        }
        let text: String = input
            .into_iter()
            .filter_map(|k| match k.code {
                KeyCode::Char(c) => Some(c),
                _ => None,
            })
            .collect();
        assert_eq!(text, "[6;28;14test");
    }

    #[test]
    fn text_editing_preserves_utf8_cursor_boundaries() {
        let mut text = "a€🙂".to_string();
        let mut cursor = text.len();
        for (key, expected, position, changed) in [
            (KeyCode::Left, "a€🙂", 4, false),
            (KeyCode::Backspace, "a🙂", 1, true),
            (KeyCode::Char('é'), "aé🙂", 3, true),
            (KeyCode::Right, "aé🙂", 7, false),
            (KeyCode::Home, "aé🙂", 0, false),
            (KeyCode::Backspace, "aé🙂", 0, false),
            (KeyCode::End, "aé🙂", 7, false),
        ] {
            assert_eq!(edit_text(&mut text, &mut cursor, key), changed);
            assert_eq!((&*text, cursor), (expected, position));
        }
    }
}
