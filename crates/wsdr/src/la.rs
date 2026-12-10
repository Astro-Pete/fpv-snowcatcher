//! The baseband's logic-analyser (LA) tap as a free-running ring (wifi-sdr `la88xx.cpp`, 8822B).
//!
//! Armed with the manual (REG) trigger selected and never triggered, the baseband keeps writing samples into the
//! top 128 KiB of the TX packet buffer (OCP 0x187A0000..0x187C0000), 8 bytes a sample, wrapping.

use crate::Result;
use crate::reg::Reg;

#[derive(Debug, Clone, Copy)]
pub struct LaRingCfg {
    /// fs = 80 MHz >> rate_sel (1 = 40, 2 = 20 MS/s).
    pub rate_sel: u32,
    /// 0 = path A 12+12-bit IQ, 4 = both paths (A in bits 0..24, B in 24..48).
    /// 0: path A alone; `DMA_BOTH_PATHS`: path A and path B in one word (A in the same bits).
    pub dma_type: u32,
    pub dbg_port: u32,
    /// 0x808[28] = 0: the CCK block freezes the bus while it holds a frame.
    pub cck_off: bool,
    /// Keep MAC RX on (the LA writer needs it) but accept no frames.
    pub filter_rx: bool,
    pub dbgport_clk: bool,
    /// Pins the initial gain index (0xc50 / 0xe50 [6:0]); higher is less gain.
    pub igi: Option<u8>,
    /// 0x838[1] = 1: OFDM carrier sense off, so the AGC never steps.
    pub no_cca: bool,
    /// RX DFIR for this bandwidth (20 / 40 / 80), or 0 to leave it.
    pub dfir: u32,
}

impl Default for LaRingCfg {
    fn default() -> Self {
        LaRingCfg {
            rate_sel: 2,
            dma_type: 0,
            dbg_port: 0x880,
            cck_off: true,
            filter_rx: true,
            dbgport_clk: true,
            igi: None,
            no_cca: false,
            dfir: 0,
        }
    }
}

/// (address, width) of everything configure() / arm() may write.
const TOUCHED: [(u16, u8); 22] = [
    (0x0100, 2),
    (0x0608, 4),
    (0x0290, 1),
    (0x010C, 1),
    (0x0106, 1),
    (0x0140, 2),
    (0x06A0, 2),
    (0x06A2, 2),
    (0x06A4, 2),
    (0x0808, 4),
    (0x08B4, 4),
    (0x08F8, 4),
    (0x08FC, 4),
    (0x095C, 4),
    (0x198C, 4),
    (0x0C50, 4),
    (0x0E50, 4),
    (0x0838, 4),
    (0x0948, 4),
    (0x094C, 4),
    (0x0C20, 4),
    (0x0E20, 4),
];

pub fn read_w(r: &Reg, a: u16, w: u8) -> Result<u32> {
    Ok(match w {
        1 => u32::from(r.r8(a)?),
        2 => u32::from(r.r16(a)?),
        _ => r.r32(a)?,
    })
}

pub fn write_w(r: &Reg, a: u16, w: u8, v: u32) -> Result<()> {
    match w {
        1 => r.w8(a, v as u8),
        2 => r.w16(a, v as u16),
        _ => r.w32(a, v),
    }
}

pub struct La8822b {
    saved: Vec<(u16, u8, u32)>,
}

impl La8822b {
    pub const RING_OCP: u32 = 0x187A_0000;

    pub fn new() -> Self {
        La8822b { saved: Vec::new() }
    }

    pub fn snapshot(&mut self, r: &Reg) -> Result<()> {
        self.saved.clear();
        for (a, w) in TOUCHED {
            self.saved.push((a, w, read_w(r, a, w)?));
        }
        Ok(())
    }

    pub fn stop(r: &Reg) -> Result<()> {
        r.w8(0x07C0, 0x00)
    }

    pub fn configure(&mut self, r: &Reg, c: &LaRingCfg) -> Result<()> {
        if self.saved.is_empty() {
            self.snapshot(r)?;
        }
        Self::stop(r)?;
        if c.filter_rx {
            r.w16(0x0100, r.r16(0x0100)? | 0x8A)?;
            r.w32(0x0608, (r.r32(0x0608)? | 0x80000) & !0xFFFF)?;
            r.w16(0x06A0, 0)?;
            r.w16(0x06A2, 0)?;
            r.w16(0x06A4, 0)?;
            r.w8(0x0290, 14)?;
            r.w8(0x010C, r.r8(0x010C)? & !4)?;
        }
        if c.cck_off {
            r.m32(0x0808, 1 << 28, 0)?;
        }
        if c.no_cca {
            r.m32(0x0838, 1 << 1, 1 << 1)?;
        }
        if c.dbgport_clk {
            r.m32(0x198C, 0x7, 0x7)?;
        }
        if let Some(igi) = c.igi {
            r.m32(0x0C50, 0x7F, u32::from(igi))?;
            r.m32(0x0E50, 0x7F, u32::from(igi))?;
        }
        if matches!(c.dfir, 20 | 40 | 80) {
            let a = if c.dfir == 40 { 1 } else { 2 };
            let b = match c.dfir {
                20 => 2,
                40 => 0,
                _ => 1,
            };
            let n20 = u32::from(c.dfir == 20);
            r.m32(0x0948, 0x3000_0000, a << 28)?;
            r.m32(0x094C, 0x3000_0000, b << 28)?;
            r.m32(0x0C20, 0x8000_0000, n20 << 31)?;
            r.m32(0x0E20, 0x8000_0000, n20 << 31)?;
        }
        r.m32(0x08F8, 0x3C0_0000, 0)?;
        r.m32(0x08B4, 0x80, 0x80)?;
        r.w32(0x08FC, c.dbg_port)?;
        r.m32(
            0x095C,
            0x8000_0FFF,
            ((c.dma_type & 0xF) << 8) | ((c.rate_sel & 7) << 5) | 3,
        )
    }

    /// Stop, then write the snapshot back. Best effort: an unplugged adapter makes every write fail.
    pub fn restore(&self, r: &Reg) {
        let _ = Self::stop(r);
        for &(a, w, v) in &self.saved {
            let _ = write_w(r, a, w, v);
        }
    }
}

impl Default for La8822b {
    fn default() -> Self {
        Self::new()
    }
}

/// LA dma_type with both RX paths in one word: path A I/Q in [11:0]/[23:12] as with 0, path B in [35:24]/[47:36]
/// (wifi-sdr `kDmaBothPaths8822b`, which PlayRX streams). On a host slow to collect (a Windows PC: the bank before
/// still shipping as the ADC reaches the end of this one) dma_type 0 came back with the last ~700 samples of most
/// banks written twice each (bright dashes in the picture), while PlayRX, streaming this mode, was clean on the
/// same PC. Whether the mode is what makes the difference is measured by `StreamStats::repeats`.
pub const DMA_BOTH_PATHS: u32 = 4;

/// LA word -> 12-bit I / Q (path A layout; path B is the same 24 bits up).
#[inline]
pub fn la_i(w: u64) -> i32 {
    (((w & 0xFFF) as u32) << 20) as i32 >> 20
}

#[inline]
pub fn la_q(w: u64) -> i32 {
    ((((w >> 12) & 0xFFF) as u32) << 20) as i32 >> 20
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sign_extension() {
        assert_eq!(la_i(0x7FF), 2047);
        assert_eq!(la_i(0x800), -2048);
        assert_eq!(la_q(0xFFF_000), -1);
        assert_eq!(la_q(0x001_000), 1);
    }
}
