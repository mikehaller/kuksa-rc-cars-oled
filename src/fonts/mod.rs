// SPDX-License-Identifier: Apache-2.0
//! Font handling: the generated built-in font registry ([`builtin`])
//! and the runtime rasterizer ([`raster`]).
//!
//! The registry is compiled into the binary by `build.rs`, so the
//! target needs no font file; arbitrary TTF files can still be loaded
//! at runtime.  Glyphs are rasterized on demand with fontdue — there
//! are no build-time bitmap tables.

pub mod builtin;
mod raster;

pub use builtin::{
    built_in_font, built_in_names, built_in_native_em, is_built_in, DEFAULT_FONT_NAME,
    DEFAULT_FONT_SIZE,
};
pub use raster::{draw, text_width, Font};
