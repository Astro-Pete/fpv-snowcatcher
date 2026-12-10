//! Card enable/disable sequences and chip version (devourer `HalJaguar2.cpp`: kPwrOn8822bUsb, kPwrOff8822bUsb,
//! run_pwr_seq, power_on, power_off, read_chip_version).

use crate::chip::{Chip, Error, Result, sleep_ms, sleep_us};

#[derive(Clone, Copy)]
enum Cmd {
    Write,
    Poll,
    Delay,
}
use Cmd::*;

const fn b(n: u8) -> u8 {
    1 << n
}

/// (offset, command, mask, value)
type Step = (u16, Cmd, u8, u8);

const PWR_ON_8822B_USB: &[Step] = &[
    (0x004A, Write, b(0), 0),
    (0x0005, Write, b(3) | b(4) | b(7), 0),
    (0xFF0A, Write, 0xFF, 0),
    (0xFF0B, Write, 0xFF, 0),
    (0x0012, Write, b(1), 0),
    (0x0012, Write, b(0), b(0)),
    (0x0020, Write, b(0), b(0)),
    (0x0001, Delay, 0, 1), // 1 ms
    (0x0000, Write, b(5), 0),
    (0x0005, Write, b(4) | b(3) | b(2), 0),
    (0x0006, Poll, b(1), b(1)),
    (0xFF1A, Write, 0xFF, 0),
    (0x0006, Write, b(0), b(0)),
    (0x0005, Write, b(7), 0),
    (0x0005, Write, b(4) | b(3), 0),
    (0x10C3, Write, b(0), b(0)),
    (0x0005, Write, b(0), b(0)),
    (0x0005, Poll, b(0), 0),
    (0x0020, Write, b(3), b(3)),
    (0x10A8, Write, 0xFF, 0),    // cut-C
    (0x10A9, Write, 0xFF, 0xef), // cut-C
    (0x10AA, Write, 0xFF, 0x0c), // cut-C
    (0x0029, Write, 0xFF, 0xF9),
    (0x0024, Write, b(2), 0),
    (0x00AF, Write, b(5), b(5)),
];

const PWR_OFF_8822B_USB: &[Step] = &[
    (0x0093, Write, 0xFF, 0xC4),
    (0x001F, Write, 0xFF, 0),
    (0x00EF, Write, 0xFF, 0),
    (0xFF1A, Write, 0xFF, 0x30),
    (0x0049, Write, b(1), 0),
    (0x0006, Write, b(0), b(0)),
    (0x0002, Write, b(1), 0),
    (0x10C3, Write, b(0), 0),
    (0x0005, Write, b(1), b(1)),
    (0x0005, Poll, b(1), 0),
    (0x0020, Write, b(3), 0),
    (0x0000, Write, b(5), b(5)),
    (0x0007, Write, 0xFF, 0x20),
    (0x0067, Write, b(5), 0),
    (0x004A, Write, b(0), 0),
    (0x0081, Write, b(7) | b(6), 0),
    (0x0005, Write, b(3) | b(4), b(3)),
    (0x0090, Write, b(1), 0),
];

fn run(c: &Chip, seq: &[Step], poll_max: u32, poll_fatal: bool) -> Result<()> {
    for &(off, cmd, msk, val) in seq {
        match cmd {
            Write => {
                let v = c.r8(off)?;
                c.w8(off, (v & !msk) | (val & msk));
            }
            Delay => sleep_ms(u64::from(val)),
            Poll => {
                let mut n = poll_max;
                let mut ok = true;
                while c.r8(off)? & msk != val & msk {
                    n -= 1;
                    if n == 0 {
                        ok = false;
                        break;
                    }
                    sleep_us(10);
                }
                if !ok && poll_fatal {
                    return Err(Error::Timeout("power-on poll (chip not responding)"));
                }
            }
        }
    }
    Ok(())
}

pub fn power_off(c: &Chip) -> Result<()> {
    run(c, PWR_OFF_8822B_USB, 2000, false)?;
    log::info!("power-off (card-disable) sequence applied");
    Ok(())
}

/// Card disable first (resets whatever state a previous user left), then card enable.
pub fn power_on(c: &Chip) -> Result<()> {
    power_off(c)?;
    run(c, PWR_ON_8822B_USB, 5000, true)?;
    log::info!("power-on sequence complete");
    Ok(())
}

#[derive(Debug, Clone, Copy, Default)]
pub struct ChipVersion {
    pub test_chip: bool,
    pub cut: u8,
    pub rf_2t2r: bool,
    pub vendor: u8,
}

pub fn read_chip_version(c: &Chip) -> Result<ChipVersion> {
    let v = c.r32(0x00F0)?;
    let vend = (((v >> 16) & 0xf) >> 2) as u8;
    let ver = ChipVersion {
        test_chip: v & (1 << 23) != 0,
        cut: ((v >> 12) & 0xf) as u8,
        rf_2t2r: v & (1 << 27) != 0,
        vendor: if vend <= 2 { vend } else { 0 },
    };
    log::info!(
        "chip: 8822B cut {} ({}{}) {} (SYS_CFG1 0x{v:08x})",
        ver.cut,
        ["TSMC", "SMIC", "UMC"][ver.vendor as usize],
        if ver.test_chip { ", test" } else { "" },
        if ver.rf_2t2r { "2T2R" } else { "1T1R" }
    );
    Ok(ver)
}
