#!/usr/bin/env python3
"""Extract the display font and golden frames for kuksa-oled-display.

This script rasterises every printable ASCII glyph of the bundled DejaVu
Sans font (assets/DejaVuSans.ttf at size 9, see assets/NOTICE) and writes

  * ``src/font_data.rs``      — embedded glyph table (bitmaps + advances)
  * ``tests/golden/*.ppm``    — reference frames rendered with Pillow,
                                used by the Rust golden tests

so the Rust renderer can be verified pixel-identical to the Pillow
reference rendering.  Run it after changing the font or layout::

    python3 tools/extract_font.py            # from the crate root

The font is bundled, so extraction is reproducible on any machine.  The
script self-checks its glyph reconstruction against Pillow for a set of
sample strings and picks the pen-advance placement mode (recorded in
``font_data.rs`` as ``PEN_MODE``) that reproduces the reference exactly.
"""

import os
import sys

try:
    from PIL import Image, ImageDraw, ImageFont
except ImportError:  # pragma: no cover
    sys.exit("Pillow is required: pip install pillow")

HERE = os.path.dirname(os.path.abspath(__file__))
CRATE = os.path.dirname(HERE)
FONT_DATA = os.path.join(CRATE, "src", "font_data.rs")
GOLDEN_DIR = os.path.join(CRATE, "tests", "golden")

WIDTH, HEIGHT = 128, 32

# Bundled font + size: DejaVu Sans at 9 px renders 7-px-tall digit ink
# (readable "8"/"9" on 1-bit); the longest status line
# ("273 VSS Signals 6 Actors") is ~122 px wide and thus fits the
# 128-px panel with margin.  Bundling keeps extraction bit-identical on
# every machine.
FONT_PATH = os.path.join(CRATE, "assets", "DejaVuSans.ttf")
FONT_SIZE = 9

# Characters that can appear on the panel: the IP line (incl. the
# "not available" fallback), nvpmodel mode names (e.g. MAXN, 5W, 10W —
# no underscores in practice), the stats headers, the values row and the
# charging asterisk.  Fonts apply ligatures (f+i, f+l, f+f) and show
# position-dependent rasterisation for a few glyphs; those quirks can
# only matter for pairs where *both* characters can be rendered together,
# i.e. pairs drawn from this set.  Everything else is tolerated.
DISPLAY_CHARS = frozenset(
    "ABCDEFGHIJKLMNOPQRSTUVWXYZ" "abcdefghijklmnopqrstuvwxyz" "0123456789 .:%*W/-,"
)

# Layout constants — must mirror src/render.rs exactly.
TEXT_X = 4
ROW_Y = [-2, 6, 14, 22]
RIGHT_X = 126  # right text edge for pairs
TOP_RIGHT_X = 117  # top line: icon owns the corner
PAIR_GAP = 4
ICON_X = 119
ICON_Y = 0

# Status icons (bit i, LSB first = pixel i of the row) — mirrors
# CHECK_ROWS / WARNING_ROWS in src/render.rs.
CHECK_ROWS = [
    0b01000000,
    0b01100000,
    0b00110001,
    0b00011011,
    0b00001110,
]
WARNING_ROWS = [
    0b00001000,
    0b00010100,
    0b00101010,
    0b01001001,
    0b01000001,
    0b01001001,
    0b01111111,
]


def extract_glyphs(font):
    """Rasterise every ASCII 32..126 glyph; return list of dicts.

    The pen advance is *measured*, not taken from ``font.getlength``: the
    Pillow default font's draw-layout advances differ from ``getlength`` for
    several glyphs (e.g. 'P' lays out at 7 px although ``getlength`` reports
    6).  Measuring via a trailing '.' marker reproduces what ``draw.text``
    actually does — which is what the original display server used.
    """
    glyphs = []
    pad = 12
    canvas_size = 48
    for code in range(32, 127):
        ch = chr(code)
        im = Image.new("1", (canvas_size, canvas_size), 0)
        d = ImageDraw.Draw(im)
        d.text((pad, pad), ch, font=font, fill=255)
        bbox = d.textbbox((pad, pad), ch, font=font)  # (x0, y0, x1, y1) ink
        x0 = bbox[0] - pad
        y0 = bbox[1] - pad
        w = max(0, bbox[2] - bbox[0])
        h = max(0, bbox[3] - bbox[1])
        rows = []
        px = im.load()
        for r in range(h):
            bits = 0
            for c in range(w):
                if px[bbox[0] + c, bbox[1] + r]:
                    bits |= 1 << c
            rows.append(bits)
        glyphs.append(
            {
                "ch": code,
                "x0": x0,
                "y0": y0,
                "w": w,
                "h": h,
                "advance": measure_advance(font, ch),
                "rows": rows,
            }
        )
    return glyphs


def measure_advance(font, ch):
    """Layout advance of `ch` as used by ``draw.text``.

    Probe: render ``ch`` followed by the marker '.', whose single ink column
    sits at ``cell + 1``.  The rightmost ink column of the probe is therefore
    ``advance(ch) + 1``.
    """
    if ch == " ":
        probe = " ."
    elif ch == ".":
        probe = ".."
    else:
        probe = ch + "."
    im = Image.new("1", (64, 32), 0)
    ImageDraw.Draw(im).text((0, 0), probe, font=font, fill=255)
    px = im.load()
    rightmost = max(
        (x for x in range(im.width) for y in range(im.height) if px[x, y]),
        default=None,
    )
    if rightmost is None:
        raise SystemExit("cannot measure advance of %r" % ch)
    return float(rightmost - 1)


def reconstruct(text, font_glyphs, kerns, mode):
    """Rebuild a 1-bit image of `text` at (0,0) from the glyph table.

    mode 0: float pen, floor  (gx = floor(pen) + x0)
    mode 1: float pen, round half up
    mode 2: integer pen, rounded advance per glyph

    Kerning adjustments (measured pairs) are applied after each glyph except
    the last, exactly like PIL's layout.
    """
    im = Image.new("1", (512, HEIGHT + 32), 0)
    px = im.load()
    pen_f = 0.0
    pen_i = 0
    chars = list(text)
    for idx, ch in enumerate(chars):
        g = font_glyphs[ord(ch) - 32]
        if mode == 0:
            gx = int(pen_f // 1) + g["x0"]
        elif mode == 1:
            gx = int((pen_f + 0.5) // 1) + g["x0"]
        else:
            gx = pen_i + g["x0"]
        for r in range(g["h"]):
            bits = g["rows"][r]
            for c in range(g["w"]):
                if (
                    bits >> c & 1
                    and 0 <= gx + c < im.width
                    and 0 <= r + g["y0"] < im.height
                ):
                    px[gx + c, g["y0"] + r] = 255
        # advance + kerning against the next character
        step = g["advance"]
        if idx + 1 < len(chars):
            step += kerns.get((ord(ch), ord(chars[idx + 1])), 0.0)
        if mode == 0:
            pen_f += step
        elif mode == 1:
            pen_f += step
        else:
            pen_i += int((step + 0.5) // 1)
    return im


def rust_f64(v):
    """Format a float as a Rust f64 literal (always with a decimal point)."""
    s = "%.17g" % v
    if "e" in s or "E" in s or "." not in s:
        s = repr(v)
    if "." not in s:
        s += ".0"
    return s


def glyph_template(g):
    """Ink pixel offsets of a glyph relative to its pen position."""
    pts = []
    for r in range(g["h"]):
        bits = g["rows"][r]
        for c in range(g["w"]):
            if bits >> c & 1:
                pts.append((g["x0"] + c, g["y0"] + r))
    return pts


def find_pen(rendered, template, nominal):
    """Locate where `template` was inked in `rendered` (1-bit PIL image).

    Returns the pen x-position; among fully-covered candidates prefers the
    one with the fewest foreign ink pixels inside the template box, then the
    one closest to `nominal`.
    """
    px = rendered.load()
    width, height = rendered.size
    xs = [p[0] for p in template]
    ys = [p[1] for p in template]
    x0, x1 = min(xs), max(xs)
    y0, y1 = min(ys), max(ys)
    best = None
    for p in range(max(0, int(nominal) - 3), int(nominal) + 4):
        if any(p + dx < 0 or p + dx >= width or dy >= height for dx, dy in template):
            continue
        covered = all(px[p + dx, dy] for dx, dy in template)
        if not covered:
            continue
        extra = 0
        for y in range(max(0, y0), min(height, y1 + 1)):
            for x in range(max(0, p + x0), min(width, p + x1 + 1)):
                if px[x, y] and (x - p, y) not in template_set(template):
                    extra += 1
        key = (extra, abs(p - nominal))
        if best is None or key < best[0]:
            best = (key, p)
    return best[1] if best else None


_TEMPLATE_CACHE = {}


def template_set(template):
    key = id(template)
    s = _TEMPLATE_CACHE.get(key)
    if s is None:
        s = set(template)
        _TEMPLATE_CACHE[key] = s
    return s


def kern_scan(font, glyphs):
    """Measure every (prev, char) kerning pair.

    Pillow's layout applies pair adjustments that ``font.getlength`` does not
    report (e.g. '()' gains +1 px).  For every pair ``a``+``b`` the true pen
    position of ``b`` is found by template-matching ``b``'s known bitmap in
    the rendering of ``a``+``b``; the adjustment is the difference to the
    plain sum of advances.
    """
    advances = {g["ch"]: g["advance"] for g in glyphs}
    templates = {g["ch"]: glyph_template(g) for g in glyphs}
    kerns = {}
    im = Image.new("1", (96, 20), 0)
    d = ImageDraw.Draw(im)

    def render(s, width=96):
        d.rectangle((0, 0, width, 19), fill=0)
        d.text((0, 0), s, font=font, fill=255)
        return im

    # kerning of a space before the dot marker (needed for the space chain)
    dot_t = templates[ord(".")]
    p = find_pen(render(" ."), dot_t, advances[ord(" ")])
    kern_space_dot = (p - advances[ord(" ")]) if p is not None else 0.0

    for ga in glyphs:
        for gb in glyphs:
            a, b = ga["ch"], gb["ch"]
            if b == ord(" "):
                # no ink to match: chain through the dot marker
                p = find_pen(
                    render(chr(a) + " ."), dot_t, advances[a] + advances[ord(" ")]
                )
                if p is None:
                    continue
                kern = p - advances[a] - advances[ord(" ")] - kern_space_dot
            else:
                # pen of `b` inside "a"+b is adv(a) + kern(a, b)
                p = find_pen(render(chr(a) + chr(b)), templates[b], advances[a])
                if p is None:
                    continue
                kern = p - advances[a]
            if abs(kern) > 1e-9:
                kerns[(a, b)] = kern
    return kerns


def verify_all_pairs(font, glyphs, kerns):
    """Check the kern model reproduces PIL for every 2-char string."""
    bad = []
    big = Image.new("1", (512, HEIGHT + 32), 0)
    d = ImageDraw.Draw(big)
    for ga in glyphs:
        for gb in glyphs:
            s = chr(ga["ch"]) + chr(gb["ch"])
            d.rectangle((0, 0, 511, HEIGHT + 31), fill=0)
            d.text((0, 0), s, font=font, fill=255)
            ref = big.copy()
            rec = reconstruct(s, glyphs, kerns, 0)
            if any((x != 0) != (y != 0) for x, y in zip(ref.getdata(), rec.getdata())):
                bad.append(s)
    return bad


def pick_pen_mode(font, glyphs, kerns, samples):
    """Find the placement mode that reproduces PIL for all sample strings."""
    ref = []
    for s in samples:
        im = Image.new("1", (512, HEIGHT + 32), 0)
        ImageDraw.Draw(im).text((0, 0), s, font=font, fill=255)
        ref.append(im)
    for mode in (0, 1, 2):
        ok = True
        for s, ref_im in zip(samples, ref):
            if any(
                (a != 0) != (b != 0)
                for a, b in zip(
                    ref_im.getdata(), reconstruct(s, glyphs, kerns, mode).getdata()
                )
            ):
                ok = False
                break
        if ok:
            return mode
    raise SystemExit(
        "ERROR: no pen-advance mode reproduces PIL exactly — "
        "check the extraction logic"
    )


def text_width(text, glyphs, kerns):
    """Rightmost ink edge — mirrors font::text_width in Rust."""
    pen = 0.0
    right = 0
    chars = list(text)
    for idx, ch in enumerate(chars):
        g = glyphs[ord(ch) - 32]
        right = max(right, int(pen // 1) + g["x0"] + g["w"])
        step = g["advance"]
        if idx + 1 < len(chars):
            step += kerns.get((ord(ch), ord(chars[idx + 1])), 0.0)
        pen += step
    return right


def truncate(text, max_w, font):
    """Mirror of render.rs::truncate (end-truncate, add '..')."""
    if text_width(text, GLYPHS, GLYPH_KERNS) <= max_w:
        return text
    s = text
    while True:
        cand = (s + "..") if s else ""
        if text_width(cand, GLYPHS, GLYPH_KERNS) <= max_w or not s:
            return cand
        s = s[:-1]


def draw_pair(d, y, label, value, right_x, font):
    """Mirror of render.rs::draw_pair."""
    if not value:
        d.text(
            (TEXT_X, y), truncate(label, right_x - TEXT_X, font), font=font, fill=255
        )
        return
    value_w = text_width(value, GLYPHS, GLYPH_KERNS)
    label_max = right_x - PAIR_GAP - value_w - TEXT_X
    d.text((TEXT_X, y), truncate(label, label_max, font), font=font, fill=255)
    d.text((right_x - value_w, y), value, font=font, fill=255)


def draw_icon(im, rows, x, y):
    px = im.load()
    for r, bits in enumerate(rows):
        for c in range(7):
            if bits >> c & 1 and 0 <= y + r < HEIGHT and 0 <= x + c < WIDTH:
                px[x + c, y + r] = 1


def render_golden(lines, icon, font):
    """Render one full frame with real PIL — mirrors src/render.rs::render.

    `lines` is a list of ("full", text) or ("pair", label, value) tuples;
    `icon` is None, "check" or "warning".
    """
    im = Image.new("1", (WIDTH, HEIGHT), 0)
    d = ImageDraw.Draw(im)
    for i, line in enumerate(lines):
        y = ROW_Y[i]
        if line[0] == "full":
            d.text((TEXT_X, y), line[1], font=font, fill=255)
        elif line[0] == "cells":
            for x, text in line[1]:
                d.text((x, y), text, font=font, fill=255)
        else:
            _, label, value = line
            right_x = TOP_RIGHT_X if i == 0 else RIGHT_X
            draw_pair(d, y, label, value, right_x, font)
    if icon == "check":
        draw_icon(im, CHECK_ROWS, ICON_X, ICON_Y)
    elif icon == "warning":
        draw_icon(im, WARNING_ROWS, ICON_X, ICON_Y)
    return im


def ppm_bytes(im):
    out = b"P5\n%d %d\n255\n" % (im.width, im.height)
    px = im.load()
    for y in range(im.height):
        for x in range(im.width):
            out += b"\xff" if px[x, y] else b"\x00"
    return out


GLYPHS = []  # filled in main()
GLYPH_KERNS = {}  # filled in main()


def pair(label, value):
    return ("pair", label, value)


def full(text):
    return ("full", text)


def cells(pairs):
    return ("cells", pairs)


GOLDEN_CASES = [
    # (name, four lines, icon)
    (
        "static",
        [
            pair("databroker", "0.7.2"),
            pair("signal-provider", "0.1.0"),
            full("273 VSS Signals 6 Actors"),
            pair("VSS Updates", "302/s"),
        ],
        "check",
    ),
    (
        "rate_low",
        [
            pair("databroker", "0.7.2"),
            pair("signal-provider", "0.1.0"),
            full("273 VSS Signals 6 Actors"),
            pair("VSS Updates", "187/s"),
        ],
        "check",
    ),
    (
        "disconnected",
        [
            pair("databroker", ""),
            pair("signal-provider", ""),
            full("Metadata: n/a"),
            pair("VSS Updates", "--/s"),
        ],
        "warning",
    ),
    (
        "system",
        [
            cells([(4, "IP: 192.0.2.15")]),
            pair("MODE: MAXN", "12.9V"),
            cells([(4, "CPU"), (28, "GPU"), (52, "RAM"), (76, "DSK"), (100, "PWR")]),
            cells([(4, "10%"), (28, "0%"), (52, "21%"), (76, "43%"), (100, "1.3W")]),
        ],
        "check",
    ),
]


def main():
    global GLYPHS, GLYPH_KERNS
    if not os.path.exists(FONT_PATH):
        raise SystemExit("bundled font missing: %s" % FONT_PATH)
    # Layout.BASIC disables OpenType ligature shaping (RAQM): "ff"/"fi"/"fl"
    # render as separate glyphs instead of ligatures, so every display
    # character pair is modelled exactly (verified below).
    font = ImageFont.truetype(
        FONT_PATH, FONT_SIZE, layout_engine=ImageFont.Layout.BASIC
    )
    glyphs = extract_glyphs(font)
    GLYPHS = glyphs

    # Sanity: max glyph geometry must fit the Rust table.
    for g in glyphs:
        if g["w"] > 16 or g["h"] > 16:
            raise SystemExit("glyph %r too large for font_data.rs" % g["ch"])

    kerns = kern_scan(font, glyphs)
    GLYPH_KERNS = kerns
    print("kerning pairs: %d" % len(kerns))
    bad_pairs = verify_all_pairs(font, glyphs, kerns)
    print("pair verification: %d/%d mismatches" % (len(bad_pairs), 95 * 95))

    # Only pairs where *both* characters can appear on the panel must be
    # modelled exactly.  Ligature sources (ff/fi/fl) and exotic punctuation
    # can never occur together on the display, so those pairs are tolerated
    # (printed for transparency).  Anything display-relevant that fails is
    # a bug in the extraction.
    def display_relevant(pair):
        return pair[0] in DISPLAY_CHARS and pair[1] in DISPLAY_CHARS

    display_bad = [s for s in bad_pairs if display_relevant(s)]
    tolerated = len(bad_pairs) - len(display_bad)
    print("tolerated non-display pairs: %d" % tolerated)
    if display_bad:
        print("DISPLAY-RELEVANT bad pairs: %r" % display_bad[:20])
        raise SystemExit("kern model incomplete for display characters — fix kern_scan")

    # Samples must consist of modelled (display) characters only — pairs
    # outside DISPLAY_CHARS are tolerated and would not reconstruct.
    display_chars = "".join(sorted(DISPLAY_CHARS))
    samples = [
        "kuksa-databroker 0.7.2",
        "signal-provider",
        "22 VSS Signals 3 Actors",
        "203 VSS Updates/Second",
        "-- VSS Updates/Second",
        "Metadata: n/a",
        "Kuksa: connecting...",
        display_chars,
        "VSS Updates/Second" * 2,
    ]
    pen_mode = pick_pen_mode(font, glyphs, kerns, samples)
    print("pen-advance mode: %d" % pen_mode)

    # ---- write src/font_data.rs ----
    name = " ".join(font.getname())
    lines = [
        "// SPDX-License-Identifier: Apache-2.0",
        "// Generated by tools/extract_font.py — DO NOT EDIT.",
        "// Source font: %s at %d px (bundled assets/DejaVuSans.ttf)"
        % (name, FONT_SIZE),
        "",
        "// NOTE: this file is include!'d into font.rs — `Glyph` is in scope.",
        "",
        "/// Pen placement mode that reproduced PIL exactly:",
        "/// 0 = floor(float pen), 1 = round(float pen), 2 = integer pen.",
        "pub const PEN_MODE: u8 = %d;" % pen_mode,
        "",
        "/// Kerning adjustments PIL's layout applies but getlength does not",
        "/// report, as (first_char, second_char, delta) triples.",
        "pub static KERN_PAIRS: &[(u8, u8, f64)] = &[",
    ]
    for (a, b), k in sorted(kerns.items()):
        lines.append("    (%d, %d, %s)," % (a, b, rust_f64(k)))
    lines.append("];")
    lines.append("")
    lines += [
        "pub static GLYPHS: &[Glyph] = &[",
    ]
    for g in glyphs:
        # pad rows to 16 entries
        row_entries = g["rows"] + [0] * (16 - len(g["rows"]))
        rows_str = ", ".join("0x%04x" % r for r in row_entries)
        lines.append(
            "    Glyph { ch: %d, x0: %d, y0: %d, w: %d, h: %d, advance: %s, rows: [%s] },"
            % (
                g["ch"],
                g["x0"],
                g["y0"],
                g["w"],
                g["h"],
                rust_f64(g["advance"]),
                rows_str,
            )
        )
    lines.append("];")
    with open(FONT_DATA, "w") as f:
        f.write("\n".join(lines) + "\n")
    print("wrote %s (%d glyphs, %d kern pairs)" % (FONT_DATA, len(glyphs), len(kerns)))

    # ---- write golden frames ----
    os.makedirs(GOLDEN_DIR, exist_ok=True)
    for name_, lines, icon in GOLDEN_CASES:
        im = render_golden(lines, icon, font)
        path = os.path.join(GOLDEN_DIR, name_ + ".ppm")
        with open(path, "wb") as f:
            f.write(ppm_bytes(im))
        print("wrote %s" % path)


if __name__ == "__main__":
    main()
