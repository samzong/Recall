use std::io::{self, Write};

use ratatui::buffer::Buffer;
use ratatui::style::Color;

use crate::tui::agent_icon_data::{ICON_SIZE, IconBitmap};
use crate::tui::source_brand::{GraphicsProtocol, IconStyle};

pub(crate) const ICON_CELL_WIDTH: u16 = 2;

const KITTY_PLACEHOLDER_CELL_0: &str = "\u{10EEEE}\u{0305}\u{0305}";
const KITTY_PLACEHOLDER_CELL_1: &str = "\u{10EEEE}\u{0305}\u{030D}";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct IconSlot {
    pub(crate) x: u16,
    pub(crate) y: u16,
    pub(crate) bitmap: &'static IconBitmap,
}

#[derive(Debug, Default)]
pub(crate) struct IconRenderer {
    protocol: Option<GraphicsProtocol>,
    kitty_uploaded_mask: u64,
    previous_sixel_slots: Vec<(u16, u16)>,
}

impl IconRenderer {
    pub(crate) fn new(protocol: GraphicsProtocol) -> Self {
        let protocol = match protocol {
            GraphicsProtocol::None => None,
            proto => Some(proto),
        };
        Self { protocol, kitty_uploaded_mask: 0, previous_sixel_slots: Vec::new() }
    }

    pub(crate) fn stamp_kitty_placeholders(&self, buf: &mut Buffer, slots: &[IconSlot]) {
        if self.protocol != Some(GraphicsProtocol::Kitty) {
            return;
        }
        let area = buf.area;
        for slot in slots {
            if slot.y < area.y
                || slot.y >= area.bottom()
                || slot.x < area.x
                || slot.x.saturating_add(1) >= area.right()
            {
                continue;
            }
            let id = slot.bitmap.id;
            let fg =
                Color::Rgb(((id >> 16) & 0xff) as u8, ((id >> 8) & 0xff) as u8, (id & 0xff) as u8);
            if let Some(cell) = buf.cell_mut((slot.x, slot.y)) {
                cell.set_symbol(KITTY_PLACEHOLDER_CELL_0).set_fg(fg);
            }
            if let Some(cell) = buf.cell_mut((slot.x + 1, slot.y)) {
                cell.set_symbol(KITTY_PLACEHOLDER_CELL_1).set_fg(fg);
            }
        }
    }

    pub(crate) fn upload_kitty_icons<W: Write>(
        &mut self,
        writer: &mut W,
        slots: &[IconSlot],
    ) -> io::Result<()> {
        if self.protocol != Some(GraphicsProtocol::Kitty) {
            return Ok(());
        }
        let mut wrote = false;
        for slot in slots {
            let bit = 1u64.checked_shl(slot.bitmap.id).unwrap_or(0);
            if bit == 0 || (self.kitty_uploaded_mask & bit) != 0 {
                continue;
            }
            write_kitty_upload(writer, slot.bitmap)?;
            self.kitty_uploaded_mask |= bit;
            wrote = true;
        }
        if wrote {
            writer.flush()?;
        }
        Ok(())
    }

    pub(crate) fn flush_sixel_icons<W: Write>(
        &mut self,
        writer: &mut W,
        slots: &[IconSlot],
    ) -> io::Result<()> {
        if self.protocol != Some(GraphicsProtocol::Sixel) {
            return Ok(());
        }
        if slots.is_empty() && self.previous_sixel_slots.is_empty() {
            return Ok(());
        }
        writer.write_all(b"\x1b7")?;
        for &(old_x, old_y) in &self.previous_sixel_slots {
            if !slots.iter().any(|s| s.x == old_x && s.y == old_y) {
                write!(writer, "\x1b[{};{}H  ", old_y + 1, old_x + 1)?;
            }
        }
        for slot in slots {
            write!(writer, "\x1b[{};{}H", slot.y + 1, slot.x + 1)?;
            write_sixel_icon(writer, slot.bitmap)?;
        }
        writer.write_all(b"\x1b8")?;
        writer.flush()?;
        self.previous_sixel_slots.clear();
        self.previous_sixel_slots.extend(slots.iter().map(|s| (s.x, s.y)));
        Ok(())
    }

    pub(crate) fn cleanup<W: Write>(&mut self, writer: &mut W) {
        if self.protocol == Some(GraphicsProtocol::Kitty) && self.kitty_uploaded_mask != 0 {
            let _ = writer.write_all(b"\x1b_Ga=d,d=A,q=2\x1b\\");
            let _ = writer.flush();
            self.kitty_uploaded_mask = 0;
        }
        self.previous_sixel_slots.clear();
    }
}

pub(crate) fn detect_graphics_protocol(style: IconStyle) -> GraphicsProtocol {
    if style == IconStyle::Off {
        return GraphicsProtocol::None;
    }
    if is_multiplexed_or_remote(
        std::env::var_os("TMUX").is_some(),
        std::env::var_os("STY").is_some(),
        std::env::var_os("SSH_CONNECTION").is_some() || std::env::var_os("SSH_TTY").is_some(),
    ) {
        return GraphicsProtocol::None;
    }

    let term = std::env::var("TERM").unwrap_or_default();
    let term_program = std::env::var("TERM_PROGRAM").unwrap_or_default();
    let kitty_window = std::env::var_os("KITTY_WINDOW_ID").is_some();

    #[cfg(unix)]
    {
        if let Some(reply) = probe_unix_terminal() {
            return classify_probe_reply(&reply, &term, &term_program, kitty_window);
        }
        GraphicsProtocol::None
    }

    #[cfg(windows)]
    {
        let wt_session = std::env::var_os("WT_SESSION").is_some();
        classify_windows_env(&term, &term_program, kitty_window, wt_session)
    }

    #[cfg(not(any(unix, windows)))]
    {
        let _ = (term, term_program, kitty_window);
        GraphicsProtocol::None
    }
}

fn is_multiplexed_or_remote(has_tmux: bool, has_screen: bool, has_ssh: bool) -> bool {
    has_tmux || has_screen || has_ssh
}

fn supports_kitty_placeholders(term: &str, term_program: &str, kitty_window: bool) -> bool {
    if kitty_window {
        return true;
    }
    let term_lower = term.to_ascii_lowercase();
    let prog_lower = term_program.to_ascii_lowercase();
    term_lower.contains("kitty")
        || term_lower.contains("ghostty")
        || prog_lower.contains("kitty")
        || prog_lower.contains("ghostty")
}

#[cfg(any(unix, test))]
fn classify_probe_reply(
    reply: &[u8],
    term: &str,
    term_program: &str,
    kitty_window: bool,
) -> GraphicsProtocol {
    let has_kitty_ack = reply.windows(10).any(|w| w == b"_Gi=31;OK\x1b")
        || reply.windows(9).any(|w| w == b"_Gi=31;OK");
    if has_kitty_ack && supports_kitty_placeholders(term, term_program, kitty_window) {
        return GraphicsProtocol::Kitty;
    }
    if da1_supports_sixel(reply) {
        return GraphicsProtocol::Sixel;
    }
    GraphicsProtocol::None
}

#[cfg(any(windows, test))]
fn classify_windows_env(
    term: &str,
    term_program: &str,
    kitty_window: bool,
    wt_session: bool,
) -> GraphicsProtocol {
    if supports_kitty_placeholders(term, term_program, kitty_window) {
        return GraphicsProtocol::Kitty;
    }
    let prog_lower = term_program.to_ascii_lowercase();
    if wt_session || prog_lower.contains("wezterm") || prog_lower.contains("mintty") {
        return GraphicsProtocol::Sixel;
    }
    GraphicsProtocol::None
}

#[cfg(any(unix, test))]
fn da1_supports_sixel(reply: &[u8]) -> bool {
    let text = String::from_utf8_lossy(reply);
    let Some(start) = text.rfind("\x1b[?") else {
        return false;
    };
    let rest = &text[start + 3..];
    let Some(end) = rest.find('c') else {
        return false;
    };
    rest[..end].split(';').any(|param| param == "4")
}

#[cfg(unix)]
fn probe_unix_terminal() -> Option<Vec<u8>> {
    use std::fs::OpenOptions;
    use std::io::Read;
    use std::os::fd::AsRawFd;
    use std::time::{Duration, Instant};

    #[repr(C)]
    struct PollFd {
        fd: i32,
        events: i16,
        revents: i16,
    }

    const POLLIN: i16 = 0x0001;

    unsafe extern "C" {
        fn poll(fds: *mut PollFd, nfds: usize, timeout: i32) -> i32;
    }

    let mut tty = OpenOptions::new().read(true).write(true).open("/dev/tty").ok()?;
    tty.write_all(b"\x1b_Gi=31,s=1,v=1,a=q,t=d,f=24;AAAA\x1b\\\x1b[c").ok()?;
    tty.flush().ok()?;

    let fd = tty.as_raw_fd();
    let deadline = Instant::now() + Duration::from_millis(80);
    let mut reply = Vec::with_capacity(128);
    let mut chunk = [0u8; 64];

    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break;
        }
        let mut pfd = PollFd { fd, events: POLLIN, revents: 0 };
        let rc = unsafe { poll(&mut pfd, 1, remaining.as_millis().min(80) as i32) };
        if rc <= 0 || (pfd.revents & POLLIN) == 0 {
            break;
        }
        match tty.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                reply.extend_from_slice(&chunk[..n]);
                if reply.contains(&b'c') && reply.windows(3).any(|w| w == b"\x1b[?") {
                    break;
                }
                if reply.len() >= 256 {
                    break;
                }
            }
            Err(_) => break,
        }
    }
    Some(reply)
}

fn expand_rgba(bitmap: &IconBitmap) -> [u8; ICON_SIZE * ICON_SIZE * 4] {
    let mut rgba = [0u8; ICON_SIZE * ICON_SIZE * 4];
    let (r, g, b) = bitmap.rgb;
    for (byte_idx, &packed) in bitmap.alpha.iter().enumerate() {
        let a0 = (packed >> 4) * 17;
        let a1 = (packed & 0x0f) * 17;
        let p0 = byte_idx * 8;
        rgba[p0] = r;
        rgba[p0 + 1] = g;
        rgba[p0 + 2] = b;
        rgba[p0 + 3] = a0;
        rgba[p0 + 4] = r;
        rgba[p0 + 5] = g;
        rgba[p0 + 6] = b;
        rgba[p0 + 7] = a1;
    }
    rgba
}

fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = u32::from(*chunk.get(1).unwrap_or(&0));
        let b2 = u32::from(*chunk.get(2).unwrap_or(&0));
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3f) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((triple >> 6) & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(triple & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

fn write_kitty_upload<W: Write>(writer: &mut W, bitmap: &IconBitmap) -> io::Result<()> {
    let rgba = expand_rgba(bitmap);
    let encoded = base64_encode(&rgba);
    write!(
        writer,
        "\x1b_Ga=T,U=1,f=32,s={ICON_SIZE},v={ICON_SIZE},c={ICON_CELL_WIDTH},r=1,i={},q=2;{encoded}\x1b\\",
        bitmap.id
    )
}

fn alpha_at(bitmap: &IconBitmap, x: usize, y: usize) -> u8 {
    let idx = y * ICON_SIZE + x;
    let byte = bitmap.alpha[idx / 2];
    if idx.is_multiple_of(2) { byte >> 4 } else { byte & 0x0f }
}

fn write_sixel_icon<W: Write>(writer: &mut W, bitmap: &IconBitmap) -> io::Result<()> {
    let (r, g, b) = bitmap.rgb;
    let pct = |c: u8| (u16::from(c) * 100 + 127) / 255;
    let dim_pct = |c: u8| (u16::from(c) * 55 + 127) / 255;

    // P2=1 keeps unset pixels transparent so terminal/selection background shows through.
    write!(
        writer,
        "\x1bP0;1q\"1;1;{ICON_SIZE};{ICON_SIZE}#1;2;{};{};{}#2;2;{};{};{}",
        pct(r),
        pct(g),
        pct(b),
        dim_pct(r),
        dim_pct(g),
        dim_pct(b),
    )?;

    let bands = ICON_SIZE.div_ceil(6);
    for band in 0..bands {
        let y0 = band * 6;
        let mut full_row = [0u8; ICON_SIZE];
        let mut mid_row = [0u8; ICON_SIZE];
        let mut any_full = false;
        let mut any_mid = false;

        for x in 0..ICON_SIZE {
            let mut full_bits = 0u8;
            let mut mid_bits = 0u8;
            for bit in 0..6 {
                let y = y0 + bit;
                if y >= ICON_SIZE {
                    break;
                }
                let a = alpha_at(bitmap, x, y);
                if a >= 8 {
                    full_bits |= 1 << bit;
                    any_full = true;
                } else if a >= 4 {
                    mid_bits |= 1 << bit;
                    any_mid = true;
                }
            }
            full_row[x] = b'?' + full_bits;
            mid_row[x] = b'?' + mid_bits;
        }

        if any_full {
            writer.write_all(b"#1")?;
            writer.write_all(&full_row)?;
        }
        if any_mid {
            if any_full {
                writer.write_all(b"$")?;
            }
            writer.write_all(b"#2")?;
            writer.write_all(&mid_row)?;
        }
        if band + 1 < bands {
            writer.write_all(b"-")?;
        }
    }
    writer.write_all(b"\x1b\\")
}

#[cfg(test)]
mod tests {
    use ratatui::layout::Rect;

    use crate::tui::agent_icon_data::ICON_CLAUDE;

    use super::*;

    #[test]
    fn base64_encodes_rfc4648_vectors() {
        assert_eq!(base64_encode(b""), "");
        assert_eq!(base64_encode(b"f"), "Zg==");
        assert_eq!(base64_encode(b"fo"), "Zm8=");
        assert_eq!(base64_encode(b"foo"), "Zm9v");
        assert_eq!(base64_encode(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn probe_reply_selects_kitty_sixel_or_fallback() {
        let kitty_reply = b"\x1b_Gi=31;OK\x1b\\\x1b[?62;22c";
        assert_eq!(
            classify_probe_reply(kitty_reply, "xterm-ghostty", "ghostty", false),
            GraphicsProtocol::Kitty
        );
        assert_eq!(
            classify_probe_reply(kitty_reply, "xterm-256color", "", true),
            GraphicsProtocol::Kitty
        );

        let wt_sixel_reply = b"\x1b[?61;4;6;7;14;21;22c";
        assert_eq!(
            classify_probe_reply(wt_sixel_reply, "xterm-256color", "", false),
            GraphicsProtocol::Sixel
        );

        let plain_reply = b"\x1b[?62;22c";
        assert_eq!(
            classify_probe_reply(plain_reply, "xterm-256color", "Apple_Terminal", false),
            GraphicsProtocol::None
        );
    }

    #[test]
    fn tmux_screen_and_ssh_always_disable_graphics() {
        assert!(is_multiplexed_or_remote(true, false, false));
        assert!(is_multiplexed_or_remote(false, true, false));
        assert!(is_multiplexed_or_remote(false, false, true));
        assert!(!is_multiplexed_or_remote(false, false, false));
    }

    #[test]
    fn windows_env_selects_sixel_for_windows_terminal() {
        assert_eq!(classify_windows_env("", "", false, true), GraphicsProtocol::Sixel);
        assert_eq!(classify_windows_env("", "WezTerm", false, false), GraphicsProtocol::Sixel);
        assert_eq!(
            classify_windows_env("xterm-ghostty", "", false, false),
            GraphicsProtocol::Kitty
        );
        assert_eq!(classify_windows_env("", "", false, false), GraphicsProtocol::None);
    }

    #[test]
    fn kitty_placeholder_stamps_two_cells_with_image_id_color() {
        let renderer = IconRenderer::new(GraphicsProtocol::Kitty);
        let mut buf = Buffer::empty(Rect::new(0, 0, 10, 2));
        renderer
            .stamp_kitty_placeholders(&mut buf, &[IconSlot { x: 2, y: 1, bitmap: &ICON_CLAUDE }]);
        let c0 = buf.cell((2, 1)).unwrap();
        let c1 = buf.cell((3, 1)).unwrap();
        assert_eq!(c0.symbol(), KITTY_PLACEHOLDER_CELL_0);
        assert_eq!(c1.symbol(), KITTY_PLACEHOLDER_CELL_1);
        assert_eq!(c0.fg, Color::Rgb(0, 0, ICON_CLAUDE.id as u8));
        assert_eq!(c1.fg, Color::Rgb(0, 0, ICON_CLAUDE.id as u8));
    }

    #[test]
    fn kitty_upload_and_sixel_encode_produce_valid_sequences() {
        let mut kitty_buf = Vec::new();
        write_kitty_upload(&mut kitty_buf, &ICON_CLAUDE).unwrap();
        let kitty_str = String::from_utf8(kitty_buf).unwrap();
        assert!(kitty_str.starts_with("\x1b_Ga=T,U=1,f=32,s=16,v=16,c=2,r=1,i=1,q=2;"));
        assert!(kitty_str.ends_with("\x1b\\"));

        let mut sixel_buf = Vec::new();
        write_sixel_icon(&mut sixel_buf, &ICON_CLAUDE).unwrap();
        let sixel_str = String::from_utf8(sixel_buf).unwrap();
        assert!(sixel_str.starts_with("\x1bP0;1q\"1;1;16;16#1;2;"));
        assert!(sixel_str.ends_with("\x1b\\"));
    }
}
