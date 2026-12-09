// SPDX-License-Identifier: Apache-2.0
//! `kuksa-oled-display` — SSD1306 OLED client for the Eclipse
//! Kuksa Databroker, written in Rust.
//!
//! Components: I2C access, SSD1306 driver (size-configurable, see
//! `oled/`), runtime TTF rasterization (`fonts/`),
//! framebuffer/text renderer, `${...}` page templates (`template.rs`,
//! `pages.rs`) and the Kuksa VAL v2 gRPC client (see `broker.rs`).

pub mod broker;
pub mod config;
pub mod fonts;
pub mod i2c;
pub mod oled;
pub mod pages;
pub mod render;
pub mod template;

pub use render::Framebuffer;
