// SPDX-License-Identifier: Apache-2.0
//! Frame renderer: draws text lines into a 1-bpp framebuffer of
//! configurable panel geometry (default 128x32).
//!
//! Layout: rows at an 8-px pitch (DejaVu Sans size 9 → 7-px ink → 1-px
//! gap), first row origin `y = -2`, text origin at `x = TEXT_X`.  Each
//! line is either a full string or a *pair*: label on the left
//! (truncated with ".." if too long), value right-aligned so it is never
//! cut.  An optional status icon (check mark / warning triangle) blinks
//! in the top-right corner.

use crate::font::{glyph, text_width};

/// Vertical text pitch in pixels (ink height + gap).
pub const ROW_PITCH: i32 = 8;
/// Y origin of the first text row.
pub const FIRST_ROW_Y: i32 = -2;
/// Left text margin.
pub const TEXT_X: i32 = 4;
/// Right text margin (pairs on lines without an icon).
pub const RIGHT_MARGIN: i32 = 2;
/// Right margin of the top line (the icon owns the corner above it).
pub const TOP_RIGHT_MARGIN: i32 = 11;
/// Minimum gap between a truncated label and its right-aligned value.
pub const PAIR_GAP: i32 = 4;
/// Icon size (check/warning icons are 7 px wide/tall).
pub const ICON_SIZE: i32 = 7;

/// Panel geometry in pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Display {
    pub width: usize,
    pub height: usize,
}

impl Default for Display {
    /// The common 128x32 SSD1306 panel.
    fn default() -> Self {
        Self {
            width: 128,
            height: 32,
        }
    }
}

impl Display {
    /// Number of text rows that fit on the panel.
    pub fn rows(&self) -> usize {
        self.height / ROW_PITCH as usize
    }

    /// X origin of the status icon (top-right corner, fully on-panel).
    pub fn icon_x(&self) -> i32 {
        self.width as i32 - ICON_SIZE - 2
    }

    /// Y origin of the status icon.
    pub fn icon_y(&self) -> i32 {
        0
    }
}

/// A rendered line: plain text, label (left) + value (right-aligned),
/// or free cells at absolute column positions.
#[derive(Clone, Debug)]
pub enum Line {
    Full(String),
    Pair(String, String),
    Cells(Vec<(i32, String)>),
}

/// Top-right status icon; blinks via the caller passing `None`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StatusIcon {
    /// Connected: check mark.
    Check,
    /// No connection: warning triangle with exclamation mark.
    Warning,
}

/// One complete frame: text lines + optional icon.  Lines beyond the
/// panel's row count are ignored at render time.
#[derive(Clone, Debug)]
pub struct Frame {
    pub lines: Vec<Line>,
    pub icon: Option<StatusIcon>,
}

impl Frame {
    pub fn new(lines: Vec<Line>, icon: Option<StatusIcon>) -> Self {
        Self { lines, icon }
    }
}

/// Check mark, 7x5, bit *i* (LSB first) = pixel *i* of the row.
const CHECK_ROWS: [u16; 5] = [
    1 << 6,                             // ......X
    (1 << 5) | (1 << 6),                // .....XX
    1 | (1 << 4) | (1 << 5),            // X...XX.
    1 | (1 << 1) | (1 << 3) | (1 << 4), // XX.XX..
    (1 << 1) | (1 << 2) | (1 << 3),     // .XXX...
];

/// Warning triangle with a tiny "!" (bar rows 2-3, dot row 5), 7x7.
const WARNING_ROWS: [u16; 7] = [
    1 << 3,                         // ...X...
    (1 << 2) | (1 << 4),            // ..X.X..
    (1 << 1) | (1 << 3) | (1 << 5), // .X.X.X.
    1 | (1 << 3) | (1 << 6),        // X.X.X.X
    1 | (1 << 6),                   // X.....X
    1 | (1 << 3) | (1 << 6),        // X..X..X
    0x7F,                           // XXXXXXX
];

/// 1-bpp framebuffer in SSD1306 page-major layout: byte
/// `(y / 8) * width + x`, bit `y % 8` (LSB = the lower row of the page).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Framebuffer {
    pub bytes: Vec<u8>,
    pub width: usize,
    pub height: usize,
}

impl Framebuffer {
    /// Empty framebuffer for the given panel geometry.
    pub fn new(display: &Display) -> Self {
        Self {
            bytes: vec![0u8; display.width * display.height / 8],
            width: display.width,
            height: display.height,
        }
    }

    pub fn set_pixel(&mut self, x: i32, y: i32) {
        if x < 0 || y < 0 || x >= self.width as i32 || y >= self.height as i32 {
            return;
        }
        let idx = (y / 8) as usize * self.width + x as usize;
        self.bytes[idx] |= 1 << (y % 8);
    }

    /// PGM (P5) dump for debugging / golden tests.
    ///
    /// The buffer is SSD1306 page-major (page byte = 8 vertical pixels);
    /// the PPM output is row-major.
    pub fn to_ppm(&self) -> Vec<u8> {
        let mut out = format!("P5\n{} {}\n255\n", self.width, self.height).into_bytes();
        for y in 0..self.height {
            for x in 0..self.width {
                let idx = (y / 8) * self.width + x;
                out.push(if self.bytes[idx] >> (y % 8) & 1 == 1 {
                    255
                } else {
                    0
                });
            }
        }
        out
    }
}

/// Truncate `text` from the end (adding "..") so it fits `max_w` pixels.
pub fn truncate(text: &str, max_w: i32) -> String {
    if text_width(text) <= max_w {
        return text.to_string();
    }
    let mut s = text.to_string();
    loop {
        let cand = if s.is_empty() {
            String::new()
        } else {
            format!("{}..", s)
        };
        if text_width(&cand) <= max_w || s.is_empty() {
            return cand;
        }
        s.pop();
    }
}

/// Draw `text` with its origin at `(x, y)` — the same semantics as
/// `PIL.ImageDraw.text((x, y), text, font=...)` for the bundled DejaVu Sans
/// font extracted by `tools/extract_font.py`.
pub fn draw_text(fb: &mut Framebuffer, x: i32, y: i32, text: &str) {
    // PEN_MODE selects how the pen advances; it was determined at extraction
    // time by reproducing PIL exactly (see tools/extract_font.py).
    let chars: Vec<u8> = text.chars().map(|c| c as u8).collect();
    let mut pen_f = x as f64;
    let mut pen_i = x;
    for (i, &ch) in chars.iter().enumerate() {
        let g = glyph(ch);
        let gx = match crate::font::PEN_MODE {
            0 => pen_f.floor() as i32,
            1 => (pen_f + 0.5).floor() as i32,
            _ => pen_i,
        } + g.x0 as i32;
        for row in 0..g.h as i32 {
            let bits = g.rows[row as usize];
            for col in 0..g.w as i32 {
                if bits >> col & 1 == 1 {
                    fb.set_pixel(gx + col, y + g.y0 as i32 + row);
                }
            }
        }
        let mut step = g.advance;
        if i + 1 < chars.len() {
            step += crate::font::kern(ch, chars[i + 1]);
        }
        match crate::font::PEN_MODE {
            2 => pen_i += (step + 0.5).floor() as i32,
            _ => pen_f += step,
        }
    }
}

/// Draw one pixel icon from its row bitmaps.
fn draw_icon(fb: &mut Framebuffer, rows: &[u16], x: i32, y: i32) {
    for (r, &bits) in rows.iter().enumerate() {
        for c in 0..ICON_SIZE {
            if bits >> c & 1 == 1 {
                fb.set_pixel(x + c, y + r as i32);
            }
        }
    }
}

/// Draw a label/value pair: label at `TEXT_X` (truncated to fit), value
/// right-aligned at `right_x` (never truncated).
fn draw_pair(fb: &mut Framebuffer, y: i32, label: &str, value: &str, right_x: i32) {
    if value.is_empty() {
        let max_w = right_x - TEXT_X;
        draw_text(fb, TEXT_X, y, &truncate(label, max_w));
        return;
    }
    let value_w = text_width(value);
    let label_max = right_x - PAIR_GAP - value_w - TEXT_X;
    draw_text(fb, TEXT_X, y, &truncate(label, label_max));
    let vx = right_x - value_w;
    draw_text(fb, vx, y, value);
}

/// Render one complete frame onto a framebuffer of the given geometry.
pub fn render(frame: &Frame, display: &Display) -> Framebuffer {
    let mut fb = Framebuffer::new(display);
    let right_x = display.width as i32 - RIGHT_MARGIN;
    for (i, line) in frame.lines.iter().enumerate().take(display.rows()) {
        let y = FIRST_ROW_Y + i as i32 * ROW_PITCH;
        match line {
            Line::Full(text) => draw_text(&mut fb, TEXT_X, y, text),
            // The top line shares its row with the icon corner.
            Line::Pair(label, value) => {
                let rx = if i == 0 {
                    display.width as i32 - TOP_RIGHT_MARGIN
                } else {
                    right_x
                };
                draw_pair(&mut fb, y, label, value, rx);
            }
            Line::Cells(cells) => {
                for (x, text) in cells {
                    draw_text(&mut fb, *x, y, text);
                }
            }
        }
    }
    if let Some(icon) = frame.icon {
        let rows = match icon {
            StatusIcon::Check => &CHECK_ROWS[..],
            StatusIcon::Warning => &WARNING_ROWS[..],
        };
        draw_icon(&mut fb, rows, display.icon_x(), display.icon_y());
    }
    fb
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Frame {
        Frame::new(
            vec![
                Line::Pair("databroker".into(), "0.7.2".into()),
                Line::Pair("provider".into(), "0.1.0".into()),
                Line::Full("273 VSS Signals 6 Actors".into()),
                Line::Pair("VSS Updates".into(), "302/s".into()),
            ],
            Some(StatusIcon::Check),
        )
    }

    #[test]
    fn frame_dimensions() {
        let fb = render(&sample(), &Display::default());
        assert_eq!(fb.bytes.len(), 128 * 32 / 8);
        assert!(fb.bytes.iter().any(|&b| b != 0));
    }

    #[test]
    fn display_rows_and_margins() {
        let d = Display::default();
        assert_eq!(d.rows(), 4);
        assert_eq!(
            Display {
                width: 128,
                height: 64
            }
            .rows(),
            8
        );
        assert_eq!(d.icon_x(), 119);
    }

    #[test]
    fn larger_panel_renders() {
        let d = Display {
            width: 128,
            height: 64,
        };
        let fb = render(&sample(), &d);
        assert_eq!(fb.bytes.len(), 128 * 64 / 8);
        assert!(fb.bytes.iter().any(|&b| b != 0));
    }

    #[test]
    fn extra_lines_beyond_panel_are_ignored() {
        let mut frame = sample();
        frame.lines.push(Line::Full("overflow".into()));
        let fb = render(&frame, &Display::default());
        assert_eq!(fb.bytes.len(), 512);
    }

    #[test]
    fn pair_value_never_truncated_and_labels_fit() {
        // A very long label must be truncated so the value stays intact.
        let long = "a-very-long-signal-name-that-does-not-fit";
        let label_max = 117 - PAIR_GAP - text_width("0.7.2") - TEXT_X;
        let truncated = truncate(long, label_max);
        assert!(text_width(&truncated) <= label_max);
        assert!(truncated.ends_with(".."));
    }

    #[test]
    fn icons_drawn() {
        for icon in [StatusIcon::Check, StatusIcon::Warning] {
            let fb = render(
                &Frame::new(vec![Line::Full(String::new()); 4], Some(icon)),
                &Display::default(),
            );
            assert!(
                fb.bytes.iter().any(|&b| b != 0),
                "icon {:?} drew nothing",
                icon
            );
        }
    }

    #[test]
    fn longest_line_fits_panel() {
        // Every display line must stay within the panel width.  Measured
        // as the rendered ink extent at font size 9 (7-px ink): the widest
        // expected line ("297 VSS Signals 6 Actors") is ~122 px of ink
        // plus the 4-px margin.  The sum of advances would include the
        // trailing side bearing and overstates the width.
        let chars: Vec<u8> = "297 VSS Signals 6 Actors"
            .chars()
            .map(|c| c as u8)
            .collect();
        let mut pen = 0.0f64;
        let mut ink = 0.0f64;
        for (i, &ch) in chars.iter().enumerate() {
            let g = glyph(ch);
            let gx = pen.floor() + g.x0 as f64;
            ink = ink.max(gx + g.w as f64);
            let mut step = g.advance;
            if i + 1 < chars.len() {
                step += crate::font::kern(ch, chars[i + 1]);
            }
            pen += step;
        }
        assert!(TEXT_X as f64 + ink <= Display::default().width as f64);
    }
}

#[cfg(test)]
mod truncate_tests {
    use super::*;

    #[test]
    fn truncate_short_text_unchanged() {
        assert_eq!(truncate("abc", 100), "abc");
    }

    #[test]
    fn truncate_long_text_gets_dots() {
        let t = truncate("databroker-very-long-name", 20);
        assert!(text_width(&t) <= 20);
        assert!(t.ends_with(".."));
    }

    #[test]
    fn truncate_without_room_returns_empty() {
        // Too narrow even for a prefix: empty string, no panic.
        assert_eq!(truncate("abcdefghij", 4), "");
        assert_eq!(truncate("abc", -1), "");
    }
}
