//! IQ calibration (devourer `Halrf8822b.cpp`: iqk_trigger and its steps; halrf_iqk_8822b): LO leakage, TX IQ and
//! RX IQ imbalance on both paths, measured by the chip's IQK engine in loopback.
//!
//! Thermal TX power tracking (the rest of `Halrf8822b`) is TX-only and not ported.

use crate::chip::{Chip, Result, sleep_ms, sleep_us};

const MASK20: u32 = 0x000F_FFFF;
const TXIQK: usize = 0;
const RXIQK1: usize = 1;
const RXIQK2: usize = 2;
const RXIQK_GS_LIMIT: u8 = 6;

pub struct Iqk<'a> {
    c: &'a Chip,
    band2g: bool,
    bw: u32,
    tmp1bcc: u8,
    iqk_step: u32,
    rxiqk_step: u32,
    kcount: u32,
    retry: [[u8; 3]; 2],
    gs_retry: [[u8; 2]; 2],
    lok_fail: [bool; 2],
    rxiqk_fail_code: [u8; 2],
    lna_idx: u8,
    isbnd: bool,
    tmp_gntwl: u32,
}

impl<'a> Iqk<'a> {
    pub fn new(c: &'a Chip) -> Self {
        Iqk {
            c,
            band2g: true,
            bw: 0,
            tmp1bcc: 0x12,
            iqk_step: 1,
            rxiqk_step: 1,
            kcount: 0,
            retry: [[0; 3]; 2],
            gs_retry: [[0; 2]; 2],
            lok_fail: [true; 2],
            rxiqk_fail_code: [0; 2],
            lna_idx: 0,
            isbnd: false,
            tmp_gntwl: 0,
        }
    }

    fn r32(&self, a: u16) -> Result<u32> {
        self.c.r32(a)
    }
    fn w32(&self, a: u16, v: u32) {
        self.c.w32(a, v);
    }
    fn w8(&self, a: u16, v: u8) {
        self.c.w8(a, v);
    }
    fn bb_get(&self, a: u16, mask: u32) -> Result<u32> {
        self.c.get_bb(a, mask)
    }
    fn bb_set(&self, a: u16, mask: u32, d: u32) -> Result<()> {
        self.c.set_bb(a, mask, d)
    }

    fn rf_get(&self, path: u8, addr: u32) -> Result<u32> {
        let base: u16 = if path == 0 { 0x2800 } else { 0x2c00 };
        Ok(self.c.r32(base + (((addr & 0xff) as u16) << 2))? & MASK20)
    }

    /// (no settle delay, unlike the HAL's rf_write)
    fn rf_set(&self, path: u8, addr: u32, mask: u32, data: u32) -> Result<()> {
        if mask == 0 {
            return Ok(());
        }
        let v = if mask != MASK20 {
            let orig = self.rf_get(path, addr)?;
            (orig & !mask) | (data << mask.trailing_zeros())
        } else {
            data
        };
        let lssi: u16 = if path == 0 { 0x0C90 } else { 0x0E90 };
        self.c.set_bb(
            lssi,
            0xFFFF_FFFF,
            (((addr & 0xff) << 20) | (v & MASK20)) & 0x0fff_ffff,
        )
    }

    fn rf_set_check(&self, path: u8, addr: u32, data: u32) -> Result<()> {
        self.rf_set(path, addr, MASK20, data)?;
        for _ in 0..100 {
            if self.rf_get(path, addr)? == data {
                break;
            }
            sleep_us(10);
            self.rf_set(path, addr, MASK20, data)?;
        }
        Ok(())
    }

    fn agc_bnd_int(&self) {
        for v in [0xf800_0008, 0xf80a_7008, 0xf801_5008, 0xf800_0008] {
            self.w32(0x1b00, v);
        }
    }

    fn bb_reset(&self) -> Result<()> {
        let mut count = 0u32;
        self.rf_set(0, 0x0, MASK20, 0x10000)?;
        self.rf_set(1, 0x0, MASK20, 0x10000)?;
        self.bb_set(0x8f8, 0x0ff0_0000, 0x0)?;
        loop {
            self.w32(0x8fc, 0x0);
            self.bb_set(0x198c, 0x7, 0x7)?;
            let mut cca_ing = self.bb_get(0xfa0, 1 << 3)? != 0;
            if count > 20000 {
                cca_ing = false;
            }
            if cca_ing {
                sleep_us(10);
                count += 1;
            } else {
                self.w8(0x808, 0x0);
                self.bb_set(0xa04, 0xf << 24, 0x0)?;
                self.bb_set(0x0, 1 << 16, 0x0)?;
                self.bb_set(0x0, 1 << 16, 0x1)?;
                if self.bb_get(0x660, 1 << 16)? != 0 {
                    self.w32(0x6b4, 0x8900_0006);
                }
                return Ok(());
            }
        }
    }

    fn afe_setting(&self, do_iqk: bool) -> Result<()> {
        if do_iqk {
            self.w32(0xc60, 0x5000_0000);
            self.w32(0xc60, 0x7007_0040);
            self.w32(0xe60, 0x5000_0000);
            self.w32(0xe60, 0x7007_0040);
            self.w32(0xc58, 0xd800_0402);
            self.w32(0xc5c, 0xd100_0120);
            self.w32(0xc6c, 0x0000_0a15);
            self.w32(0xe58, 0xd800_0402);
            self.w32(0xe5c, 0xd100_0120);
            self.w32(0xe6c, 0x0000_0a15);
            self.bb_reset()?;
        } else {
            self.w32(0xc60, 0x5000_0000);
            self.w32(0xc60, 0x7003_8040);
            self.w32(0xe60, 0x5000_0000);
            self.w32(0xe60, 0x7003_8040);
        }
        self.bb_set(0x9a4, 1 << 31, 0x0)
    }

    fn rfe_setting(&self) {
        // ext_pa off
        self.w32(0xcb0, 0x7777_7777);
        self.w32(0xcb4, 0x0000_7777);
        self.w32(0xcbc, 0x0000_0100);
        self.w32(0xeb0, 0x7777_7777);
        self.w32(0xeb4, 0x0000_7777);
        self.w32(0xebc, 0x0000_0100);
    }

    fn rf_setting(&self) -> Result<()> {
        self.w32(0x1b00, 0xf800_0008);
        self.w32(0x1bb8, 0x0000_0000);
        for path in 0..2 {
            let tmp = (self.rf_get(path, 0xdf)? & !(1 << 4)) | (1 << 1) | (1 << 11);
            self.rf_set_check(path, 0xdf, tmp)?;
            self.rf_set(path, 0x65, MASK20, 0x09000)?;
            self.rf_set(path, 0xef, 1 << 19, 0x1)?;
            self.rf_set(path, 0x33, MASK20, 0x00026)?;
            self.rf_set(path, 0x3e, MASK20, 0x00037)?;
            self.rf_set(
                path,
                0x3f,
                MASK20,
                if self.band2g { 0x5efce } else { 0xdefce },
            )?;
            self.rf_set(path, 0xef, 1 << 19, 0x0)?;
        }
        Ok(())
    }

    fn configure_macbb(&self) -> Result<()> {
        self.w8(0x522, 0x7f);
        self.bb_set(0x550, (1 << 11) | (1 << 3), 0x0)?;
        self.bb_set(0x90c, 1 << 15, 0x1)?;
        self.bb_set(0xc94, 1 << 0, 0x1)?;
        self.bb_set(0xe94, 1 << 0, 0x1)?;
        self.bb_set(0xc94, (1 << 11) | (1 << 10), 0x1)?;
        self.bb_set(0xe94, (1 << 11) | (1 << 10), 0x1)?;
        self.w32(0xc00, 0x0000_0004);
        self.w32(0xe00, 0x0000_0004);
        self.bb_set(0xb00, 1 << 8, 0x0)?;
        self.bb_set(0x808, 1 << 28, 0x0)?;
        self.bb_set(0x838, (1 << 3) | (1 << 2) | (1 << 1), 0x7)
    }

    fn lok_setting(&self, path: u8) -> Result<()> {
        self.w32(0x1b00, 0xf800_0008 | (u32::from(path) << 1));
        self.w32(0x1bcc, 0x9);
        self.w8(0x1b23, 0x00);
        if self.band2g {
            self.w8(0x1b2b, 0x00);
            self.rf_set(path, 0x56, MASK20, 0x50df2)?;
            self.rf_set(path, 0x8f, MASK20, 0xadc00)?;
            self.rf_set(path, 0xef, 1 << 4, 0x1)?;
            self.rf_set(path, 0x33, 0x3, 0x0)
        } else {
            self.w8(0x1b2b, 0x80);
            self.rf_set(path, 0x56, MASK20, 0x5086c)?;
            self.rf_set(path, 0x8f, MASK20, 0xa9c00)?;
            self.rf_set(path, 0xef, 1 << 4, 0x1)?;
            self.rf_set(path, 0x33, 0x3, 0x1)
        }
    }

    fn txk_setting(&self, path: u8) -> Result<()> {
        self.w32(0x1b00, 0xf800_0008 | (u32::from(path) << 1));
        self.w32(0x1bcc, 0x9);
        self.w32(0x1b20, 0x0144_0008);
        self.w32(0x1b00, if path == 0 { 0xf800_000a } else { 0xf800_0008 });
        self.w32(0x1bcc, 0x3f);
        if self.band2g {
            self.rf_set(path, 0x56, MASK20, 0x50df2)?;
            self.rf_set(path, 0x8f, MASK20, 0xadc00)?;
            self.w8(0x1b2b, 0x00);
        } else {
            self.rf_set(path, 0x56, MASK20, 0x500ef)?;
            self.rf_set(path, 0x8f, MASK20, 0xa9c00)?;
            self.w8(0x1b2b, 0x80);
        }
        Ok(())
    }

    fn rxk1_setting(&self, path: u8) -> Result<()> {
        self.w32(0x1b00, 0xf800_0008 | (u32::from(path) << 1));
        if self.band2g {
            self.w8(0x1bcc, 0x9);
            self.w8(0x1b2b, 0x00);
            self.w32(0x1b20, 0x0145_0008);
            self.w32(0x1b24, 0x0146_0c88);
            self.rf_set(path, 0x56, MASK20, 0x510e0)?;
            self.rf_set(path, 0x8f, MASK20, 0xacc00)
        } else {
            self.w8(0x1bcc, 0x09);
            self.w8(0x1b2b, 0x80);
            self.w32(0x1b20, 0x0085_0008);
            self.w32(0x1b24, 0x0046_0048);
            self.rf_set(path, 0x56, MASK20, 0x510e0)?;
            self.rf_set(path, 0x8f, MASK20, 0xadc00)
        }
    }

    fn rxk2_setting(&mut self, path: u8, is_gs: bool) -> Result<()> {
        self.w32(0x1b00, 0xf800_0008 | (u32::from(path) << 1));
        if self.band2g {
            if is_gs {
                self.tmp1bcc = 0x12;
            }
            self.w8(0x1bcc, self.tmp1bcc);
            self.w8(0x1b2b, 0x00);
            self.w32(0x1b20, 0x0145_0008);
            self.w32(0x1b24, 0x0146_0848);
            self.rf_set(path, 0x56, MASK20, 0x510e0)?;
            self.rf_set(path, 0x8f, MASK20, 0xa9c00)
        } else {
            if is_gs {
                self.tmp1bcc = if path == 0 { 0x12 } else { 0x09 };
            }
            self.w8(0x1bcc, self.tmp1bcc);
            self.w8(0x1b2b, 0x80);
            self.w32(0x1b20, 0x0085_0008);
            self.w32(0x1b24, 0x0046_0848);
            self.rf_set(path, 0x56, MASK20, 0x51060)?;
            self.rf_set(path, 0x8f, MASK20, 0xa9c00)
        }
    }

    fn set_rf0x8(&self, path: u8) -> Result<()> {
        for _ in 0..30000 {
            self.rf_set(path, 0xef, MASK20, 0x0)?;
            self.rf_set(path, 0x8, MASK20, 0x0)?;
            if self.rf_get(path, 0x8)? == 0x0 {
                break;
            }
        }
        Ok(())
    }

    fn ltec_ready_wait(&self) -> Result<()> {
        let mut j = 0;
        while self.c.r8(0x1703)? & (1 << 5) == 0 && j < 30000 {
            j += 1;
        }
        Ok(())
    }

    fn ltec_read(&self, reg: u16) -> Result<u32> {
        self.w32(0x1700, 0x800f_0000 | u32::from(reg));
        self.ltec_ready_wait()?;
        self.r32(0x1708)
    }

    fn ltec_write(&self, reg: u16, mask: u32, val: u32) -> Result<()> {
        if mask == 0 {
            return Ok(());
        }
        let data = if mask != 0xffff_ffff {
            (self.ltec_read(reg)? & !mask) | (val << mask.trailing_zeros())
        } else {
            val
        };
        self.w32(0x1704, data);
        self.ltec_ready_wait()?;
        self.w32(0x1700, 0xc00f_0000 | u32::from(reg));
        Ok(())
    }

    /// true = failed
    fn check_cal(&self, path: u8, cmd: u8) -> Result<bool> {
        let mut fail = true;
        let mut delay_count = 0u32;
        loop {
            if self.rf_get(path, 0x8)? == 0x12345 {
                fail = if cmd == 0 {
                    false
                } else {
                    self.bb_get(0x1b08, 1 << 26)? != 0
                };
                break;
            }
            sleep_us(10);
            delay_count += 1;
            if delay_count >= 20000 {
                break;
            }
        }
        self.set_rf0x8(path)?;
        Ok(fail)
    }

    fn rxk_gsearch(&mut self, path: u8, step: usize) -> Result<bool> {
        const IQMUX: [u8; 4] = [0x9, 0x12, 0x1b, 0x24];
        let p = u32::from(path);
        if step == RXIQK1 {
            let cmd = 0xf800_0208 | (1 << (p + 4));
            self.ltec_write(0x38, 0xffff, 0x7700)?;
            self.w32(0x1b00, cmd);
            self.w32(0x1b00, cmd + 1);
            sleep_us(10);
            let fail = self.check_cal(path, 1)?;
            self.ltec_write(0x38, 0xffff_ffff, self.tmp_gntwl)?;
            return Ok(fail);
        }
        let Some(mut idx) = IQMUX.iter().position(|&m| m == self.tmp1bcc) else {
            return Ok(true);
        };
        self.w32(0x1b00, 0xf800_0008 | (p << 1));
        self.w32(0x1bcc, u32::from(self.tmp1bcc));
        let cmd = 0xf800_0308 | (1 << (p + 4));
        self.ltec_write(0x38, 0xffff, 0x7700)?;
        self.w32(0x1b00, cmd);
        self.w32(0x1b00, cmd + 1);
        sleep_us(10);
        let _ = self.check_cal(path, 1)?;
        self.ltec_write(0x38, 0xffff_ffff, self.tmp_gntwl)?;
        let rf_reg0 = self.rf_get(path, 0x0)?;
        self.w32(0x1b00, 0xf800_0008 | (p << 1));
        let tmp = (rf_reg0 & 0x1fe0) >> 5;
        self.lna_idx = (tmp >> 5) as u8;
        let bb_idx = tmp & 0x1f;
        let mut fail;
        if bb_idx == 0x1 {
            if self.lna_idx != 0 {
                self.lna_idx -= 1;
            } else if idx != 3 {
                idx += 1;
            } else {
                self.isbnd = true;
            }
            fail = true;
        } else if bb_idx == 0xa {
            if idx != 0 {
                idx -= 1;
            } else if self.lna_idx != 0x7 {
                self.lna_idx += 1;
            } else {
                self.isbnd = true;
            }
            fail = true;
        } else {
            fail = false;
        }
        if self.isbnd {
            fail = false;
        }
        self.tmp1bcc = IQMUX[idx];
        if fail {
            self.w32(0x1b00, 0xf800_0008 | (p << 1));
            let t = (self.r32(0x1b24)? & 0xffff_e3ff) | (u32::from(self.lna_idx) << 10);
            self.w32(0x1b24, t);
        }
        Ok(fail)
    }

    fn lok_one_shot(&mut self, path: u8) -> Result<bool> {
        let cmd = 0xf800_0008 | (1 << (4 + u32::from(path)));
        self.ltec_write(0x38, 0xffff, 0x7700)?;
        self.w32(0x1b00, cmd);
        self.w32(0x1b00, cmd + 1);
        sleep_us(10);
        let notready = self.check_cal(path, 0)?;
        self.ltec_write(0x38, 0xffff_ffff, self.tmp_gntwl)?;
        self.lok_fail[path as usize] = notready;
        Ok(notready)
    }

    fn one_shot(&self, path: u8, idx: usize) -> Result<bool> {
        const IQK_APPLY: [u16; 2] = [0xc94, 0xe94];
        let p = u32::from(path);
        let cmd = match idx {
            TXIQK => 0xf800_0008 | ((self.bw + 4) << 8) | (1 << (p + 4)),
            RXIQK1 => {
                if self.bw == 2 {
                    0xf800_0808 | (1 << (p + 4))
                } else {
                    0xf800_0708 | (1 << (p + 4))
                }
            }
            _ => {
                self.w32(0x1b00, 0xf800_0008 | (p << 1));
                let t = (self.r32(0x1b24)? & 0xffff_e3ff) | (u32::from(self.lna_idx & 0x7) << 10);
                self.w32(0x1b24, t);
                0xf800_0008 | ((self.bw + 9) << 8) | (1 << (p + 4))
            }
        };
        self.ltec_write(0x38, 0xffff, 0x7700)?;
        self.w32(0x1b00, cmd);
        self.w32(0x1b00, cmd + 1);
        sleep_us(10);
        let fail = self.check_cal(path, 1)?;
        self.ltec_write(0x38, 0xffff_ffff, self.tmp_gntwl)?;
        self.w32(0x1b00, 0xf800_0008 | (p << 1));
        if idx == TXIQK && fail {
            self.bb_set(IQK_APPLY[path as usize], 1 << 0, 0x0)?;
        }
        if idx == RXIQK2 {
            self.w32(0x1b38, 0x2000_0000);
            if fail {
                self.bb_set(IQK_APPLY[path as usize], (1 << 11) | (1 << 10), 0x0)?;
            }
        }
        Ok(fail)
    }

    fn rx_iqk_by_path(&mut self, path: u8) -> Result<()> {
        let pi = path as usize;
        match self.rxiqk_step {
            1 => {
                self.rxk1_setting(path)?;
                loop {
                    let fail = self.rxk_gsearch(path, RXIQK1)?;
                    if fail && self.gs_retry[pi][0] < 2 {
                        self.gs_retry[pi][0] += 1;
                    } else if fail {
                        self.rxiqk_fail_code[pi] = 0;
                        self.rxiqk_step = 5;
                        break;
                    } else {
                        self.rxiqk_step += 1;
                        break;
                    }
                }
            }
            2 => {
                self.rxk2_setting(path, true)?;
                self.isbnd = false;
                loop {
                    let fail = self.rxk_gsearch(path, RXIQK2)?;
                    if fail && self.gs_retry[pi][1] < RXIQK_GS_LIMIT {
                        self.gs_retry[pi][1] += 1;
                    } else {
                        self.rxiqk_step += 1;
                        break;
                    }
                }
            }
            3 | 4 => {
                let (k, code) = if self.rxiqk_step == 3 {
                    (RXIQK1, 1)
                } else {
                    (RXIQK2, 2)
                };
                if k == RXIQK1 {
                    self.rxk1_setting(path)?;
                } else {
                    self.rxk2_setting(path, false)?;
                }
                loop {
                    let fail = self.one_shot(path, k)?;
                    if fail && self.retry[pi][k] < 2 {
                        self.retry[pi][k] += 1;
                    } else if fail {
                        self.rxiqk_fail_code[pi] = code;
                        self.rxiqk_step = 5;
                        break;
                    } else {
                        self.rxiqk_step += 1;
                        break;
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn iqk_by_path_subfunction(&mut self, path: u8) -> Result<()> {
        loop {
            self.rx_iqk_by_path(path)?;
            if self.rxiqk_step == 5 {
                self.iqk_step += 1;
                self.rxiqk_step = 1;
                break;
            }
        }
        self.kcount += 1;
        Ok(())
    }

    fn iqk_by_path(&mut self) -> Result<()> {
        loop {
            match self.iqk_step {
                1 | 2 => {
                    let path = (self.iqk_step - 1) as u8;
                    self.lok_setting(path)?;
                    self.lok_one_shot(path)?;
                    self.iqk_step += 1;
                }
                3 | 4 => {
                    let path = (self.iqk_step - 3) as u8;
                    self.txk_setting(path)?;
                    let fail = self.one_shot(path, TXIQK)?;
                    self.kcount += 1;
                    if fail && self.retry[path as usize][TXIQK] < 3 {
                        self.retry[path as usize][TXIQK] += 1;
                    } else {
                        self.iqk_step += 1;
                    }
                }
                5 => self.iqk_by_path_subfunction(0)?,
                6 => self.iqk_by_path_subfunction(1)?,
                _ => {}
            }
            if self.iqk_step == 7 {
                for i in 0..2u32 {
                    self.w32(0x1b00, 0xf800_0008 | (i << 1));
                    self.w32(0x1b2c, 0x7);
                    self.w32(0x1bcc, 0x0);
                    self.w32(0x1b38, 0x2000_0000);
                }
                return Ok(());
            }
        }
    }

    fn start_iqk(&mut self) -> Result<()> {
        for path in 0..2 {
            let tmp = self.rf_get(path, 0x1)? | (1 << 5) | (1 << 0);
            self.rf_set(path, 0x1, MASK20, tmp)?;
        }
        self.iqk_by_path()
    }

    pub fn trigger(&mut self, band2g: bool) -> Result<()> {
        self.band2g = band2g;
        self.bw = 0;
        const MAC_REG: [u16; 2] = [0x520, 0x550];
        const BB_REG: [u16; 21] = [
            0x808, 0x90c, 0xc00, 0xcb0, 0xcb4, 0xcbc, 0xe00, 0xeb0, 0xeb4, 0xebc, 0x1990, 0x9a4,
            0xa04, 0xb00, 0x838, 0xc58, 0xc5c, 0xc6c, 0xe58, 0xe5c, 0xe6c,
        ];
        const RF_REG: [u32; 5] = [0xdf, 0x8f, 0x65, 0x0, 0x1];
        self.w32(0x1b10, 0x8801_1c00); // iqk_init
        self.kcount = 0;
        self.iqk_step = 1;
        self.rxiqk_step = 1;
        self.lok_fail = [true; 2];
        self.rxiqk_fail_code = [0; 2];
        self.retry = [[0; 3]; 2];
        self.gs_retry = [[0; 2]; 2];
        self.tmp_gntwl = self.ltec_read(0x38)?;
        let mac_bk: Vec<u32> = MAC_REG
            .iter()
            .map(|&a| self.r32(a))
            .collect::<Result<_>>()?;
        let bb_bk: Vec<u32> = BB_REG.iter().map(|&a| self.r32(a)).collect::<Result<_>>()?;
        let mut rf_bk = [[0u32; 2]; 5];
        for (i, &a) in RF_REG.iter().enumerate() {
            rf_bk[i] = [self.rf_get(0, a)?, self.rf_get(1, a)?];
        }
        loop {
            self.configure_macbb()?;
            self.afe_setting(true)?;
            self.rfe_setting();
            self.agc_bnd_int();
            self.rf_setting()?;
            self.start_iqk()?;
            self.afe_setting(false)?;
            // restore MAC / BB, then RF
            for (i, &a) in MAC_REG.iter().enumerate() {
                self.w32(a, mac_bk[i]);
            }
            for (i, &a) in BB_REG.iter().enumerate() {
                self.w32(a, bb_bk[i]);
            }
            self.rf_set(0, 0xef, MASK20, 0x0)?;
            self.rf_set(1, 0xef, MASK20, 0x0)?;
            self.rf_set_check(0, 0xdf, rf_bk[0][0] & !(1 << 4))?;
            self.rf_set_check(1, 0xdf, rf_bk[0][1] & !(1 << 4))?;
            for i in 1..5 {
                self.rf_set(0, RF_REG[i], MASK20, rf_bk[i][0])?;
                self.rf_set(1, RF_REG[i], MASK20, rf_bk[i][1])?;
            }
            if self.iqk_step == 7 {
                break;
            }
            self.kcount = 0;
            sleep_ms(50);
        }
        self.rf_set(0, 0xb8, MASK20, 0x00a00)?;
        self.rf_set(0, 0xb8, MASK20, 0x80a00)?;
        log::info!(
            "IQK done: LOK fail A/B {}/{}, TXK retry {}/{}, RXK gain-search retry A {}/{} B {}/{}, one-shot retry A {}/{} B {}/{}",
            self.lok_fail[0],
            self.lok_fail[1],
            self.retry[0][TXIQK],
            self.retry[1][TXIQK],
            self.gs_retry[0][0],
            self.gs_retry[0][1],
            self.gs_retry[1][0],
            self.gs_retry[1][1],
            self.retry[0][RXIQK1],
            self.retry[0][RXIQK2],
            self.retry[1][RXIQK1],
            self.retry[1][RXIQK2]
        );
        Ok(())
    }
}
