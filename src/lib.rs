// SPDX-License-Identifier: Apache-2.0
//! `kuksa-oled-display` — SSD1306 OLED client for the Eclipse
//! Kuksa Databroker, written in Rust.
//!
//! Components: I2C access, SSD1306 driver (size-configurable, see
//! `oled-ssd1306.rs`), runtime TTF rasterization (`font.rs`),
//! framebuffer/text renderer, `${...}` page templates (`template.rs`,
//! `pages.rs`) and the Kuksa VAL v2 gRPC client (see `broker.rs`).

pub mod broker;
pub mod config;
pub mod fonts;
pub mod i2c;
#[path = "oled-ssd1306.rs"]
pub mod oled_ssd1306;
pub mod pages;
pub mod render;
pub mod template;

pub use render::Framebuffer;
