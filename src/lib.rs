// SPDX-License-Identifier: Apache-2.0
//! `kuksa-oled-display` — SSD1306 (128x32) OLED client for the Eclipse
//! Kuksa Databroker, written in Rust.
//!
//! Components: I2C access, SSD1306 driver, embedded DejaVu Sans bitmap
//! font, framebuffer/text renderer and the Kuksa VAL v2 gRPC client
//! (see `broker.rs`).

pub mod broker;
pub mod font;
pub mod i2c;
pub mod oled;
pub mod pages;
pub mod render;

pub use render::Framebuffer;
