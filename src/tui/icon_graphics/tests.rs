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
fn kitty_placeholder_stamps_two_cells_with_image_id_color() {
    let renderer = IconRenderer::new(GraphicsProtocol::Kitty);
    let mut buf = Buffer::empty(Rect::new(0, 0, 10, 2));
    renderer.stamp_kitty_placeholders(&mut buf, &[IconSlot::new(2, 1, &ICON_CLAUDE)]);
    let c0 = buf.cell((2, 1)).unwrap();
    let c1 = buf.cell((3, 1)).unwrap();
    assert_eq!(c0.symbol(), KITTY_PLACEHOLDER_CELL_0);
    assert_eq!(c1.symbol(), KITTY_PLACEHOLDER_CELL_1);
    assert_eq!(c0.fg, Color::Rgb(0, 0, u8::try_from(ICON_CLAUDE.id).unwrap()));
    assert_eq!(c1.fg, Color::Rgb(0, 0, u8::try_from(ICON_CLAUDE.id).unwrap()));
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

    let mut out2 = Vec::new();
    renderer.prepare_buffer(&mut buf, &mut slots);
    renderer.flush_sixel_icons(&mut out2, &slots).unwrap();
    assert!(out2.is_empty());

    let mut slots3 = vec![IconSlot::new(1, 1, &ICON_CODEX)];
    renderer.prepare_buffer(&mut buf, &mut slots3);
    let mut out3 = Vec::new();
    renderer.flush_sixel_icons(&mut out3, &slots3).unwrap();
    let s3 = String::from_utf8(out3).unwrap();
    assert!(s3.contains("  \x1b[0m\x1b[2;2H\x1bP0;1q"));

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
    assert!(kitty_str.starts_with("\x1b_Ga=T,U=1,f=32,o=z,s=96,v=96,c=2,r=1,i=1,q=2;"));
    assert!(kitty_str.ends_with("\x1b\\"));

    let mut sixel_buf = Vec::new();
    write_sixel_icon(&mut sixel_buf, &ICON_CLAUDE, DEFAULT_SIXEL_SIZE, DEFAULT_SIXEL_SIZE).unwrap();
    let sixel_str = String::from_utf8(sixel_buf).unwrap();
    assert!(sixel_str.starts_with("\x1bP0;1q\"1;1;16;16#1;2;"));
    assert!(sixel_str.ends_with("\x1b\\"));
}
