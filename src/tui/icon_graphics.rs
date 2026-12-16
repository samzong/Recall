use std::io::{self, Write};

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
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
    pub(crate) bg: Color,
}

impl IconSlot {
    pub(crate) fn new(x: u16, y: u16, bitmap: &'static IconBitmap) -> Self {
        Self { x, y, bitmap, bg: Color::Reset }
    }
}

pub(crate) fn clip_icon_slots(slots: &mut Vec<IconSlot>, rect: Rect) {
    slots.retain(|slot| {
        let overlaps_x = slot.x < rect.right() && slot.x.saturating_add(ICON_CELL_WIDTH) > rect.x;
        let overlaps_y = slot.y >= rect.y && slot.y < rect.bottom();
        !(overlaps_x && overlaps_y)
    });
}

#[derive(Debug, Default)]
pub(crate) struct IconRenderer {
    protocol: Option<GraphicsProtocol>,
    kitty_uploaded_mask: u64,
    last_area: Rect,
    previous_sixel_slots: Vec<(u16, u16, u32, Color)>,
    pending_sixel_clears: Vec<(u16, u16, Color)>,
}

impl IconRenderer {
    pub(crate) fn new(protocol: GraphicsProtocol) -> Self {
        let protocol = match protocol {
            GraphicsProtocol::None => None,
            proto => Some(proto),
        };
        Self {
            protocol,
            kitty_uploaded_mask: 0,
            last_area: Rect::default(),
            previous_sixel_slots: Vec::new(),
            pending_sixel_clears: Vec::new(),
        }
    }

    pub(crate) fn prepare_buffer(&mut self, buf: &mut Buffer, slots: &mut [IconSlot]) {
        let area = buf.area;
        if area != self.last_area {
            self.last_area = area;
            self.previous_sixel_slots.clear();
            self.pending_sixel_clears.clear();
        }
        for slot in slots.iter_mut() {
            if slot.y >= area.y
                && slot.y < area.bottom()
                && slot.x >= area.x
                && slot.x < area.right()
                && let Some(cell) = buf.cell((slot.x, slot.y))
            {
                slot.bg = cell.bg;
            }
        }

        if self.protocol == Some(GraphicsProtocol::Kitty) {
            self.stamp_kitty_placeholders(buf, slots);
        } else if self.protocol == Some(GraphicsProtocol::Sixel) {
            self.pending_sixel_clears.clear();
            for &(old_x, old_y, _, _) in &self.previous_sixel_slots {
                for cx in [old_x, old_x.saturating_add(1)] {
                    let covered_by_new = slots
                        .iter()
                        .any(|s| s.y == old_y && (cx == s.x || cx == s.x.saturating_add(1)));
                    if covered_by_new {
                        continue;
                    }
                    if old_y >= area.y
                        && old_y < area.bottom()
                        && cx >= area.x
                        && cx < area.right()
                        && let Some(cell) = buf.cell((cx, old_y))
                        && cell.symbol() == " "
                        && !self
                            .pending_sixel_clears
                            .iter()
                            .any(|&(px, py, _)| px == cx && py == old_y)
                    {
                        self.pending_sixel_clears.push((cx, old_y, cell.bg));
                    }
                }
            }
        }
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
        let unchanged = self.pending_sixel_clears.is_empty()
            && slots.len() == self.previous_sixel_slots.len()
            && slots.iter().zip(&self.previous_sixel_slots).all(|(s, &(ox, oy, oid, obg))| {
                s.x == ox && s.y == oy && s.bitmap.id == oid && s.bg == obg
            });
        if unchanged {
            return Ok(());
        }

        writer.write_all(b"\x1b7")?;
        for &(cx, cy, cbg) in &self.pending_sixel_clears {
            write!(writer, "\x1b[{};{}H", cy + 1, cx + 1)?;
            write_sgr_bg(writer, cbg)?;
            writer.write_all(b" \x1b[0m")?;
        }
        for slot in slots {
            let same_as_prev = self.previous_sixel_slots.iter().any(|&(ox, oy, oid, obg)| {
                ox == slot.x && oy == slot.y && oid == slot.bitmap.id && obg == slot.bg
            });
            if same_as_prev {
                continue;
            }
            // Erase any previous Sixel pixels at this cell before drawing the new icon
            // so transparent P2=1 pixels never composite over a scrolled-away icon.
            write!(writer, "\x1b[{};{}H", slot.y + 1, slot.x + 1)?;
            write_sgr_bg(writer, slot.bg)?;
            writer.write_all(b"  \x1b[0m")?;
            write!(writer, "\x1b[{};{}H", slot.y + 1, slot.x + 1)?;
            write_sixel_icon(writer, slot.bitmap)?;
        }
        writer.write_all(b"\x1b8")?;
        writer.flush()?;
        self.pending_sixel_clears.clear();
        self.previous_sixel_slots.clear();
        self.previous_sixel_slots.extend(slots.iter().map(|s| (s.x, s.y, s.bitmap.id, s.bg)));
        Ok(())
    }

    pub(crate) fn cleanup<W: Write>(&mut self, writer: &mut W) {
        if self.protocol == Some(GraphicsProtocol::Kitty) && self.kitty_uploaded_mask != 0 {
            let _ = writer.write_all(b"\x1b_Ga=d,d=A,q=2\x1b\\");
            let _ = writer.flush();
            self.kitty_uploaded_mask = 0;
        }
        self.previous_sixel_slots.clear();
        self.pending_sixel_clears.clear();
    }
}

fn write_sgr_bg<W: Write>(writer: &mut W, color: Color) -> io::Result<()> {
    match color {
        Color::Reset => writer.write_all(b"\x1b[49m"),
        Color::Black => writer.write_all(b"\x1b[40m"),
        Color::Red => writer.write_all(b"\x1b[41m"),
        Color::Green => writer.write_all(b"\x1b[42m"),
        Color::Yellow => writer.write_all(b"\x1b[43m"),
        Color::Blue => writer.write_all(b"\x1b[44m"),
        Color::Magenta => writer.write_all(b"\x1b[45m"),
        Color::Cyan => writer.write_all(b"\x1b[46m"),
        Color::Gray => writer.write_all(b"\x1b[47m"),
        Color::DarkGray => writer.write_all(b"\x1b[100m"),
        Color::LightRed => writer.write_all(b"\x1b[101m"),
        Color::LightGreen => writer.write_all(b"\x1b[102m"),
        Color::LightYellow => writer.write_all(b"\x1b[103m"),
        Color::LightBlue => writer.write_all(b"\x1b[104m"),
        Color::LightMagenta => writer.write_all(b"\x1b[105m"),
        Color::LightCyan => writer.write_all(b"\x1b[106m"),
        Color::White => writer.write_all(b"\x1b[107m"),
        Color::Indexed(n) => write!(writer, "\x1b[48;5;{n}m"),
        Color::Rgb(r, g, b) => write!(writer, "\x1b[48;2;{r};{g};{b}m"),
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
    use crate::tui::agent_icon_data::{ICON_CLAUDE, ICON_CODEX};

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
        renderer.stamp_kitty_placeholders(&mut buf, &[IconSlot::new(2, 1, &ICON_CLAUDE)]);
        let c0 = buf.cell((2, 1)).unwrap();
        let c1 = buf.cell((3, 1)).unwrap();
        assert_eq!(c0.symbol(), KITTY_PLACEHOLDER_CELL_0);
        assert_eq!(c1.symbol(), KITTY_PLACEHOLDER_CELL_1);
        assert_eq!(c0.fg, Color::Rgb(0, 0, ICON_CLAUDE.id as u8));
        assert_eq!(c1.fg, Color::Rgb(0, 0, ICON_CLAUDE.id as u8));
    }

    #[test]
    fn sixel_flush_erases_before_redrawing_changed_icon_and_skips_unchanged() {
        let mut renderer = IconRenderer::new(GraphicsProtocol::Sixel);
        let mut buf = Buffer::empty(Rect::new(0, 0, 10, 3));
        let mut slots = vec![IconSlot::new(1, 1, &ICON_CLAUDE)];
        renderer.prepare_buffer(&mut buf, &mut slots);

        let mut out1 = Vec::new();
        renderer.flush_sixel_icons(&mut out1, &slots).unwrap();
        assert!(!out1.is_empty());

        // Identical frame produces zero redundant output.
        let mut out2 = Vec::new();
        renderer.prepare_buffer(&mut buf, &mut slots);
        renderer.flush_sixel_icons(&mut out2, &slots).unwrap();
        assert!(out2.is_empty());

        // Scrolled icon at same (x, y) erases old cell with spaces before writing new Sixel.
        let mut slots3 = vec![IconSlot::new(1, 1, &ICON_CODEX)];
        renderer.prepare_buffer(&mut buf, &mut slots3);
        let mut out3 = Vec::new();
        renderer.flush_sixel_icons(&mut out3, &slots3).unwrap();
        let s3 = String::from_utf8(out3).unwrap();
        assert!(s3.contains("  \x1b[0m\x1b[2;2H\x1bP0;1q"));

        // Closing a popup where cell x gets text ('d') and cell x+1 stays space (' ')
        // still clears cell x+1 individually so no half-cell Sixel sliver remains.
        buf.cell_mut((1, 1)).unwrap().set_symbol("d");
        buf.cell_mut((2, 1)).unwrap().set_symbol(" ");
        let mut empty_slots = Vec::new();
        renderer.prepare_buffer(&mut buf, &mut empty_slots);
        let mut out4 = Vec::new();
        renderer.flush_sixel_icons(&mut out4, &empty_slots).unwrap();
        let s4 = String::from_utf8(out4).unwrap();
        assert!(s4.contains("\x1b[2;3H\x1b[49m \x1b[0m"));
        assert!(!s4.contains("\x1b[2;2H"));
    }

    #[test]
    fn clip_icon_slots_keeps_uncovered_slots_and_drops_overlapping_ones() {
        let mut slots = vec![IconSlot::new(1, 5, &ICON_CLAUDE), IconSlot::new(20, 5, &ICON_CODEX)];
        clip_icon_slots(&mut slots, Rect::new(15, 2, 40, 10));
        assert_eq!(slots.len(), 1);
        assert_eq!(slots[0].x, 1);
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
