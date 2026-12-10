//! The RTL8812BU as a software-defined radio.
//!
//! Port of wifi-sdr (gilankpam fork, commit `6b70d22`, as used by fpvDROID): `rtlreg`, `session`, `la88xx`,
//! `cpu88xx`, `c2h88xx`, `stream88xx`, `receiver`, `usbmode`, and the on-chip programs in `src/fw/*.S`.
//!
//! How it works: the 8822B baseband has a logic-analyser tap that writes 12-bit ADC samples into a ring in the
//! chip's TX FIFO. A small MIPS16e2 program loaded onto the chip's CPU ships each 64 KiB ring bank to the host over
//! USB bulk-IN. Here the banks are reassembled, checked for gaps and staleness, and handed on as IQ.
//!
//! Status: Phase 2. Streaming at 20 / 40 MS/s from path A or both paths (`stream::run`). The restarting
//! receiver (wifi-sdr `receiver.cpp`) comes with the live app (Phase 3).

pub mod cpu;
mod holes;
pub mod la;
pub mod reg;
pub mod stream;
#[cfg(windows)]
mod winusb;

pub use holes::{HoleCount, Holes};
pub use la::{LaRingCfg, la_i, la_q};
pub use stream::{BANK_BYTES, BANK_SAMPLES, BankInfo, StreamCfg, StreamStats};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Driver(#[from] rtl8822b::UsbError),
    #[error("usb: {0}")]
    Usb(String),
    #[error("chip: {0}")]
    Chip(String),
}

pub type Result<T> = std::result::Result<T, Error>;

use num_complex::Complex32;

/// One IQ sample, scaled to roughly +-1.0.
pub type Cf32 = Complex32;

/// Sample rates the 8822B streams continuously on USB 3 (wifi-sdr README).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SampleRate {
    Msps20,
    Msps40,
}

impl SampleRate {
    pub fn hz(self) -> f64 {
        match self {
            SampleRate::Msps20 => 20e6,
            SampleRate::Msps40 => 40e6,
        }
    }
}

/// What a bank of samples was captured with (wifi-sdr `BankMeta`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BankMeta {
    /// Running bank number; a jump means banks were lost.
    pub seq: u64,
    pub sample_rate_hz: f64,
    /// The chip's hardware centre frequency.
    pub centre_hz: f64,
    /// Gain the bank was captured at, or `None` while a gain change was part-way through it.
    pub gain_db: Option<f32>,
}

/// A bank of IQ from both receive paths (A and B come from the same LA word, so they are coherent at 40 MS/s).
#[derive(Debug, Clone)]
pub struct Bank {
    pub meta: BankMeta,
    pub path_a: Vec<Cf32>,
    pub path_b: Option<Vec<Cf32>>,
}

/// Receiver settings (wifi-sdr `RxSettings`, the parts the analog decoder uses).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RxSettings {
    pub centre_hz: f64,
    pub rate: SampleRate,
    /// `None`: the chip's own AGC. `Some`: fixed gain (~0.95 dB per step over ~45 dB).
    pub fixed_gain_db: Option<f32>,
    pub want_path_b: bool,
}
