// SPDX-License-Identifier: Apache-2.0
//! OLED panel drivers: the generic interface ([`oled`]) and the
//! SSD1306 implementation ([`ssd1306`]).

// The generic interface module intentionally shares the folder name;
// other controllers will join as siblings of `oled.rs`.
#[allow(clippy::module_inception)]
pub mod oled;
pub mod ssd1306;

pub use oled::{Bus, Oled, DEFAULT_OLED_ADDR};
pub use ssd1306::{init_sequence, Ssd1306};
