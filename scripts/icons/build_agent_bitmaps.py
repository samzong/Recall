#!/usr/bin/env python3
from __future__ import annotations

import argparse
import math
import zlib
from pathlib import Path
from xml.etree import ElementTree

from fontTools.pens.basePen import BasePen
from fontTools.pens.boundsPen import BoundsPen
from fontTools.pens.transformPen import TransformPen
from fontTools.svgLib.path import SVGPath

ROOT = Path(__file__).resolve().parents[2]
MARKS_DIR = ROOT / "assets" / "icons" / "marks"
DEFAULT_OUTPUT = ROOT / "src" / "tui" / "agent_icon_data.rs"

SIZE = 96
SUPERSAMPLE = 4
PAD = SIZE / 16

ICONS: list[tuple[str, int, tuple[int, int, int]] | tuple[str, int, tuple[int, int, int], str]] = [
    ("claude", 1, (217, 119, 87)),
    ("codex", 2, (16, 163, 127)),
    ("opencode", 3, (245, 166, 35)),
    ("omp", 4, (255, 139, 61)),
    ("cline", 5, (238, 105, 80)),
    ("kimi", 6, (105, 102, 255)),
    ("kilo", 7, (0, 188, 212)),
    ("pi", 8, (190, 120, 255)),
    ("cursor", 9, (190, 190, 190)),
    ("copilot", 10, (137, 87, 229)),
    ("deepseek", 11, (77, 107, 254)),
    ("gemini", 12, (66, 133, 244)),
    ("qwen", 13, (99, 102, 241)),
    ("grok", 14, (210, 210, 210)),
    ("agy", 15, (139, 92, 246)),
    ("kiro", 16, (152, 101, 245)),
    ("amp", 17, (180, 130, 240)),
    ("devin", 18, (101, 169, 206)),
    ("qodercli", 19, (34, 197, 94)),
    ("kimchi", 20, (239, 68, 68)),
    ("muse", 21, (136, 178, 229)),
    ("crush", 22, (236, 72, 153)),
    ("droid", 23, (36, 200, 157)),
    ("minimax", 24, (244, 63, 94)),
    ("xiaomimimo", 25, (251, 146, 60)),
    ("goose", 26, (242, 184, 70)),
    ("openhands", 27, (250, 204, 21)),
    ("codebuddy", 28, (56, 189, 248)),
    ("trae", 29, (50, 240, 140)),
    ("junie", 30, (74, 222, 128)),
    ("zedindustries", 31, (59, 130, 246)),
    ("warp", 32, (1, 164, 255)),
    ("cherrystudio", 33, (239, 83, 80)),
    ("codewhale", 34, (56, 189, 248)),
    ("roo", 35, (62, 180, 137)),
    ("mistralvibe", 36, (255, 112, 0)),
    ("zcode", 37, (72, 187, 120)),
    ("primeagent", 38, (168, 85, 247)),
    ("gjc", 39, (96, 165, 250)),
    ("senpi", 40, (244, 114, 182), "pi"),
    ("rxagent", 41, (45, 212, 191)),
    ("openclaude", 42, (234, 179, 8), "claude"),
    ("copilotchat", 43, (94, 129, 172), "copilot"),
    ("agydesktop", 44, (56, 189, 248), "agy"),
    ("stepcode", 45, (104, 192, 255)),
    ("hermes", 46, (201, 148, 62)),
]


class PolygonCollectorPen(BasePen):
    def __init__(self) -> None:
        super().__init__(None)
        self.contours: list[list[tuple[float, float]]] = []
        self._current: list[tuple[float, float]] = []

    def _moveTo(self, p0: tuple[float, float]) -> None:
        if self._current:
            self.contours.append(self._current)
        self._current = [p0]

    def _lineTo(self, p1: tuple[float, float]) -> None:
        self._current.append(p1)

    def _curveToOne(self, p1, p2, p3) -> None:
        if not self._current:
            self._current = [p3]
            return
        x0, y0 = self._current[-1]
        x1, y1 = p1
        x2, y2 = p2
        x3, y3 = p3
        steps = 16
        for i in range(1, steps + 1):
            t = i / steps
            mt = 1.0 - t
            x = mt**3 * x0 + 3 * mt**2 * t * x1 + 3 * mt * t**2 * x2 + t**3 * x3
            y = mt**3 * y0 + 3 * mt**2 * t * y1 + 3 * mt * t**2 * y2 + t**3 * y3
            self._current.append((x, y))

    def _qCurveToOne(self, p1, p2) -> None:
        if not self._current:
            self._current = [p2]
            return
        x0, y0 = self._current[-1]
        x1, y1 = p1
        x2, y2 = p2
        steps = 12
        for i in range(1, steps + 1):
            t = i / steps
            mt = 1.0 - t
            x = mt**2 * x0 + 2 * mt * t * x1 + t**2 * x2
            y = mt**2 * y0 + 2 * mt * t * y1 + t**2 * y2
            self._current.append((x, y))

    def _closePath(self) -> None:
        if self._current:
            self.contours.append(self._current)
            self._current = []

    def _endPath(self) -> None:
        if self._current:
            self.contours.append(self._current)
            self._current = []


def svg_to_polygons(path: Path) -> list[list[tuple[float, float]]]:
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

    x0, y0, x1, y1 = bounds_pen.bounds
    dx = max(x1 - x0, 1e-6)
    dy = max(y1 - y0, 1e-6)
    inner = SIZE - 2.0 * PAD
    scale = min(inner / dx, inner / dy)
    tx = (SIZE - dx * scale) / 2.0 - x0 * scale
    ty = (SIZE - dy * scale) / 2.0 - y0 * scale

    collector = PolygonCollectorPen()
    transform = TransformPen(collector, (scale, 0.0, 0.0, scale, tx, ty))
    svg_path.draw(transform)
    if collector._current:
        collector.contours.append(collector._current)
    return [c for c in collector.contours if len(c) >= 3]


def rasterize(contours: list[list[tuple[float, float]]], rgb: tuple[int, int, int]) -> bytes:
    coverage = bytearray(SIZE * SIZE)
    for sy in range(SIZE * SUPERSAMPLE):
        y = (sy + 0.5) / SUPERSAMPLE
        crossings = []
        for poly in contours:
            x0, y0 = poly[-1]
            for x1, y1 in poly:
                if (y0 > y) != (y1 > y):
                    x = x0 + (y - y0) * (x1 - x0) / (y1 - y0)
                    crossings.append(math.ceil(x * SUPERSAMPLE - 0.5))
                x0, y0 = x1, y1
        crossings.sort()
        row = (sy // SUPERSAMPLE) * SIZE
        for left, right in zip(crossings[::2], crossings[1::2], strict=True):
            for sx in range(left, right):
                coverage[row + sx // SUPERSAMPLE] += 1

    if not any(coverage):
        raise ValueError("empty icon")
    rgba = bytearray(bytes((*rgb, 0)) * (SIZE * SIZE))
    rgba[3::4] = bytes(round(255 * n / SUPERSAMPLE**2) for n in coverage)
    return zlib.compress(rgba, level=9)


def generate(output: Path) -> None:
    entries: list[tuple[str, int, tuple[int, int, int], bytes]] = []
    for spec in ICONS:
        name, icon_id, rgb = spec[0], spec[1], spec[2]
        svg_stem = spec[3] if len(spec) == 4 else name
        svg_path = MARKS_DIR / f"{svg_stem}.svg"
        if not svg_path.is_file():
            raise FileNotFoundError(f"missing SVG mark: {svg_path}")
        contours = svg_to_polygons(svg_path)
        packed = rasterize(contours, rgb)
        if len(packed) > 3072:
            raise ValueError(f"{name}: compressed icon exceeds one Kitty transfer")
        entries.append((name, icon_id, rgb, packed))

    lines: list[str] = [
        "// @generated by scripts/icons/build_agent_bitmaps.py — do not edit by hand.",
        f"pub(crate) const ICON_SIZE: usize = {SIZE};",
        "",
        "#[derive(Debug, Clone, Copy, PartialEq, Eq)]",
        "pub(crate) struct IconBitmap {",
        "    pub(crate) id: u32,",
        "    pub(crate) rgb: (u8, u8, u8),",
        "    pub(crate) zlib_rgba: &'static [u8],",
        "}",
        "",
    ]

    for name, icon_id, (r, g, b), packed in entries:
        const_name = f"ICON_{name.upper()}"
        lines.append(f"pub(crate) const {const_name}: IconBitmap = IconBitmap {{")
        lines.append(f"    id: {icon_id},")
        lines.append(f"    rgb: ({r}, {g}, {b}),")
        lines.append("    zlib_rgba: &[")
        for row in range(0, len(packed), 15):
            chunk = ", ".join(f"0x{byte:02x}" for byte in packed[row : row + 15])
            lines.append(f"        {chunk},")
        lines.append("    ],")
        lines.append("};")
        lines.append("")

    output.parent.mkdir(parents=True, exist_ok=True)
    output.write_text("\n".join(lines), encoding="utf-8", newline="\n")
    compressed_bytes = sum(len(entry[3]) for entry in entries)
    print(f"Generated {output} ({len(entries)} icons, {compressed_bytes} compressed bytes)")


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, default=DEFAULT_OUTPUT)
    args = parser.parse_args()
    generate(args.output)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
