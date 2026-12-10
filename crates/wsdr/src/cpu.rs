//! RAM-only code for the 8822B's embedded MIPS16e2 CPU (wifi-sdr `cpu88xx.cpp`). Nothing here touches flash or
//! efuse: a power cycle, or the next bring-up (which downloads the vendor firmware again), undoes it.
//!
//! Image = the vendor firmware's IMEM prologue [0, 0x230) (CP0 / stack set-up that falls through) + our program
//! linked at 0x80000230. The prologue comes from the Realtek firmware file and is checked against a known hash.

use crate::reg::Reg;
use crate::{Error, Result};

const PROLOGUE: usize = 0x230;
const IMEM_OCP: u32 = 0x00_0000;
const DMEM_OCP: u32 = 0x20_0000;
const STAGE_IMEM: u32 = 0x1878_1000;
const STAGE_VERIFY: u32 = 0x1878_8000;
const STAGE_DMEM: u32 = 0x1878_F000;
const MAX_IMAGE: usize = 0x7000;
/// FNV-1a 64 of IMEM[0, 0x230) of the 8822B NIC firmware (identical in every build wifi-sdr examined).
const PROLOGUE_FNV: u64 = 0x51e7_eb70_efe1_3d14;

pub fn fnv1a(p: &[u8]) -> u64 {
    p.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, &b| {
        (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

/// The prologue from a Realtek 8822B firmware image (the file rtl8822b downloads).
pub fn vendor_prologue(fw: &[u8]) -> Result<Vec<u8>> {
    let le32 = |o: usize| u32::from_le_bytes(fw[o..o + 4].try_into().unwrap()) as usize;
    if fw.len() < 64 || u16::from_le_bytes([fw[0], fw[1]]) != 0x8822 {
        return Err(Error::Chip(
            "8822B firmware image missing or invalid".into(),
        ));
    }
    let imem_off = 64 + le32(0x24) + 8;
    if imem_off + PROLOGUE > fw.len() {
        return Err(Error::Chip("8822B firmware image too short".into()));
    }
    let v = fw[imem_off..imem_off + PROLOGUE].to_vec();
    if fnv1a(&v) != PROLOGUE_FNV {
        return Err(Error::Chip(
            "8822B IMEM prologue differs from the validated build; refusing to splice".into(),
        ));
    }
    Ok(v)
}

pub fn halt(r: &Reg) -> Result<()> {
    r.m8(0x0003, 0x04, 0x00)?; // SYS_FUNC_EN+1 [2]: CPU enable
    r.m8(0x001D, 0x01, 0x00) // [0]: CPU clock / IO enable
}

/// Halts the CPU, platform-resets it, loads prologue + `prog` into IMEM and verifies the read-back.
pub fn load(r: &Reg, prologue: &[u8], prog: &[u8]) -> Result<()> {
    let mut img = prologue.to_vec();
    img.extend_from_slice(prog);
    img.resize((img.len() + 7) & !7, 0);
    if img.len() > MAX_IMAGE {
        return Err(Error::Chip("on-chip program too large".into()));
    }
    halt(r)?;
    // platform reset (halmac pltfm_reset_88xx; the 0x09 toggle is 8822B-specific)
    r.m8(0x1082, 0x01, 0x00)?;
    r.m8(0x0009, 0x40, 0x00)?;
    r.m8(0x1082, 0x01, 0x01)?;
    r.m8(0x0009, 0x40, 0x40)?;
    r.w32(0x1080, r.r32(0x1080)? | 0x10100)?; // WL_PLATFORM_RST | DDMA_EN
    r.w16(0x0080, (r.r16(0x0080)? & 0x3800) | 1)?; // FWDL_EN
    r.sram_write(STAGE_IMEM, &img)?;
    r.ddma(STAGE_IMEM, IMEM_OCP, img.len() as u32)?;
    r.ddma(IMEM_OCP, STAGE_VERIFY, img.len() as u32)?;
    let mut back = vec![0u8; img.len()];
    r.sram_read(STAGE_VERIFY, &mut back)?;
    if back != img {
        return Err(Error::Chip(
            "IMEM read-back mismatch after the DDMA load".into(),
        ));
    }
    Ok(())
}

pub fn start(r: &Reg) -> Result<()> {
    // FW_DW_RDY | IMEM / DMEM DW_OK + CHKSUM_OK (host-forged, as halmac does), FWDL_EN cleared
    r.w16(0x0080, (r.r16(0x0080)? & 0x3800) | 0x4078)?;
    r.m8(0x001D, 0x01, 0x01)?;
    r.m8(0x0003, 0x04, 0x04)
}

pub fn dmem_write(r: &Reg, off: u32, buf: &[u8]) -> Result<()> {
    assert!((off as usize | buf.len()) & 3 == 0, "dmem_write alignment");
    r.sram_write(STAGE_DMEM, buf)?;
    r.ddma(STAGE_DMEM, DMEM_OCP + off, buf.len() as u32)
}

pub fn dmem_read(r: &Reg, off: u32, buf: &mut [u8]) -> Result<()> {
    assert!((off as usize | buf.len()) & 3 == 0, "dmem_read alignment");
    r.ddma(DMEM_OCP + off, STAGE_DMEM, buf.len() as u32)?;
    r.sram_read(STAGE_DMEM, buf)
}
