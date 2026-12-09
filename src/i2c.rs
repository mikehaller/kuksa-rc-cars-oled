// SPDX-License-Identifier: Apache-2.0
//! I2C device handle on `/dev/i2c-<bus>` (Linux i2c-dev).

use std::fs;
use std::io;
use std::os::fd::AsRawFd;

/// Kernel UAPI (linux/i2c-dev.h), mirrored locally because the libc crate
/// does not export them on all targets.
#[repr(C)]
struct I2cMsg {
    addr: u16,
    flags: u16,
    len: u16,
    buf: *mut u8,
}

#[repr(C)]
struct I2cRdwrIoctlData {
    msgs: *mut I2cMsg,
    nmsgs: u32,
}

const I2C_M_RD: u16 = 0x0001;
const I2C_RDWR: libc::c_ulong = 0x0707;

pub struct I2cBus {
    file: fs::File,
}

impl I2cBus {
    /// Open `/dev/i2c-<bus>`.
    ///
    /// NB: uses `std::fs::OpenOptions` instead of raw `libc::open`: the
    /// variadic FFI call misbehaves on aarch64-unknown-linux-musl and
    /// returns ENOENT even for existing device nodes.
    pub fn open(bus: u32) -> io::Result<Self> {
        let path = format!("/dev/i2c-{}", bus);
        let file = fs::OpenOptions::new().read(true).write(true).open(&path)?;
        Ok(Self { file })
    }

    /// Select the I2C slave address for subsequent transfers on this fd.
    pub fn select(&self, addr: u16) -> io::Result<()> {
        // I2C_SLAVE = 0x0703 (Linux i2c-dev.h)
        let rc = unsafe { libc::ioctl(self.file.as_raw_fd(), 0x0703, addr as libc::c_long) };
        if rc != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    /// `write_i2c_block_data`-style write of raw bytes.
    pub fn write(&self, bytes: &[u8]) -> io::Result<()> {
        let mut written = 0usize;
        while written < bytes.len() {
            let n = unsafe {
                libc::write(
                    self.file.as_raw_fd(),
                    bytes[written..].as_ptr() as *const libc::c_void,
                    bytes.len() - written,
                )
            };
            if n <= 0 {
                return Err(io::Error::last_os_error());
            }
            written += n as usize;
        }
        Ok(())
    }

    /// Read `len` bytes starting at register `reg` as one combined
    /// transaction (write pointer, repeated start, read) — mirrors
    /// smbus' `read_i2c_block_data`.
    pub fn read_reg(&self, addr: u16, reg: u8, len: usize) -> io::Result<Vec<u8>> {
        let mut buf = vec![0u8; len];
        let mut msgs = [
            I2cMsg {
                addr,
                flags: 0,
                len: 1,
                buf: &[reg] as *const u8 as *mut u8,
            },
            I2cMsg {
                addr,
                flags: I2C_M_RD,
                len: len as u16,
                buf: buf.as_mut_ptr(),
            },
        ];
        let mut data = I2cRdwrIoctlData {
            msgs: msgs.as_mut_ptr(),
            nmsgs: 2,
        };
        let rc = unsafe {
            libc::ioctl(
                self.file.as_raw_fd(),
                // `as _` adapts to the platform's ioctl request type
                // (c_ulong on gnu, c_int on musl).
                I2C_RDWR as _,
                &mut data as *mut I2cRdwrIoctlData,
            )
        };
        if rc < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(buf)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_missing_bus_fails() {
        // Bus 999 does not exist on a normal system.
        let err = match I2cBus::open(999) {
            Ok(_) => panic!("expected an error for a missing bus"),
            Err(e) => e,
        };
        assert_eq!(err.kind(), std::io::ErrorKind::NotFound);
    }

    /// I2C operations on a non-I2C file descriptor must fail cleanly.
    #[test]
    fn operations_on_plain_file_fail() {
        let path = std::env::temp_dir().join("kuksa-oled-i2c-test");
        let file = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(true)
            .open(&path)
            .unwrap();
        let bus = I2cBus { file };
        // ioctl I2C_SLAVE on a regular file: ENOTTY.
        assert!(bus.select(0x3C).is_err());
        // Plain write works (the file accepts the bytes).
        assert!(bus.write(b"abc").is_ok());
        // Combined write+read ioctl fails on a regular file.
        assert!(bus.read_reg(0x3C, 0x00, 4).is_err());
        std::fs::remove_file(&path).ok();
    }
}
