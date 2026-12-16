#!/usr/bin/env python3
"""Build or install the lightweight RecallAgentIcons-Regular.ttf icon font.

Glyph metrics match monospace terminal fonts (UPM 1000, advance 600, ascent
1020, descent -300) and reuse the U+E1A0..U+E1CA Private Use Area codepoint
table shared with herdr-radar and OminiSymbols so installed icon fonts stay
mutually compatible.

Build from SVG marks:
    uv run --with fonttools python scripts/fonts/build_agent_icons.py

Install / uninstall into the current user's font directory (no admin required):
    python3 scripts/fonts/build_agent_icons.py --install
    python3 scripts/fonts/build_agent_icons.py --uninstall
    python3 scripts/fonts/build_agent_icons.py --check
"""
from __future__ import annotations

import argparse
import os
import shutil
import subprocess
import sys
from pathlib import Path
from xml.etree import ElementTree

ROOT = Path(__file__).resolve().parents[2]
MARKS_DIR = ROOT / "assets" / "fonts" / "marks"
DEFAULT_OUTPUT = ROOT / "assets" / "fonts" / "RecallAgentIcons-Regular.ttf"

FONT_FAMILY = "Recall Agent Icons"
FONT_PS_NAME = "RecallAgentIcons-Regular"
FONT_VERSION = "1.0.0"
FONT_FILENAME = "RecallAgentIcons-Regular.ttf"
FONT_TIMESTAMP = 2082844800  # 1970-01-01 in OpenType's 1904 epoch.

UPM = 1000
ADVANCE = 600
ASCENT = 1020
DESCENT = -300
MAX_WIDTH = 560
MAX_HEIGHT = 760
CENTER_Y = 365

# PUA codepoint mapping shared with herdr-radar and OminiSymbols.
GLYPHS: dict[str, int] = {
    "claude": 0xE1A0,
    "codex": 0xE1A1,
    "opencode": 0xE1A2,
    "omp": 0xE1A3,
    "cline": 0xE1A4,
    "kimi": 0xE1A6,
    "kilo": 0xE1A7,
    "pi": 0xE1A9,
    "cursor": 0xE1AB,
    "copilot": 0xE1AC,
    "deepseek": 0xE1AD,
    "gemini": 0xE1AE,
    "qwen": 0xE1B0,
    "grok": 0xE1B1,
    "agy": 0xE1B2,
    "kiro": 0xE1B3,
    "amp": 0xE1B4,
    "devin": 0xE1B5,
    "qodercli": 0xE1B6,
    "kimchi": 0xE1B8,
    "muse": 0xE1B9,
    "crush": 0xE1BA,
    "droid": 0xE1BB,
    "minimax": 0xE1BC,
    "xiaomimimo": 0xE1BD,
    "goose": 0xE1BE,
    "openhands": 0xE1BF,
    "codebuddy": 0xE1C6,
    "trae": 0xE1C7,
    "junie": 0xE1C8,
    "zedindustries": 0xE1C9,
    "warp": 0xE1CA,
}


def svg_glyph(path: Path):
    from fontTools.pens.boundsPen import BoundsPen
    from fontTools.pens.cu2quPen import Cu2QuPen
    from fontTools.pens.transformPen import TransformPen
    from fontTools.pens.ttGlyphPen import TTGlyphPen
    from fontTools.svgLib.path import SVGPath

    root = ElementTree.parse(path).getroot()
    for element in root.iter():
        tag = element.tag.rsplit("}", 1)[-1]
        if tag not in {"svg", "path", "title"}:
            raise ValueError(f"{path}: unexpected element {tag!r}")
    svg_path = SVGPath(str(path))
    bounds_pen = BoundsPen(None)
    svg_path.draw(bounds_pen)
    if bounds_pen.bounds is None:
        raise ValueError(f"{path}: no outlines")
    x_min, y_min, x_max, y_max = bounds_pen.bounds
    dx = x_max - x_min
    dy = y_max - y_min
    scale = min(MAX_WIDTH / dx, MAX_HEIGHT / dy)
    x_offset = (ADVANCE - dx * scale) / 2 - x_min * scale
    y_offset = CENTER_Y + dy * scale / 2 + y_min * scale
    glyph_pen = TTGlyphPen(None)
    quadratic_pen = Cu2QuPen(glyph_pen, max_err=1.0, reverse_direction=True)
    transform_pen = TransformPen(
        quadratic_pen, (scale, 0, 0, -scale, x_offset, y_offset)
    )
    svg_path.draw(transform_pen)
    return glyph_pen.glyph()


def build(output: Path) -> None:
    from fontTools.fontBuilder import FontBuilder
    from fontTools.pens.ttGlyphPen import TTGlyphPen

    names = list(GLYPHS.keys())
    codepoints = {cp: name for name, cp in GLYPHS.items()}
    if len(codepoints) != len(names):
        raise ValueError("duplicate codepoint in GLYPHS")

    empty_pen = TTGlyphPen(None)
    glyphs: dict[str, object] = {".notdef": empty_pen.glyph()}
    for name in names:
        svg_path = MARKS_DIR / f"{name}.svg"
        if not svg_path.is_file():
            raise FileNotFoundError(f"missing SVG mark: {svg_path}")
        glyphs[name] = svg_glyph(svg_path)

    builder = FontBuilder(UPM, isTTF=True)
    builder.setupGlyphOrder([".notdef", *names])
    builder.setupCharacterMap(codepoints)
    builder.setupGlyf(glyphs)
    builder.setupHorizontalMetrics({name: (ADVANCE, 0) for name in glyphs})
    builder.setupHorizontalHeader(ascent=ASCENT, descent=DESCENT, lineGap=0)
    builder.setupNameTable(
        {
            "copyright": "See assets/fonts/THIRD_PARTY_NOTICES.md; marks belong to their respective owners.",
            "familyName": FONT_FAMILY,
            "styleName": "Regular",
            "uniqueFontIdentifier": f"recall-agent-icons:{FONT_VERSION}",
            "fullName": f"{FONT_FAMILY} Regular",
            "version": f"Version {FONT_VERSION}",
            "psName": FONT_PS_NAME,
            "licenseDescription": "MIT License; see assets/fonts/THIRD_PARTY_NOTICES.md.",
        }
    )
    builder.setupOS2(
        sTypoAscender=ASCENT,
        sTypoDescender=DESCENT,
        sTypoLineGap=0,
        usWinAscent=ASCENT,
        usWinDescent=-DESCENT,
        sxHeight=500,
        sCapHeight=700,
        xAvgCharWidth=ADVANCE,
        achVendID="RCLL",
        fsType=0,
    )
    builder.setupPost(isFixedPitch=1)
    builder.setupMaxp()
    builder.font["head"].created = FONT_TIMESTAMP
    builder.font["head"].modified = FONT_TIMESTAMP
    output.parent.mkdir(parents=True, exist_ok=True)
    builder.save(output)
    print(f"Built {output} ({output.stat().st_size} bytes, {len(names)} glyphs)")


def selfcheck(path: Path) -> None:
    from fontTools.pens.boundsPen import BoundsPen
    from fontTools.svgLib.path import SVGPath
    from fontTools.ttLib import TTFont

    font = TTFont(path)
    glyf = font["glyf"]
    cmap = font.getBestCmap()
    for name, cp in GLYPHS.items():
        assert cmap.get(cp) == name, f"missing cmap entry U+{cp:04X} -> {name}"
        glyph_pen = BoundsPen(None)
        glyf[name].draw(glyph_pen, glyf)
        width = glyph_pen.bounds[2] - glyph_pen.bounds[0]
        height = glyph_pen.bounds[3] - glyph_pen.bounds[1]
        svg_pen = BoundsPen(None)
        SVGPath(str(MARKS_DIR / f"{name}.svg")).draw(svg_pen)
        sx0, sy0, sx1, sy1 = svg_pen.bounds
        expected = (sx1 - sx0) / (sy1 - sy0)
        assert abs(width / height - expected) < 0.03, (
            f"{name}: aspect {width / height:.3f} != svg {expected:.3f}"
        )
        assert width <= MAX_WIDTH + 8 and height <= MAX_HEIGHT + 8, (
            f"{name}: {width:.1f}x{height:.1f} overflows {MAX_WIDTH}x{MAX_HEIGHT}"
        )
    print(f"selfcheck OK ({len(GLYPHS)} glyphs)")


def user_font_dir() -> Path:
    if sys.platform == "darwin":
        return Path.home() / "Library" / "Fonts"
    if sys.platform == "win32":
        local_app_data = Path(os.environ.get("LOCALAPPDATA", str(Path.home() / "AppData" / "Local")))
        return local_app_data / "Microsoft" / "Windows" / "Fonts"
    xdg_data = Path(os.environ.get("XDG_DATA_HOME", str(Path.home() / ".local" / "share")))
    return xdg_data / "fonts"


def install_font(source: Path) -> None:
    if not source.is_file():
        raise FileNotFoundError(f"font file not found: {source}")
    dest_dir = user_font_dir()
    dest_dir.mkdir(parents=True, exist_ok=True)
    dest = dest_dir / FONT_FILENAME
    shutil.copy2(source, dest)
    if sys.platform == "win32":
        subprocess.run(
            [
                "reg",
                "add",
                r"HKCU\Software\Microsoft\Windows NT\CurrentVersion\Fonts",
                "/v",
                f"{FONT_FAMILY} (TrueType)",
                "/t",
                "REG_SZ",
                "/d",
                str(dest),
                "/f",
            ],
            check=False,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )
    elif sys.platform != "darwin":
        subprocess.run(
            ["fc-cache", "-f"],
            check=False,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )
    print(f"Installed {dest}")
    print("Restart your terminal (or add 'Recall Agent Icons' as a fallback font) to pick up the glyphs.")


def uninstall_font() -> None:
    dest = user_font_dir() / FONT_FILENAME
    if dest.exists():
        dest.unlink()
        print(f"Removed {dest}")
    else:
        print(f"Not installed at {dest}")
    if sys.platform == "win32":
        subprocess.run(
            [
                "reg",
                "delete",
                r"HKCU\Software\Microsoft\Windows NT\CurrentVersion\Fonts",
                "/v",
                f"{FONT_FAMILY} (TrueType)",
                "/f",
            ],
            check=False,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )
    elif sys.platform != "darwin":
        subprocess.run(
            ["fc-cache", "-f"],
            check=False,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, default=DEFAULT_OUTPUT)
    parser.add_argument("--install", action="store_true", help="Install the font for the current user")
    parser.add_argument("--uninstall", action="store_true", help="Remove the installed user font")
    parser.add_argument("--check", action="store_true", help="Check whether the user font is installed")
    args = parser.parse_args()

    if args.check:
        dest = user_font_dir() / FONT_FILENAME
        status = "installed" if dest.is_file() else "absent"
        print(f"RecallAgentIcons: {status} ({dest})")
        return 0
    if args.uninstall:
        uninstall_font()
        return 0
    if args.install:
        install_font(args.output)
        return 0

    build(args.output)
    selfcheck(args.output)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
