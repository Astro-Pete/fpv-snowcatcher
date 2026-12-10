//! Register helpers shared by the bring-up stages (devourer `RtlAdapter`: rtw_read/rtw_write, phy_set_bb_reg,
//! efuse_OneByteRead).

use crate::usb::{Usb, UsbError};
use std::time::Duration;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Usb(#[from] UsbError),
    #[error("{0}: timed out")]
    Timeout(&'static str),
    #[error("firmware: {0}")]
    Firmware(String),
    #[error("{0}")]
    Other(String),
}

pub type Result<T> = std::result::Result<T, Error>;

pub(crate) fn sleep_us(us: u64) {
    std::thread::sleep(Duration::from_micros(us));
}

pub(crate) fn sleep_ms(ms: u64) {
    std::thread::sleep(Duration::from_millis(ms));
}

/// Register access with devourer's semantics: reads fail loudly (`?`), writes are fire-and-forget (a failed write
/// is logged by the transport, as upstream does).
pub struct Chip {
    pub usb: Usb,
}

impl Chip {
    pub fn new(usb: Usb) -> Self {
        Chip { usb }
    }

    pub fn r8(&self, a: u16) -> Result<u8> {
        Ok(self.usb.r8(a)?)
    }
    pub fn r16(&self, a: u16) -> Result<u16> {
        Ok(self.usb.r16(a)?)
    }
    pub fn r32(&self, a: u16) -> Result<u32> {
        Ok(self.usb.r32(a)?)
    }
    pub fn w8(&self, a: u16, v: u8) {
        self.usb.w8(a, v);
    }
    pub fn w16(&self, a: u16, v: u16) {
        self.usb.w16(a, v);
    }
    pub fn w32(&self, a: u16, v: u32) {
        self.usb.w32(a, v);
    }

    /// read-modify-write of a byte: `(v & !clear) | set`
    pub fn m8(&self, a: u16, clear: u8, set: u8) -> Result<()> {
        let v = self.r8(a)?;
        self.w8(a, (v & !clear) | set);
        Ok(())
    }
    pub fn m32(&self, a: u16, clear: u32, set: u32) -> Result<()> {
        let v = self.r32(a)?;
        self.w32(a, (v & !clear) | set);
        Ok(())
    }

    /// `phy_set_bb_reg`: the masked field of a 32-bit register, `data` shifted to the mask's lowest bit. A full mask
    /// writes without reading.
    pub fn set_bb(&self, a: u16, mask: u32, data: u32) -> Result<()> {
        let v = if mask == 0xffff_ffff {
            data
        } else {
            let old = self.r32(a)?;
            (old & !mask) | ((data << mask.trailing_zeros()) & mask)
        };
        self.w32(a, v);
        Ok(())
    }

    /// `phy_query_bb_reg`: the masked field, shifted down.
    pub fn get_bb(&self, a: u16, mask: u32) -> Result<u32> {
        Ok((self.r32(a)? & mask) >> mask.trailing_zeros())
    }

    /// One byte of the physical efuse (`efuse_OneByteRead`); 0xff on timeout.
    pub fn efuse_byte(&self, addr: u16) -> Result<u8> {
        const EFUSE_CTRL: u16 = 0x0030;
        self.w8(EFUSE_CTRL + 1, addr as u8);
        let v = self.r8(EFUSE_CTRL + 2)?;
        self.w8(EFUSE_CTRL + 2, ((addr >> 8) as u8 & 0x03) | (v & 0xfc));
        let v = self.r8(EFUSE_CTRL + 3)?;
        self.w8(EFUSE_CTRL + 3, v & 0x7f);
        let mut n = 0;
        while self.r8(EFUSE_CTRL + 3)? & 0x80 == 0 && n < 1000 {
            sleep_ms(1);
            n += 1;
        }
        if n < 100 {
            self.r8(EFUSE_CTRL)
        } else {
            log::error!("efuse read 0x{addr:x} timed out");
            Ok(0xff)
        }
    }
}
