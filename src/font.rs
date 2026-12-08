// SPDX-License-Identifier: Apache-2.0
//! Runtime TTF font rasterization (fontdue/ttf-parser).
//!
//! Glyphs are rasterized on demand at the configured pixel size — no
//! build-time generation step and any TrueType font can be used.  The
//! bundled DejaVu Sans (see assets/DejaVuSans.NOTICE) is the compiled-in default;
//! other fonts can be selected via `--font` or the config file.

use std::path::Path;

use fontdue::{Font as TtfFont, FontSettings, Metrics};

/// The bundled DejaVu Sans font (assets/DejaVuSans.ttf), embedded so the
/// binary is self-contained.
pub const DEFAULT_FONT_BYTES: &[u8] = include_bytes!("../assets/DejaVuSans.ttf");

/// Default font size in pixels (em).  Chosen so the ink (including
/// descenders) fits the 8-px row pitch of the panel layout.
pub const DEFAULT_FONT_SIZE: f32 = 7.0;

/// A loaded font plus its rasterization size.
pub struct Font {
    inner: TtfFont,
    size: f32,
}

impl Font {
    /// The bundled DejaVu Sans at [`DEFAULT_FONT_SIZE`].
    pub fn default_font() -> Result<Font, String> {
        Font::from_bytes(DEFAULT_FONT_BYTES, DEFAULT_FONT_SIZE)
    }

    /// Load a font from raw TTF bytes.
    pub fn from_bytes(data: &[u8], size: f32) -> Result<Font, String> {
        let inner =
            TtfFont::from_bytes(data, FontSettings::default()).map_err(|e| e.to_string())?;
        Ok(Font { inner, size })
    }

    /// Load a font from a file path.
    pub fn from_path(path: &Path, size: f32) -> Result<Font, String> {
        let data = std::fs::read(path).map_err(|e| format!("{}: {}", path.display(), e))?;
        Font::from_bytes(&data, size)
    }

    /// Rasterization size in pixels (em).
    pub fn size(&self) -> f32 {
        self.size
    }

    /// Rasterize one character: `(metrics, coverage bitmap)`.  The bitmap
    /// is `width * height` bytes, 0..=255 coverage, first row on top.
    /// Missing characters fall back to the font's default glyph.
    pub fn rasterize(&self, ch: char) -> (Metrics, Vec<u8>) {
        self.inner.rasterize(ch, self.size)
    }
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
        let font = Font::default_font().expect("bundled font must load");
        assert_eq!(font.size(), DEFAULT_FONT_SIZE);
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
