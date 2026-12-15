// SPDX-License-Identifier: Apache-2.0
//! Frame renderer: draws text lines into a 1-bpp framebuffer of
//! configurable panel geometry (default 128x32).
//!
//! Layout: the line pitch follows the font — the ASCII ink height plus
//! the configured line spacing — and the first ink row starts at pixel
//! row 0 with no left margin.  Glyphs are rasterized at runtime from
//! the configured TTF font (see `fonts/`).  Each
//! line is either a full string or a *pair*: label on the left
//! (truncated with ".." if too long), value right-aligned so it is never
//! cut.  An optional status icon (check mark / warning triangle) blinks
//! in the top-right corner.

use gif::{Encoder as GifEncoder, Frame as GifFrame, Repeat as GifRepeat};
use png::{ColorType, Encoder};

use crate::fonts::{self, Font};
use crate::log_warn;

/// Left text margin — zero, so text starts at the first pixel.
pub const TEXT_X: i32 = 0;
/// Right text margin (pairs on lines without an icon).
pub const RIGHT_MARGIN: i32 = 2;
/// Right margin of the top line (the icon owns the corner above it).
pub const TOP_RIGHT_MARGIN: i32 = 11;
/// Minimum gap between a truncated label and its right-aligned value.
pub const PAIR_GAP: i32 = 4;
/// Icon size (check/warning icons are 7 px wide/tall).
pub const ICON_SIZE: i32 = 7;

/// Panel geometry in pixels plus the text layout spacing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Display {
    pub width: usize,
    pub height: usize,
    /// Blank lines between two text lines (0 disables the gap).
    pub line_spacing: usize,
    /// Blank pixel rows above the first text line (default 0).
    pub margin_top: usize,
    /// Blank pixel columns left of the text (default 0).
    pub margin_left: usize,
}

impl Default for Display {
    /// The common 128x32 SSD1306 panel with a one-line gap.
    fn default() -> Self {
        Self {
            width: 128,
            height: 32,
            line_spacing: 1,
            margin_top: 0,
            margin_left: 0,
        }
    }
}

impl Display {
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

impl Line {
    /// Plain-text view of the line (debugging and scripting, e.g. the
    /// console renderer prints it next to the ASCII art).
    pub fn text(&self) -> String {
        match self {
            Line::Full(s) => s.clone(),
            Line::Pair(label, value) => format!("{label} {value}"),
            Line::Cells(cells) => cells
                .iter()
                .map(|(_, s)| s.as_str())
                .collect::<Vec<_>>()
                .join(" "),
        }
    }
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
            // Partial pages included: panels whose height is not a
            // multiple of eight still address their last (short) page.
            bytes: vec![0u8; display.width * display.height.div_ceil(8)],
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

    /// ASCII art rendering, one character per pixel — for console
    /// debugging on machines without I2C/OLED hardware.  Lit pixels
    /// render as `#`, unlit ones as spaces (like a dark display), so
    /// the text stays readable.
    pub fn to_ascii(&self) -> String {
        let mut out = String::with_capacity((self.width * self.height + self.height) * 2);
        for y in 0..self.height {
            for x in 0..self.width {
                let idx = (y / 8) * self.width + x;
                out.push(if self.bytes[idx] >> (y % 8) & 1 == 1 {
                    '#'
                } else {
                    ' '
                });
            }
            out.push('\n');
        }
        out
    }

    /// 8-bit grayscale PNG encoding — for viewers and editors that do
    /// not understand the raw PPM format.
    /// Per-pixel ink values (0 = off, 1 = on) in row-major order.
    fn ink_values(&self) -> Vec<u8> {
        let mut pixels = vec![0u8; self.width * self.height];
        for y in 0..self.height {
            for x in 0..self.width {
                let idx = (y / 8) * self.width + x;
                pixels[y * self.width + x] = if self.bytes[idx] >> (y % 8) & 1 == 1 {
                    1
                } else {
                    0
                };
            }
        }
        pixels
    }

    /// GIF palette indices: lit pixels become 1 (white), unlit ones 0
    /// (black) — the OLED's white-on-black look.
    pub fn to_gif_indices(&self) -> Vec<u8> {
        self.ink_values()
    }

    pub fn to_png(&self) -> Vec<u8> {
        let pixels: Vec<u8> = self.ink_values().into_iter().map(|v| v * 255).collect();
        let mut out = Vec::new();
        {
            let mut encoder = Encoder::new(&mut out, self.width as u32, self.height as u32);
            encoder.set_color(ColorType::Grayscale);
            let mut writer = encoder.write_header().expect("PNG header");
            writer.write_image_data(&pixels).expect("PNG data");
        }
        out
    }

    /// PGM (P5) dump for debugging / golden tests.
    ///
    /// The buffer is SSD1306 page-major (page byte = 8 vertical pixels);
    /// the PPM output is row-major.
    pub fn to_ppm(&self) -> Vec<u8> {
        let mut out = format!("P5\n{} {}\n255\n", self.width, self.height).into_bytes();
        out.extend(self.ink_values().into_iter().map(|v| v * 255));
        out
    }
}

/// Encode frames as an animated GIF: a two-colour global palette
/// (index 0 black, index 1 white, matching the OLED look),
/// `delay_cs` tenths of a second per frame, looping forever.
pub fn to_gif(frames: &[Framebuffer], delay_cs: u16) -> Result<Vec<u8>, String> {
    let first = frames.first().ok_or("no frames to encode")?;
    let (w, h) = (first.width as u16, first.height as u16);
    let palette = [0u8, 0, 0, 255, 255, 255];
    let mut out = Vec::new();
    {
        let mut enc = GifEncoder::new(&mut out, w, h, &palette).map_err(|e| e.to_string())?;
        enc.set_repeat(GifRepeat::Infinite)
            .map_err(|e| e.to_string())?;
        for fb in frames {
            let frame = GifFrame {
                delay: delay_cs,
                width: w,
                height: h,
                buffer: fb.to_gif_indices().into(),
                ..Default::default()
            };
            enc.write_frame(&frame).map_err(|e| e.to_string())?;
        }
    }
    Ok(out)
}

/// Number of text rows that fit on the panel: the line pitch follows
/// the font (ASCII ink height + line spacing), the first ink row starts
/// at pixel row `margin_top`.
pub fn text_rows(display: &Display, font: &Font) -> usize {
    let pitch = font.text_height() as i32 + display.line_spacing as i32;
    let top = display.margin_top as i32;
    ((display.height as i32 - top + display.line_spacing as i32) / pitch).max(1) as usize
}

/// Truncate `text` from the end (adding "..") so it fits `max_w` pixels.
pub fn truncate(text: &str, max_w: i32, font: &Font) -> String {
    if fonts::text_width(text, font) <= max_w {
        return text.to_string();
    }
    let mut s = text.to_string();
    loop {
        let cand = if s.is_empty() {
            String::new()
        } else {
            format!("{}..", s)
        };
        if fonts::text_width(&cand, font) <= max_w || s.is_empty() {
            return cand;
        }
        s.pop();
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
fn draw_pair(
    fb: &mut Framebuffer,
    baseline: i32,
    label: &str,
    value: &str,
    right_x: i32,
    left: i32,
    font: &Font,
) {
    if value.is_empty() {
        let max_w = right_x - left;
        fonts::draw(fb, left, baseline, &truncate(label, max_w, font), font);
        return;
    }
    let value_w = fonts::text_width(value, font);
    let label_max = right_x - PAIR_GAP - value_w - left;
    fonts::draw(fb, left, baseline, &truncate(label, label_max, font), font);
    let vx = right_x - value_w;
    fonts::draw(fb, vx, baseline, value, font);
}

/// Render one complete frame onto a framebuffer of the given geometry.
/// The line pitch is the font's ASCII ink height plus the configured
/// line spacing; the first ink row starts at pixel row 0.
pub fn render(frame: &Frame, display: &Display, font: &Font) -> Framebuffer {
    let mut fb = Framebuffer::new(display);
    let right_x = display.width as i32 - RIGHT_MARGIN;
    let pitch = font.text_height() as i32 + display.line_spacing as i32;
    let top = display.margin_top as i32;
    let left = TEXT_X + display.margin_left as i32;
    let rows = text_rows(display, font) as i32;
    // Warn about content the panel cannot show: lines beyond the panel
    // height are skipped and wider lines are clipped at the edge, so
    // say so instead of failing silently.
    if frame.lines.len() > rows as usize {
        log_warn!(
            "{} lines do not fit on {} rows of {}x{}",
            frame.lines.len(),
            rows,
            display.width,
            display.height
        );
    }
    for (i, line) in frame.lines.iter().enumerate() {
        let right = match line {
            Line::Full(text) => fonts::text_width(text, font),
            Line::Pair(label, value) => {
                fonts::text_width(label, font) + PAIR_GAP + fonts::text_width(value, font)
            }
            Line::Cells(cells) => cells
                .iter()
                .map(|(x, text)| *x + fonts::text_width(text, font))
                .max()
                .unwrap_or(0),
        };
        if right > display.width as i32 {
            // Include the offending line's text so the log shows which
            // message is being clipped (the text is cut at the edge).
            log_warn!(
                "line {} reaches {} px, the panel is {} px wide: clipping '{}'",
                i + 1,
                right,
                display.width,
                line.text()
            );
        }
    }
    for (i, line) in frame.lines.iter().enumerate().take(rows as usize) {
        let baseline = font.baseline0() + top + i as i32 * pitch;
        match line {
            Line::Full(text) => fonts::draw(&mut fb, left, baseline, text, font),
            // The top line shares its row with the icon corner.
            Line::Pair(label, value) => {
                let rx = if i == 0 {
                    display.width as i32 - TOP_RIGHT_MARGIN
                } else {
                    right_x
                };
                draw_pair(&mut fb, baseline, label, value, rx, left, font);
            }
            Line::Cells(cells) => {
                for (x, text) in cells {
                    fonts::draw(&mut fb, *x + left, baseline, text, font);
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

    fn test_font() -> Font {
        Font::default_font().unwrap()
    }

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
        let fb = render(&sample(), &Display::default(), &test_font());
        assert_eq!(fb.bytes.len(), 128 * 32 / 8);
        assert!(fb.bytes.iter().any(|&b| b != 0));
    }

    #[test]
    fn line_pitch_follows_the_font() {
        // The default font (spleen-5x8) has 8 px of ASCII ink; with the
        // default 1 px spacing the pitch is 9 px, so a 32 px panel fits
        // three text rows starting at pixel row 0.
        let font = test_font();
        assert_eq!(font.text_height(), 8);
        let frame = Frame::new(vec![Line::Full("AAAAAAAA".into()); 5], None);
        let fb = render(&frame, &Display::default(), &font);
        let ink_row = |y: usize| (0..128).any(|x| fb.bytes[(y / 8) * 128 + x] >> (y % 8) & 1 == 1);
        assert!(ink_row(0), "first ink row sits at pixel row 0");
        assert!(!ink_row(6), "row 6 is already past the letter ink");
        assert!(!ink_row(8), "rows 6..=8 are the spacing gap");
        assert!(ink_row(9), "line 2 starts at row 9");
        assert!(!ink_row(27), "no fourth row: 4 x 9 > 32 + 1");
    }

    #[test]
    fn text_starts_at_the_first_pixel() {
        // No left or top margin: the first ink pixel is (0, 0).
        let frame = Frame::new(vec![Line::Full("X".into())], None);
        let fb = render(&frame, &Display::default(), &test_font());
        assert_eq!(fb.bytes[0] & 1, 1, "pixel (0,0) must be lit");
    }

    #[test]
    fn display_defaults_and_margins() {
        let d = Display::default();
        assert_eq!(d.line_spacing, 1);
        assert_eq!(d.icon_x(), 119);
    }

    #[test]
    fn larger_panel_renders() {
        let d = Display {
            width: 128,
            height: 64,
            line_spacing: 1,
            margin_top: 0,
            margin_left: 0,
        };
        let fb = render(&sample(), &d, &test_font());
        assert_eq!(fb.bytes.len(), 128 * 64 / 8);
        assert!(fb.bytes.iter().any(|&b| b != 0));
    }

    #[test]
    fn extra_lines_beyond_panel_are_ignored() {
        let mut frame = sample();
        frame.lines.push(Line::Full("overflow".into()));
        let fb = render(&frame, &Display::default(), &test_font());
        assert_eq!(fb.bytes.len(), 512);
    }

    #[test]
    fn pair_value_never_truncated_and_labels_fit() {
        // A very long label must be truncated so the value stays intact.
        let font = test_font();
        let long = "a-very-long-signal-name-that-does-not-fit";
        let label_max = 117 - PAIR_GAP - fonts::text_width("0.7.2", &font) - TEXT_X;
        let truncated = truncate(long, label_max, &font);
        assert!(fonts::text_width(&truncated, &font) <= label_max);
        assert!(truncated.ends_with(".."));
    }

    #[test]
    fn png_roundtrip() {
        let fb = render(&sample(), &Display::default(), &test_font());
        let png = fb.to_png();
        assert!(png.starts_with(&[0x89, b'P', b'N', b'G']));
        let decoder = png::Decoder::new(std::io::Cursor::new(png));
        let mut reader = decoder.read_info().expect("PNG info");
        let info = reader.info().clone();
        assert_eq!(info.width, 128);
        assert_eq!(info.height, 32);
        let mut buf = vec![0u8; info.raw_bytes()];
        reader.next_frame(&mut buf).expect("PNG frame");
        for y in 0..32 {
            for x in 0..128 {
                let expect = fb.bytes[(y / 8) * 128 + x] >> (y % 8) & 1;
                assert_eq!(buf[y * 128 + x] != 0, expect == 1);
            }
        }
    }

    #[test]
    fn gif_roundtrip() {
        // Two frames with different content so the animation is real.
        let fb1 = render(&sample(), &Display::default(), &test_font());
        let mut fb2 = fb1.clone();
        fb2.set_pixel(0, 0);
        let data = to_gif(&[fb1.clone(), fb2.clone()], 10).expect("encode gif");
        assert!(data.starts_with(b"GIF89a"), "GIF magic");

        // Decode again and compare every pixel.
        let mut dec = gif::Decoder::new(std::io::Cursor::new(&data)).expect("gif info");
        assert_eq!(dec.width() as usize, fb1.width);
        assert_eq!(dec.height() as usize, fb1.height);
        let mut decoded: Vec<(u16, Vec<u8>)> = Vec::new();
        while let Some(frame) = dec.read_next_frame().expect("frame") {
            decoded.push((frame.delay, frame.buffer.to_vec()));
        }
        assert_eq!(decoded.len(), 2);
        for ((delay, buffer), expect) in decoded.iter().zip([fb1, fb2]) {
            assert_eq!(*delay, 10);
            for y in 0..expect.height {
                for x in 0..expect.width {
                    let lit = expect.bytes[(y / 8) * expect.width + x] >> (y % 8) & 1 == 1;
                    assert_eq!(buffer[y * expect.width + x] == 1, lit);
                }
            }
        }
    }

    #[test]
    fn ascii_art_has_one_row_per_pixel_line() {
        let fb = render(&sample(), &Display::default(), &test_font());
        let art = fb.to_ascii();
        let lines: Vec<&str> = art.lines().collect();
        assert_eq!(lines.len(), 32);
        assert!(lines.iter().all(|l| l.len() == 128));
        assert!(art.contains('#'), "ink must show up in ASCII art");
        assert!(!art.contains('.'), "unlit pixels must be spaces, not dots");
    }

    #[test]
    fn icons_drawn() {
        for icon in [StatusIcon::Check, StatusIcon::Warning] {
            let fb = render(
                &Frame::new(vec![Line::Full(String::new()); 4], Some(icon)),
                &Display::default(),
                &test_font(),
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
        // Every display line must stay within the panel width: the widest
        // expected line ("297 VSS Signals 6 Actors") plus the 4-px margin.
        let font = test_font();
        let ink = fonts::text_width("297 VSS Signals 6 Actors", &font);
        assert!(TEXT_X + ink <= Display::default().width as i32);
    }

    #[test]
    fn margins_shift_the_text() {
        let font = test_font();
        let frame = Frame::new(vec![Line::Full("X".into())], None);
        let plain = render(&frame, &Display::default(), &font);
        let marg = render(
            &frame,
            &Display {
                width: 128,
                height: 32,
                line_spacing: 1,
                margin_top: 3,
                margin_left: 4,
            },
            &font,
        );
        let ink =
            |fb: &Framebuffer, x: usize, y: usize| fb.bytes[(y / 8) * 128 + x] >> (y % 8) & 1 == 1;
        // Without margins the 'X' touches pixel (0, 0); the margins
        // move it to (4, 3) and no pixel stays behind.
        assert!(ink(&plain, 0, 0));
        assert!(!ink(&marg, 0, 0));
        assert!(ink(&marg, 4, 3));
        assert!(!ink(&marg, 3, 3));
        assert!(!ink(&marg, 4, 2));
    }

    /// Panel geometries the renderer must cope with, including
    /// heights that are not a multiple of eight (short last page).
    const PANELS: [(usize, usize); 6] = [
        (128, 32),
        (128, 64),
        (256, 64),
        (396, 484),
        (450, 450),
        (410, 502),
    ];

    #[test]
    fn renders_on_every_panel_geometry() {
        for (w, h) in PANELS {
            let display = Display {
                width: w,
                height: h,
                line_spacing: 1,
                margin_top: 0,
                margin_left: 0,
            };
            let fb = render(&sample(), &display, &test_font());
            assert_eq!(
                fb.bytes.len(),
                w * h.div_ceil(8),
                "{}x{} framebuffer size",
                w,
                h
            );
            assert!(fb.bytes.iter().any(|&b| b != 0), "{}x{} stays empty", w, h);
            // The console art never grows beyond the frame.
            let art = fb.to_ascii();
            assert_eq!(art.lines().count(), h, "{}x{} art rows", w, h);
            assert!(
                art.lines().all(|l| l.chars().count() == w),
                "{}x{} art columns",
                w,
                h
            );
        }
    }

    #[test]
    fn every_font_renders_single_and_multiline_text() {
        for name in crate::fonts::built_in_names() {
            let font = crate::fonts::built_in_font(name, 8.0).unwrap();
            let single = render(
                &Frame::new(vec![Line::Full("OLED".into())], None),
                &Display::default(),
                &font,
            );
            let multi = render(
                &Frame::new(
                    vec![Line::Full("one".into()), Line::Full("two".into())],
                    None,
                ),
                &Display::default(),
                &font,
            );
            for (label, fb) in [("single", single), ("multi", multi)] {
                assert!(
                    fb.bytes.iter().any(|&b| b != 0),
                    "font {} renders {} line(s) empty",
                    name,
                    label
                );
                let art = fb.to_ascii();
                assert_eq!(art.lines().count(), 32, "font {} {} art rows", name, label);
                assert!(art.lines().all(|l| l.chars().count() == 128));
            }
        }
        // The files in assets/ are the ones compiled in; load them
        // directly as well.
        let assets = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets");
        let mut ttf = 0;
        for entry in std::fs::read_dir(assets).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().and_then(|e| e.to_str()) == Some("ttf") {
                Font::from_path(&path, 8.0).unwrap();
                ttf += 1;
            }
        }
        assert_eq!(ttf, crate::fonts::built_in_names().len());
    }

    #[test]
    fn overlong_text_is_clipped_to_the_frame() {
        // A line far wider than the panel: pixels past the right edge
        // are dropped, the frame stays exactly its own size.
        let long = "x".repeat(300);
        let fb = render(
            &Frame::new(vec![Line::Full(long)], None),
            &Display::default(),
            &test_font(),
        );
        let art = fb.to_ascii();
        assert_eq!(art.lines().count(), 32);
        assert!(art.lines().all(|l| l.chars().count() == 128));
        assert!(fb.bytes.iter().any(|&b| b != 0));
    }

    #[test]
    fn three_ten_px_lines_with_two_gaps_fill_32px() {
        // DejaVu at an em size whose ASCII ink is exactly 10 px; with a
        // 1 px gap the pitch is 11 px, so a 32 px panel fits exactly
        // three lines plus two gaps.
        let display = Display {
            width: 128,
            height: 32,
            line_spacing: 1,
            margin_top: 0,
            margin_left: 0,
        };
        let ink_row = |fb: &Framebuffer, y: usize| {
            (0..128).any(|x| fb.bytes[(y / 8) * 128 + x] >> (y % 8) & 1 == 1)
        };
        // The first em size whose ASCII ink box is exactly 10 px high.
        let mut chosen = None;
        for em in (80..=200).map(|v| v as f32 / 10.0) {
            let font = crate::fonts::built_in_font("dejavu-sans", em).unwrap();
            if font.text_height() == 10 {
                chosen = Some(font);
                break;
            }
        }
        let font = chosen.expect("a 10 px ink size exists");
        // Where the font puts the first ink row (baseline rounding can
        // shift it by a pixel); the pitch arithmetic is what matters.
        let probe = render(
            &Frame::new(vec![Line::Full("A".into())], None),
            &display,
            &font,
        );
        let first = (0..32).find(|&y| ink_row(&probe, y)).expect("font has ink");
        let frame = Frame::new(vec![Line::Full("AAAAAAAA".into()); 5], None);
        let fb = render(&frame, &display, &font);
        assert_eq!(font.text_height(), 10);
        assert!(ink_row(&fb, first), "line 1 starts at row {}", first);
        assert!(
            !ink_row(&fb, first + 10),
            "row {} is the first gap",
            first + 10
        );
        assert!(
            ink_row(&fb, first + 11),
            "line 2 starts at row {}",
            first + 11
        );
        assert!(
            !ink_row(&fb, first + 21),
            "row {} is the second gap",
            first + 21
        );
        assert!(
            ink_row(&fb, first + 22),
            "line 3 starts at row {}",
            first + 22
        );
        // 3 lines x 10 px ink + 2 gaps x 1 px = 32 px: the pitch adds
        // up so that exactly three lines fit and a fourth does not.
        assert_eq!((32 + 1) / (font.text_height() as i32 + 1), 3);
    }
}

#[cfg(test)]
mod truncate_tests {
    use super::*;

    #[test]
    fn truncate_short_text_unchanged() {
        let font = Font::default_font().unwrap();
        assert_eq!(truncate("abc", 100, &font), "abc");
    }

    #[test]
    fn truncate_long_text_gets_dots() {
        let font = Font::default_font().unwrap();
        let t = truncate("databroker-very-long-name", 20, &font);
        assert!(fonts::text_width(&t, &font) <= 20);
        assert!(t.ends_with(".."));
    }

    #[test]
    fn truncate_without_room_returns_empty() {
        // Too narrow even for a prefix: empty string, no panic.
        let font = Font::default_font().unwrap();
        assert_eq!(truncate("abcdefghij", 4, &font), "");
        assert_eq!(truncate("abc", -1, &font), "");
    }
}
