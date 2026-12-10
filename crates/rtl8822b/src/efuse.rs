//! The efuse logical map (devourer `HalJaguar2::read_efuse_logical_map`): the chip's one-time-programmed
//! calibration, MAC address and board options, stored as a packed list of (offset, word-enable) records.

use crate::chip::{Chip, Result};

pub const MAP_SIZE: usize = 0x200;

pub struct Efuse {
    pub map: Vec<u8>,
}

impl Efuse {
    pub fn read(c: &Chip) -> Result<Self> {
        const PHYS_MAX: u16 = 1024;
        let mut map = vec![0xffu8; MAP_SIZE];
        let mut phys = 0u16;
        while phys < PHYS_MAX {
            let hdr = c.efuse_byte(phys)?;
            phys += 1;
            if hdr == 0xff {
                break;
            }
            let (offset, word_en) = if hdr & 0x1f == 0x0f {
                // extended header
                let ext = c.efuse_byte(phys)?;
                phys += 1;
                if ext & 0x0f == 0x0f {
                    continue;
                }
                (
                    (u16::from(ext & 0xf0) >> 1) | (u16::from(hdr & 0xe0) >> 5),
                    ext & 0x0f,
                )
            } else {
                (u16::from(hdr >> 4) & 0x0f, hdr & 0x0f)
            };
            let base = offset << 3;
            for i in 0..4u16 {
                if word_en & (1 << i) != 0 {
                    continue;
                }
                for k in 0..2u16 {
                    let d = c.efuse_byte(phys)?;
                    phys += 1;
                    let idx = usize::from(base + i * 2 + k);
                    if idx < MAP_SIZE {
                        map[idx] = d;
                    }
                }
            }
        }
        Ok(Efuse { map })
    }

    pub fn byte(&self, off: usize) -> u8 {
        self.map.get(off).copied().unwrap_or(0xff)
    }

    /// The board's RF front-end type (EEPROM_RFE_OPTION_8822B, 0xCA); unprogrammed -> 0.
    pub fn rfe_type(&self) -> u8 {
        match self.byte(0xCA) {
            0xff => {
                log::info!("efuse: rfe_type unprogrammed, using 0");
                0
            }
            r => {
                log::info!("efuse: rfe_type 0x{r:02x}");
                r
            }
        }
    }
}
