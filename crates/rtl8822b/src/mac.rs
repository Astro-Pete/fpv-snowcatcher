//! MAC init (devourer `HalmacJaguar2MacInit.cpp`, 8822B over USB) and the TX descriptor fields it and the
//! firmware download use (`FrameParserJaguar2.h`).

use crate::chip::{Chip, Error, Result, sleep_ms, sleep_us};

// registers
const REG_SYS_FUNC_EN: u16 = 0x0002;
const REG_RSV_CTRL: u16 = 0x001C;
const REG_RF_CTRL: u16 = 0x001F;
const REG_GPIO_MUXCFG: u16 = 0x0040;
const REG_LED_CFG: u16 = 0x004C;
const REG_PAD_CTRL1: u16 = 0x0064;
pub(crate) const REG_SYS_CFG2: u16 = 0x00FC;
const REG_WLRF1: u16 = 0x00EC;
const REG_MCUFW_CTRL: u16 = 0x0080;
const REG_ANAPAR_MAC_0: u16 = 0x1018;
const REG_CPU_DMEM_CON: u16 = 0x1080;
const REG_CR: u16 = 0x0100;
const REG_TXDMA_PQ_MAP: u16 = 0x010C;
const REG_RXFF_BNDY: u16 = 0x011C;
const REG_FIFOPAGE_CTRL_2: u16 = 0x0204;
const REG_AUTO_LLT_V1: u16 = 0x0208;
const REG_TXDMA_OFFSET_CHK: u16 = 0x020C;
const REG_RQPN_CTRL_2: u16 = 0x022C;
const REG_FIFOPAGE_INFO_1: u16 = 0x0230;
const REG_FIFOPAGE_INFO_2: u16 = 0x0234;
const REG_FIFOPAGE_INFO_3: u16 = 0x0238;
const REG_FIFOPAGE_INFO_4: u16 = 0x023C;
const REG_FIFOPAGE_INFO_5: u16 = 0x0240;
pub(crate) const REG_H2C_HEAD: u16 = 0x0244;
const REG_H2C_TAIL: u16 = 0x0248;
pub(crate) const REG_H2C_READ_ADDR: u16 = 0x024C;
const REG_H2C_INFO: u16 = 0x0254;
const REG_FWFF_CTRL: u16 = 0x029C;
const REG_FWFF_PKT_INFO: u16 = 0x02A0;
const REG_FWHW_TXQ_CTRL: u16 = 0x0420;
const REG_BCNQ_BDNY_V1: u16 = 0x0424;
const REG_BCNQ1_BDNY_V1: u16 = 0x0456;
const REG_WMAC_FWPKT_CR: u16 = 0x0601;
const REG_WMAC_CSIDMA_CFG: u16 = 0x169C;
const REG_H2CQ_CSR: u16 = 0x1330;
const REG_SW_AMPDU_BURST_MODE_CTRL: u16 = 0x04BC;
const REG_AMPDU_MAX_TIME_V1: u16 = 0x0455;
const REG_TX_HANG_CTRL: u16 = 0x045E;
const REG_PROT_MODE_CTRL: u16 = 0x04C8;
const REG_BAR_MODE_CTRL: u16 = 0x04CC;
const REG_FAST_EDCA_VOVI_SETTING: u16 = 0x1448;
const REG_FAST_EDCA_BEBK_SETTING: u16 = 0x144C;
const REG_INIRTS_RATE_SEL: u16 = 0x0480;
const REG_TIMER0_SRC_SEL: u16 = 0x05B4;
const REG_TXPAUSE: u16 = 0x0522;
const REG_SLOT: u16 = 0x051B;
const REG_PIFS: u16 = 0x0512;
const REG_SIFS: u16 = 0x0514;
const REG_EDCA_VO_PARAM: u16 = 0x0500;
const REG_EDCA_VI_PARAM: u16 = 0x0504;
const REG_RD_NAV_NXT: u16 = 0x0544;
const REG_RXTSF_OFFSET_CCK: u16 = 0x055E;
const REG_BCN_CTRL: u16 = 0x0550;
const REG_TBTT_PROHIBIT: u16 = 0x0540;
const REG_DRVERLYINT: u16 = 0x0558;
const REG_BCNDMATIM: u16 = 0x0559;
const REG_TX_PTCL_CTRL: u16 = 0x0520;
const REG_RXFLTMAP0: u16 = 0x06A0;
const REG_RXFLTMAP2: u16 = 0x06A4;
const REG_RCR: u16 = 0x0608;
const REG_RX_PKT_LIMIT: u16 = 0x060C;
const REG_TCR: u16 = 0x0604;
const REG_WMAC_TRXPTCL_CTL: u16 = 0x0668;
const REG_SND_PTCL_CTRL: u16 = 0x0718;
const REG_WMAC_OPTION_FUNCTION: u16 = 0x07D0;
const REG_RXDMA_MODE: u16 = 0x0290;
const REG_USB_USBSTAT: u16 = 0xFE11;

const SYS_FUNC_EN_VAL: u8 = 0xD8;
const CHIP_VER_B_CUT: u8 = 1;
const MAC_TRX_ENABLE: u8 = 0xFF;
const BIT_FWEN: u8 = 0x80;
const BIT_AUTO_INIT_LLT_V1: u8 = 0x01;
const BLK_DESC_NUM: u8 = 0x3;

// FIFO plan (8822B)
const TX_FIFO_SIZE: u32 = 262_144;
const RX_FIFO_SIZE: u32 = 24_576;
const TX_PAGE_SHIFT: u32 = 7; // 128-byte pages
const C2H_PKT_BUF: u32 = 256;
pub(crate) const RSVD_PG_DRV_NUM: u16 = 16;
const RSVD_PG_H2C_EXTRAINFO_NUM: u16 = 24;
const RSVD_PG_H2C_STATICINFO_NUM: u16 = 8;
const RSVD_PG_H2CQ_NUM: u16 = 8;
const RSVD_PG_CPU_INSTRUCTION_NUM: u16 = 0;
const RSVD_PG_FW_TXBUF_NUM: u16 = 4;
const RSVD_PG_CSIBUF_NUM: u16 = 50;
const PG_HQ: u16 = 64;
const PG_NQ: u16 = 64;
const PG_LQ: u16 = 64;
const PG_EXQ: u16 = 0;
const PG_GAP: u16 = 1;

const TX_FIFO_PG_NUM: u16 = (TX_FIFO_SIZE >> TX_PAGE_SHIFT) as u16; // 2048
const RSVD_PG_NUM: u16 = RSVD_PG_DRV_NUM
    + RSVD_PG_H2C_EXTRAINFO_NUM
    + RSVD_PG_H2C_STATICINFO_NUM
    + RSVD_PG_H2CQ_NUM
    + RSVD_PG_CPU_INSTRUCTION_NUM
    + RSVD_PG_FW_TXBUF_NUM
    + RSVD_PG_CSIBUF_NUM; // 110
/// First reserved page: the boundary between the TX queues and the reserved pages.
pub const RSVD_BOUNDARY: u16 = TX_FIFO_PG_NUM - RSVD_PG_NUM; // 1938

// ---- TX descriptor (48 bytes) ----

pub const TXDESC_SIZE: usize = 48;

fn set_bits(d: &mut [u8], off: usize, shift: u32, len: u32, v: u32) {
    let mut w = u32::from_le_bytes(d[off..off + 4].try_into().unwrap());
    let mask = (if len == 32 {
        u32::MAX
    } else {
        (1u32 << len) - 1
    }) << shift;
    w = (w & !mask) | ((v << shift) & mask);
    d[off..off + 4].copy_from_slice(&w.to_le_bytes());
}

pub(crate) fn txdesc_pktsize(d: &mut [u8], v: u32) {
    set_bits(d, 0x00, 0, 16, v);
}
pub(crate) fn txdesc_offset(d: &mut [u8], v: u32) {
    set_bits(d, 0x00, 16, 8, v);
}
pub(crate) fn txdesc_bmc(d: &mut [u8], v: u32) {
    set_bits(d, 0x00, 24, 1, v);
}
pub(crate) fn txdesc_qsel(d: &mut [u8], v: u32) {
    set_bits(d, 0x04, 8, 5, v);
}
pub(crate) fn txdesc_pkt_offset(d: &mut [u8], v: u32) {
    set_bits(d, 0x04, 24, 5, v);
}
pub(crate) fn txdesc_en_hwseq(d: &mut [u8], v: u32) {
    set_bits(d, 0x20, 15, 1, v);
}
pub(crate) fn txdesc_disqselseq(d: &mut [u8], v: u32) {
    set_bits(d, 0x00, 31, 1, v);
}

/// `cal_txdesc_chksum_8822b`: XOR of the first 32 bytes as 16-bit words, into dword 7 bits 0..15.
pub(crate) fn txdesc_checksum(d: &mut [u8]) {
    set_bits(d, 0x1C, 0, 16, 0);
    let le16 = |w: usize| u16::from_le_bytes([d[2 * w], d[2 * w + 1]]);
    let mut c = 0u16;
    for i in 0..8 {
        c ^= le16(2 * i) ^ le16(2 * i + 1);
    }
    set_bits(d, 0x1C, 0, 16, u32::from(c));
}

pub struct MacInit {
    h2c_seq: u8,
}

impl MacInit {
    pub fn new() -> Self {
        MacInit { h2c_seq: 0 }
    }

    pub fn next_h2c_seq(&mut self) -> u8 {
        let s = self.h2c_seq;
        self.h2c_seq = self.h2c_seq.wrapping_add(1);
        s
    }

    pub fn enable_bb_rf(&self, c: &Chip, enable: bool) -> Result<()> {
        if enable {
            c.m8(REG_SYS_FUNC_EN, 0, 0x03)?;
            c.m8(REG_RF_CTRL, 0, 0x07)?;
            c.m32(REG_WLRF1, 0, 0x7 << 24)?;
        } else {
            c.m8(REG_SYS_FUNC_EN, 0x03, 0)?;
            c.m8(REG_RF_CTRL, 0x07, 0)?;
            c.m32(REG_WLRF1, 0x7 << 24, 0)?;
        }
        Ok(())
    }

    pub fn pre_init_system_cfg(&self, c: &Chip) -> Result<()> {
        c.w8(REG_RSV_CTRL, 0);
        // USB: REG_SYS_CFG2+3 == 0x20 workaround
        if c.r8(REG_SYS_CFG2 + 3)? == 0x20 {
            c.m8(0xFE5B, 0, 1 << 4)?;
        }
        // pinmux
        c.m32(REG_PAD_CTRL1, (1 << 28) | (1 << 29), (1 << 28) | (1 << 29))?;
        c.m32(REG_LED_CFG, (1 << 25) | (1 << 26), 0)?;
        c.m32(REG_GPIO_MUXCFG, 1 << 2, 1 << 2)?;
        self.enable_bb_rf(c, false)?;
        log::info!("pre_init_system_cfg done");
        Ok(())
    }

    pub fn init_system_cfg(&self, c: &Chip, cut: u8) -> Result<()> {
        // 8822B: only BIT_WL_PLATFORM_RST in REG_CPU_DMEM_CON (DDMA_EN wedges the DLFW rsvd-page TX FIFO)
        c.m32(REG_CPU_DMEM_CON, 0, 1 << 16)?;
        c.m8(REG_SYS_FUNC_EN + 1, 0, SYS_FUNC_EN_VAL)?;
        // disable boot-from-flash
        let tmp = c.r32(REG_MCUFW_CTRL)?;
        if tmp & (1 << 20) != 0 {
            c.w32(REG_MCUFW_CTRL, tmp & !(1 << 20));
            c.m32(REG_GPIO_MUXCFG, 1 << 19, 0)?;
        }
        if cut == CHIP_VER_B_CUT {
            c.m8(REG_ANAPAR_MAC_0, 0x07, 0)?;
        }
        log::info!("init_system_cfg done (cut {cut})");
        Ok(())
    }

    fn init_trx_cfg(&self, c: &Chip) -> Result<()> {
        // VO/VI -> NQ, BE/BK -> LQ, MG/HI -> HQ
        let pqmap: u16 = (3 << 14) | (3 << 12) | (1 << 10) | (1 << 8) | (2 << 6) | (2 << 4);
        c.w16(REG_TXDMA_PQ_MAP, pqmap);
        let en_fwff = c.r8(REG_WMAC_FWPKT_CR)? & BIT_FWEN;
        if en_fwff != 0 {
            c.m8(REG_WMAC_FWPKT_CR, BIT_FWEN, 0)?;
        }
        c.w8(REG_CR, 0);
        let v = c.r16(REG_FWFF_PKT_INFO)?;
        c.w16(REG_FWFF_CTRL, v);
        c.w8(REG_CR, MAC_TRX_ENABLE);
        if en_fwff != 0 {
            c.m8(REG_WMAC_FWPKT_CR, 0, BIT_FWEN)?;
        }
        c.w32(REG_H2CQ_CSR, 1 << 31);
        self.priority_queue_cfg(c)?;
        self.init_h2c(c)
    }

    fn priority_queue_cfg(&self, c: &Chip) -> Result<()> {
        let acq_pg_num = TX_FIFO_PG_NUM - RSVD_PG_NUM;
        let rsvd_boundary = acq_pg_num;
        let rsvd_csibuf_addr = TX_FIFO_PG_NUM - RSVD_PG_CSIBUF_NUM;
        let pub_pg = acq_pg_num - PG_HQ - PG_NQ - PG_LQ - PG_EXQ - PG_GAP;
        c.w16(REG_FIFOPAGE_INFO_1, PG_HQ);
        c.w16(REG_FIFOPAGE_INFO_2, PG_LQ);
        c.w16(REG_FIFOPAGE_INFO_3, PG_NQ);
        c.w16(REG_FIFOPAGE_INFO_4, PG_EXQ);
        c.w16(REG_FIFOPAGE_INFO_5, pub_pg);
        c.m32(REG_RQPN_CTRL_2, 0, 1 << 31)?;
        c.w16(REG_WMAC_CSIDMA_CFG, rsvd_csibuf_addr);
        c.m8(REG_FWHW_TXQ_CTRL + 2, 0, 1 << 4)?;
        // set_bcn_boundary (init_mac_cfg passes true)
        c.w16(REG_FIFOPAGE_CTRL_2, rsvd_boundary);
        c.w16(REG_BCNQ_BDNY_V1, rsvd_boundary);
        c.w16(REG_FIFOPAGE_CTRL_2 + 2, rsvd_boundary);
        c.w16(REG_BCNQ1_BDNY_V1, rsvd_boundary);
        c.w32(REG_RXFF_BNDY, RX_FIFO_SIZE - C2H_PKT_BUF - 1);
        let v8 = (c.r8(REG_AUTO_LLT_V1)? & !(0xf << 4)) | (BLK_DESC_NUM << 4);
        c.w8(REG_AUTO_LLT_V1, v8);
        c.w8(REG_AUTO_LLT_V1 + 3, BLK_DESC_NUM);
        c.m8(REG_TXDMA_OFFSET_CHK + 1, 0, 1 << 1)?;
        c.m8(REG_AUTO_LLT_V1, 0, BIT_AUTO_INIT_LLT_V1)?;
        let mut cnt = 1000;
        while c.r8(REG_AUTO_LLT_V1)? & BIT_AUTO_INIT_LLT_V1 != 0 {
            cnt -= 1;
            if cnt == 0 {
                return Err(Error::Timeout("LLT auto-init"));
            }
        }
        c.w8(REG_CR + 3, 0); // transfer mode NORMAL
        log::info!("priority_queue_cfg done (rsvd boundary {rsvd_boundary})");
        Ok(())
    }

    fn init_h2c(&self, c: &Chip) -> Result<()> {
        let cur = TX_FIFO_PG_NUM
            - RSVD_PG_CSIBUF_NUM
            - RSVD_PG_FW_TXBUF_NUM
            - RSVD_PG_CPU_INSTRUCTION_NUM
            - RSVD_PG_H2CQ_NUM;
        let h2cq_addr = u32::from(cur) << TX_PAGE_SHIFT;
        let h2cq_size = u32::from(RSVD_PG_H2CQ_NUM) << TX_PAGE_SHIFT;
        let v = (c.r32(REG_H2C_HEAD)? & 0xFFFC_0000) | h2cq_addr;
        c.w32(REG_H2C_HEAD, v);
        let v = (c.r32(REG_H2C_READ_ADDR)? & 0xFFFC_0000) | h2cq_addr;
        c.w32(REG_H2C_READ_ADDR, v);
        let v = (c.r32(REG_H2C_TAIL)? & 0xFFFC_0000) | (h2cq_addr + h2cq_size);
        c.w32(REG_H2C_TAIL, v);
        let v8 = (c.r8(REG_H2C_INFO)? & 0xFC) | 0x01;
        c.w8(REG_H2C_INFO, v8);
        let v8 = (c.r8(REG_H2C_INFO)? & 0xFB) | 0x04;
        c.w8(REG_H2C_INFO, v8);
        let v8 = (c.r8(REG_TXDMA_OFFSET_CHK + 1)? & 0x7f) | 0x80;
        c.w8(REG_TXDMA_OFFSET_CHK + 1, v8);
        Ok(())
    }

    pub fn init_mac_cfg(&self, c: &Chip) -> Result<()> {
        self.init_trx_cfg(c)?;
        c.m32(0x0024, (1 << 20) | (1 << 21), 0)?;
        c.w8(0x055c, 80);
        c.w8(0x0638, 80);
        self.init_protocol_cfg(c)?;
        self.init_edca_cfg(c)?;
        self.init_wmac_cfg(c)?;
        log::info!("init_mac_cfg done");
        Ok(())
    }

    fn init_protocol_cfg(&self, c: &Chip) -> Result<()> {
        c.m8(REG_SW_AMPDU_BURST_MODE_CTRL, 1 << 6, 0)?;
        c.w8(REG_AMPDU_MAX_TIME_V1, 0x70);
        c.m8(REG_TX_HANG_CTRL, 0, 1 << 2)?; // BIT_EN_EOF_V1
        // RTS length / time thresholds, max agg packets
        let v: u32 = 0xFF | (0x08 << 8) | (0x20 << 16) | (0x20 << 24);
        c.w32(REG_PROT_MODE_CTRL, v);
        c.w16(REG_BAR_MODE_CTRL + 2, 0x01 | (0x08 << 8));
        c.w8(REG_FAST_EDCA_VOVI_SETTING, 0x06);
        c.w8(REG_FAST_EDCA_VOVI_SETTING + 2, 0x06);
        c.w8(REG_FAST_EDCA_BEBK_SETTING, 0x06);
        c.w8(REG_FAST_EDCA_BEBK_SETTING + 2, 0x06);
        c.m8(REG_INIRTS_RATE_SEL, 0, 1 << 5)?;
        Ok(())
    }

    fn init_edca_cfg(&self, c: &Chip) -> Result<()> {
        c.m8(REG_TIMER0_SRC_SEL, (1 << 4) | (1 << 5) | (1 << 6), 0)?;
        c.w16(REG_TXPAUSE, 0x0000);
        c.w8(REG_SLOT, 0x09);
        c.w8(REG_PIFS, 0x19);
        c.w32(REG_SIFS, 0x0A | (0x0E << 8) | (0x10 << 16) | (0x10 << 24));
        c.w16(REG_EDCA_VO_PARAM + 2, 0x186);
        c.w16(REG_EDCA_VI_PARAM + 2, 0x3BC);
        c.w32(REG_RD_NAV_NXT, 0x05 | (0x1B << 16));
        c.w16(REG_RXTSF_OFFSET_CCK, 0x30 | (0x30 << 8));
        c.m8(REG_BCN_CTRL, 0, 1 << 3)?; // BIT_EN_BCN_FUNCTION
        c.w32(REG_TBTT_PROHIBIT, 0x04 | (0x064 << 8));
        c.w8(REG_DRVERLYINT, 0x04);
        c.w8(REG_BCNDMATIM, 0x02);
        c.m8(REG_TX_PTCL_CTRL + 1, 1 << 4, 0)?;
        Ok(())
    }

    fn init_wmac_cfg(&self, c: &Chip) -> Result<()> {
        c.w32(0x0620, 0xFFFF_FFFF); // REG_MAR
        c.w32(0x0624, 0xFFFF_FFFF);
        c.w32(REG_RXFLTMAP0, 0x0FFF_FFFF);
        c.w16(REG_RXFLTMAP2, 0xFFFF);
        c.w32(REG_RCR, 0xE400_220E);
        c.w8(REG_RX_PKT_LIMIT, (12288u32 >> 9) as u8);
        c.w8(REG_TCR + 2, 0x30);
        c.w8(REG_TCR + 1, 0x30);
        c.m8(REG_WMAC_TRXPTCL_CTL + 4, 0, 1 << 1)?;
        c.m8(REG_SND_PTCL_CTRL, 0, 1 << 6)?; // BIT_R_DISABLE_CHECK_VHTSIGB_CRC
        c.w32(REG_WMAC_OPTION_FUNCTION + 8, 0x3081_0041);
        c.w8(REG_WMAC_OPTION_FUNCTION + 4, 0x98);
        Ok(())
    }

    pub fn init_usb_cfg(&self, c: &Chip) -> Result<()> {
        let mut v: u8 = (1 << 1) | (0x3 << 2); // DMA_MODE | BURST_CNT
        if c.r8(REG_SYS_CFG2 + 3)? == 0x20 {
            // USB 3: burst size 0
        } else if c.r8(REG_USB_USBSTAT)? & 0x3 == 0x1 {
            v |= 0x1 << 4; // USB 2 high speed
        } else {
            v |= 0x2 << 4; // full speed
        }
        c.w8(REG_RXDMA_MODE, v);
        let t = c.r16(REG_TXDMA_OFFSET_CHK)?;
        c.w16(REG_TXDMA_OFFSET_CHK, t | (1 << 9));
        const RXDMA_AGG_PG_TH: u16 = 0x0280;
        let dma_usb_agg = c.r8(RXDMA_AGG_PG_TH + 3)? & !(1 << 7);
        let agg_enable = c.r8(REG_TXDMA_PQ_MAP)? | (1 << 2);
        let v32 = c.r32(RXDMA_AGG_PG_TH)?;
        c.w32(RXDMA_AGG_PG_TH, v32 & !(1 << 29));
        c.w8(REG_TXDMA_PQ_MAP, agg_enable);
        c.w8(RXDMA_AGG_PG_TH + 3, dma_usb_agg);
        let ss = c.r8(REG_SYS_CFG2 + 3)? == 0x20;
        c.w16(
            RXDMA_AGG_PG_TH,
            0x03 | (u16::from(if ss { 0x0Au8 } else { 0x20 }) << 8),
        );
        log::info!("init_usb_cfg (RXDMA_MODE 0x{v:02x}, RX aggregation on)");
        Ok(())
    }

    /// A 32-byte H2C packet through the H2C queue (QSEL 0x13).
    pub fn send_h2c_pkt(&self, c: &Chip, pkt: &[u8; 32]) -> bool {
        let mut frame = [0u8; TXDESC_SIZE + 32];
        txdesc_pktsize(&mut frame, 32);
        txdesc_qsel(&mut frame, 0x13);
        txdesc_checksum(&mut frame);
        frame[TXDESC_SIZE..].copy_from_slice(pkt);
        c.usb.bulk_write(c.usb.first_bulk_out_ep(), &frame)
    }

    pub fn wait_h2c_drained(&self, c: &Chip, timeout_ms: u32) -> Result<()> {
        for _ in 0..timeout_ms {
            let head = c.r32(REG_H2C_HEAD)? & 0x3ffff;
            let rd = c.r32(REG_H2C_READ_ADDR)? & 0x3ffff;
            if head == rd {
                break;
            }
            sleep_us(200);
        }
        Ok(())
    }

    /// halmac send_general_info: GENERAL_INFO + PHYDM_INFO H2Cs (arms the firmware's dynamic engine).
    pub fn send_fw_general_info(
        &mut self,
        c: &Chip,
        rfe_type: u8,
        r2t2r: bool,
        cut: u8,
        package: u8,
    ) -> Result<()> {
        let fw_txbuf_addr = TX_FIFO_PG_NUM - RSVD_PG_CSIBUF_NUM - RSVD_PG_FW_TXBUF_NUM;
        let mut gen_ = [0u8; 32];
        gen_[0] = 0x01;
        gen_[1] = 0xff;
        gen_[2] = 0x0d; // SUB_CMD_ID_GENERAL_INFO
        gen_[4] = 8 + 4;
        gen_[6] = self.next_h2c_seq();
        gen_[10] = (fw_txbuf_addr - RSVD_BOUNDARY) as u8;
        if !self.send_h2c_pkt(c, &gen_) {
            return Err(Error::Other("GENERAL_INFO H2C send failed".into()));
        }
        let mut phy = [0u8; 32];
        phy[0] = 0x01;
        phy[1] = 0xff;
        phy[2] = 0x11; // SUB_CMD_ID_PHYDM_INFO
        phy[4] = 8 + 8;
        phy[6] = self.next_h2c_seq();
        phy[8] = rfe_type;
        phy[9] = if r2t2r { 0x02 } else { 0x04 };
        phy[10] = cut;
        phy[11] = if r2t2r { 0x33 } else { 0x11 }; // rx_ant | tx_ant << 4
        phy[12] = 0x00; // ext_pa
        phy[13] = package;
        phy[14] = 0x00; // mp_mode
        if !self.send_h2c_pkt(c, &phy) {
            return Err(Error::Other("PHYDM_INFO H2C send failed".into()));
        }
        sleep_ms(5);
        let head = c.r32(REG_H2C_HEAD)? & 0x3ffff;
        let rd = c.r32(REG_H2C_READ_ADDR)? & 0x3ffff;
        log::info!(
            "firmware general/phydm info sent (rfe {rfe_type}, cut {cut}, package {package}): {}",
            if head == rd { "consumed" } else { "pending" }
        );
        Ok(())
    }
}

impl Default for MacInit {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reserved_boundary() {
        assert_eq!(RSVD_BOUNDARY, 1938);
    }

    #[test]
    fn h2c_descriptor_matches_trace() {
        // the reference trace's two H2C packets start 20000000 00130000 ... (pktsize 32, qsel 0x13)
        let mut f = [0u8; TXDESC_SIZE];
        txdesc_pktsize(&mut f, 32);
        txdesc_qsel(&mut f, 0x13);
        txdesc_checksum(&mut f);
        assert_eq!(&f[..8], &[0x20, 0, 0, 0, 0, 0x13, 0, 0]);
        assert_eq!(&f[0x1C..0x1E], &[0x20, 0x13]); // 0x0020 ^ 0x1300
    }
}
