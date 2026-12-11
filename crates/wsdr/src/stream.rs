//! Continuous LA streaming from the 8822B (wifi-sdr `stream88xx.cpp`, `c2h88xx.cpp`, `bulkin88xx.h`, with the
//! fpvDROID / AnalogRX / Play League robustness changes).
//!
//! `stream8822b.S` on the chip's CPU ships each completed 64 KiB ring bank (8192 samples) as four C2H data packets
//! and a trailer, out of bulk-IN endpoint 0x84. Here the banks are put back together in order and checked:
//! - framing: every packet is the expected C2H descriptor and length, in order; the trailer's seq matches;
//! - timing: from the CPU's own stamps, each part went out before the ADC came back to it;
//! - staleness: the descriptors and the last-sample sentinel the CPU wrote last time round must have been
//!   overwritten by the ADC.
//!
//! Not ported: synthetic and gapped modes, live gain changes, the onboard unwedge pulse (`unwedge_us`, 0 as in
//! wsdr_probe). A wedged C2H engine still gets the host-side pulse after the run.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use nusb::Endpoint;
use nusb::transfer::{Buffer, Bulk, Completion, In};

use crate::cpu;
use crate::la::{La8822b, LaRingCfg, read_w, write_w};
use crate::reg::Reg;
use crate::{Error, Result};

/// The on-chip streamer (GPL-2.0, `firmware/streamer/stream8822b.S`, assembled).
pub static STREAM8822B_BIN: &[u8] = include_bytes!("../../../firmware/streamer/stream8822b.bin");

pub const BANK_BYTES: usize = 0x10000;
pub const BANK_SAMPLES: usize = BANK_BYTES / 8;
const PREFIX: usize = 128;
const CHUNK: usize = 16352;
const STAMPS: usize = 40;
const TRAILER_PAYLOAD: usize = PREFIX + STAMPS;
const FULL: usize = 16384;
const CUT: usize = 15360;
const STATE_OFF: u32 = 0x1000;
const REC_OFF: u32 = 0x1100;
const TRAILER_OCP: u32 = 0x1870_1000;
const BANK_CPU: [u32; 2] = [0xB87A_0000, 0xB87B_0000];
const BANK_C2H: [u32; 2] = [0x16000, 0x06000];
const SENTINEL: [u8; 8] = [0xE1, 0xF1, 0x47, 0x5E, 0xA5, 0xA5, 0xA5, 0xA5];
const START_RETRIES: u32 = 2;
const START_GRACE_BANKS: u32 = 4;
const PART_MARGIN5: i32 = 100;
const BANK_SEND5: i32 = 825;
const MAX_STRAYS: u32 = 256;
const BULK_IN: u8 = 0x84;

fn word(bank: &[u8], i: usize) -> u64 {
    u64::from_le_bytes(bank[8 * i..8 * i + 8].try_into().unwrap())
}

/// Puts back `n` samples from word `at` on that the chip's CPU wrote a descriptor over (a stale window: the packet
/// before left the chip after the CPU had moved on, which a host slow to collect causes; ~40 % of banks on some
/// Windows PCs). Left in, each is a burst of random phase, a bright dash in the picture. I and Q are interpolated
/// in a straight line between the samples either side (n samples at 40 MS/s: 75 ns), the other bits kept.
fn mend_window(bank: &mut [u8], at: usize, n: usize) {
    let a = word(bank, at - 1);
    let b = word(bank, at + n);
    let (ai, aq, bi, bq) = (
        crate::la_i(a),
        crate::la_q(a),
        crate::la_i(b),
        crate::la_q(b),
    );
    for j in 1..=n {
        let t = |x: i32, y: i32| x + (y - x) * j as i32 / (n as i32 + 1);
        let (i, q) = (t(ai, bi), t(aq, bq));
        let w = (a & !0xFF_FFFF) | (i as u64 & 0xFFF) | ((q as u64 & 0xFFF) << 12);
        let p = 8 * (at + j - 1);
        bank[p..p + 8].copy_from_slice(&w.to_le_bytes());
    }
}

fn chunk_off(k: usize) -> usize {
    PREFIX + k * CHUNK
}

fn desc(payload: usize) -> [u8; 24] {
    let mut d = [0u8; 24];
    d[0] = (payload & 0xFF) as u8;
    d[1] = ((payload >> 8) & 0x3F) as u8;
    d[3] = 0x80; // OWN
    d[11] = 0x10; // C2H
    d
}

/// The C2H request word for a C2H-mapped byte address.
fn c2h_request(addr: u32) -> u32 {
    (addr & 0xFFFF) | ((addr >> 16) << 24) | 0x10000
}

fn hex12(p: &[u8]) -> String {
    p.iter()
        .take(12)
        .map(|b| format!("{b:02x}"))
        .collect::<Vec<_>>()
        .join(".")
}

#[derive(Debug, Clone)]
pub struct StreamCfg {
    pub la: LaRingCfg,
    /// Bulk-IN transfers kept queued (>= 20 MS/s needs ~256).
    pub depth: usize,
    /// Ship a bank this long after the ADC is due to finish it.
    pub guard_us: i32,
    pub pkt_timeout_ms: u64,
    /// The onboard program skips a bank it would start too late for.
    pub skip_late: bool,
    /// Banks that may be dropped within the last 64 before a run is called broken and ends (upstream: 4, as a
    /// chain). A host pause of P ms costs about P / 0.205 banks at 40 MS/s.
    pub max_drop_burst: u32,
    /// Past `max_drop_burst`, the run carries on as long as a usable bank came within this many banks (0: it ends
    /// at once, as upstream). The banks lost in a host stall are late, short or overwritten but still in step
    /// (each bank's trailer checks its number), so riding the stall out loses only those banks, where a restart
    /// lost ~0.15 s more and churned the USB stack. Broken framing still ends the run at once.
    pub ride_out_banks: u32,
}

impl Default for StreamCfg {
    fn default() -> Self {
        StreamCfg {
            la: LaRingCfg::default(),
            depth: 32,
            guard_us: 20,
            pkt_timeout_ms: 200,
            skip_late: true,
            max_drop_burst: 4,
            ride_out_banks: 0,
        }
    }
}

impl StreamCfg {
    pub fn fs(&self) -> f64 {
        80e6 / f64::from(1u32 << self.la.rate_sel)
    }
    pub fn period_us(&self) -> f64 {
        BANK_SAMPLES as f64 / self.fs() * 1e6
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct BankInfo {
    pub seq: u32,
    pub bank: usize,
    /// Shipping start - bank due time.
    pub late_us: f64,
    pub ship_us: f64,
    pub end_us: f64,
    /// A CPU-written marker survived: part of the bank is from the previous revolution.
    pub stale: bool,
}

#[derive(Debug, Clone, Default)]
pub struct StreamStats {
    pub banks: u64,
    pub strays: u32,
    pub stale: u32,
    /// Stale windows put back (`mend_window`).
    pub repaired: u32,
    /// Samples the chip's capture failed to write, filled in (`Holes`): held (the sample before again, near a
    /// bank's end) and unwritten (the buffer's value from two banks ago, near its start). 0 on a healthy host.
    pub repeats: u64,
    pub unwritten: u64,
    pub start_retries: u32,
    pub start_late_skips: u32,
    pub mid_drops: u32,
    /// Stalls ridden out past `max_drop_burst` (`StreamCfg::ride_out_banks`).
    pub rode_out: u32,
    pub mended: u32,
    pub cut: u32,
    pub skipped: u32,
    pub late_max_us: f64,
    pub ship_max_us: f64,
    pub end_max_us: f64,
    pub wall_s: f64,
    /// Empty unless the stream stopped on a fault.
    pub error: String,
    pub wedged: bool,
}

/// Bulk-IN reader: a queue of transfers completed in submission order, one transfer = one C2H packet. On Windows
/// the reads go straight to WinUSB (`winusb.rs`) unless `FPV_USB_READER=nusb`.
enum Reader {
    Nusb(NusbReader),
    #[cfg(windows)]
    Win(crate::winusb::WinReader),
}

impl Reader {
    fn new(usb: &rtl8822b::Usb) -> Result<Self> {
        let ep = usb
            .interface()
            .endpoint::<Bulk, In>(BULK_IN)
            .map_err(|e| Error::Usb(format!("bulk IN: {e}")))?;
        #[cfg(windows)]
        if std::env::var("FPV_USB_READER").as_deref() != Ok("nusb") {
            let h = usb.interface().winusb_handle();
            return Ok(Reader::Win(crate::winusb::WinReader::new(h, ep, FULL)));
        }
        Ok(Reader::Nusb(NusbReader { ep, head: None }))
    }

    fn start(&mut self, depth: usize) {
        match self {
            Reader::Nusb(r) => r.start(depth),
            #[cfg(windows)]
            Reader::Win(r) => r.start(depth),
        }
    }

    fn next(&mut self, timeout: Duration) -> bool {
        match self {
            Reader::Nusb(r) => r.next(timeout),
            #[cfg(windows)]
            Reader::Win(r) => r.next(timeout),
        }
    }

    fn head(&self) -> (&[u8], bool) {
        match self {
            Reader::Nusb(r) => r.head(),
            #[cfg(windows)]
            Reader::Win(r) => r.head(),
        }
    }

    fn release(&mut self) {
        match self {
            Reader::Nusb(r) => r.release(),
            #[cfg(windows)]
            Reader::Win(r) => r.release(),
        }
    }

    fn drain(&mut self, ms: u64) {
        let end = Instant::now() + Duration::from_millis(ms);
        while Instant::now() < end {
            if self.next(Duration::from_millis(1)) {
                self.release();
            }
        }
    }

    fn stop(&mut self) {
        match self {
            Reader::Nusb(r) => r.stop(),
            #[cfg(windows)]
            Reader::Win(r) => r.stop(),
        }
    }
}

struct NusbReader {
    ep: Endpoint<Bulk, In>,
    head: Option<Completion>,
}

impl NusbReader {
    fn start(&mut self, depth: usize) {
        for _ in 0..depth {
            self.ep.submit(Buffer::new(FULL));
        }
    }

    /// Waits for the head transfer; false on timeout.
    fn next(&mut self, timeout: Duration) -> bool {
        if self.head.is_none() && self.ep.pending() > 0 {
            self.head = self.ep.wait_next_complete(timeout);
        }
        self.head.is_some()
    }

    fn head(&self) -> (&[u8], bool) {
        let c = self.head.as_ref().expect("no head transfer");
        (
            &c.buffer[..c.actual_len.min(c.buffer.len())],
            c.status.is_ok(),
        )
    }

    /// Resubmits the head transfer at the tail.
    fn release(&mut self) {
        if let Some(c) = self.head.take() {
            let mut b = c.buffer;
            b.clear();
            b.set_requested_len(FULL);
            self.ep.submit(b);
        }
    }

    fn stop(&mut self) {
        self.head = None;
        self.ep.cancel_all();
        let t0 = Instant::now();
        while self.ep.pending() > 0 && t0.elapsed() < Duration::from_secs(1) {
            let _ = self.ep.wait_next_complete(Duration::from_millis(20));
        }
    }
}

/// The RX-path registers the streamer programs (MAC RX on, no frames accepted; RXDMA mode 14), saved first.
struct RxPath {
    saved: Vec<(u16, u8, u32)>,
}

impl RxPath {
    const TOUCHED: [(u16, u8); 11] = [
        (0x0100, 2),
        (0x0608, 4),
        (0x06A0, 2),
        (0x06A2, 2),
        (0x06A4, 2),
        (0x0290, 1),
        (0x010C, 1),
        (0x07C0, 1),
        (0x0601, 1),
        (0x029C, 2),
        (0x02A0, 2),
    ];

    fn new(r: &Reg) -> Result<Self> {
        let mut saved = Vec::new();
        for (a, w) in Self::TOUCHED {
            saved.push((a, w, read_w(r, a, w)?));
        }
        Ok(RxPath { saved })
    }

    fn apply(&self, r: &Reg) -> Result<()> {
        r.w16(0x0100, r.r16(0x0100)? | 0x8A)?;
        r.w32(0x0608, (r.r32(0x0608)? | 0x80000) & !0xFFFF)?;
        r.w16(0x06A0, 0)?;
        r.w16(0x06A2, 0)?;
        r.w16(0x06A4, 0)?;
        r.w8(0x0290, 14)?;
        r.w8(0x010C, r.r8(0x010C)? & !4)?;
        r.w8(0x07C0, 0)
    }

    fn restore(&self, r: &Reg) {
        for &(a, w, v) in &self.saved {
            let _ = write_w(r, a, w, v);
        }
    }
}

/// The C2H engine has wedged: no packet for a whole timeout, yet the last request written to 0x294 is pending.
fn c2h_wedged(r: &Reg) -> bool {
    match r.r32(0x0294) {
        Ok(v) if v & 0x10000 != 0 => {
            std::thread::sleep(Duration::from_millis(2));
            matches!(r.r32(0x0294), Ok(v) if v & 0x10000 != 0)
        }
        _ => false,
    }
}

/// Frees a wedged C2H engine: the RX DMA enables (REG_CR bits 1 and 3) off and on (fpvDROID, measured).
fn unwedge(r: &Reg) -> Result<()> {
    let cr = r.r16(0x0100)?;
    r.w16(0x0100, cr & !0x000A)?;
    std::thread::sleep(Duration::from_millis(2));
    r.w16(0x0100, cr)
}

/// Where the CPU program got to (for a missed first packet).
fn chip_state(r: &Reg) -> String {
    let go = || -> Result<String> {
        let now = r.r32(0x0568)?;
        let mut s = [0u8; 20];
        cpu::dmem_read(r, STATE_OFF, &mut s)?;
        let w = |i: usize| u32::from_le_bytes(s[4 * i..4 * i + 4].try_into().unwrap());
        Ok(format!(
            "; magic {:08x} seq {} state {} t_arm {} now {now} r294 {:08x} r7c0 {:08x} r288 {:08x}",
            w(0),
            w(1),
            w(2),
            w(4),
            r.r32(0x0294)?,
            r.r32(0x07C0)?,
            r.r32(0x0288)?
        ))
    };
    go().unwrap_or_else(|e| format!("; state unreadable: {e}"))
}

/// The window `StreamCfg::max_drop_burst` counts drops in.
const DROP_WINDOW: u32 = 64;

struct Drops {
    /// The banks dropped within the last DROP_WINDOW.
    recent: std::collections::VecDeque<u32>,
    limit: u32,
    /// See `StreamCfg::ride_out_banks`.
    ride_out: u32,
    /// The last bank handed on whole.
    last_good: u32,
    /// Riding out a stall now (past `limit`), for one log line a stall.
    riding: bool,
}

impl Drops {
    /// A bank dropped mid-run; false when more than `limit` of the last 64 banks were dropped (not an occasional
    /// pause). Counted in a window, not as a chain: drops ~20 a second on a busy Windows PC came close enough
    /// together that a chain of them (each within 64 banks of the one before) once reached 32 and ended a
    /// healthy run, a restart the picture did not need.
    fn mid(&mut self, st: &mut StreamStats, s: u32, why: &str) -> bool {
        while self
            .recent
            .front()
            .is_some_and(|&f| s.wrapping_sub(f) >= DROP_WINDOW)
        {
            self.recent.pop_front();
        }
        self.recent.push_back(s);
        if self.recent.len() as u32 > self.limit {
            let gap = s.wrapping_sub(self.last_good);
            if gap > self.ride_out {
                return false;
            }
            if !self.riding {
                self.riding = true;
                st.rode_out += 1;
                log::warn!(
                    "stream: more than {} of the last {DROP_WINDOW} banks lost at bank {s}: riding it out ({} such this run)",
                    self.limit,
                    st.rode_out
                );
            }
        } else {
            self.riding = false;
        }
        st.mid_drops += 1;
        if st.mid_drops <= 4 || st.mid_drops.is_multiple_of(50) {
            log::warn!(
                "stream: bank {s} {why}, dropped ({} this run)",
                st.mid_drops
            );
        }
        true
    }

    /// A packet of the bank came short of its end: the bank cannot be completed.
    fn cut(&mut self, st: &mut StreamStats, s: u32, part: usize, dropped_already: bool) -> bool {
        st.cut += 1;
        if dropped_already {
            return true;
        }
        if s < START_GRACE_BANKS {
            if st.start_late_skips < 4 {
                log::warn!(
                    "stream: bank {s} part {part} cut short at the start of the run, dropped"
                );
            }
            st.start_late_skips += 1;
            return true;
        }
        self.mid(st, s, &format!("part {part} cut short"))
    }
}

fn stray(
    st: &mut StreamStats,
    s: u32,
    part: usize,
    p: &[u8],
    here: &mut u32,
) -> std::result::Result<(), String> {
    if st.strays < 8 {
        log::warn!(
            "stream: stray bank {s} part {part} len {}: {}",
            p.len(),
            hex12(p)
        );
    }
    st.strays += 1;
    *here += 1;
    if *here > MAX_STRAYS {
        return Err(format!("framing: bank {s}: more than {MAX_STRAYS} strays"));
    }
    Ok(())
}

/// Streams until `on_bank` returns false, `stop` is set, or a fault. `bank` is BANK_BYTES bytes: BANK_SAMPLES
/// little-endian u64 LA words. `prologue`: the vendor IMEM prologue (`cpu::vendor_prologue`). Restores every
/// register it touched.
pub fn run(
    usb: &rtl8822b::Usb,
    cfg: &StreamCfg,
    prologue: &[u8],
    mut on_bank: impl FnMut(&[u8], &BankInfo) -> bool,
    stop: Option<&AtomicBool>,
) -> StreamStats {
    let mut st = StreamStats::default();
    let r = Reg::new(usb);
    let t0 = Instant::now();
    let mut la = La8822b::new();
    let mut rx: Option<RxPath> = None;
    let mut reader = match Reader::new(usb) {
        Ok(rd) => rd,
        Err(e) => {
            st.error = e.to_string();
            return st;
        }
    };
    let res = stream_loop(
        &r,
        cfg,
        prologue,
        &mut on_bank,
        stop,
        &mut st,
        &mut la,
        &mut rx,
        &mut reader,
    );
    if let Err(e) = res {
        st.error = e;
    }
    st.wall_s = t0.elapsed().as_secs_f64();
    let _ = cpu::halt(&r);
    reader.stop();
    if st.wedged {
        let _ = unwedge(&r);
    }
    la.restore(&r);
    if let Some(rx) = &rx {
        rx.restore(&r);
    }
    st
}

#[allow(clippy::too_many_arguments)]
fn start(
    r: &Reg,
    cfg: &StreamCfg,
    prologue: &[u8],
    la: &mut La8822b,
    rx: &RxPath,
    reader: &mut Reader,
    skip5: u32,
) -> Result<()> {
    let period5 = 512u32 << cfg.la.rate_sel;
    let guard5 = (cfg.guard_us * 5) as u32;
    cpu::load(r, prologue, STREAM8822B_BIN)?;
    rx.apply(r)?;
    la.configure(r, &cfg.la)?;
    // (wifi-sdr reads the IGI bytes here for live gain; kept for register-trace parity)
    r.r8(0x0C50)?;
    r.r8(0x0E50)?;
    let mut trl = vec![0u8; 24 + TRAILER_PAYLOAD];
    trl[..24].copy_from_slice(&desc(TRAILER_PAYLOAD));
    r.sram_write(TRAILER_OCP, &trl)?;
    let data_desc = desc(CHUNK);
    let state: [u32; 15] = [
        0,
        0,
        0,
        0,
        0,
        1, // live data
        period5,
        guard5,
        u32::from_le_bytes(data_desc[..4].try_into().unwrap()),
        0, // not gapped
        0, // unwedge_us
        0,
        0,
        skip5,
        0,
    ];
    let bytes: Vec<u8> = state.iter().flat_map(|w| w.to_le_bytes()).collect();
    cpu::dmem_write(r, STATE_OFF, &bytes)?;
    let mut rec = [[0u32; 16]; 2];
    for b in 0..2 {
        rec[b][0] = BANK_CPU[b];
        for k in 0..4 {
            let d = (chunk_off(k) - 24) as u32;
            rec[b][1 + 2 * k] = BANK_CPU[b] + d;
            rec[b][2 + 2 * k] = c2h_request(BANK_C2H[b] + d);
        }
    }
    let bytes: Vec<u8> = rec.iter().flatten().flat_map(|w| w.to_le_bytes()).collect();
    cpu::dmem_write(r, REC_OFF, &bytes)?;
    reader.start(cfg.depth);
    reader.drain(10);
    cpu::start(r)?;
    // Now and then the CPU stalls at its first MAC-register access until the host reads the MAC block: polling
    // 0x7C0 releases it (wifi-sdr issue #2).
    let p0 = Instant::now();
    while r.r8(0x07C0)? != 0xCB && p0.elapsed() < Duration::from_millis(1) {}
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn stream_loop(
    r: &Reg,
    cfg: &StreamCfg,
    prologue: &[u8],
    on_bank: &mut impl FnMut(&[u8], &BankInfo) -> bool,
    stop: Option<&AtomicBool>,
    st: &mut StreamStats,
    la: &mut La8822b,
    rx_slot: &mut Option<RxPath>,
    reader: &mut Reader,
) -> std::result::Result<(), String> {
    let e = |e: Error| e.to_string();
    let stopped = || stop.is_some_and(|s| s.load(Ordering::Relaxed));
    let period5 = 512i32 << cfg.la.rate_sel;
    let guard5 = cfg.guard_us * 5;
    let adc_back5 =
        |at: usize| period5 - guard5 + (at as i64 * i64::from(period5) / BANK_BYTES as i64) as i32;
    let skip5 = if cfg.skip_late {
        (adc_back5(0) - BANK_SEND5).max(1) as u32
    } else {
        0
    };
    let data_desc = desc(CHUNK);
    let trl_desc = desc(TRAILER_PAYLOAD);
    let mut bank = vec![0u8; BANK_BYTES];
    let mut mend = vec![0u8; 2 * FULL];
    let mut cur: Vec<u8> = Vec::with_capacity(FULL);
    let mut seen = [false; 2];
    let mut holes = crate::Holes::new();
    let first_ms =
        ((4.0 * cfg.period_us() + f64::from(cfg.guard_us.max(0))) / 1000.0).max(20.0) as u64;

    *rx_slot = Some(RxPath::new(r).map_err(e)?);
    la.snapshot(r).map_err(e)?; // before cpu::load: its SRAM writes move the debug window
    let rx = rx_slot.as_ref().unwrap();
    start(r, cfg, prologue, la, rx, reader, skip5).map_err(e)?;

    // waits in slices of at most 20 ms so that a stop request ends a long wait early
    let next = |reader: &mut Reader, ms: u64| -> bool {
        let mut waited = 0;
        loop {
            if reader.next(Duration::from_millis(20.min(ms - waited))) {
                return true;
            }
            waited += 20;
            if waited >= ms || stopped() {
                return false;
            }
        }
    };

    let mut drops = Drops {
        recent: std::collections::VecDeque::new(),
        limit: cfg.max_drop_burst,
        ride_out: cfg.ride_out_banks,
        last_good: 0,
        riding: false,
    };
    let mut odd_k = 0u32;
    let mut seq: u32 = 0;
    loop {
        if stopped() {
            return Ok(());
        }
        let mut b = (seq & 1) as usize;
        let mut part = 0usize;
        let mut late_skip = false;
        let mut strays_here = 0u32;
        let mut bi = BankInfo {
            seq,
            bank: b,
            ..Default::default()
        };
        while part < 5 {
            let first = seq == 0 && part == 0;
            let retry = first && st.start_retries < START_RETRIES;
            if !next(reader, if retry { first_ms } else { cfg.pkt_timeout_ms }) {
                if stopped() {
                    return Ok(());
                }
                if c2h_wedged(r) {
                    st.wedged = true;
                    return Err(format!(
                        "C2H wedged (bank {seq} part {part}){}",
                        chip_state(r)
                    ));
                }
                let why = if first { chip_state(r) } else { String::new() };
                if retry {
                    log::warn!("stream: no first packet in {first_ms} ms, starting again{why}");
                    st.start_retries += 1;
                    cpu::halt(r).map_err(e)?;
                    reader.stop();
                    start(r, cfg, prologue, la, rx, reader, skip5).map_err(e)?;
                    continue;
                }
                return Err(format!(
                    "no packet within timeout (bank {seq} part {part}){why}"
                ));
            }
            let ok;
            {
                let (d, o) = reader.head();
                cur.clear();
                cur.extend_from_slice(d);
                ok = o;
            }
            if !ok {
                return Err("bulk-IN transfer failed".into());
            }
            let len = cur.len();
            let c2h = len >= 24 && cur[11] & 0x10 != 0;
            let shaped = len == 24 + CHUNK
                || len == 24 + TRAILER_PAYLOAD
                || len == FULL
                || len == CUT + 24 + TRAILER_PAYLOAD;
            if !c2h || !shaped {
                stray(st, seq, part, &cur, &mut strays_here)?;
                reader.release();
                continue;
            }
            // the trailer one part early: the bank was overrun (late start); drop it and stay in step
            if part < 4
                && len == 24 + TRAILER_PAYLOAD
                && cur[..12] == trl_desc[..12]
                && (seq < START_GRACE_BANKS
                    || late_skip
                    || drops.mid(st, seq, &format!("short ({part} of 4 parts)")))
            {
                if seq < START_GRACE_BANKS {
                    if st.start_late_skips < 4 {
                        log::warn!(
                            "stream: bank {seq} short ({part} of 4 parts) at the start of the run, dropped"
                        );
                    }
                    st.start_late_skips += 1;
                }
                late_skip = true;
                reader.release();
                break;
            }
            let mut trailer = part == 4;
            let mut use_mend = false;
            let mut off = 0usize;
            let mut plen = len;
            if !trailer && len == FULL {
                // A data packet with K bytes before it (a whole 16 KiB transfer, then K - 8 bytes): either its own
                // start twice (an RX DMA pulse freed it), or the packet before cut short (K = 15360).
                mend[..FULL].copy_from_slice(&cur);
                reader.release();
                let got = next(reader, cfg.pkt_timeout_ms) && reader.head().1;
                let k = if got { reader.head().0.len() + 8 } else { 0 };
                if !(1024..=CUT).contains(&k) || k % 1024 != 0 || mend[k..k + 12] != data_desc[..12]
                {
                    let m = mend[..FULL].to_vec();
                    stray(st, seq, part, &m, &mut strays_here)?;
                    continue; // the transfer after it (in hand or not yet come) is looked at afresh
                }
                let n2 = reader.head().0.len();
                mend[FULL..FULL + n2].copy_from_slice(reader.head().0);
                if k != CUT || part == 3 || mend[..FULL - k] == mend[k..FULL] {
                    st.mended += 1;
                    if k != 8192 {
                        odd_k += 1;
                        if odd_k <= 4 || odd_k.is_multiple_of(50) {
                            log::warn!(
                                "stream: bank {seq} part {part}: the packet came with its first {k} bytes twice, put back together ({odd_k} such this run)"
                            );
                        }
                    }
                } else {
                    if !drops.cut(st, seq, part, late_skip) {
                        return Err(format!("framing: bank {seq} part {part} cut short"));
                    }
                    late_skip = true;
                    part += 1;
                }
                use_mend = true;
                off = k;
                plen = 24 + CHUNK;
            } else if part == 3
                && len == CUT + 24 + TRAILER_PAYLOAD
                && cur[..12] == data_desc[..12]
                && cur[CUT..CUT + 12] == trl_desc[..12]
            {
                if !drops.cut(st, seq, part, late_skip) {
                    return Err(format!("framing: bank {seq} part 3 cut short"));
                }
                late_skip = true;
                part = 4;
                trailer = true;
                off = CUT;
                plen = 24 + TRAILER_PAYLOAD;
            }
            let src: &[u8] = if use_mend { &mend[off..] } else { &cur[off..] };
            let want = if trailer { &trl_desc } else { &data_desc };
            let want_len = 24 + if trailer { TRAILER_PAYLOAD } else { CHUNK };
            if plen != want_len || src[..12] != want[..12] {
                let overrun = !trailer
                    && plen == want_len
                    && seq >= START_GRACE_BANKS
                    && (late_skip
                        || drops.mid(
                            st,
                            seq,
                            &format!("part {part} overwritten ({})", hex12(src)),
                        ));
                if !overrun {
                    return Err(format!(
                        "framing: bank {seq} part {part} len {plen} desc {}",
                        hex12(src)
                    ));
                }
                late_skip = true;
            }
            if !trailer {
                bank[chunk_off(part)..chunk_off(part) + CHUNK]
                    .copy_from_slice(&src[24..24 + CHUNK]);
            } else {
                bank[..PREFIX].copy_from_slice(&src[24..24 + PREFIX]);
                let w = |i: usize| {
                    u32::from_le_bytes(
                        src[24 + PREFIX + 4 * i..24 + PREFIX + 4 * i + 4]
                            .try_into()
                            .unwrap(),
                    )
                };
                let (ts_seq, target5, start5, end5) = (w(0), w(1), w(2), w(3));
                let taken5 = [w(5), w(6), w(7), w(8)];
                let ts_skipped = w(9);
                if ts_seq != seq {
                    // the onboard program skipped banks it was too late for, and counts them
                    let jump = ts_seq.wrapping_sub(seq);
                    if ts_skipped.wrapping_sub(st.skipped) != jump || jump > 100_000 {
                        return Err(format!("trailer seq {ts_seq} != {seq}"));
                    }
                    drops.recent.clear();
                    st.mid_drops += jump;
                    st.skipped += jump;
                    if st.skipped <= 8 || st.skipped % 500 < jump {
                        log::warn!(
                            "stream: bank {ts_seq}: the chip skipped {jump} bank(s) it was too late for ({} this run)",
                            st.skipped
                        );
                    }
                    seq = ts_seq;
                    bi.seq = seq;
                    b = (seq & 1) as usize;
                    bi.bank = b;
                }
                let end_rel5 = end5.wrapping_sub(target5) as i32;
                bi.late_us = f64::from(start5.wrapping_sub(target5) as i32) / 5.0;
                bi.ship_us = f64::from(end5.wrapping_sub(start5) as i32) / 5.0;
                bi.end_us = f64::from(end_rel5) / 5.0;
                let mut late_why = String::new();
                for k in 0..4 {
                    let at5 =
                        (if k == 0 { start5 } else { taken5[k - 1] }).wrapping_sub(target5) as i32;
                    if at5 > adc_back5(chunk_off(k) - 24) - PART_MARGIN5 {
                        late_why = format!("part {k} started {} us after due", at5 / 5);
                        break;
                    }
                }
                if late_why.is_empty() && end_rel5 > adc_back5(BANK_BYTES) - PART_MARGIN5 {
                    late_why = format!("ended {} us after due", bi.end_us as i32);
                }
                if !late_why.is_empty() {
                    if seq < START_GRACE_BANKS {
                        late_skip = true;
                        if st.start_late_skips < 4 {
                            log::warn!(
                                "stream: bank {seq} {late_why} at the start of the run, dropped"
                            );
                        }
                        st.start_late_skips += 1;
                    } else if late_skip || drops.mid(st, seq, &late_why) {
                        late_skip = true;
                    } else {
                        return Err(format!("deadline: bank {seq} {late_why}"));
                    }
                }
            }
            reader.release();
            part += 1;
        }
        if late_skip {
            seen[b] = true;
            holes.forget(b);
            seq = seq.wrapping_add(1);
            continue;
        }
        // the CPU-written windows (descriptors, the sentinel in the last sample) must have been overwritten
        if seen[b] {
            for k in 0..4 {
                if bank[chunk_off(k) - 24..chunk_off(k) - 12] == data_desc[..12] {
                    bi.stale = true;
                    st.repaired += 1;
                    mend_window(&mut bank, (chunk_off(k) - 24) / 8, 3);
                }
            }
            if bank[BANK_BYTES - 8..] == SENTINEL {
                bi.stale = true;
                st.repaired += 1;
                let n = BANK_BYTES / 8;
                let w = word(&bank, n - 2);
                bank[BANK_BYTES - 8..].copy_from_slice(&w.to_le_bytes());
            }
        }
        seen[b] = true;
        let hc = holes.mend(&mut bank[..BANK_BYTES], b);
        st.repeats += u64::from(hc.held);
        st.unwritten += u64::from(hc.unwritten);
        st.banks += 1;
        st.stale += u32::from(bi.stale);
        st.late_max_us = st.late_max_us.max(bi.late_us);
        st.ship_max_us = st.ship_max_us.max(bi.ship_us);
        st.end_max_us = st.end_max_us.max(bi.end_us);
        drops.last_good = seq;
        if !on_bank(&bank, &bi) {
            return Ok(());
        }
        seq = seq.wrapping_add(1);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn mend_window_interpolates_iq() {
        let mut bank = vec![0u8; 64];
        let pack =
            |i: i32, q: i32, hi: u64| (hi << 24) | (i as u64 & 0xFFF) | ((q as u64 & 0xFFF) << 12);
        bank[8..16].copy_from_slice(&pack(-100, 40, 0x5A).to_le_bytes());
        bank[16..40].copy_from_slice(&[0xA8; 24]); // a descriptor over 3 samples
        bank[40..48].copy_from_slice(&pack(300, -360, 0x11).to_le_bytes());
        super::mend_window(&mut bank, 2, 3);
        let got: Vec<(i32, i32)> = (2..5)
            .map(|k| {
                let w = super::word(&bank, k);
                (crate::la_i(w), crate::la_q(w))
            })
            .collect();
        assert_eq!(got, vec![(0, -60), (100, -160), (200, -260)]);
        assert_eq!(super::word(&bank, 2) >> 24, 0x5A);
    }

    use super::*;

    #[test]
    fn descriptors_and_requests() {
        // as the reference trace stages them
        assert_eq!(desc(TRAILER_PAYLOAD)[..4], [0xa8, 0x00, 0x00, 0x80]);
        assert_eq!(
            u32::from_le_bytes(desc(CHUNK)[..4].try_into().unwrap()),
            0x8000_3fe0
        );
        assert_eq!(c2h_request(0x16000 + 0x68), 0x0101_6068);
        assert_eq!(STREAM8822B_BIN.len(), 320);
    }
}
