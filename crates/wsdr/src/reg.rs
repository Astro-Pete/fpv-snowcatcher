//! Register, on-chip SRAM and DDMA access (wifi-sdr `rtlreg.cpp`).
//!
//! All register traffic is the Realtek vendor control request 0x05. On SuperSpeed the chip STALLs vendor reads of
//! 512 bytes or more, so block transfers are capped at 504 bytes there (4096 on USB 2).
//!
//! On-chip SRAM in the 0x18xxxxxx OCP region (TX packet buffer 0x18780000, RX buffer 0x18700000) is reached through
//! the packet-buffer debug window: 0x0106 = 0x69, 0x0140 = (ocp >> 12) & 0xfff, then 4 KiB at register 0x8000.
//! IMEM / DMEM are reached only through DDMA channel 0 (0x1200 source, 0x1204 destination, 0x1208 = OWN | length),
//! staged through the TX buffer.

use std::time::{Duration, Instant};

use rtl8822b::Usb;

use crate::{Error, Result};

const PKTBUF_DBG_SEL: u16 = 0x0106;
const PKTBUF_PAGE: u16 = 0x0140;
const WINDOW: u16 = 0x8000;
const DDMA_CH0: u16 = 0x1200;

pub struct Reg<'a> {
    usb: &'a Usb,
    cap: usize,
}

impl<'a> Reg<'a> {
    pub fn new(usb: &'a Usb) -> Self {
        Reg {
            usb,
            cap: if usb.superspeed { 504 } else { 4096 },
        }
    }

    pub fn usb(&self) -> &'a Usb {
        self.usb
    }

    fn rd(&self, a: u16, len: usize) -> Result<u32> {
        let b = self.usb.read_bytes(u32::from(a), len)?;
        let mut v = [0u8; 4];
        v[..len].copy_from_slice(&b);
        Ok(u32::from_le_bytes(v))
    }

    fn wr(&self, a: u16, v: u32, len: usize) -> Result<()> {
        if self.usb.write_bytes(u32::from(a), &v.to_le_bytes()[..len]) {
            Ok(())
        } else {
            Err(Error::Usb(format!("write 0x{a:04x} failed")))
        }
    }

    pub fn r8(&self, a: u16) -> Result<u8> {
        Ok(self.rd(a, 1)? as u8)
    }
    pub fn r16(&self, a: u16) -> Result<u16> {
        Ok(self.rd(a, 2)? as u16)
    }
    pub fn r32(&self, a: u16) -> Result<u32> {
        self.rd(a, 4)
    }
    pub fn w8(&self, a: u16, v: u8) -> Result<()> {
        self.wr(a, u32::from(v), 1)
    }
    pub fn w16(&self, a: u16, v: u16) -> Result<()> {
        self.wr(a, u32::from(v), 2)
    }
    pub fn w32(&self, a: u16, v: u32) -> Result<()> {
        self.wr(a, v, 4)
    }

    /// Bits in `mask` take the corresponding bits of `val` (already shifted). Always writes.
    pub fn m32(&self, a: u16, mask: u32, val: u32) -> Result<()> {
        self.w32(a, (self.r32(a)? & !mask) | (val & mask))
    }
    pub fn m8(&self, a: u16, mask: u8, val: u8) -> Result<()> {
        self.w8(a, (self.r8(a)? & !mask) | (val & mask))
    }

    pub fn block_read(&self, a: u16, buf: &mut [u8]) -> Result<()> {
        assert!(buf.len() <= self.cap, "block_read beyond the EP0 cap");
        let b = self.usb.read_bytes(u32::from(a), buf.len())?;
        buf.copy_from_slice(&b);
        Ok(())
    }

    pub fn block_write(&self, a: u16, buf: &[u8]) -> Result<()> {
        assert!(buf.len() <= self.cap, "block_write beyond the EP0 cap");
        if self.usb.write_bytes(u32::from(a), buf) {
            Ok(())
        } else {
            Err(Error::Usb(format!(
                "block write 0x{a:04x} ({} bytes) failed",
                buf.len()
            )))
        }
    }

    /// OCP SRAM (0x18xxxxxx) through the debug window; any length, split at pages and the EP0 cap.
    pub fn sram_read(&self, mut ocp: u32, buf: &mut [u8]) -> Result<()> {
        let mut page = u32::MAX;
        self.w8(PKTBUF_DBG_SEL, 0x69)?;
        let mut done = 0;
        while done < buf.len() {
            let off = (ocp & 0xfff) as usize;
            let chunk = (buf.len() - done).min(0x1000 - off).min(self.cap);
            let pg = (ocp & 0xff_ffff) >> 12;
            if pg != page {
                self.w16(PKTBUF_PAGE, pg as u16)?;
                page = pg;
            }
            self.block_read(WINDOW + off as u16, &mut buf[done..done + chunk])?;
            ocp += chunk as u32;
            done += chunk;
        }
        Ok(())
    }

    pub fn sram_write(&self, mut ocp: u32, buf: &[u8]) -> Result<()> {
        let mut page = u32::MAX;
        self.w8(PKTBUF_DBG_SEL, 0x69)?;
        let mut done = 0;
        while done < buf.len() {
            let off = (ocp & 0xfff) as usize;
            let chunk = (buf.len() - done).min(0x1000 - off).min(self.cap);
            let pg = (ocp & 0xff_ffff) >> 12;
            if pg != page {
                self.w16(PKTBUF_PAGE, pg as u16)?;
                page = pg;
            }
            self.block_write(WINDOW + off as u16, &buf[done..done + chunk])?;
            ocp += chunk as u32;
            done += chunk;
        }
        Ok(())
    }

    /// DDMA channel 0 copy between OCP addresses. `len` a multiple of 4.
    pub fn ddma(&self, src: u32, dst: u32, len: u32) -> Result<()> {
        assert!(len & 3 == 0 && len < (1 << 24), "ddma length");
        let cmd = [src, dst, 0x8000_0000 | len];
        if self.cap >= 12 {
            let mut b = [0u8; 12];
            for (i, w) in cmd.iter().enumerate() {
                b[4 * i..4 * i + 4].copy_from_slice(&w.to_le_bytes());
            }
            self.block_write(DDMA_CH0, &b)?;
        } else {
            for (i, &w) in cmd.iter().enumerate() {
                self.w32(DDMA_CH0 + 4 * i as u16, w)?;
            }
        }
        let t0 = Instant::now();
        loop {
            let c = self.r32(DDMA_CH0 + 8)?;
            if c & 0x8000_0000 == 0 {
                return Ok(());
            }
            if t0.elapsed() > Duration::from_millis(20) {
                return Err(Error::Chip(format!(
                    "DDMA ch0 stuck busy, ctrl 0x{c:08x} src 0x{src:08x} dst 0x{dst:08x}"
                )));
            }
        }
    }
}
