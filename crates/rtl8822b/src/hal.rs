//! Baseband and RF set-up (devourer `HalJaguar2.cpp`, 8822B): phydm tables, kfree trims, TRX mode, channel and
//! bandwidth, LC calibration, RFE / beamforming init, coex antenna grant, RX enable.
//!
//! Not ported (TX or Wi-Fi only, no effect on raw sample capture): TX power (`apply_tx_power` and its rate
//! tables), thermal TX power tracking, the 8821C variant, 5/10 MHz narrowband, fast retune, the firmware channel
//! switch. The spur notch that `spur_calibration` applies on a few Wi-Fi channels is measured but not applied
//! (see `spur_calibration`).

use crate::chip::{Chip, Result, sleep_ms, sleep_us};
use crate::efuse::Efuse;
use crate::power::ChipVersion;
use crate::tables;

/// RF register access through the LSSI 3-wire port (write) and the direct read window.
pub fn rf_read(c: &Chip, path: u8, addr: u32) -> Result<u32> {
    let base: u16 = if path == 0 { 0x2800 } else { 0x2c00 };
    Ok(c.r32(base + (((addr & 0xff) as u16) << 2))? & 0x000F_FFFF)
}

pub fn rf_write(c: &Chip, path: u8, addr: u32, value: u32) -> Result<()> {
    if addr == 0xfe || addr == 0xffe {
        sleep_ms(50);
        return Ok(());
    }
    let lssi: u16 = if path == 0 { 0x0C90 } else { 0x0E90 };
    let d = (((addr & 0xff) << 20) | (value & 0x000f_ffff)) & 0x0fff_ffff;
    c.set_bb(lssi, 0xFFFF_FFFF, d)?;
    sleep_us(1);
    Ok(())
}

pub fn rf_set(c: &Chip, path: u8, addr: u32, mask: u32, value: u32) -> Result<()> {
    if mask == 0 {
        return Ok(());
    }
    let data = if mask != 0x000F_FFFF {
        let orig = rf_read(c, path, addr)?;
        (orig & !mask) | (value << mask.trailing_zeros())
    } else {
        value
    };
    rf_write(c, path, addr, data)
}

/// A BB table entry: the delay pseudo-addresses 0xf9..0xfe, else a full 32-bit write.
fn bb_write(c: &Chip, addr: u32, value: u32) -> Result<()> {
    match addr {
        0xfe => sleep_ms(50),
        0xfd => sleep_ms(5),
        0xfc => sleep_ms(1),
        0xfb => sleep_us(50),
        0xfa => sleep_us(5),
        0xf9 => sleep_us(1),
        _ => {
            c.set_bb(addr as u16, 0xFFFF_FFFF, value)?;
            sleep_us(1);
        }
    }
    Ok(())
}

/// The board / chip conditions a phydm table's conditional blocks are matched against.
#[derive(Clone, Copy)]
struct PhyContext {
    cut: u8,
    interface: u8, // ODM_ITRF_USB
    platform: u8,  // ODM_CE
    package: u8,
    rfe: u8,
}

fn check_positive(ctx: &PhyContext, c1: u32) -> bool {
    let cut = if ctx.cut == 0 { 15 } else { ctx.cut }; // ODM_CUT_A -> 15
    let pkg = if ctx.package == 0 { 15 } else { ctx.package };
    let driver1 = (u32::from(cut) << 24)
        | ((u32::from(ctx.interface) & 0xF0) << 16)
        | (u32::from(ctx.platform) << 16)
        | (u32::from(pkg) << 12)
        | ((u32::from(ctx.interface) & 0x0F) << 8)
        | u32::from(ctx.rfe);
    for m in [0x0F00_0000u32, 0x0000_F000, 0x0000_0F00] {
        if c1 & m != 0 && c1 & m != driver1 & m {
            return false;
        }
    }
    c1 & 0xFF == driver1 & 0xFF
}

/// devourer `PhyTableLoader::Load`: (addr, value) pairs with phydm's if / else-if / else / endif blocks.
fn load_table(
    table: &[u32],
    ctx: &PhyContext,
    mut write: impl FnMut(u32, u32) -> Result<()>,
) -> Result<()> {
    const POSITIVE: u32 = 1 << 31;
    const NEGATIVE: u32 = 1 << 30;
    let (mut matched, mut skipped) = (true, false);
    let mut pre_v1 = 0u32;
    for pair in table.as_chunks::<2>().0 {
        let (v1, v2) = (pair[0], pair[1]);
        if v1 & (POSITIVE | NEGATIVE) != 0 {
            if v1 & POSITIVE != 0 {
                match (v1 >> 28) & 0x3 {
                    3 => {
                        // endif
                        matched = true;
                        skipped = false;
                    }
                    2 => matched = !skipped, // else
                    _ => pre_v1 = v1,        // if / else-if: the condition word
                }
            } else if !skipped {
                if check_positive(ctx, pre_v1) {
                    matched = true;
                    skipped = true;
                } else {
                    matched = false;
                    skipped = false;
                }
            } else {
                matched = false;
            }
        } else if matched {
            write(v1, v2)?;
        }
    }
    Ok(())
}

pub struct Hal<'a> {
    c: &'a Chip,
    ver: ChipVersion,
    kfree_bb_gain: [[u8; 2]; 6],
    kfree_2g: bool,
    kfree_5g: bool,
    aac_checked: bool,
}

impl<'a> Hal<'a> {
    pub fn new(c: &'a Chip, ver: ChipVersion) -> Self {
        Hal {
            c,
            ver,
            kfree_bb_gain: [[0; 2]; 6],
            kfree_2g: false,
            kfree_5g: false,
            aac_checked: false,
        }
    }

    fn paths(&self) -> u8 {
        if self.ver.rf_2t2r { 2 } else { 1 }
    }

    pub fn apply_tables(&self, rfe: u8) -> Result<()> {
        let c = self.c;
        let ctx = PhyContext {
            cut: self.ver.cut,
            interface: 0x02,
            platform: 0x04,
            package: 0,
            rfe,
        };
        c.set_bb(0x808, (1 << 28) | (1 << 29), 0x0)?; // phydm pre-setting
        load_table(&tables::PHY_REG, &ctx, |a, v| bb_write(c, a, v))?;
        load_table(&tables::AGC_TAB, &ctx, |a, v| bb_write(c, a, v))?;
        load_table(&tables::RADIOA, &ctx, |a, v| rf_write(c, 0, a, v))?;
        load_table(&tables::RADIOB, &ctx, |a, v| rf_write(c, 1, a, v))?;
        c.set_bb(0x808, (1 << 28) | (1 << 29), 0x3)?; // post-setting
        log::info!("BB/AGC/RF tables applied (rfe 0x{rfe:02x})");
        Ok(())
    }

    /// halrf kfree: efuse power trims and the PA-bias RF LUT correction.
    pub fn kfree_init(&mut self) -> Result<()> {
        let c = self.c;
        let pg2 = c.efuse_byte(0x3EE)?;
        if pg2 != 0xFF {
            self.kfree_bb_gain[0] = [pg2 & 0xF, (pg2 & 0xF0) >> 4];
            self.kfree_2g = true;
        }
        if c.efuse_byte(0x3EC)? != 0xFF {
            const OFFS_A: [u16; 5] = [0x3EC, 0x3E8, 0x3E4, 0x3E0, 0x3DC];
            const OFFS_B: [u16; 5] = [0x3EB, 0x3E7, 0x3E3, 0x3DF, 0x3DB];
            for g in 0..5 {
                self.kfree_bb_gain[1 + g] = [c.efuse_byte(OFFS_A[g])?, c.efuse_byte(OFFS_B[g])?];
            }
            self.kfree_5g = true;
        }
        log::info!(
            "kfree: power trim 2g {} 5g {} (0x3EE 0x{pg2:02x})",
            self.kfree_2g,
            self.kfree_5g
        );
        if c.efuse_byte(0x3D5)? == 0xFF {
            return Ok(());
        }
        for path in 0..self.paths() {
            let pg = c.efuse_byte(if path == 0 { 0x3D5 } else { 0x3D6 })? & 0xF;
            let bias: i32 = if pg & 1 != 0 {
                i32::from(pg >> 1)
            } else {
                -i32::from(pg >> 1)
            };
            rf_write(c, path, 0xef, 0x00000)?;
            let r51 = rf_read(c, path, 0x51)?;
            let r52 = rf_read(c, path, 0x52)?;
            let mut r3f = ((r52 & 0xe0000) >> 17)
                | (((r52 & 0x18000) >> 15) << 3)
                | ((r52 & 0xf) << 5)
                | (((r51 & 0x78) >> 3) << 9)
                | (((r52 & 0x2000) >> 13) << 13);
            let pa = (((r3f & 0x1e00) >> 9) as i8 as i32 + bias).clamp(0, 7);
            r3f = (r3f & 0xfe1ff) | ((pa as u32) << 9);
            rf_set(c, path, 0xef, 1 << 10, 0x1)?;
            rf_write(c, path, 0x33, 0x0)?;
            rf_write(c, path, 0x3f, r3f)?;
            rf_set(c, path, 0x33, 1 << 0, 0x1)?;
            rf_write(c, path, 0x3f, r3f)?;
            rf_set(c, path, 0x33, 1 << 1, 0x1)?;
            rf_write(c, path, 0x3f, r3f)?;
            rf_set(c, path, 0x33, 0x3, 0x3)?;
            rf_write(c, path, 0x3f, r3f)?;
            rf_set(c, path, 0xef, 1 << 10, 0x0)?;
            log::info!("kfree: PA bias path {path} = {bias} (rf 0x3f 0x{r3f:05x})");
        }
        Ok(())
    }

    fn kfree_apply(&self, channel: u8) -> Result<()> {
        let c = self.c;
        let g2 = channel <= 14;
        let idx: i32 = if g2 && self.kfree_2g {
            0
        } else if !g2 && self.kfree_5g {
            match channel {
                36..=48 => 1,
                52..=64 => 2,
                100..=120 => 3,
                122..=144 => 4,
                149.. => 5,
                _ => -1,
            }
        } else {
            -1
        };
        for path in 0..self.paths() {
            let data = if idx >= 0 {
                u32::from(self.kfree_bb_gain[idx as usize][path as usize])
            } else {
                0
            };
            rf_set(c, path, 0xde, 1 << 0, 1)?;
            rf_set(c, path, 0xde, 1 << 4, 1)?;
            rf_set(c, path, 0x65, 0xffff, 0x9000)?;
            rf_set(c, path, 0x55, 1 << 5, 1)?;
            rf_set(c, path, 0x55, 1 << 19, data & 1)?;
            rf_set(c, path, 0x55, 0x7c000, (data & 0x1f) >> 1)?;
            if idx < 0 {
                rf_set(c, path, 0xde, 1 << 0, 0)?;
                rf_set(c, path, 0xde, 1 << 4, 1)?;
                rf_set(c, path, 0x65, 0xffff, 0x9000)?;
                rf_set(c, path, 0x55, 1 << 5, 0)?;
                rf_set(c, path, 0x55, 1 << 7, 0)?;
            }
        }
        Ok(())
    }

    /// RF mode table and the TX / RX antenna-path blocks (config_phydm_trx_mode).
    pub fn config_trx_mode(&self) -> Result<()> {
        let c = self.c;
        let two = self.ver.rf_2t2r;
        let path: u32 = if two { 0x3 } else { 0x1 };
        c.set_bb(0x0c08, 0x0000ffff, 0x3231)?;
        if two {
            c.set_bb(0x0e08, 0x0000ffff, 0x3231)?;
        }
        c.set_bb(0x093c, (1 << 19) | (1 << 18), 0x3)?;
        c.set_bb(0x080c, (1 << 29) | (1 << 28), 0x1)?;
        c.set_bb(0x080c, 1 << 30, 0x1)?;
        c.set_bb(0x080c, 0xff, (path << 4) | path)?;
        c.set_bb(0x0a04, 0xf000_0000, 0x8)?;
        c.set_bb(0x093c, 0xfff0_0000, 0x001)?;
        if two {
            c.set_bb(0x0940, 0xfff0, 0x043)?;
        } else {
            c.set_bb(0x0940, 0xf0, 0x1)?;
            c.set_bb(0x0940, 0xff00, 0x0)?;
        }
        c.set_bb(0x19a8, 0xffff_ffff, 0xd90a_0000)?;
        c.set_bb(0x0a2c, 1 << 22, 0x0)?;
        c.set_bb(0x0a2c, 1 << 18, 0x0)?;
        c.set_bb(0x0a04, 0x0f00_0000, 0x0)?;
        c.set_bb(0x0808, 0xff, (path << 4) | path)?;
        let v = u32::from(two);
        c.set_bb(0x1904, 1 << 16, v)?;
        c.set_bb(0x0800, 1 << 28, v)?;
        c.set_bb(0x0850, 1 << 23, v)?;
        for _ in 0..100 {
            rf_write(c, 0, 0xef, 0x80000)?;
            rf_write(c, 0, 0x33, 0x00001)?;
            sleep_us(2);
            if rf_read(c, 0, 0x33)? & 0xfffff == 0x00001 {
                break;
            }
        }
        rf_write(c, 0, 0xef, 0x80000)?;
        rf_write(c, 0, 0x33, 0x00001)?;
        rf_write(c, 0, 0x3e, 0x00034)?;
        rf_write(c, 0, 0x3f, 0x4080c)?;
        rf_write(c, 0, 0xef, 0x00000)?;
        log::info!("trx mode configured (paths 0x{path:x})");
        Ok(())
    }

    fn rfe_ifem(&self, channel: u8) -> Result<()> {
        let c = self.c;
        let g2 = channel <= 14;
        let (a, b) = if g2 {
            (0x745774, 0x57)
        } else {
            (0x477547, 0x75)
        };
        c.set_bb(0x0cb0, 0xffffff, a)?;
        c.set_bb(0x0eb0, 0xffffff, a)?;
        c.set_bb(0x0cb4, 0x0000ff00, b)?;
        c.set_bb(0x0eb4, 0x0000ff00, b)?;
        c.set_bb(0x0cbc, 0x3f, 0x0)?;
        c.set_bb(0x0cbc, (1 << 11) | (1 << 10), 0x0)?;
        c.set_bb(0x0ebc, 0x3f, 0x0)?;
        c.set_bb(0x0ebc, (1 << 11) | (1 << 10), 0x0)?;
        let v = if g2 { 0xa501 } else { 0xa5a5 };
        c.set_bb(0x0ca0, 0x0000ffff, v)?;
        c.set_bb(0x0ea0, 0x0000ffff, v)?;
        Ok(())
    }

    pub fn igi_toggle(&self) -> Result<()> {
        let c = self.c;
        let igi = c.r32(0x0c50)? & 0x7f;
        c.set_bb(0x0c50, 0x7f, igi.wrapping_sub(2))?;
        c.set_bb(0x0c50, 0x7f, igi)?;
        c.set_bb(0x0e50, 0x7f, igi.wrapping_sub(2))?;
        c.set_bb(0x0e50, 0x7f, igi)?;
        Ok(())
    }

    /// Measures the BB's PSD at the known spur frequencies of a few Wi-Fi channels. devourer then applies an NBI
    /// notch and CSI mask (Wi-Fi demodulation aids); that part is not ported: the spur positions are all outside
    /// the band analog FPV uses near them, and a notch has no place in a raw-sample receiver.
    fn spur_calibration(&self, channel: u8, bw: u8) -> Result<()> {
        let c = self.c;
        let r2t2r = self.ver.rf_2t2r;
        c.set_bb(0x087c, 1 << 13, 0x0)?;
        c.set_bb(0x0c20, 1 << 28, 0x0)?;
        c.set_bb(0x0e20, 1 << 28, 0x0)?;
        for a in (0x880u16..=0x89c).step_by(4) {
            c.w32(a, 0);
        }
        c.set_bb(0x0874, 0x1, 0x0)?;
        let g2 = channel <= 14;
        let mut idx: u8 = 16;
        if g2 {
            if bw == 0 {
                if (5..=8).contains(&channel) {
                    idx = channel - 5;
                } else if channel == 13 {
                    idx = 4;
                }
            } else if bw == 1 && (3..=11).contains(&channel) {
                idx = channel + 2;
            }
        } else {
            idx = match channel {
                153 => 0,
                161 => 1,
                54 => 2,
                118 => 3,
                151 => 4,
                159 => 5,
                58 => 6,
                122 => 7,
                155 => 8,
                _ => 16,
            };
        }
        if idx > 13 {
            return Ok(());
        }
        const FREQ_2G: [u32; 14] = [
            0xFC67, 0xFC27, 0xFFE6, 0xFFA6, 0xFC67, 0xFCE7, 0xFCA7, 0xFC67, 0xFC27, 0xFFE6, 0xFFA6,
            0xFF66, 0xFF26, 0xFCE7,
        ];
        const FREQ_5G: [u32; 10] = [
            0xFFC0, 0xFFC0, 0xFC81, 0xFC81, 0xFC41, 0xFC40, 0xFF80, 0xFF80, 0xFF40, 0xFD42,
        ];
        if !g2 && idx >= 10 {
            return Ok(());
        }
        let f_base = if g2 {
            FREQ_2G[idx as usize]
        } else {
            FREQ_5G[idx as usize]
        };
        let (mut max_a, mut max_b) = (0u32, 0u32);
        for k in 0..3 {
            let f_pt = f_base - 1 + k;
            for _ in 0..3 {
                c.set_bb(0x0c00, 0xff, 0x4)?;
                c.set_bb(0x0e00, 0xff, 0x4)?;
                let r910 = (c.r32(0x0910)? >> 12) & 0xf;
                c.set_bb(0x0808, 0xff, 0x11)?;
                c.set_bb(0x0910, 0xffff_ffff, (1 << 22) | f_pt)?;
                sleep_us(500);
                max_a = max_a.max(c.r32(0x0f44)? & 0xffff);
                c.set_bb(0x0910, 1 << 22, 0x0)?;
                if r2t2r {
                    c.set_bb(0x0808, 0xff, 0x22)?;
                    c.set_bb(0x0910, 0xffff_ffff, (1 << 22) | (1 << 16) | f_pt)?;
                    sleep_us(500);
                    max_b = max_b.max(c.r32(0x0f44)? & 0xffff);
                    c.set_bb(0x0910, 1 << 22, 0x0)?;
                }
                c.set_bb(0x0c00, 0xff, 0x7)?;
                c.set_bb(0x0e00, 0xff, 0x7)?;
                c.set_bb(0x0910, 0xf000, r910)?;
                let rx_ant: u32 = if r2t2r { 0x3 } else { 0x1 };
                c.set_bb(0x0808, 0xff, (rx_ant << 4) | rx_ant)?;
                self.igi_toggle()?;
            }
        }
        const THRESHOLD: u32 = 0x8D;
        if max_a >= THRESHOLD || max_b >= THRESHOLD {
            log::warn!(
                "spur cal: ch {channel} bw {bw}: spur measured (A {max_a}, B {max_b}); devourer would notch it (not ported)"
            );
        } else {
            log::debug!("spur cal: ch {channel} bw {bw}: below threshold (A {max_a}, B {max_b})");
        }
        Ok(())
    }

    /// The central channel of a 40 / 80 MHz channel given the primary 20 MHz channel and its index.
    pub fn central_ch(channel: u8, bw: u8, primary_ch_idx: u8) -> u8 {
        match bw {
            1 => {
                if primary_ch_idx == 2 {
                    channel - 2
                } else {
                    channel + 2
                }
            }
            2 => {
                const OFF80: [i32; 5] = [0, 6, 2, -2, -6];
                (i32::from(channel)
                    + OFF80[if primary_ch_idx <= 4 {
                        primary_ch_idx as usize
                    } else {
                        0
                    }]) as u8
            }
            _ => channel,
        }
    }

    fn rf_be(cch: u8) -> u32 {
        const CYCLE: [u8; 6] = [0x7, 0x6, 0x6, 0x5, 0x0, 0x0];
        const HIGH_BAND: [u8; 15] = [
            0x5, 0x5, 0x0, 0x7, 0x7, 0x6, 0x5, 0x5, 0x0, 0x7, 0x7, 0x6, 0x5, 0x5, 0x0,
        ];
        u32::from(if cch <= 14 {
            0x0
        } else if cch >= 149 {
            HIGH_BAND[((cch.min(177) - 149) >> 1) as usize]
        } else {
            CYCLE[(((cch.max(36) - 36) >> 1) % 6) as usize]
        })
    }

    fn agc_table_5g(cch: u8) -> u32 {
        if cch < 80 {
            0x1
        } else if cch <= 144 {
            0x2
        } else {
            0x3
        }
    }

    fn cfo_fc_5g(cch: u8) -> u32 {
        match cch {
            0..=51 => 0x494,
            52..=99 => 0x453,
            100..=117 => 0x452,
            _ => 0x412,
        }
    }

    /// Full channel / bandwidth set (`set_channel_bw`, 8822B, 20 / 40 / 80 MHz). bw: 0 = 20, 1 = 40, 2 = 80.
    pub fn set_channel_bw(&self, channel: u8, bw: u8, rfe: u8, primary_ch_idx: u8) -> Result<()> {
        let c = self.c;
        let cch = Self::central_ch(channel, bw, primary_ch_idx);
        let g2 = cch <= 14;
        let r2t2r = self.ver.rf_2t2r;
        self.rfe_ifem(cch)?;
        let mut rf18 = rf_read(c, 0, 0x18)?;
        rf18 &= !((1 << 18) | (1 << 17) | 0xff);
        rf18 |= u32::from(cch);
        if g2 {
            c.set_bb(0x0958, 0x1f, 0x0)?;
            c.set_bb(0x0860, 0x1ffe_0000, 0x96a)?;
            if cch == 14 {
                c.set_bb(0x0a24, 0xffff_ffff, 0x0000_6577)?;
                c.set_bb(0x0a28, 0x0000_ffff, 0x0000)?;
            } else {
                c.set_bb(0x0a24, 0xffff_ffff, 0x384f_6577)?;
                c.set_bb(0x0a28, 0x0000_ffff, 0x1525)?;
            }
        } else {
            c.set_bb(0x0958, 0x1f, Self::agc_table_5g(cch))?;
            c.set_bb(0x0860, 0x1ffe_0000, Self::cfo_fc_5g(cch))?;
        }
        c.set_bb(0x0c04, (1 << 21) | (1 << 18), 0x0)?;
        c.set_bb(0x0e04, (1 << 21) | (1 << 18), 0x0)?;
        if !g2 || !matches!(rfe, 3 | 5 | 8 | 17) {
            c.set_bb(0x08cc, 0xffff_ffff, 0x0810_8000)?;
            c.set_bb(0x08d8, 1 << 27, 0x0)?;
        } else {
            c.set_bb(0x08cc, 0xffff_ffff, 0x0810_8492)?;
            c.set_bb(0x08d8, 1 << 27, 0x1)?;
        }
        rf_set(
            c,
            0,
            0xbe,
            (1 << 17) | (1 << 16) | (1 << 15),
            Self::rf_be(cch),
        )?;
        if cch == 144 {
            rf_set(c, 0, 0xdf, 1 << 18, 0x1)?;
            rf18 |= 1 << 17;
        } else {
            rf_set(c, 0, 0xdf, 1 << 18, 0x0)?;
            if cch > 144 {
                rf18 |= 1 << 18;
            } else if cch >= 80 {
                rf18 |= 1 << 17;
            }
        }
        let mut v8ac = c.r32(0x08ac)?;
        let sub = u32::from(primary_ch_idx & 0xf) << 2;
        match bw {
            1 => {
                c.set_bb(0x0a00, 1 << 4, u32::from(primary_ch_idx == 1))?;
                v8ac &= 0xFF3F_F300;
                v8ac |= sub | 0x1;
                c.set_bb(0x08ac, 0xffff_ffff, v8ac)?;
                c.set_bb(0x08c4, 1 << 30, 0x1)?;
                rf18 &= !((1 << 11) | (1 << 10));
                rf18 |= 1 << 11;
            }
            2 => {
                v8ac &= 0xFCEF_CF00;
                v8ac |= sub | 0x2;
                c.set_bb(0x08ac, 0xffff_ffff, v8ac)?;
                c.set_bb(0x08c4, 1 << 30, 0x1)?;
                rf18 &= !((1 << 11) | (1 << 10));
                rf18 |= 1 << 10;
                if matches!(rfe, 2 | 3 | 17) {
                    c.set_bb(0x0840, 0x0000_f000, 0x6)?;
                    c.set_bb(0x08c8, 1 << 10, 0x1)?;
                }
            }
            _ => {
                v8ac &= 0xFFCF_FC00;
                c.set_bb(0x08ac, 0xffff_ffff, v8ac)?;
                c.set_bb(0x08c4, 1 << 30, 0x1)?;
                rf18 |= (1 << 11) | (1 << 10);
            }
        }
        if g2 {
            rf18 &= 0x0006_0cff;
        }
        rf_write(c, 0, 0x18, rf18)?;
        if r2t2r {
            rf_write(c, 1, 0x18, rf18)?;
        }
        rf_set(c, 0, 0xb8, 1 << 19, 0)?;
        rf_set(c, 0, 0xb8, 1 << 19, 1)?;
        let (a, b, n20) = match bw {
            1 => (0x1, 0x0, 0x0),
            2 => (0x2, 0x1, 0x0),
            _ => (0x2, 0x2, 0x1),
        };
        c.set_bb(0x0948, (1 << 29) | (1 << 28), a)?;
        c.set_bb(0x094c, (1 << 29) | (1 << 28), b)?;
        c.set_bb(0x0c20, 1 << 31, n20)?;
        c.set_bb(0x0e20, 1 << 31, n20)?;
        {
            let col = if g2 {
                usize::from(r2t2r)
            } else if r2t2r {
                3
            } else {
                2
            };
            const CCA_IFEM: [[u32; 4]; 3] = [
                [0x75C97010, 0x75C97010, 0x75C97010, 0x75C97010],
                [0x79a0eaaa, 0x79A0EAAC, 0x79a0eaaa, 0x79a0eaaa],
                [0x87765541, 0x87746341, 0x87765541, 0x87746341],
            ];
            const CCA_IFEM_RFE: [[u32; 4]; 3] = [
                [0x75da8010, 0x75da8010, 0x75da8010, 0x75da8010],
                [0x79a0eaaa, 0x97A0EAAC, 0x79a0eaaa, 0x79a0eaaa],
                [0x87765541, 0x86666341, 0x87765561, 0x86666361],
            ];
            let cca = if matches!(rfe, 3 | 5 | 12 | 15 | 16 | 17 | 19) {
                &CCA_IFEM_RFE
            } else {
                &CCA_IFEM
            };
            c.set_bb(0x082c, 0xffff_ffff, cca[0][col])?;
            c.set_bb(0x0830, 0xffff_ffff, cca[1][col])?;
            c.set_bb(0x0838, 0xffff_ffff, cca[2][col])?;
            if bw == 0 && !g2 && ((52..=64).contains(&cch) || (100..=144).contains(&cch)) {
                c.set_bb(0x0838, 0xf0, 0x5)?;
            }
        }
        let rx_ant: u32 = if r2t2r { 0x3 } else { 0x1 };
        c.set_bb(0x0808, 0xff, 0x0)?;
        c.set_bb(0x0808, 0xff, rx_ant | (rx_ant << 4))?;
        self.igi_toggle()?;
        self.spur_calibration(channel, bw)?;
        self.kfree_apply(channel)?;
        log::debug!("channel set: ch {channel} (central {cch}) bw {bw} (rf18 0x{rf18:05x})");
        Ok(())
    }

    /// LC calibration: locks the RF LO.
    pub fn do_lck(&mut self) -> Result<()> {
        let c = self.c;
        if !self.aac_checked {
            let temp = (rf_read(c, 0, 0xc9)? & 0xf8) >> 3;
            if !(4..=7).contains(&temp) {
                rf_set(c, 0, 0xca, 1 << 19, 0x0)?;
                rf_set(c, 0, 0xb2, 0x7c000, 0x6)?;
            }
            self.aac_checked = true;
        }
        let c00 = c.r32(0x0c00)?;
        let e00 = c.r32(0x0e00)?;
        c.w32(0x0c00, 0x4);
        c.w32(0x0e00, 0x4);
        rf_write(c, 0, 0x0, 0x10000)?;
        if self.ver.rf_2t2r {
            rf_write(c, 1, 0x0, 0x10000)?;
        }
        let lc_cal = rf_read(c, 0, 0x18)?;
        rf_write(c, 0, 0xc4, 0x01402)?; // disable RTK
        rf_write(c, 0, 0x18, lc_cal | 0x08000)?; // start LCK
        sleep_ms(100);
        let mut locked = false;
        for _ in 0..5 {
            if rf_read(c, 0, 0x18)? & 0x8000 == 0 {
                locked = true;
                break;
            }
            sleep_ms(10);
        }
        rf_write(c, 0, 0x18, lc_cal)?;
        rf_write(c, 0, 0xc4, 0x81402)?;
        c.w32(0x0c00, c00);
        c.w32(0x0e00, e00);
        rf_write(c, 0, 0x0, 0x3ffff)?;
        if self.ver.rf_2t2r {
            rf_write(c, 1, 0x0, 0x3ffff)?;
        }
        let (r18, r0) = (rf_read(c, 0, 0x18)?, rf_read(c, 0, 0x0)?);
        if locked {
            log::info!("LCK locked (RF A 0x18 {r18:05x}, 0x00 {r0:05x})");
        } else {
            log::warn!("LCK timed out: LO not locked (RF A 0x18 {r18:05x})");
        }
        Ok(())
    }

    /// phydm RFE mux (phydm_rfe_init).
    pub fn rfe_init(&self) -> Result<()> {
        let c = self.c;
        c.set_bb(0x0064, (1 << 29) | (1 << 28), 0x3)?;
        c.set_bb(0x004c, (1 << 26) | (1 << 25), 0x0)?;
        c.set_bb(0x0040, 1 << 2, 0x1)?;
        c.set_bb(0x1990, 0x3f, 0x30)?;
        c.set_bb(0x1990, (1 << 11) | (1 << 10), 0x3)?;
        c.set_bb(0x0974, 0x3f, 0x3f)?;
        c.set_bb(0x0974, (1 << 11) | (1 << 10), 0x3)?;
        Ok(())
    }

    /// rtl8822b_phy_bf_init.
    pub fn bf_init(&self) -> Result<()> {
        let c = self.c;
        let mut v32 = c.r32(0x14c0)?;
        v32 |= 1 << 16;
        v32 = (v32 & !(0xF << 12)) | (0xA << 12);
        v32 &= !(1 << 7);
        v32 &= !0x3f;
        c.w32(0x14c0, v32);
        c.w8(0x167c, (3 << 4) | (1 << 6));
        c.w16(0x1680, 0);
        let v8 = c.r8(0x042f)? | (1 << 6);
        c.w8(0x042f, v8);
        c.w8(0x045f, 0x10);
        let v8 = (c.r8(0x06df)? & 0xC0) | 0x4;
        c.w8(0x06df, v8);
        c.w32(0x1c94, 0xAFFF_AFFF);
        Ok(())
    }

    /// Grants the antenna to WLAN (the chip is a Wi-Fi / Bluetooth combo).
    pub fn coex_wlan_only(&self, is_5g: bool) -> Result<()> {
        let c = self.c;
        c.set_bb(0x004c, 0x0180_0000, 0x2)?;
        c.set_bb(0x0cb4, 0xff, 0x77)?;
        c.set_bb(0x0974, 0x300, 0x3)?;
        c.set_bb(0x1990, 0x300, 0x0)?;
        c.set_bb(0x0cbc, 0x80000, 0x0)?;
        c.set_bb(0x0070, 0xff00_0000, 0x0e)?;
        c.set_bb(0x1704, 0xffff_ffff, 0x7700)?;
        c.set_bb(0x1700, 0xffff_ffff, 0xc00f_0038)?;
        c.set_bb(0x0cbc, 0x300, if is_5g { 0x1 } else { 0x2 })?;
        Ok(())
    }

    /// MAC TX / RX on, RX filter, initial gain.
    pub fn enable_rx(&self, igi: u8) -> Result<()> {
        let c = self.c;
        c.w16(0x0100, 0x06FF);
        let rcr = 0xF000_002Fu32;
        c.w32(0x0608, rcr);
        let igi = u32::from(igi & 0x7f);
        c.set_bb(0x0c50, 0x7f, igi)?;
        c.set_bb(0x0e50, 0x7f, igi)?;
        log::info!("RX enabled (RCR 0x{rcr:08x}, IGI 0x{igi:02x})");
        Ok(())
    }
}

/// Unused efuse helper kept beside the HAL for the TX power port (Phase 5).
#[allow(dead_code)]
fn xtal_cap_default(e: &Efuse) -> u8 {
    if e.byte(0xB9) == 0xFF {
        0x20
    } else {
        e.byte(0xB9) & 0x3f
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn central_channels() {
        assert_eq!(Hal::central_ch(180, 1, 1), 182);
        assert_eq!(Hal::central_ch(184, 1, 2), 182);
        assert_eq!(Hal::central_ch(36, 0, 0), 36);
    }

    #[test]
    fn table_conditions() {
        // the cut / interface / platform / rfe word for cut 3, USB, CE, rfe 3
        let ctx = PhyContext {
            cut: 3,
            interface: 2,
            platform: 4,
            package: 0,
            rfe: 3,
        };
        assert!(check_positive(&ctx, 0x0000_0003));
        assert!(!check_positive(&ctx, 0x0000_0005));
        assert!(check_positive(&ctx, 0x0300_0003));
        assert!(!check_positive(&ctx, 0x0100_0003));
    }
}
