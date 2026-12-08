#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""Convert an X11 BDF bitmap font to TrueType (for fontdue/OLED use).

Spleen ships BDF only; this builds a 1-unit-per-pixel-outline TTF with
fontTools (pixel rectangles as glyf contours), so rasterization at the
matching pixel size is exact.
"""
import re
import sys

from fontTools.fontBuilder import FontBuilder
from fontTools.pens.ttGlyphPen import TTGlyphPen

UNITS_PER_PX = 128  # unitsPerEm = 8 * 128 = 1024


def parse_bdf(path):
    glyphs = []  # (encoding, name, advance, bbx(w,h,x,y), rows[list[int]])
    cur = None
    in_bitmap = False
    with open(path, encoding="utf-8") as f:
        for line in f:
            line = line.strip()
            if line.startswith("STARTCHAR"):
                cur = {"name": line.split(None, 1)[1], "rows": []}
                in_bitmap = False
            elif line.startswith("ENDCHAR"):
                if cur and cur["rows"]:
                    glyphs.append(cur)
                cur = None
            elif line.startswith("ENCODING") and cur is not None:
                cur["enc"] = int(line.split()[1])
            elif line.startswith("DWIDTH") and cur is not None:
                cur["advance"] = int(line.split()[1])
            elif line.startswith("BBX") and cur is not None:
                w, h, x, y = (int(v) for v in line.split()[1:5])
                cur["bbx"] = (w, h, x, y)
            elif line == "BITMAP" and cur is not None:
                in_bitmap = True
            elif in_bitmap and cur is not None and cur["rows"] is not None:
                cur["rows"].append(int(line, 16))
            elif line.startswith("ENDFONT"):
                break
    out = []
    for g in glyphs:
        if "enc" not in g or "bbx" not in g:
            continue
        if not (0 <= g["enc"] <= 0x10FFFF and not (0xD800 <= g["enc"] <= 0xDFFF)):
            continue
        out.append(g)
    return out


def build_ttf(bdf_path, out_path, family):
    glyphs = parse_bdf(bdf_path)
    assert glyphs, "no glyphs parsed"

    # 1 unit = 1 pixel, scaled by UNITS_PER_PX.
    upem = 8 * UNITS_PER_PX

    used = set()
    order = [".notdef"]
    names = {}  # encoding -> glyph name
    glyf_glyphs = {}
    metrics = {}
    cmap = {}

    # .notdef: empty glyph with the unit advance.
    pen = TTGlyphPen(None)
    glyf_glyphs[".notdef"] = pen.glyph()
    adv = glyphs[0].get("advance", 5) * UNITS_PER_PX
    metrics[".notdef"] = (adv, 0)

    for g in glyphs:
        w, h, xoff, yoff = g["bbx"]
        enc = g["enc"]
        # PostScript names may not contain spaces.
        base = re.sub(r"[^A-Za-z0-9_]", "_", g["name"])
        name = base
        n = 1
        while name in used:
            n += 1
            name = f"{base}_{n}"
        used.add(name)

        pen = TTGlyphPen(None)
        for r, row in enumerate(g["rows"]):
            # Leftmost pixel = most significant bit of the (padded) row.
            padded = ((w + 3) // 4) * 4
            top_y = yoff + h - 1 - r
            for c in range(w):
                if (row >> (padded - 1 - c)) & 1:
                    px = (xoff + c) * UNITS_PER_PX
                    py = top_y * UNITS_PER_PX
                    s = UNITS_PER_PX
                    # TrueType outer contour: clockwise (y-up).
                    pen.moveTo((px, py + s))
                    pen.lineTo((px + s, py + s))
                    pen.lineTo((px + s, py))
                    pen.lineTo((px, py))
                    pen.closePath()
        glyf_glyphs[name] = pen.glyph()
        metrics[name] = (g.get("advance", 5) * UNITS_PER_PX, xoff * UNITS_PER_PX)
        if enc not in cmap:
            cmap[enc] = name

    fb = FontBuilder(unitsPerEm=upem, isTTF=True)
    fb.setupGlyphOrder(order + list(glyf_glyphs.keys())[1:])
    fb.setupGlyf(glyf_glyphs)
    fb.setupCharacterMap(cmap)
    fb.setupHorizontalMetrics(metrics)
    # Glyph ink spans y=-1..7 px (BBX 5 8 0 -1); keep the font header
    # generous but inside the em square.
    fb.setupHorizontalHeader(ascent=7 * UNITS_PER_PX, descent=-1 * UNITS_PER_PX)
    fb.setupNameTable(
        {
            "familyName": family,
            "styleName": "Regular",
            "uniqueFontIdentifier": f"{family} Regular; 1.000",
            "fullName": family,
            "version": "1.000",
            "psName": family.replace(" ", ""),
            "description": "Converted from BDF (X11 bitmap font) with bdf2ttf.",
        }
    )
    fb.setupOS2()
    fb.setupPost()
    fb.save(out_path)
    print(f"wrote {out_path}: {len(glyf_glyphs)} glyphs, upem={upem}")


if __name__ == "__main__":
    build_ttf(sys.argv[1], sys.argv[2], sys.argv[3] if len(sys.argv) > 3 else "Converted")