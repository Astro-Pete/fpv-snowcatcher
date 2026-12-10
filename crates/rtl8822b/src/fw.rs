//! Firmware download (devourer `HalmacJaguar2Fw.cpp`): the image goes page by page into the TX FIFO's reserved
//! pages over bulk OUT, then the chip's DMA copies each page to the CPU's DMEM / IMEM; then the CPU starts.
//!
//! The firmware is Realtek's (not GPL) and is loaded at runtime: see firmware/README.md and
//! scripts/extract-firmware.py.

use crate::chip::{Chip, Error, Result, sleep_us};
use crate::mac::{
    RSVD_BOUNDARY, TXDESC_SIZE, txdesc_bmc, txdesc_checksum, txdesc_disqselseq, txdesc_en_hwseq,
    txdesc_offset, txdesc_pkt_offset, txdesc_pktsize, txdesc_qsel,
};
use std::path::{Path, PathBuf};

const REG_SYS_FUNC_EN: u16 = 0x0002;
const REG_SYS_CLK_CTRL: u16 = 0x0008;
const REG_RSV_CTRL: u16 = 0x001C;
const REG_MCUFW_CTRL: u16 = 0x0080;
const REG_CR: u16 = 0x0100;
const REG_TXDMA_PQ_MAP: u16 = 0x010C;
const REG_TXDMA_STATUS: u16 = 0x0210;
const REG_RQPN_CTRL_2: u16 = 0x022C;
const REG_FIFOPAGE_INFO_1: u16 = 0x0230;
const REG_FIFOPAGE_CTRL_2: u16 = 0x0204;
const REG_FWHW_TXQ_CTRL: u16 = 0x0420;
const REG_BCN_CTRL: u16 = 0x0550;
const REG_CPU_DMEM_CON: u16 = 0x1080;
const REG_FW_DBG7: u16 = 0x10FC;
const REG_DDMA_CH0SA: u16 = 0x1200;
const REG_DDMA_CH0DA: u16 = 0x1204;
const REG_DDMA_CH0CTRL: u16 = 0x1208;
const REG_H2CQ_CSR: u16 = 0x1330;

const BIT_HCI_TXDMA_EN: u8 = 1 << 0;
const BIT_TXDMA_EN: u8 = 1 << 2;
const BIT_FW_DW_RDY: u16 = 1 << 14;
const BIT_DDMACH0_CHKSUM_CONT: u32 = 1 << 24;
const BIT_DDMACH0_RESET_CHKSUM_STS: u32 = 1 << 25;
const BIT_DDMACH0_CHKSUM_STS: u32 = 1 << 27;
const BIT_DDMACH0_CHKSUM_EN: u32 = 1 << 29;
const BIT_DDMACH0_OWN: u32 = 1 << 31;
const BIT_MASK_DDMACH0_DLEN: u32 = 0x3ffff;
const BIT_IMEM_DW_OK: u8 = 1 << 3;
const BIT_IMEM_CHKSUM_OK: u8 = 1 << 4;
const BIT_DMEM_DW_OK: u8 = 1 << 5;
const BIT_DMEM_CHKSUM_OK: u8 = 1 << 6;
const HALMAC_DMA_MAPPING_HIGH: u8 = 3;
const OCPBASE_TXBUF_88XX: u32 = 0x1878_0000;
const OCPBASE_DMEM_88XX: u32 = 0x0020_0000;
const DDMA_POLLING_COUNT: u32 = 1000;
const TX_DESC_SIZE_88XX: u32 = 48;
const ILLEGAL_KEY_GROUP: u32 = 0xFAAA_AA00;
const QSEL_BEACON: u32 = 0x10;

const HDR_SIZE: usize = 64;
const HDR_CHKSUM_SIZE: u32 = 8;
const HDR_MEM_USAGE: usize = 24;
const HDR_DMEM_ADDR: usize = 32;
const HDR_DMEM_SIZE: usize = 36;
const HDR_IMEM_SIZE: usize = 48;
const HDR_EMEM_SIZE: usize = 52;
const HDR_EMEM_ADDR: usize = 56;
const HDR_IMEM_ADDR: usize = 60;

const DLFW_PKT_SIZE: u32 = 4096;

/// Where to look for `rtw8822b_fw.bin`: `$RTL8822B_FIRMWARE`, then `firmware/` under the current directory and
/// next to the executable (and its parents, for `target/debug`).
pub fn find_firmware() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("RTL8822B_FIRMWARE") {
        return Some(PathBuf::from(p));
    }
    let name = Path::new("firmware").join("rtw8822b_fw.bin");
    let mut dirs = vec![std::env::current_dir().ok()];
    if let Ok(exe) = std::env::current_exe() {
        // a macOS app bundle: Contents/MacOS/<exe> -> Contents/Resources/firmware/
        if let Some(contents) = exe.parent().and_then(Path::parent) {
            dirs.push(Some(contents.join("Resources")));
        }
        dirs.extend(
            exe.ancestors()
                .skip(1)
                .take(4)
                .map(|d| Some(d.to_path_buf())),
        );
    }
    dirs.into_iter()
        .flatten()
        .map(|d| d.join(&name))
        .find(|p| p.exists())
}

fn le32(b: &[u8], off: usize) -> u32 {
    u32::from_le_bytes(b[off..off + 4].try_into().unwrap())
}

pub struct Firmware<'a> {
    c: &'a Chip,
    /// Packet offset added to the last page (bulk OUT lengths that are multiples of 512 get 8 bytes extra).
    last_pkt_offset: u32,
    rsvd_boundary: u16,
}

impl<'a> Firmware<'a> {
    pub fn new(c: &'a Chip) -> Self {
        // download happens before queue init: the boundary is page 0 here
        Firmware {
            c,
            last_pkt_offset: 0,
            rsvd_boundary: 0,
        }
    }

    pub fn with_rsvd_boundary(mut self) -> Self {
        self.rsvd_boundary = RSVD_BOUNDARY;
        self
    }

    fn check_size(fw: &[u8]) -> Result<()> {
        if fw.len() < HDR_SIZE {
            return Err(Error::Firmware("smaller than its header".into()));
        }
        let dmem = le32(fw, HDR_DMEM_SIZE) + HDR_CHKSUM_SIZE;
        let imem = le32(fw, HDR_IMEM_SIZE) + HDR_CHKSUM_SIZE;
        let emem = if fw[HDR_MEM_USAGE] & (1 << 4) != 0 {
            le32(fw, HDR_EMEM_SIZE) + HDR_CHKSUM_SIZE
        } else {
            0
        };
        let real = HDR_SIZE as u32 + dmem + imem + emem;
        if fw.len() as u32 != real {
            return Err(Error::Firmware(format!(
                "size {} != {real} from its header",
                fw.len()
            )));
        }
        Ok(())
    }

    fn wlan_cpu_en(&self, enable: bool) -> Result<()> {
        let c = self.c;
        if enable {
            c.m8(REG_RSV_CTRL + 1, 0, 0x1)?;
            c.m8(REG_SYS_FUNC_EN + 1, 0, 1 << 2)?;
        } else {
            c.m8(REG_SYS_FUNC_EN + 1, 1 << 2, 0)?;
            c.m8(REG_RSV_CTRL + 1, 0x1, 0)?;
        }
        Ok(())
    }

    fn pltfm_reset(&self) -> Result<()> {
        let c = self.c;
        c.m8(REG_CPU_DMEM_CON + 2, 0x1, 0)?;
        c.m8(REG_SYS_CLK_CTRL + 1, 1 << 6, 0)?;
        c.m8(REG_CPU_DMEM_CON + 2, 0, 0x1)?;
        c.m8(REG_SYS_CLK_CTRL + 1, 0, 1 << 6)?;
        Ok(())
    }

    fn ltecoex_wait(&self) -> Result<bool> {
        let mut cnt = 10000u32;
        while self.c.r8(0x1700 + 3)? & (1 << 5) == 0 {
            if cnt == 0 {
                return Ok(false);
            }
            cnt -= 1;
            sleep_us(50);
        }
        Ok(true)
    }

    fn ltecoex_read(&self, offset: u16) -> Result<u32> {
        if !self.ltecoex_wait()? {
            log::error!("DLFW: ltecoex not ready (read)");
            return Ok(0);
        }
        self.c.w32(0x1700, 0x800F_0000 | u32::from(offset));
        self.c.r32(0x1708)
    }

    fn ltecoex_write(&self, offset: u16, val: u32) -> Result<()> {
        if !self.ltecoex_wait()? {
            log::error!("DLFW: ltecoex not ready (write)");
            return Ok(());
        }
        self.c.w32(0x1704, val);
        self.c.w32(0x1700, 0xC00F_0000 | u32::from(offset));
        Ok(())
    }

    fn iddma_en(&self, src: u32, dest: u32, ctrl: u32) -> Result<bool> {
        let c = self.c;
        c.w32(REG_DDMA_CH0SA, src);
        c.w32(REG_DDMA_CH0DA, dest);
        c.w32(REG_DDMA_CH0CTRL, ctrl);
        let mut cnt = DDMA_POLLING_COUNT;
        while c.r32(REG_DDMA_CH0CTRL)? & BIT_DDMACH0_OWN != 0 {
            cnt -= 1;
            if cnt == 0 {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn iddma_dlfw(&self, src: u32, dest: u32, len: u32, first: bool) -> Result<()> {
        let c = self.c;
        let mut cnt = DDMA_POLLING_COUNT;
        while c.r32(REG_DDMA_CH0CTRL)? & BIT_DDMACH0_OWN != 0 {
            cnt -= 1;
            if cnt == 0 {
                return Err(Error::Firmware("DMA channel 0 not ready".into()));
            }
        }
        let mut ctrl = BIT_DDMACH0_CHKSUM_EN | BIT_DDMACH0_OWN | (len & BIT_MASK_DDMACH0_DLEN);
        if !first {
            ctrl |= BIT_DDMACH0_CHKSUM_CONT;
        }
        if !self.iddma_en(src, dest, ctrl)? {
            return Err(Error::Firmware("DMA copy did not finish".into()));
        }
        Ok(())
    }

    fn check_chksum(&self, mem_addr: u32) -> Result<()> {
        let c = self.c;
        let mut fw_ctrl = c.r8(REG_MCUFW_CTRL)?;
        let imem = mem_addr < OCPBASE_DMEM_88XX;
        if c.r32(REG_DDMA_CH0CTRL)? & BIT_DDMACH0_CHKSUM_STS != 0 {
            if imem {
                fw_ctrl = (fw_ctrl | BIT_IMEM_DW_OK) & !BIT_IMEM_CHKSUM_OK;
            } else {
                fw_ctrl = (fw_ctrl | BIT_DMEM_DW_OK) & !BIT_DMEM_CHKSUM_OK;
            }
            c.w8(REG_MCUFW_CTRL, fw_ctrl);
            return Err(Error::Firmware("checksum failed".into()));
        }
        fw_ctrl |= if imem {
            BIT_IMEM_DW_OK | BIT_IMEM_CHKSUM_OK
        } else {
            BIT_DMEM_DW_OK | BIT_DMEM_CHKSUM_OK
        };
        c.w8(REG_MCUFW_CTRL, fw_ctrl);
        Ok(())
    }

    /// One chunk into the reserved pages at `pg_addr` (devourer `send_fw_page`; also the beacon / rsvd-page path).
    pub fn send_page(&mut self, pg_addr: u16, chunk: &[u8], beacon_desc: bool) -> Result<bool> {
        let c = self.c;
        if chunk.is_empty() {
            return Ok(false);
        }
        c.w16(REG_FIFOPAGE_CTRL_2, (pg_addr & 0xfff) | (1 << 15));
        let cr1 = c.r8(REG_CR + 1)?;
        c.w8(REG_CR + 1, cr1 | 0x1);
        let txq2 = c.r8(REG_FWHW_TXQ_CTRL + 2)?;
        if !beacon_desc {
            c.w8(REG_FWHW_TXQ_CTRL + 2, txq2 & !(1 << 6));
        }
        const PACKET_OFFSET_SZ: usize = 8;
        let mut len = TXDESC_SIZE + chunk.len();
        let add_pkt_offset = len.is_multiple_of(512);
        if add_pkt_offset {
            len += PACKET_OFFSET_SZ;
        }
        self.last_pkt_offset = if add_pkt_offset {
            PACKET_OFFSET_SZ as u32
        } else {
            0
        };
        let mut frame = vec![0u8; len];
        txdesc_pktsize(&mut frame, chunk.len() as u32);
        if add_pkt_offset {
            frame[TXDESC_SIZE + PACKET_OFFSET_SZ..].copy_from_slice(chunk);
            txdesc_offset(&mut frame, (TXDESC_SIZE + PACKET_OFFSET_SZ) as u32);
            txdesc_pkt_offset(&mut frame, 1);
        } else {
            frame[TXDESC_SIZE..].copy_from_slice(chunk);
            txdesc_offset(&mut frame, TXDESC_SIZE as u32);
        }
        txdesc_qsel(&mut frame, QSEL_BEACON);
        if beacon_desc {
            txdesc_bmc(&mut frame, 1);
            txdesc_en_hwseq(&mut frame, 1);
            txdesc_disqselseq(&mut frame, 1);
        }
        txdesc_checksum(&mut frame);
        let sent = c.usb.bulk_write(c.usb.first_bulk_out_ep(), &frame);
        let mut status = sent;
        if sent {
            let mut cnt = 1000;
            while c.r8(REG_FIFOPAGE_CTRL_2 + 1)? & (1 << 7) == 0 {
                cnt -= 1;
                if cnt == 0 {
                    log::error!(
                        "DLFW: reserved page {pg_addr} ({} bytes): no valid flag",
                        chunk.len()
                    );
                    status = false;
                    break;
                }
                sleep_us(10);
            }
        } else {
            log::error!("DLFW: reserved-page bulk OUT failed");
        }
        c.w16(REG_FIFOPAGE_CTRL_2, self.rsvd_boundary | (1 << 15));
        c.w8(REG_FWHW_TXQ_CTRL + 2, txq2);
        c.w8(REG_CR + 1, cr1);
        Ok(status)
    }

    #[allow(clippy::wrong_self_convention)]
    fn to_mem(&mut self, fw: &[u8], src: u32, dest: u32, size: u32) -> Result<()> {
        self.c
            .m32(REG_DDMA_CH0CTRL, 0, BIT_DDMACH0_RESET_CHKSUM_STS)?;
        let (mut off, mut residue, mut first) = (0u32, size, true);
        while residue != 0 {
            let pkt = residue.min(DLFW_PKT_SIZE);
            if !self.send_page(
                (src >> 7) as u16,
                &fw[off as usize..(off + pkt) as usize],
                false,
            )? {
                return Err(Error::Firmware("page download failed".into()));
            }
            self.iddma_dlfw(
                OCPBASE_TXBUF_88XX + src + TX_DESC_SIZE_88XX + self.last_pkt_offset,
                dest + off,
                pkt,
                first,
            )?;
            first = false;
            off += pkt;
            residue -= pkt;
        }
        self.check_chksum(dest)
    }

    fn start(&mut self, fw: &[u8]) -> Result<()> {
        let dmem = le32(fw, HDR_DMEM_SIZE) + HDR_CHKSUM_SIZE;
        let imem = le32(fw, HDR_IMEM_SIZE) + HDR_CHKSUM_SIZE;
        let emem = if fw[HDR_MEM_USAGE] & (1 << 4) != 0 {
            le32(fw, HDR_EMEM_SIZE) + HDR_CHKSUM_SIZE
        } else {
            0
        };
        let v16 = (self.c.r16(REG_MCUFW_CTRL)? & 0x3800) | 0x1;
        self.c.w16(REG_MCUFW_CTRL, v16);
        let body = &fw[HDR_SIZE..];
        self.to_mem(body, 0, le32(fw, HDR_DMEM_ADDR) & !(1 << 31), dmem)?;
        self.to_mem(
            &body[dmem as usize..],
            0,
            le32(fw, HDR_IMEM_ADDR) & !(1 << 31),
            imem,
        )?;
        if emem != 0 {
            self.to_mem(
                &body[(dmem + imem) as usize..],
                0,
                le32(fw, HDR_EMEM_ADDR) & !(1 << 31),
                emem,
            )?;
        }
        Ok(())
    }

    fn end_flow(&self) -> Result<()> {
        let c = self.c;
        c.w32(REG_TXDMA_STATUS, 1 << 2);
        let fw_ctrl = c.r16(REG_MCUFW_CTRL)?;
        if fw_ctrl & 0x50 != 0x50 {
            return Err(Error::Firmware(format!(
                "IMEM/DMEM checksum not ready (0x{fw_ctrl:04x})"
            )));
        }
        c.w16(REG_MCUFW_CTRL, (fw_ctrl | BIT_FW_DW_RDY) & !0x1);
        self.wlan_cpu_en(true)?;
        log::info!("DLFW: download ok, CPU started, waiting for the firmware");
        let mut cnt = 5000;
        while c.r16(REG_MCUFW_CTRL)? != 0xC078 {
            if cnt == 0 {
                if c.r32(REG_FW_DBG7)? & 0xFFFF_FF00 == ILLEGAL_KEY_GROUP {
                    log::error!("DLFW: illegal key");
                }
                return Err(Error::Firmware("not ready (0x80 != 0xC078)".into()));
            }
            cnt -= 1;
            sleep_us(50);
        }
        log::info!("DLFW: firmware ready (0x80 = 0xC078)");
        Ok(())
    }

    /// devourer `download_firmware`: one attempt.
    pub fn download(&mut self, fw: &[u8]) -> Result<()> {
        let c = self.c;
        Self::check_size(fw)?;
        let lte_coex_backup = self.ltecoex_read(0x38)?;
        self.wlan_cpu_en(false)?;
        // registers changed for the download, restored after it: (register, width, value)
        let mut bk: Vec<(u16, u8, u32)> = Vec::with_capacity(6);
        bk.push((
            REG_TXDMA_PQ_MAP + 1,
            1,
            u32::from(c.r8(REG_TXDMA_PQ_MAP + 1)?),
        ));
        c.w8(REG_TXDMA_PQ_MAP + 1, HALMAC_DMA_MAPPING_HIGH << 6);
        bk.push((REG_CR, 1, u32::from(c.r8(REG_CR)?)));
        bk.push((REG_H2CQ_CSR, 4, 1 << 31));
        c.w8(REG_CR, BIT_HCI_TXDMA_EN | BIT_TXDMA_EN);
        c.w32(REG_H2CQ_CSR, 1 << 31);
        bk.push((
            REG_FIFOPAGE_INFO_1,
            2,
            u32::from(c.r16(REG_FIFOPAGE_INFO_1)?),
        ));
        let rqpn = c.r32(REG_RQPN_CTRL_2)? | (1 << 31);
        bk.push((REG_RQPN_CTRL_2, 4, rqpn));
        c.w16(REG_FIFOPAGE_INFO_1, 0x200);
        c.w32(REG_RQPN_CTRL_2, rqpn);
        let bcn = c.r8(REG_BCN_CTRL)?;
        bk.push((REG_BCN_CTRL, 1, u32::from(bcn)));
        c.w8(REG_BCN_CTRL, (bcn & !(1 << 3)) | (1 << 4));
        self.pltfm_reset()?;
        let r = self.start(fw);
        for &(reg, len, val) in &bk {
            match len {
                1 => c.w8(reg, val as u8),
                2 => c.w16(reg, val as u16),
                _ => c.w32(reg, val),
            }
        }
        let r = r.and_then(|()| self.end_flow());
        if let Err(e) = r {
            c.m8(REG_MCUFW_CTRL, 0x1, 0)?;
            c.m8(REG_SYS_FUNC_EN + 1, 0, 1 << 2)?;
            self.ltecoex_write(0x38, lte_coex_backup)?;
            return Err(e);
        }
        self.ltecoex_write(0x38, lte_coex_backup)
    }
}
