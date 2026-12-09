// SPDX-License-Identifier: Apache-2.0
//! Generic OLED panel interface: the bus abstraction every controller
//! driver needs plus the panel trait that drivers implement.

use std::io;

use crate::i2c::I2cBus;

/// Common I2C address of small OLED panels.
pub const DEFAULT_OLED_ADDR: u16 = 0x3C;

/// Bus operations a driver needs — abstracted so the protocol logic
/// can be tested without hardware (see the `tests` module in
/// [`super::ssd1306`]).
pub trait Bus {
    /// Select the slave address for subsequent transfers.
    fn select(&self, addr: u16) -> io::Result<()>;
    /// Write raw bytes.
    fn write(&self, bytes: &[u8]) -> io::Result<()>;
}

impl Bus for I2cBus {
    fn select(&self, addr: u16) -> io::Result<()> {
        I2cBus::select(self, addr)
    }
    fn write(&self, bytes: &[u8]) -> io::Result<()> {
        I2cBus::write(self, bytes)
    }
}

/// A writable OLED panel.  The framebuffer byte layout is
/// controller-specific; each driver translates it to its own GDRAM
/// layout.
pub trait Oled {
    /// Panel width in pixels.
    fn width(&self) -> usize;
    /// Panel height in pixels.
    fn height(&self) -> usize;
    /// Write one full framebuffer.
    fn write_frame(&self, frame: &[u8]) -> io::Result<()>;
    /// Clear the panel (all pixels off).
    fn clear(&self) -> io::Result<()>;
}
