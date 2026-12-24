#!/usr/bin/env python3
"""Generate the COLRv1 fixture fonts for the FreeType COLR rasterizer tests.

The paint fixture is `crates/sonicterm-font/test-fonts/colr-paint-fixture.ttf`. Each
colour glyph isolates one conversion of the FreeType COLRv1 walker, so a pixel
test can tell a correct mapping from a mistaken one:

- `lin` (U+E000): a 1600-unit square filled with a vertical red-to-blue linear
  gradient, red at the bottom; gradient anchors in font units.
- `rad` (U+E001): the square filled with a radial gradient, centre (800, 800),
  radii 200 and 800, red to blue.
- `sweep` (U+E002): the square filled with a full-turn sweep gradient in four
  hard bands (red, green, blue, yellow) around its centre.
- `scaled` (U+E003): an origin marker and the square scaled by 0.5 around
  (400, 1200), a pivot whose x and y differ.
- `rotated` (U+E004): an origin marker and the square rotated 180 degrees
  around (400, 1200).
- `skewed` (U+E005): an origin marker and the square skewed 30 degrees in x
  around (0, 800).
- `moved` (U+E006): an origin marker and a 400-unit square under an affine
  transform translating it by (800, 200).
- `clipped` (U+E007): the red square under a ClipBox of (0, 0, 800, 1600).
- `composed` (U+E008): the blue square under a SRC_IN composite of the green
  square with a 400-unit red backdrop square, so only that corner turns green.
- `nested` (U+E009): the blue square under a SRC_OVER composite whose backdrop is
  a SRC_IN composite (yellow in the 400-unit corner) and whose source is a green
  400-unit square moved to (800, 800).
- `shared` (U+E00A): `lin` painted twice, the second time moved by (1600, 0), so
  two branches of the graph reuse one child.

The graph fixture is `colr-graph-fixture.ttf` beside it. Its graphs are ones a
walker must bound. HarfBuzz refuses such a font's whole COLR table, so they stay
out of the paint fixture, whose glyphs it draws as a reference:

- `cyclic` (U+E000): a glyph whose paint refers to itself.
- `deep` (U+E001): the red square under more nested transforms than the walker
  follows.
- `fan0`..`fan6` (U+E002..U+E008): each glyph paints the previous one eight
  times, so `fan6` reaches over 200,000 paints with a depth well inside the limit.

Every glyph has a ClipBox. The units per em are 2048, so no test size maps the
font onto a whole number of pixels. Run it with fontTools installed:

    python3 scripts/generate-colr-fixture.py

The output is deterministic: the head table's timestamps are fixed.
"""

from __future__ import annotations

from pathlib import Path

from fontTools.fontBuilder import FontBuilder
from fontTools.pens.ttGlyphPen import TTGlyphPen

FIXTURE_DIRECTORY = Path(__file__).resolve().parent.parent / "crates/sonicterm-font/test-fonts"
PAINT_OUTPUT = FIXTURE_DIRECTORY / "colr-paint-fixture.ttf"
GRAPH_OUTPUT = FIXTURE_DIRECTORY / "colr-graph-fixture.ttf"
UNITS_PER_EM = 2048
# 2024-01-01T00:00:00Z in seconds since 1904-01-01, the head table's epoch.
FIXED_TIMESTAMP = 3786825600
RED, BLUE, GREEN, YELLOW = 0, 1, 2, 3
PALETTE = [(1.0, 0.0, 0.0, 1.0), (0.0, 0.0, 1.0, 1.0), (0.0, 1.0, 0.0, 1.0), (1.0, 1.0, 0.0, 1.0)]
OUTLINE_GLYPHS = {"square": 1600, "marker": 100, "small": 400}
FAN_LEVELS = 6
FAN_WIDTH = 8
DEEP_TRANSFORMS = 80
COLOR_GLYPHS = [
    "lin",
    "rad",
    "sweep",
    "scaled",
    "rotated",
    "skewed",
    "moved",
    "clipped",
    "composed",
    "nested",
    "shared",
]
GRAPH_GLYPHS = ["cyclic", "deep", *(f"fan{level}" for level in range(FAN_LEVELS + 1))]
FIRST_CODEPOINT = 0xE000


def square_outline(side_units: int):
    """A closed square contour from the origin to (`side_units`, `side_units`)."""
    pen = TTGlyphPen(None)
    pen.moveTo((0, 0))
    pen.lineTo((0, side_units))
    pen.lineTo((side_units, side_units))
    pen.lineTo((side_units, 0))
    pen.closePath()
    return pen.glyph()


def empty_outline():
    """A glyph with no contours, used for .notdef and every colour base glyph."""
    return TTGlyphPen(None).glyph()


def color_line(stops):
    """A pad-extended colour line from `(offset, palette_index)` pairs."""
    return {
        "Extend": "pad",
        "ColorStop": [
            {"StopOffset": offset, "PaletteIndex": index, "Alpha": 1.0} for offset, index in stops
        ],
    }


def solid_glyph(glyph_name: str, palette_index: int):
    """PaintGlyph of `glyph_name` filled with one palette colour."""
    return {
        "Format": 10,
        "Glyph": glyph_name,
        "Paint": {"Format": 2, "PaletteIndex": palette_index, "Alpha": 1.0},
    }


def with_marker(paint):
    """Layers: a green origin marker under `paint`, so the ink always starts at x = 0."""
    return {"Format": 1, "Layers": [solid_glyph("marker", GREEN), paint]}


def translated(paint, shift_x: int, shift_y: int):
    """`paint` moved by (`shift_x`, `shift_y`) font units."""
    return {"Format": 14, "Paint": paint, "dx": shift_x, "dy": shift_y}


def composite(mode: str, source, backdrop):
    """PaintComposite of `source` with `backdrop` under the COLR composite `mode`."""
    return {"Format": 32, "SourcePaint": source, "CompositeMode": mode, "BackdropPaint": backdrop}


def base_glyph(glyph_name: str):
    """PaintColrGlyph: the whole paint graph of another colour glyph."""
    return {"Format": 11, "Glyph": glyph_name}


def nested_transforms(paint, count: int):
    """`paint` under `count` nested one-unit translations."""
    for _ in range(count):
        paint = translated(paint, 1, 0)
    return paint


def graph_paints():
    """The graphs a walker must bound: a cycle, a deep chain, and glyphs whose graph grows
    eightfold per level while its depth grows by two."""
    paints = {
        "cyclic": base_glyph("cyclic"),
        "deep": nested_transforms(solid_glyph("square", RED), DEEP_TRANSFORMS),
        "fan0": solid_glyph("small", RED),
    }
    for level in range(1, FAN_LEVELS + 1):
        paints[f"fan{level}"] = {
            "Format": 1,
            "Layers": [base_glyph(f"fan{level - 1}") for _ in range(FAN_WIDTH)],
        }
    return paints


def color_paints():
    """The paint graph of each colour glyph, keyed by glyph name."""
    red_square = solid_glyph("square", RED)
    return {
        "lin": {
            "Format": 10,
            "Glyph": "square",
            "Paint": {
                "Format": 4,
                "ColorLine": color_line([(0.0, RED), (1.0, BLUE)]),
                "x0": 0,
                "y0": 0,
                "x1": 0,
                "y1": 1600,
                "x2": 1600,
                "y2": 0,
            },
        },
        "rad": {
            "Format": 10,
            "Glyph": "square",
            "Paint": {
                "Format": 6,
                "ColorLine": color_line([(0.0, RED), (1.0, BLUE)]),
                "x0": 800,
                "y0": 800,
                "r0": 200,
                "x1": 800,
                "y1": 800,
                "r1": 800,
            },
        },
        "sweep": {
            "Format": 10,
            "Glyph": "square",
            "Paint": {
                "Format": 8,
                "ColorLine": color_line(
                    [
                        (0.0, RED),
                        (0.25, RED),
                        (0.25, GREEN),
                        (0.5, GREEN),
                        (0.5, BLUE),
                        (0.75, BLUE),
                        (0.75, YELLOW),
                        (1.0, YELLOW),
                    ]
                ),
                "centerX": 800,
                "centerY": 800,
                "startAngle": 0.0,
                "endAngle": 360.0,
            },
        },
        "scaled": with_marker(
            {
                "Format": 18,
                "Paint": red_square,
                "scaleX": 0.5,
                "scaleY": 0.5,
                "centerX": 400,
                "centerY": 1200,
            }
        ),
        "rotated": with_marker(
            {"Format": 26, "Paint": red_square, "angle": 180.0, "centerX": 400, "centerY": 1200}
        ),
        "skewed": with_marker(
            {
                "Format": 30,
                "Paint": red_square,
                "xSkewAngle": 30.0,
                "ySkewAngle": 0.0,
                "centerX": 0,
                "centerY": 800,
            }
        ),
        "moved": with_marker(
            {
                "Format": 12,
                "Paint": solid_glyph("small", RED),
                "Transform": {"xx": 1.0, "yx": 0.0, "xy": 0.0, "yy": 1.0, "dx": 800, "dy": 200},
            }
        ),
        "clipped": red_square,
        "composed": {
            "Format": 1,
            "Layers": [
                solid_glyph("square", BLUE),
                composite("src_in", solid_glyph("square", GREEN), solid_glyph("small", RED)),
            ],
        },
        "nested": {
            "Format": 1,
            "Layers": [
                solid_glyph("square", BLUE),
                composite(
                    "src_over",
                    translated(solid_glyph("small", GREEN), 800, 800),
                    composite("src_in", solid_glyph("square", YELLOW), solid_glyph("small", RED)),
                ),
            ],
        },
        "shared": {
            "Format": 1,
            "Layers": [base_glyph("lin"), translated(base_glyph("lin"), 1600, 0)],
        },
    }


CLIP_BOXES = {
    "lin": (0, 0, 1600, 1600),
    "rad": (0, 0, 1600, 1600),
    "sweep": (0, 0, 1600, 1600),
    "scaled": (0, 0, 1700, 1700),
    "rotated": (-1000, 0, 1700, 2500),
    "skewed": (-1200, 0, 2800, 1700),
    "moved": (0, 0, 1700, 1700),
    "clipped": (0, 0, 800, 1600),
    "composed": (0, 0, 1600, 1600),
    "nested": (0, 0, 1600, 1600),
    "shared": (0, 0, 3200, 1600),
}
GRAPH_CLIP_BOXES = {glyph_name: (0, 0, 1700, 1600) for glyph_name in GRAPH_GLYPHS}


def build(output: Path, color_glyphs: list[str], paints, clip_boxes) -> None:
    """Build one fixture font holding `color_glyphs` and write it to `output`."""
    glyph_order = [".notdef", *OUTLINE_GLYPHS, *color_glyphs]
    builder = FontBuilder(UNITS_PER_EM, isTTF=True)
    builder.setupGlyphOrder(glyph_order)
    builder.setupCharacterMap(
        {FIRST_CODEPOINT + offset: name for offset, name in enumerate(color_glyphs)}
    )
    outlines = {".notdef": empty_outline()}
    outlines.update({name: square_outline(side) for name, side in OUTLINE_GLYPHS.items()})
    outlines.update({name: empty_outline() for name in color_glyphs})
    builder.setupGlyf(outlines)
    builder.setupHorizontalMetrics({name: (UNITS_PER_EM, 0) for name in glyph_order})
    builder.setupHorizontalHeader(ascent=1800, descent=-400)
    builder.setupNameTable({"familyName": "SonicTerm COLR Fixture", "styleName": "Regular"})
    builder.setupOS2(sTypoAscender=1800, sTypoDescender=-400, usWinAscent=1800, usWinDescent=400)
    builder.setupPost()
    builder.setupCPAL([PALETTE])
    builder.setupCOLR(paints, version=1, clipBoxes=clip_boxes)
    builder.font["head"].created = FIXED_TIMESTAMP
    builder.font["head"].modified = FIXED_TIMESTAMP
    # fontTools would stamp `modified` with the current time on save; turning that off keeps it fixed.
    builder.font.recalcTimestamp = False
    output.parent.mkdir(parents=True, exist_ok=True)
    builder.font.save(str(output))
    print(f"wrote {output}")


if __name__ == "__main__":
    build(PAINT_OUTPUT, COLOR_GLYPHS, color_paints(), CLIP_BOXES)
    build(GRAPH_OUTPUT, GRAPH_GLYPHS, graph_paints(), GRAPH_CLIP_BOXES)
