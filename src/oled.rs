// SPDX-License-Identifier: Apache-2.0
//! SSD1306 (128x32, I2C) driver — framebuffer in page-addressing mode.
//!
//! Pixel (x, y) lives in page `y / 8`, bit `y % 8` — the classic SSD1306
//! GDRAM layout used by Adafruit_SSD1306.

use std::io;

use crate::i2c::I2cBus;

pub const WIDTH: usize = 128;
pub const HEIGHT: usize = 32;
pub const PAGES: usize = HEIGHT / 8;

/// Bytes per full framebuffer (page-major, WIDTH bytes per page).
pub const FRAME_BYTES: usize = WIDTH * PAGES;

/// Common I2C address of small SSD1306 panels.
pub const DEFAULT_OLED_ADDR: u16 = 0x3C;

/// I2C operations the driver needs — abstracted so the protocol logic
/// can be tested without hardware (see the `tests` module below).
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

/// SSD1306 init sequence for a 128x32 panel (Adafruit_SSD1306 defaults:
/// VCC charge pump, page addressing, contrast 0xCF).
pub fn init_sequence() -> &'static [&'static [u8]] {
    &[
        &[0xAE],       // display off
        &[0xD5, 0x80], // clock divide / osc freq
        &[0xA8, 0x1F], // multiplex ratio = 32-1
        &[0xD3, 0x00], // display offset = 0
        &[0x40],       // start line = 0
        &[0x8D, 0x14], // charge pump on (VCC)
        &[0x20, 0x02], // page addressing mode
        &[0xA1],       // segment remap (col 127 = SEG0)
        &[0xC8],       // COM scan dec (rows flipped)
        &[0xDA, 0x02], // alternative COM pins (32-row panel)
        &[0x81, 0xCF], // contrast
        &[0xD9, 0xF1], // pre-charge period
        &[0xDB, 0x40], // VCOMH deselect level
        &[0xA4],       // resume RAM content
        &[0xA6],       // normal (not inverted)
        &[0xAF],       // display on
    ]
}

/// Page-select command for one GDRAM page (column address 0, low/upper
/// nibbles).
fn page_cmd(page: usize) -> [u8; 3] {
    [0xB0 | page as u8, 0x00, 0x10]
}

pub struct Ssd1306<B: Bus> {
    bus: B,
    addr: u16,
}

impl Ssd1306<I2cBus> {
    /// Open the panel on a real I2C bus.
    pub fn new(bus: I2cBus, addr: u16) -> io::Result<Self> {
        Self::with_bus(bus, addr)
    }
}

impl<B: Bus> Ssd1306<B> {
    /// Initialize the panel on any [`Bus`].
    pub fn with_bus(bus: B, addr: u16) -> io::Result<Self> {
        let panel = Self { bus, addr };
        // The slave address persists per fd, so one select up front is
        // enough for all later transfers.
        panel.bus.select(panel.addr)?;
        panel.init()?;
        Ok(panel)
    }

    fn cmd(&self, bytes: &[u8]) -> io::Result<()> {
        // Control byte 0x00 = command, 0x40 = data (SSD1306 Co/DC-I2C bit).
        let mut buf = Vec::with_capacity(bytes.len() + 1);
        buf.push(0x00);
        buf.extend_from_slice(bytes);
        self.bus.write(&buf)
    }

    fn init(&self) -> io::Result<()> {
        for cmd in init_sequence() {
            self.cmd(cmd)?;
        }
        Ok(())
    }

    /// Write a 128x32 framebuffer (512 bytes, page-major, LSB = top row).
    pub fn write_frame(&self, frame: &[u8; FRAME_BYTES]) -> io::Result<()> {
        for page in 0..PAGES {
            // Page select, column address 0 (low/upper nibbles).
            self.cmd(&page_cmd(page))?;
            // Data transfers start with a 0x40 control byte.
            let mut buf = Vec::with_capacity(WIDTH + 1);
            buf.push(0x40);
            buf.extend_from_slice(&frame[page * WIDTH..(page + 1) * WIDTH]);
            self.bus.write(&buf)?;
        }
        Ok(())
    }

    /// Clear the panel (all pixels off).
    pub fn clear(&self) -> io::Result<()> {
        let blank = [0u8; FRAME_BYTES];
        self.write_frame(&blank)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// Mock bus that records every write and select.
    #[derive(Default)]
    struct MockBus {
        selects: Mutex<Vec<u16>>,
        writes: Mutex<Vec<Vec<u8>>>,
    }

    impl Bus for MockBus {
        fn select(&self, addr: u16) -> io::Result<()> {
            self.selects.lock().unwrap().push(addr);
            Ok(())
        }
        fn write(&self, bytes: &[u8]) -> io::Result<()> {
            self.writes.lock().unwrap().push(bytes.to_vec());
            Ok(())
        }
    }

    #[test]
    fn init_writes_sequence_with_control_bytes() {
        let bus = MockBus::default();
        let writes = {
            let _panel = Ssd1306::with_bus(MockBusRef(&bus), DEFAULT_OLED_ADDR).unwrap();
            bus.writes.lock().unwrap().clone()
        };
        // One select up front, then one write per init command.
        assert_eq!(*bus.selects.lock().unwrap(), vec![DEFAULT_OLED_ADDR]);
        assert_eq!(writes.len(), init_sequence().len());
        for (write, cmd) in writes.iter().zip(init_sequence()) {
            assert_eq!(write[0], 0x00, "command control byte");
            assert_eq!(&write[1..], *cmd);
        }
    }

    #[test]
    fn write_frame_sends_pages_in_order() {
        let bus = MockBus::default();
        let frame = {
            let mut f = [0u8; FRAME_BYTES];
            for (i, b) in f.iter_mut().enumerate() {
                *b = i as u8;
            }
            f
        };
        {
            let panel = Ssd1306::with_bus(MockBusRef(&bus), 0x3C).unwrap();
            panel.write_frame(&frame).unwrap();
            panel.clear().unwrap();
        }
        let writes = bus.writes.lock().unwrap();
        // init (16) + 2 frames x 4 pages x (cmd + data) = 16 + 16 = 32
        assert_eq!(writes.len(), 16 + 2 * PAGES * 2);
        // First frame: page commands 0xB0..0xB3 with the right payloads.
        for page in 0..PAGES {
            let cmd = &writes[16 + page * 2];
            assert_eq!(cmd, &[0x00, 0xB0 | page as u8, 0x00, 0x10]);
            let data = &writes[16 + page * 2 + 1];
            assert_eq!(data[0], 0x40, "data control byte");
            assert_eq!(
                &data[1..],
                &frame[page * WIDTH..(page + 1) * WIDTH],
                "page {}",
                page
            );
        }
    }

    #[test]
    fn clear_sends_zero_framebuffer() {
        let bus = MockBus::default();
        {
            let panel = Ssd1306::with_bus(MockBusRef(&bus), 0x3C).unwrap();
            panel.clear().unwrap();
        }
        let writes = bus.writes.lock().unwrap();
        for write in writes.iter().skip(16) {
            if write[0] == 0x40 {
                assert!(write[1..].iter().all(|&b| b == 0));
            }
        }
    }

    /// Small wrapper so the test can keep a handle on the MockBus while
    /// the panel owns one too (Bus is implemented for the reference).
    struct MockBusRef<'a>(&'a MockBus);

    impl Bus for MockBusRef<'_> {
        fn select(&self, addr: u16) -> io::Result<()> {
            self.0.select(addr)
        }
        fn write(&self, bytes: &[u8]) -> io::Result<()> {
            self.0.write(bytes)
        }
    }
}
