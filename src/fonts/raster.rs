// SPDX-License-Identifier: Apache-2.0
//! Runtime TTF rasterization (fontdue/ttf-parser): the [`Font`] type
//! and the pixel-level helpers used by the renderer.
//!
//! Glyphs are rasterized on demand — no build-time bitmap tables.
//! Bitmap fonts always render at their native em size (one pixel per
//! design pixel — the only size that stays crisp); `--font-size` only
//! applies to scalable fonts such as DejaVu Sans or `--font-file` TTFs.

use std::path::Path;

use fontdue::{Font as TtfFont, FontSettings, Metrics};

use crate::fonts::builtin::{built_in_font, DEFAULT_FONT_NAME, DEFAULT_FONT_SIZE};

/// A loaded font plus its rasterization size and layout metrics.
#[derive(Debug)]
pub struct Font {
    inner: TtfFont,
    /// Em size in pixels.
    size: f32,
    /// Height of the ASCII reference ink in pixels — the basis of the
    /// line pitch (ink height plus the configured line spacing).
    ink_height: usize,
    /// Baseline y that places the first ink row of line 0 at pixel row 0.
    baseline0: i32,
}

impl Font {
    /// The default built-in font ([`DEFAULT_FONT_NAME`]) at
    /// [`DEFAULT_FONT_SIZE`].
    pub fn default_font() -> Result<Font, String> {
        built_in_font(DEFAULT_FONT_NAME, DEFAULT_FONT_SIZE)
    }

    /// Load a font from raw TTF bytes at the given em size in pixels.
    pub fn from_bytes(data: &[u8], size: f32) -> Result<Font, String> {
        let inner =
            TtfFont::from_bytes(data, FontSettings::default()).map_err(|e| e.to_string())?;
        let (ink_height, baseline0) = ascii_ink_box(&inner, size);
        Ok(Font {
            inner,
            size,
            ink_height,
            baseline0,
        })
    }

    /// Load a font from a file path.
    pub fn from_path(path: &Path, size: f32) -> Result<Font, String> {
        let data = std::fs::read(path).map_err(|e| format!("{}: {}", path.display(), e))?;
        Font::from_bytes(&data, size)
    }

    /// Effective rasterization size in pixels (em).
    pub fn size(&self) -> f32 {
        self.size
    }

    /// Height of the ASCII reference ink in pixels — one rendered text
    /// line is this tall.
    pub fn text_height(&self) -> usize {
        self.ink_height
    }

    /// Baseline y that places the first ink row of the first line at
    /// pixel row 0 (no top margin).
    pub fn baseline0(&self) -> i32 {
        self.baseline0
    }

    /// Rasterize one character: `(metrics, coverage bitmap)`.  The bitmap
    /// is `width * height` bytes, 0..=255 coverage, first row on top.
    /// Missing characters fall back to the font's default glyph.
    pub fn rasterize(&self, ch: char) -> (Metrics, Vec<u8>) {
        self.inner.rasterize(ch, self.size)
    }
}

/// Union ink box of the printable ASCII reference set (0x20..=0x7E)
/// at `size`, returned as (ink height in px, baseline y placing the
/// ink top at pixel row 0).  fontdue y grows upwards; `ymin` is the
/// ink-box bottom offset.
fn ascii_ink_box(inner: &TtfFont, size: f32) -> (usize, i32) {
    let mut bottom = f32::INFINITY;
    let mut top = f32::NEG_INFINITY;
    let mut cap_top = f32::NEG_INFINITY;
    for cp in 0x20u32..0x7F {
        let ch = char::from_u32(cp).expect("ASCII code point");
        let (m, _) = inner.rasterize(ch, size);
        if m.height == 0 {
            continue; // blank glyph (e.g. space)
        }
        bottom = bottom.min(m.ymin as f32);
        top = top.max(m.ymin as f32 + m.height as f32);
        if ch.is_ascii_uppercase() || ch.is_ascii_digit() {
            cap_top = cap_top.max(m.ymin as f32 + m.height as f32);
        }
    }
    // The pitch basis is the full ink height (descenders included); the
    // baseline is placed from the uppercase/digit top so ordinary text
    // starts at pixel row 0.  Rarer tall glyphs (lowercase ascenders
    // such as 'b' or 'd', braces) may lose their topmost pixel, exactly
    // like the classic 8-px-row pixel-font layout.
    let height = (top - bottom).ceil().max(1.0) as usize;
    let baseline0 = (cap_top - 1.0) as i32;
    (height, baseline0)
}

/// Coverage threshold (0..=255) for turning a pixel on.  Small sizes
/// produce light anti-aliased ink, so keep this below 50%.
const COVERAGE_THRESHOLD: u8 = 64;

/// Draw `text` with its baseline at `(x, baseline_y)` — pixels whose
/// coverage reaches [`COVERAGE_THRESHOLD`] are set.
pub fn draw(fb: &mut crate::render::Framebuffer, x: i32, baseline_y: i32, text: &str, font: &Font) {
    let mut pen = x as f32;
    for ch in text.chars() {
        let (m, bitmap) = font.rasterize(ch);
        let gx = pen.floor() as i32 + m.xmin;
        // Bitmap row 0 is the top row.  In fontdue coordinates y grows
        // upwards from the baseline and ymin is the offset of the ink
        // box's *bottom*, so the top row sits at
        // baseline - ymin - height + 1; row r goes downwards from there.
        let top = baseline_y - m.ymin - m.height as i32 + 1;
        for row in 0..m.height {
            for col in 0..m.width {
                let coverage = bitmap[row * m.width + col];
                if coverage >= COVERAGE_THRESHOLD {
                    fb.set_pixel(gx + col as i32, top + row as i32);
                }
            }
        }
        pen += m.advance_width;
    }
}

/// Rightmost ink edge of `text` relative to its origin (for truncation
/// and right alignment).
pub fn text_width(text: &str, font: &Font) -> i32 {
    let mut pen = 0.0f32;
    let mut right = 0i32;
    for ch in text.chars() {
        let (m, _) = font.rasterize(ch);
        let edge = pen.floor() as i32 + m.xmin + m.width as i32;
        if edge > right {
            right = edge;
        }
        pen += m.advance_width;
    }
    right
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_font_loads() {
        let font = Font::default_font().expect("default built-in font must load");
        // The default is spleen-5x8, whose native em size is 8 px.
        assert_eq!(font.size(), 8.0);
    }

    #[test]
    fn rasterize_has_ink() {
        let font = Font::default_font().unwrap();
        let (m, bitmap) = font.rasterize('A');
        assert!(m.width > 0 && m.height > 0);
        assert_eq!(bitmap.len(), m.width * m.height);
        assert!(bitmap.iter().any(|&c| c > 0), "'A' must have ink");
    }

    #[test]
    fn missing_glyph_falls_back() {
        let font = Font::default_font().unwrap();
        // An unmapped code point must not panic; the font substitutes a
        // default glyph whose bitmap matches its metrics.
        let (m, bitmap) = font.rasterize('\u{10FFFF}');
        assert_eq!(bitmap.len(), m.width * m.height);
    }

    #[test]
    fn text_width_grows_with_text() {
        let font = Font::default_font().unwrap();
        assert_eq!(text_width("", &font), 0);
        let one = text_width("M", &font);
        let many = text_width("MMMM", &font);
        assert!(many > one);
    }

    #[test]
    fn custom_font_from_path_missing_file() {
        let err = Font::from_path(Path::new("/nonexistent/font.ttf"), 7.0);
        assert!(err.is_err());
    }

    #[test]
    fn garbage_font_rejected() {
        assert!(Font::from_bytes(b"not a font", 7.0).is_err());
    }
}
