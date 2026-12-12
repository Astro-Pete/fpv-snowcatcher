//! Bring-up in devourer's order (`RtlJaguar2Device::bring_up`, 8822B over USB, RX use).
//!
//! Power-on, chip version, system config, firmware download, MAC / USB config, BB/RF enable, efuse rfe, firmware
//! general info, PHY tables, kfree, TRX mode, channel, LCK, IQK, RFE / BF init, coex, RX enable.
//!
//! Left out (TX only): TX power and thermal TX power tracking.

use crate::chip::{Chip, Error, Result};
use crate::efuse::Efuse;
use crate::fw::{Firmware, find_firmware};
use crate::hal::Hal;
use crate::iqk::Iqk;
use crate::mac::MacInit;
use crate::power::{self, ChipVersion};
use crate::usb::Usb;

/// How far `bring_up` goes (for checking a partial port against the reference trace).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Stage {
    Firmware,
    MacCfg,
    GeneralInfo,
    Full,
}

/// devourer `tx.ack_timeout_us` default.
const ACK_TIMEOUT_US: u8 = 128;

pub struct Device {
    pub chip: Chip,
    pub version: ChipVersion,
    pub efuse: Option<Efuse>,
    pub rfe: u8,
    mac: MacInit,
}

impl Device {
    pub fn open(want: Option<(u16, u16)>) -> Result<Self> {
        let usb = Usb::open(want)?;
        let chip = Chip::new(usb);
        let mut id = chip.r8(crate::mac::REG_SYS_CFG2)?;
        for _ in 0..8 {
            if id != crate::identify::CHIP_COLD {
                break;
            }
            crate::chip::sleep_ms(60); // just plugged in: the chip is settling
            id = chip.r8(crate::mac::REG_SYS_CFG2)?;
        }
        if id != crate::identify::CHIP_8822B {
            return Err(Error::Other(format!(
                "not an RTL8812BU: its chip is {} (id 0x{id:02x})",
                crate::chip_name(id).unwrap_or("another kind")
            )));
        }
        Ok(Device {
            chip,
            version: ChipVersion::default(),
            efuse: None,
            rfe: 0,
            mac: MacInit::new(),
        })
    }

    /// `channel`: the primary 20 MHz channel; `bw_mhz`: 20, 40 or 80 (wifi-sdr: primary index 1 above 20 MHz).
    pub fn bring_up(&mut self, stop_after: Stage, channel: u8, bw_mhz: u32) -> Result<()> {
        let fw_path = find_firmware().ok_or_else(|| {
            Error::Firmware("rtw8822b_fw.bin not found (run scripts/extract-firmware.py, or set RTL8822B_FIRMWARE)".into())
        })?;
        let fw = std::fs::read(&fw_path)
            .map_err(|e| Error::Firmware(format!("{}: {e}", fw_path.display())))?;
        let c = &self.chip;

        // power-on + DLFW, retried as a unit (a warm chip's firmware handshake sometimes hangs; a fresh power
        // cycle clears it): devourer kBringupTries
        const TRIES: usize = 4;
        let mut last = None;
        for attempt in 0..TRIES {
            if attempt > 0 {
                log::error!(
                    "firmware download failed, full power-cycle retry {}/{TRIES}",
                    attempt + 1
                );
            }
            self.mac.pre_init_system_cfg(c)?;
            power::power_on(c)?;
            self.version = power::read_chip_version(c)?;
            self.mac.init_system_cfg(c, self.version.cut)?;
            // download_default_firmware: two tries with a CPU reset
            let mut r = Firmware::new(c).download(&fw);
            if let Err(e) = &r {
                log::error!("DLFW: {e}; CPU-reset retry");
                r = Firmware::new(c).download(&fw);
            }
            match r {
                Ok(()) => {
                    last = None;
                    break;
                }
                Err(e) => last = Some(e),
            }
        }
        if let Some(e) = last {
            return Err(e);
        }
        log::info!("firmware booted");
        if stop_after == Stage::Firmware {
            return Ok(());
        }

        self.mac.init_mac_cfg(c)?;
        self.mac.init_usb_cfg(c)?;
        self.mac.enable_bb_rf(c, true)?;
        log::info!("MAC config done, BB/RF enabled");
        if stop_after == Stage::MacCfg {
            return Ok(());
        }

        let efuse = Efuse::read(c)?;
        self.rfe = efuse.rfe_type();
        self.efuse = Some(efuse);
        // package type 7 on the 8822B (devourer: as the kernel's mac-hidden C2H reports on the bench part)
        self.mac
            .send_fw_general_info(c, self.rfe, self.version.rf_2t2r, self.version.cut, 7)?;
        c.usb.trace_flush();
        if stop_after == Stage::GeneralInfo {
            return Ok(());
        }
        let bw = match bw_mhz {
            20 => 0,
            40 => 1,
            80 => 2,
            b => return Err(Error::Other(format!("unsupported bandwidth {b} MHz"))),
        };
        let pci = u8::from(bw > 0);
        let mut hal = Hal::new(c, self.version);
        hal.apply_tables(self.rfe)?;
        hal.kfree_init()?;
        hal.config_trx_mode()?;
        hal.set_channel_bw(channel, bw, self.rfe, pci)?;
        hal.do_lck()?;
        Iqk::new(c).trigger(channel <= 14)?;
        hal.config_trx_mode()?;
        hal.rfe_init()?;
        hal.bf_init()?;
        hal.coex_wlan_only(channel > 14)?;
        hal.enable_rx(0x40)?;
        c.w8(0x0640, ACK_TIMEOUT_US);
        c.usb.trace_flush();
        log::info!("bring-up complete: ch {channel}, {bw_mhz} MHz");
        Ok(())
    }

    /// Moves a brought-up adapter to another channel without a new bring-up (wifi-sdr `Session::tune`): the
    /// channel and bandwidth registers only, no LCK / IQK (the bring-up's calibration is kept; RX is barely
    /// affected). Then, on both paths, RF18 is written with a different channel byte and back again: the 8822B's
    /// synthesizer only re-latches on a change of that byte. Call it while the adapter is not streaming.
    /// The chip's thermal meter, raw (RF path A 0x42 bits 15:10, 0..63, higher is hotter): a plain read of the
    /// direct window, no trigger (devourer HalJaguar2 GetThermalStatus).
    pub fn thermal(&self) -> Result<u8> {
        Ok(((crate::hal::rf_read(&self.chip, 0, 0x42)? >> 10) & 0x3f) as u8)
    }

    pub fn retune(&mut self, channel: u8, bw_mhz: u32) -> Result<()> {
        let bw = match bw_mhz {
            20 => 0,
            40 => 1,
            80 => 2,
            b => return Err(Error::Other(format!("unsupported bandwidth {b} MHz"))),
        };
        let c = &self.chip;
        let hal = Hal::new(c, self.version);
        hal.set_channel_bw(channel, bw, self.rfe, u8::from(bw > 0))?;
        for path in 0..2u16 {
            let lssi = if path == 1 { 0x0E90 } else { 0x0C90 };
            let rf18 = c.r32((if path == 1 { 0x2C00 } else { 0x2800 }) + (0x18 << 2))? & 0xF_FFFF;
            let alt = (rf18 & !0xFF) | if rf18 & 0xFF == 1 { 2 } else { 1 };
            c.w32(lssi, (0x18 << 20) | alt);
            c.w32(lssi, (0x18 << 20) | rf18);
        }
        c.usb.trace_flush();
        log::debug!("retuned: ch {channel}, {bw_mhz} MHz");
        Ok(())
    }
}
