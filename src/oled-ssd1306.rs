// SPDX-License-Identifier: Apache-2.0
//! SSD1306 (I2C) driver — framebuffer in page-addressing mode.
//!
//! Pixel (x, y) lives in page `y / 8`, bit `y % 8` — the classic SSD1306
//! GDRAM layout used by Adafruit_SSD1306.
//!
//! The panel geometry (width, height) and the I2C address are configurable,
//! so other SSD1306-based panels (128x32, 128x64, ...) work with the same
//! driver.  Additional controller chips can be added as sibling drivers
//! behind the same [`crate::render::Framebuffer`] interface.

use std::io;

use crate::i2c::I2cBus;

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

/// SSD1306 init sequence for the given panel geometry (Adafruit_SSD1306
/// defaults: VCC charge pump, page addressing, contrast 0xCF).
pub fn init_sequence(height: usize) -> Vec<Vec<u8>> {
    // COM pin configuration depends on the panel height.
    let com_pins: u8 = if height <= 32 { 0x02 } else { 0x12 };
    vec![
        vec![0xAE],                     // display off
        vec![0xD5, 0x80],               // clock divide / osc freq
        vec![0xA8, (height as u8 - 1)], // multiplex ratio = height-1
        vec![0xD3, 0x00],               // display offset = 0
        vec![0x40],                     // start line = 0
        vec![0x8D, 0x14],               // charge pump on (VCC)
        vec![0x20, 0x02],               // page addressing mode
        vec![0xA1],                     // segment remap (col N-1 = SEG0)
        vec![0xC8],                     // COM scan dec (rows flipped)
        vec![0xDA, com_pins],           // COM pins
        vec![0x81, 0xCF],               // contrast
        vec![0xD9, 0xF1],               // pre-charge period
        vec![0xDB, 0x40],               // VCOMH deselect level
        vec![0xA4],                     // resume RAM content
        vec![0xA6],                     // normal (not inverted)
        vec![0xAF],                     // display on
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
    width: usize,
    height: usize,
}

impl Ssd1306<I2cBus> {
    /// Open the panel on a real I2C bus.
    pub fn new(bus: I2cBus, addr: u16, width: usize, height: usize) -> io::Result<Self> {
        Self::with_bus(bus, addr, width, height)
    }
}

impl<B: Bus> Ssd1306<B> {
    /// Initialize the panel on any [`Bus`].
    pub fn with_bus(bus: B, addr: u16, width: usize, height: usize) -> io::Result<Self> {
        if width == 0 || height == 0 || !height.is_multiple_of(8) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("invalid panel geometry {}x{}", width, height),
            ));
        }
        let panel = Self {
            bus,
            addr,
            width,
            height,
        };
        // The slave address persists per fd, so one select up front is
        // enough for all later transfers.
        panel.bus.select(panel.addr)?;
        panel.init()?;
        Ok(panel)
    }

    /// Panel width in pixels.
    pub fn width(&self) -> usize {
        self.width
    }

    /// Panel height in pixels.
    pub fn height(&self) -> usize {
        self.height
    }

    /// Number of GDRAM pages (`height / 8`).
    pub fn pages(&self) -> usize {
        self.height / 8
    }

    /// Bytes of one full framebuffer (page-major, `width` bytes per page).
    pub fn frame_bytes(&self) -> usize {
        self.width * self.pages()
    }

    fn cmd(&self, bytes: &[u8]) -> io::Result<()> {
        // Control byte 0x00 = command, 0x40 = data (SSD1306 Co/DC-I2C bit).
        let mut buf = Vec::with_capacity(bytes.len() + 1);
        buf.push(0x00);
        buf.extend_from_slice(bytes);
        self.bus.write(&buf)
    }

    fn init(&self) -> io::Result<()> {
        for cmd in init_sequence(self.height) {
            self.cmd(&cmd)?;
        }
        Ok(())
    }

    /// Write a framebuffer: `width * height / 8` bytes, page-major,
    /// bit 0 = top row of the page (SSD1306 GDRAM layout).
    pub fn write_frame(&self, frame: &[u8]) -> io::Result<()> {
        if frame.len() != self.frame_bytes() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!(
                    "framebuffer has {} bytes, expected {}",
                    frame.len(),
                    self.frame_bytes()
                ),
            ));
        }
        for page in 0..self.pages() {
            // Page select, column address 0 (low/upper nibbles).
            self.cmd(&page_cmd(page))?;
            // Data transfers start with a 0x40 control byte.
            let mut buf = Vec::with_capacity(self.width + 1);
            buf.push(0x40);
            buf.extend_from_slice(&frame[page * self.width..(page + 1) * self.width]);
            self.bus.write(&buf)?;
        }
        Ok(())
    }

    /// Clear the panel (all pixels off).
    pub fn clear(&self) -> io::Result<()> {
        let blank = vec![0u8; self.frame_bytes()];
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

    #[test]
    fn init_writes_sequence_with_control_bytes() {
        let bus = MockBus::default();
        let writes = {
            let _panel = Ssd1306::with_bus(MockBusRef(&bus), DEFAULT_OLED_ADDR, 128, 32).unwrap();
            bus.writes.lock().unwrap().clone()
        };
        // One select up front, then one write per init command.
        assert_eq!(*bus.selects.lock().unwrap(), vec![DEFAULT_OLED_ADDR]);
        let expected = init_sequence(32);
        assert_eq!(writes.len(), expected.len());
        for (write, cmd) in writes.iter().zip(&expected) {
            assert_eq!(write[0], 0x00, "command control byte");
            assert_eq!(&write[1..], cmd.as_slice());
        }
    }

    #[test]
    fn init_adapts_to_panel_height() {
        // 128x64: multiplex ratio 0x3F and alternative COM pins (0x12).
        let seq = init_sequence(64);
        let mux = seq.iter().find(|c| c[0] == 0xA8).unwrap();
        assert_eq!(mux, &vec![0xA8, 0x3F]);
        let com = seq.iter().find(|c| c[0] == 0xDA).unwrap();
        assert_eq!(com, &vec![0xDA, 0x12]);
    }

    #[test]
    fn invalid_geometry_rejected() {
        let bus = MockBus::default();
        assert!(Ssd1306::with_bus(MockBusRef(&bus), 0x3C, 128, 31).is_err());
        assert!(Ssd1306::with_bus(MockBusRef(&bus), 0x3C, 0, 32).is_err());
    }

    #[test]
    fn write_frame_sends_pages_in_order() {
        let bus = MockBus::default();
        let panel_bytes = 128 * 32 / 8;
        let frame = {
            let mut f = vec![0u8; panel_bytes];
            for (i, b) in f.iter_mut().enumerate() {
                *b = i as u8;
            }
            f
        };
        {
            let panel = Ssd1306::with_bus(MockBusRef(&bus), 0x3C, 128, 32).unwrap();
            assert_eq!(panel.pages(), 4);
            assert_eq!(panel.frame_bytes(), panel_bytes);
            panel.write_frame(&frame).unwrap();
            panel.clear().unwrap();
        }
        let writes = bus.writes.lock().unwrap();
        // init (16) + 2 frames x 4 pages x (cmd + data) = 16 + 16 = 32
        assert_eq!(writes.len(), init_sequence(32).len() + 2 * 4 * 2);
        // First frame: page commands 0xB0..0xB3 with the right payloads.
        let init_len = init_sequence(32).len();
        for page in 0..4 {
            let cmd = &writes[init_len + page * 2];
            assert_eq!(cmd, &[0x00, 0xB0 | page as u8, 0x00, 0x10]);
            let data = &writes[init_len + page * 2 + 1];
            assert_eq!(data[0], 0x40, "data control byte");
            assert_eq!(
                &data[1..],
                &frame[page * 128..(page + 1) * 128],
                "page {}",
                page
            );
        }
    }

    #[test]
    fn wrong_frame_size_rejected() {
        let bus = MockBus::default();
        let panel = Ssd1306::with_bus(MockBusRef(&bus), 0x3C, 128, 32).unwrap();
        assert!(panel.write_frame(&[0u8; 10]).is_err());
    }

    #[test]
    fn clear_sends_zero_framebuffer() {
        let bus = MockBus::default();
        {
            let panel = Ssd1306::with_bus(MockBusRef(&bus), 0x3C, 128, 32).unwrap();
            panel.clear().unwrap();
        }
        let writes = bus.writes.lock().unwrap();
        for write in writes.iter().skip(init_sequence(32).len()) {
            if write[0] == 0x40 {
                assert!(write[1..].iter().all(|&b| b == 0));
            }
        }
    }

    #[test]
    fn larger_panel_frame() {
        // 128x64 panel: 1024-byte frames, 8 pages.
        let bus = MockBus::default();
        {
            let panel = Ssd1306::with_bus(MockBusRef(&bus), 0x3C, 128, 64).unwrap();
            assert_eq!(panel.frame_bytes(), 1024);
            panel.write_frame(&vec![0u8; 1024]).unwrap();
        }
        let writes = bus.writes.lock().unwrap();
        let data_writes = writes.iter().filter(|w| w[0] == 0x40).count();
        assert_eq!(data_writes, 8, "one data write per page");
    }
}
