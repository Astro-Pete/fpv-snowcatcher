//! The analog video decoder: discriminator output (MHz, one sample at a time) -> RGB frames.
//!
//! Port of kepyur `Decoder` (`video.cpp`, PlayRX v0.9.3.43), which follows vtx-spike's `vtxview.cpp`.
//! Ported so far: sync and luma filters (classic and comb), adaptive comb, acquisition, sync-gated levels,
//! the line PLL with freewheel and re-phase, vertical sync and fields, burst PLL and colour (NTSC, PAL-D),
//! sparkle repair, smooth lines (edge-based line averaging), woven frames.
//! Two-core decoding (the filter half and the track half on two threads): `two_core`.
//! Not yet: denoise, edge colour, still weave, the widescreen signal, async frames.

use crate::Cf32;
use crate::biquad::{Biquad, group_delay};
use std::f64::consts::PI;

// 0.7071 (not 1/sqrt 2) is upstream's Q: kept so the filters match it exactly
#[allow(clippy::approx_constant)]
const Q_BUTTERWORTH: f64 = 0.7071;

/// Timing of one video standard (upstream `VideoStd`).
#[derive(Debug, PartialEq)]
pub struct VideoStd {
    /// Line period.
    pub t_us: f64,
    /// Active video start after the hsync leading edge.
    pub a0_us: f64,
    /// Active video width.
    pub aw_us: f64,
    /// Active lines per field.
    pub active: usize,
    /// Lines from the field's first broad pulse to the first active line.
    pub skip: i64,
    pub name: &'static str,
}

pub static NTSC: VideoStd = VideoStd {
    t_us: 63.5556,
    a0_us: 9.4,
    aw_us: 52.6,
    active: 240,
    skip: 18,
    name: "NTSC",
};
pub static PAL: VideoStd = VideoStd {
    t_us: 64.0,
    a0_us: 10.5,
    aw_us: 52.0,
    active: 288,
    skip: 22,
    name: "PAL",
};

fn is_pal(s: &VideoStd) -> bool {
    std::ptr::eq(s, &PAL)
}

fn subcarrier(s: &VideoStd) -> f64 {
    if is_pal(s) {
        4.433_618_75e6
    } else {
        315e6 / 88.0
    }
}

/// A finished picture: 4 bytes per pixel (R, G, B, 0xff). Valid only during the callback.
pub struct Frame<'a> {
    pub data: &'a [u8],
    pub width: usize,
    /// 480 (NTSC) or 576 (PAL)
    pub height: usize,
    pub std: &'static VideoStd,
}

pub type FrameSink = Box<dyn FnMut(&Frame) + Send>;

/// Rows of the picture as they are finished, for a low-latency display (field mode only). `data` is the whole
/// picture as built so far (the rows past `y1` still hold the previous field); `y0..y1` are the rows just written.
/// Valid only during the callback.
pub struct Lines<'a> {
    pub data: &'a [u8],
    pub width: usize,
    pub height: usize,
    pub y0: usize,
    pub y1: usize,
    pub std: &'static VideoStd,
}

pub type LineSink = Box<dyn FnMut(&Lines) + Send>;

/// A discriminator sample's mark (`decode`'s `bad`): the data here was lost on the way and stood in for
/// (`FrontEnd::stand_in`). A line touching one keeps the previous picture's row (sparkle repair on).
pub const MARK_LOST: u8 = 2;

/// With sparkle repair, a row can still be redrawn until this many rows after it have come in.
const MEND_LAG: i64 = 3;

#[derive(Debug, Clone, Copy)]
pub struct DecoderOpts {
    pub width: usize,
    /// true: every field as a picture (60/50 Hz); false: two fields woven into frames.
    pub fields: bool,
    /// None: automatic.
    pub std_force: Option<&'static VideoStd>,
    /// Only try sync at the high-frequency end.
    pub force_invert: bool,
    /// Decode colour (falls back to grey when there is no usable burst).
    pub colour: bool,
    /// NTSC brightness: true = comb (colour cancelled with the line before; sharp, no ringing),
    /// false = classic (3 MHz low-pass + subcarrier notch). PAL always uses the notch.
    pub comb_luma: bool,
    /// Adaptive comb: falls back to the notch where the line before is clearly different (OSD text, horizons).
    pub adaptive_comb: bool,
    /// Sparkle repair: FM clicks patched over, badly hit lines redrawn from their neighbours.
    pub repair: bool,
    /// Smooth lines: each field's lines in their own place, the lines between interpolated along edges.
    /// Off: each field line shown twice.
    pub smooth_lines: bool,
    /// Noise reduction: still parts of the picture blended with the last picture (`denoise`).
    pub denoise: bool,
    /// Clean colour at sharp edges: the colour fringes beside OSD text faded out (`edge_colour`).
    pub edge_colour: bool,
    /// Still weave (with smooth lines): where nothing moved, the line between is the other field's real line.
    pub still_weave: bool,
}

/// The decoder's switches that can change while it runs (`Decoder::set_live_opts`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Switches {
    pub repair: bool,
    pub adaptive_comb: bool,
    pub smooth_lines: bool,
    pub colour: bool,
    pub denoise: bool,
    pub edge_colour: bool,
    pub still_weave: bool,
}

impl Default for DecoderOpts {
    /// The settings upstream's `kp_replay` decodes with (and so the reference frames).
    fn default() -> Self {
        DecoderOpts {
            width: 720,
            fields: true,
            std_force: None,
            force_invert: false,
            colour: true,
            comb_luma: true,
            adaptive_comb: false,
            repair: false,
            smooth_lines: false,
            denoise: false,
            edge_colour: false,
            still_weave: false,
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct DecoderStats {
    pub acquiring: bool,
    /// Levels in MHz of discriminator output.
    pub sign: f32,
    pub tip: f32,
    pub blank: f32,
    /// Since the last acquisition.
    pub lines: u64,
    pub lines_locked: u64,
    /// Since construction.
    pub fields: u64,
    pub frames: u64,
    pub acquisitions: u64,
    pub losses: u64,
    /// Line grid moved onto a jumped signal without re-acquiring.
    pub rephases: u64,
    pub clicks_repaired: u64,
    pub lines_kept: u64,
    /// Lines over lost data that kept the previous picture's row.
    pub lines_lost: u64,
    /// Tracked line period.
    pub line_us: f64,
    /// Locked fraction over the last ~2 fields.
    pub lock_recent: f32,
    /// Colour is being decoded (burst present and steady).
    pub colour: bool,
    /// Mean burst phase error (rad).
    pub burst_err: f32,
    pub std_name: &'static str,
    /// Noise reduction: the picture's estimated noise (0..255 steps) and the fraction of the last field blended.
    pub denoise_noise: f32,
    pub denoise_still: f32,
}

const RING: usize = 65536;
const MASK: u64 = (RING - 1) as u64;
const RECENT: usize = 1024;
const HIST_BINS: usize = 800;
const HLO: f64 = -8.0;
const HHI: f64 = 8.0;

#[inline(always)]
fn ri(i: u64) -> usize {
    (i & MASK) as usize
}

#[inline(always)]
fn ri_i(i: i64) -> usize {
    (i as u64 & MASK) as usize
}

/// A ring buffer of fixed size: indices masked with `MASK` need no bounds check.
fn ring<T: Copy>(v: T) -> Box<[T; RING]> {
    vec![v; RING]
        .into_boxed_slice()
        .try_into()
        .unwrap_or_else(|_| unreachable!())
}

/// IEEE remainder (C's `std::remainder`).
fn remainder(x: f64, y: f64) -> f64 {
    x - (x / y).round_ties_even() * y
}

pub struct Decoder {
    fs: f64,
    sink: Option<FrameSink>,
    line_sink: Option<LineSink>,
    /// Field rows written to `frame` for the line sink, and rows whose in-between line is written (smooth lines).
    own_done: usize,
    between_done: usize,
    o: DecoderOpts,
    std_: &'static VideoStd,
    sign: f32,
    tip: f32,
    blank: f32,
    thr: f32,
    n: u64,
    luma_ring: Box<[f32; RING]>,
    chroma_ring: Box<[Cf32; RING]>,
    bad_ring: Box<[u8; RING]>,
    // colour
    cl_r1: Biquad,
    cl_r2: Biquad,
    cl_i1: Biquad,
    cl_i2: Biquad,
    lo: Cf32,
    lo_step: Cf32,
    c_phase: f64,
    c_dphi: f64,
    c_last_line: i64,
    c_mag: f32,
    c_err: f32,
    colour_on: bool,
    c_good: i32,
    prev_uv: Vec<Cf32>,
    comb_on: bool,
    cdel_comb: f64,
    /// The filter half (None while it runs elsewhere: `two_core`).
    filt: Option<Box<FilterHalf>>,
    // pulses and lines
    low: bool,
    longrun: bool,
    low_start: u64,
    t: f64,
    line_start: f64,
    lines: u64,
    lines_locked: u64,
    line_idx: u64,
    acquisitions: u64,
    losses: u64,
    line_low: u64,
    line_has_longrun: bool,
    line_longrun_start: u64,
    prev_line_vsync: bool,
    // sparkle repair
    bad_from: i64,
    mend_field: u64,
    mend_cur: i32,
    clicks_repaired: u64,
    lines_kept: u64,
    lines_lost: u64,
    dn: crate::denoise::Denoise,
    ec: crate::edge_colour::EdgeColour,
    sw: crate::still_weave::Weave,
    // acquisition
    acq: Vec<f32>,
    acq_n: usize,
    acquiring: bool,
    // pictures
    field_a: Vec<u8>,
    field_b: Vec<u8>,
    frame: Vec<u8>,
    have_a: bool,
    have_b: bool,
    cur_field: i32,
    field_line0: i64,
    frames_out: u64,
    fields_seen: u64,
    // levels
    hist: Vec<u32>,
    hdec: i32,
    hist_count: u64,
    gated_lines: u64,
    miss_run: i32,
    stray_run: i32,
    last_stray: f64,
    rephases: u64,
    recent: [u8; RECENT],
    recent_pos: usize,
    recent_n: usize,
    recent_locked: usize,
}

impl Decoder {
    pub fn new(fs: f64, sink: Option<FrameSink>, o: DecoderOpts) -> Self {
        let o = DecoderOpts {
            width: o.width.clamp(1, MAX_W),
            ..o
        };
        let lp_luma = Biquad::lowpass(3.0e6, fs, 0.54);
        let lp_luma2 = Biquad::lowpass(3.0e6, fs, 1.31);
        let lp_wide = Biquad::lowpass(4.8e6, fs, 0.6);
        // colour/brightness registration: the classic chain was aligned by hand (0.21 us); the comb luma filter is
        // faster, so colour must come that much later relative to it
        let classic = group_delay(lp_luma, Some(lp_luma2), None);
        let comb = group_delay(lp_wide, None, None);
        let mut d = Decoder {
            fs,
            sink,
            line_sink: None,
            own_done: 0,
            between_done: 0,
            o,
            std_: &NTSC,
            sign: 1.0,
            tip: -1.0,
            blank: 0.0,
            thr: -0.5,
            n: 0,
            luma_ring: ring(0.0),
            chroma_ring: ring(Cf32::new(0.0, 0.0)),
            bad_ring: ring(0),
            // chroma: mixed down by the subcarrier, 4th-order Butterworth low-pass at 1.2 MHz (U/V bandwidth)
            cl_r1: Biquad::lowpass(1.2e6, fs, 0.54),
            cl_r2: Biquad::lowpass(1.2e6, fs, 1.31),
            cl_i1: Biquad::lowpass(1.2e6, fs, 0.54),
            cl_i2: Biquad::lowpass(1.2e6, fs, 1.31),
            lo: Cf32::new(1.0, 0.0),
            lo_step: Cf32::new(1.0, 0.0),
            c_phase: 0.0,
            c_dphi: 0.0,
            c_last_line: -1,
            c_mag: 0.0,
            c_err: 1.0,
            colour_on: false,
            c_good: 0,
            prev_uv: Vec::new(),
            comb_on: false,
            cdel_comb: 0.21e-6 * fs + (classic - comb),
            filt: Some(Box::new(FilterHalf::new(
                fs,
                lp_luma,
                lp_luma2,
                lp_wide,
                o.adaptive_comb,
            ))),
            low: false,
            longrun: false,
            low_start: 0,
            t: 0.0,
            line_start: -1.0,
            lines: 0,
            lines_locked: 0,
            line_idx: 0,
            acquisitions: 0,
            losses: 0,
            line_low: 0,
            line_has_longrun: false,
            line_longrun_start: 0,
            prev_line_vsync: false,
            bad_from: -1,
            mend_field: u64::MAX,
            mend_cur: -1,
            clicks_repaired: 0,
            lines_kept: 0,
            lines_lost: 0,
            dn: crate::denoise::Denoise::default(),
            ec: crate::edge_colour::EdgeColour::default(),
            sw: crate::still_weave::Weave::new(),
            acq: vec![0.0; (fs * 0.06) as usize], // 60 ms
            acq_n: 0,
            acquiring: true,
            field_a: Vec::new(),
            field_b: Vec::new(),
            frame: Vec::new(),
            have_a: false,
            have_b: false,
            cur_field: -1,
            field_line0: 0,
            frames_out: 0,
            fields_seen: 0,
            hist: vec![0; HIST_BINS],
            hdec: 0,
            hist_count: 0,
            gated_lines: 0,
            miss_run: 0,
            stray_run: 0,
            last_stray: -1.0,
            rephases: 0,
            recent: [0; RECENT],
            recent_pos: 0,
            recent_n: 0,
            recent_locked: 0,
        };
        d.set_std(o.std_force.unwrap_or(&NTSC));
        d
    }

    /// Rows as they are finished (field mode), in addition to whole pictures.
    pub fn set_line_sink(&mut self, s: Option<LineSink>) {
        self.line_sink = s;
    }

    pub fn opts(&self) -> &DecoderOpts {
        &self.o
    }

    /// Changes the switches that take effect at once (repair, adaptive comb, smooth lines, colour).
    pub fn set_live_opts(&mut self, s: Switches) {
        self.o.denoise = s.denoise;
        self.o.edge_colour = s.edge_colour;
        self.o.still_weave = s.still_weave;
        self.o.repair = s.repair;
        self.o.adaptive_comb = s.adaptive_comb;
        if let Some(f) = self.filt.as_mut() {
            f.adaptive = s.adaptive_comb;
        }
        self.o.smooth_lines = s.smooth_lines;
        self.o.colour = s.colour;
    }

    pub fn stats(&self) -> DecoderStats {
        DecoderStats {
            acquiring: self.acquiring,
            sign: self.sign,
            tip: self.tip,
            blank: self.blank,
            lines: self.lines,
            lines_locked: self.lines_locked,
            fields: self.fields_seen,
            frames: self.frames_out,
            acquisitions: self.acquisitions,
            losses: self.losses,
            rephases: self.rephases,
            clicks_repaired: self.clicks_repaired,
            lines_kept: self.lines_kept,
            lines_lost: self.lines_lost,
            line_us: self.t / self.fs * 1e6,
            lock_recent: if self.recent_n > 0 {
                self.recent_locked as f32 / self.recent_n as f32
            } else {
                0.0
            },
            colour: self.colour_on,
            burst_err: self.c_err,
            std_name: self.std_.name,
            denoise_noise: self.dn.stats().0,
            denoise_still: if self.o.denoise {
                self.dn.stats().1
            } else {
                0.0
            },
        }
    }

    /// Discriminator output (MHz) -> frames. `bad`: the front end's click marks (sparkle repair).
    pub fn decode(&mut self, d: &[f32], bad: Option<&[u8]>) {
        // one sample at a time through both halves: the filter half sees the track half's values as they are
        let Some(mut f) = self.filt.take() else {
            return;
        };
        match bad {
            Some(b) => {
                for (&x, &bd) in d.iter().zip(b) {
                    let y = f.sample(x, self.published());
                    self.track(y, bd);
                }
            }
            None => {
                for &x in d {
                    let y = f.sample(x, self.published());
                    self.track(y, 0);
                }
            }
        }
        self.filt = Some(f);
    }

    /// What the filter half uses of the track half's state.
    #[inline(always)]
    pub(crate) fn published(&self) -> Published {
        Published {
            t: self.t,
            depth: self.blank - self.tip,
            comb: self.comb_on,
            std: self.std_,
        }
    }

    /// Takes the filter half out (to run it on another thread: `TwoCore`).
    pub(crate) fn take_filter(&mut self) -> Option<Box<FilterHalf>> {
        self.filt.take()
    }

    /// The track half: colour, the line grid, drawing the lines, the pictures.
    #[inline(always)]
    pub(crate) fn track(&mut self, y: Filtered, bad: u8) {
        self.luma_ring[ri(self.n)] = y.luma;
        self.bad_ring[ri(self.n)] = bad;
        let m = y.m;
        if self.o.colour {
            // the oscillator's phase belongs to the absolute sample index: burst and picture share it
            let c = y.cin * self.lo.conj();
            self.lo *= self.lo_step;
            if self.n & 4095 == 0 {
                self.lo /= self.lo.norm();
            }
            let re = self.cl_r2.run(self.cl_r1.run(c.re));
            let im = self.cl_i2.run(self.cl_i1.run(c.im));
            self.chroma_ring[ri(self.n)] = Cf32::new(re, im);
        }
        let now = self.n;
        self.n += 1;
        if self.acquiring {
            if self.acq_n < self.acq.len() {
                self.acq[self.acq_n] = m;
                self.acq_n += 1;
            } else {
                self.acquire();
            }
            return;
        }
        if self.gated_lines < 64 {
            self.track_levels(m); // until the sync-gated measurement has settled
        }
        let w = self.sign * m;
        // pulse tracking
        if !self.low && w < self.thr {
            self.low = true;
            self.low_start = now;
            self.longrun = false;
        } else if self.low {
            if !self.longrun && (now - self.low_start) as f64 > 0.3 * self.t {
                self.longrun = true;
                if !self.line_has_longrun {
                    self.line_has_longrun = true;
                    self.line_longrun_start = self.low_start;
                }
            }
            if w >= self.thr {
                self.low = false;
                let wid = (now - self.low_start) as f64 / self.fs * 1e6;
                if wid > 3.0 && wid < 6.5 {
                    self.on_hsync(self.low_start as f64);
                }
            }
            self.line_low += 1;
        }
        // freewheel: line overdue by > 8 % with no edge
        if self.line_start >= 0.0 && now as f64 > self.line_start + self.t * 1.08 {
            let ls = self.line_start;
            self.miss_run += 1;
            self.count_line(false);
            self.render_line(ls, false);
            self.close_line(ls + self.t);
            self.check_lost();
        }
    }

    fn set_std(&mut self, s: &'static VideoStd) {
        self.std_ = s;
        self.t = s.t_us * 1e-6 * self.fs;
        self.field_a = vec![0; self.o.width * s.active * 4];
        self.field_b = self.field_a.clone();
        self.frame = vec![0; self.o.width * s.active * 2 * 4];
        let a = 2.0 * PI * subcarrier(s) / self.fs;
        self.lo_step = Cf32::new(a.cos() as f32, a.sin() as f32);
        self.comb_on = self.o.comb_luma && !is_pal(s); // PAL's colour needs a two-line comb: notch for now
        self.prev_uv = vec![Cf32::new(0.0, 0.0); self.o.width];
        self.colour_on = false;
        self.c_good = 0;
        self.c_last_line = -1;
    }

    fn count_line(&mut self, locked: bool) {
        self.lines += 1;
        if locked {
            self.lines_locked += 1;
        }
        if self.recent_n == RECENT {
            self.recent_locked -= usize::from(self.recent[self.recent_pos]);
        } else {
            self.recent_n += 1;
        }
        self.recent[self.recent_pos] = u8::from(locked);
        self.recent_locked += usize::from(locked);
        self.recent_pos = (self.recent_pos + 1) % RECENT;
    }

    /// Lost when fewer than 40 % of the last ~2 fields' lines found their hsync.
    fn check_lost(&mut self) {
        let window = RECENT.min(2 * if is_pal(self.std_) { 312 } else { 262 });
        if self.recent_n < window {
            return;
        }
        if self.recent_locked * 10 < self.recent_n * 4 {
            self.losses += 1;
            log::info!(
                "video: lost lock ({}/{} recent lines), re-acquiring",
                self.recent_locked,
                self.recent_n
            );
            self.restart_acquisition();
        }
    }

    fn restart_acquisition(&mut self) {
        self.acquiring = true;
        self.acq_n = 0;
        self.lines = 0;
        self.lines_locked = 0;
        self.cur_field = -1;
        self.have_a = false;
        self.have_b = false;
        self.recent_n = 0;
        self.recent_locked = 0;
        self.recent_pos = 0;
        self.line_start = -1.0;
        self.gated_lines = 0;
        self.miss_run = 0;
        self.stray_run = 0;
        self.last_stray = -1.0;
    }

    #[inline(always)]
    fn hist_bin(v: f32) -> i32 {
        ((f64::from(v) - HLO) / (HHI - HLO) * HIST_BINS as f64) as i32
    }

    /// Level tracking histogram (every 8th sample), refreshed every ~40 ms.
    fn track_levels(&mut self, m: f32) {
        self.hdec = self.hdec.wrapping_add(1);
        if self.hdec & 7 != 0 {
            return;
        }
        let b = Self::hist_bin(self.sign * m);
        if (0..HIST_BINS as i32).contains(&b) {
            self.hist[b as usize] += 1;
            self.hist_count += 1;
        }
        if self.hist_count >= (self.fs * 0.04 / 8.0) as u64 {
            if let Some((t, bl)) = self.levels_from_hist(self.hist_count as u32) {
                self.tip = 0.8 * self.tip + 0.2 * t;
                self.blank = 0.8 * self.blank + 0.2 * bl;
                self.thr = 0.5 * (self.tip + self.blank);
            }
            self.hist.fill(0);
            self.hist_count = 0;
        }
    }

    fn levels_from_acq(&mut self, sgn: f32) -> Option<(f32, f32)> {
        self.hist.fill(0);
        let mut total = 0u32;
        for i in (0..self.acq_n).step_by(4) {
            let b = Self::hist_bin(sgn * self.acq[i]);
            if !(0..HIST_BINS as i32).contains(&b) {
                continue;
            }
            self.hist[b as usize] += 1;
            total += 1;
        }
        let r = self.levels_from_hist(total);
        self.hist.fill(0);
        r
    }

    /// Sync tip and blanking from the histogram's two lowest clear peaks.
    fn levels_from_hist(&self, total: u32) -> Option<(f32, f32)> {
        let nb = HIST_BINS as i32;
        if total < 1000 {
            return None;
        }
        let h = &self.hist;
        let (mut p0, mut p1) = (0i32, nb - 1);
        let mut c = 0u32;
        for i in 0..nb {
            c += h[i as usize];
            if f64::from(c) >= f64::from(total) * 0.005 {
                p0 = i;
                break;
            }
        }
        c = 0;
        for i in (0..nb).rev() {
            c += h[i as usize];
            if f64::from(c) >= f64::from(total) * 0.005 {
                p1 = i;
                break;
            }
        }
        if p1 - p0 < 20 {
            return None;
        }
        let mut sm = vec![0f32; HIST_BINS];
        for i in 0..nb {
            let mut s = 0f32;
            for k in -4..=4 {
                let j = i + k;
                if j >= 0 && j < nb {
                    s += h[j as usize] as f32;
                }
            }
            sm[i as usize] = s / 9.0;
        }
        let mut mx = 0f32;
        for i in p0..=p1 {
            mx = mx.max(sm[i as usize]);
        }
        let mut peaks: Vec<i32> = Vec::new();
        let dist = 3.max((p1 - p0) / 40);
        for i in p0..=p1 {
            if sm[i as usize] < mx * 0.02 {
                continue;
            }
            let mut ok = true;
            let mut k = -dist;
            while k <= dist && ok {
                let j = i + k;
                if k != 0 && j >= 0 && j < nb && sm[j as usize] > sm[i as usize] {
                    ok = false;
                }
                k += 1;
            }
            if ok && peaks.last().is_none_or(|&l| i - l > dist) {
                peaks.push(i);
            }
        }
        if peaks.len() < 2 {
            return None;
        }
        let bw = ((HHI - HLO) / f64::from(nb)) as f32;
        let tipv = HLO as f32 + (peaks[0] as f32 + 0.5) * bw;
        let span = (p1 - p0) as f32 * bw;
        for &pk in &peaks[1..] {
            let v = HLO as f32 + (pk as f32 + 0.5) * bw;
            if v - tipv > 0.12 * span {
                return Some((tipv, v));
            }
        }
        None
    }

    /// Acquisition: polarity, levels and line period from a 60 ms buffer.
    fn acquire(&mut self) {
        let (mut best, mut bt, mut bb, mut bs) = (0f32, 0f32, 0f32, 0f32);
        for sgn in [1.0f32, -1.0] {
            if self.o.force_invert && sgn > 0.0 {
                continue;
            }
            let Some((t, b)) = self.levels_from_acq(sgn) else {
                continue;
            };
            let th = 0.5 * (t + b);
            let mut edges: Vec<f64> = Vec::new();
            let (mut lo, mut ls) = (false, 0usize);
            for i in 0..self.acq_n {
                let v = sgn * self.acq[i];
                if !lo && v < th {
                    lo = true;
                    ls = i;
                } else if lo && v >= th {
                    lo = false;
                    let w = (i - ls) as f64 / self.fs * 1e6;
                    if w > 3.0 && w < 6.5 {
                        edges.push(ls as f64);
                    }
                }
            }
            if edges.len() < 30 {
                continue;
            }
            let mut good: Vec<f64> = edges
                .windows(2)
                .map(|e| (e[1] - e[0]) / self.fs * 1e6)
                .filter(|&iv| iv > 62.5 && iv < 65.0)
                .collect();
            let score = good.len() as f32 / (edges.len() - 1) as f32;
            log::debug!(
                "video acq: sign {sgn:+} tip {t:.2} blank {b:.2}, {} pulses, score {score:.2}",
                edges.len()
            );
            if score > best && !good.is_empty() {
                best = score;
                bs = sgn;
                bt = t;
                bb = b;
                good.sort_by(f64::total_cmp);
                let tus = good[good.len() / 2];
                if self.o.std_force.is_none() {
                    let s: &'static VideoStd = if (tus - NTSC.t_us).abs() < (tus - PAL.t_us).abs() {
                        &NTSC
                    } else {
                        &PAL
                    };
                    if !std::ptr::eq(s, self.std_) {
                        self.set_std(s);
                    }
                }
                self.t = tus * 1e-6 * self.fs;
            }
        }
        if best > 0.3 {
            self.sign = bs;
            self.tip = bt;
            self.blank = bb;
            self.thr = 0.5 * (self.tip + self.blank);
            self.acquiring = false;
            self.line_start = -1.0;
            self.acquisitions += 1;
            log::info!(
                "video: acquired, sync {} end, tip {:.2} blank {:.2} MHz, line {:.3} us -> {}, score {:.2}",
                if self.sign > 0.0 { "low" } else { "high" },
                self.tip,
                self.blank,
                self.t / self.fs * 1e6,
                self.std_.name,
                best
            );
        }
        self.acq_n = 0;
    }

    /// Burst: updates the reference phase from the chroma over the burst window; false when there is no colour.
    fn burst(&mut self, ls: f64, pal_v: &mut bool) -> bool {
        let us = 1e-6 * self.fs;
        let (i0, i1) = ((ls + 6.0 * us) as i64, (ls + 7.8 * us) as i64);
        if i1 >= self.n as i64 || self.n as i64 - i0 > MASK as i64 {
            return false;
        }
        let mut b = Cf32::new(0.0, 0.0);
        for i in i0..i1 {
            b += self.chroma_ring[ri_i(i)];
        }
        b /= (i1 - i0) as f32;
        let mag = b.norm();
        let li = self.line_idx as i64;
        let pred = if self.c_last_line < 0 {
            f64::from(b.arg())
        } else {
            self.c_phase + self.c_dphi * (li - self.c_last_line) as f64
        };
        let mut e = f64::from((b * Cf32::from_polar(1.0, (-pred) as f32)).arg());
        *pal_v = false;
        if is_pal(self.std_) {
            // the burst sits 45 degrees either side of the reference: a normal line's burst lands at -45 at
            // baseband, a V-switched line's at +45
            *pal_v = e > 0.0;
            e += if *pal_v { -PI / 4.0 } else { PI / 4.0 };
        }
        if self.c_last_line < 0 {
            self.c_phase = pred + e;
            self.c_dphi = 0.0;
        } else {
            self.c_phase = pred + 0.2 * e;
            self.c_dphi += 0.01 * e / (li - self.c_last_line).max(1) as f64;
        }
        self.c_phase = remainder(self.c_phase, 2.0 * PI);
        self.c_last_line = li;
        self.c_mag += 0.05 * (mag - self.c_mag);
        self.c_err += 0.05 * (e.abs() as f32 - self.c_err);
        // colour killer, with hysteresis: a burst near the expected size (~1/4 of the sync depth) and steady
        let ok = self.c_mag > 0.08 * (self.blank - self.tip) && self.c_err < 0.5;
        self.c_good = if ok {
            (self.c_good + 1).min(60)
        } else {
            (self.c_good - 2).max(0)
        };
        if !self.colour_on && self.c_good >= 40 {
            self.colour_on = true;
        }
        if self.colour_on && self.c_good == 0 {
            self.colour_on = false;
        }
        self.colour_on
    }

    fn render_line(&mut self, ls: f64, locked_line: bool) {
        if self.cur_field < 0 {
            return;
        }
        let k = self.line_idx as i64 - self.field_line0 - self.std_.skip;
        if k < 0 || k >= self.std_.active as i64 {
            return;
        }
        let rep = self.o.repair;
        if rep && self.over_lost(ls) {
            // the data under this line was lost: the row keeps the previous picture of this field (~33 ms old)
            // rather than the stand-in's flat grey; levels and colour aren't measured from it
            self.lines_lost += 1;
            self.bad_from = -1;
            if self.line_sink.is_some() {
                self.emit_lines((k + 1 - MEND_LAG).max(0) as usize);
            }
            return;
        }
        if locked_line {
            self.measure_levels(ls);
        }
        let hit = rep && self.patch_line(ls); // clicks patched; true = still badly hit
        let mut pal_v = false;
        let col = self.o.colour && locked_line && self.burst(ls, &mut pal_v);
        let width = self.o.width;
        let fs = self.fs;
        let a0 = self.std_.a0_us * 1e-6 * fs;
        let aw = self.std_.aw_us * 1e-6 * fs;
        let white = self.blank + 2.5 * (self.blank - self.tip);
        let yscale = 1.0 / (white - self.blank);
        // chroma -> U/V in luma units: the burst is 20/92.5 (NTSC) or 0.15/0.7 (PAL) of black-to-white
        let k_uv = 0.215 / self.c_mag.max(1e-6);
        let rot = Cf32::from_polar(1.0, (-self.c_phase) as f32);
        let cdel = if self.comb_on {
            self.cdel_comb
        } else {
            0.21e-6 * fs
        }; // chroma minus luma filter delay
        let pal = is_pal(self.std_);
        let (sign, blank, n) = (self.sign, self.blank, self.n as i64);
        let field = if self.cur_field == 0 {
            &mut self.field_a
        } else {
            &mut self.field_b
        };
        let row = &mut field[k as usize * width * 4..(k as usize + 1) * width * 4];
        let dn = self.o.denoise;
        if dn {
            self.dn.keep(row); // this row as it was shown last field
        }
        let ec = col && self.o.edge_colour;
        if ec {
            self.ec.start_row(width);
        }
        for x in 0..width {
            let p = ls + a0 + aw * x as f64 / width as f64;
            let i0 = p as i64;
            let px = &mut row[x * 4..x * 4 + 4];
            if i0 + 8 >= n || n - i0 > MASK as i64 - 8 {
                px.copy_from_slice(&[0, 0, 0, 0xff]);
                continue;
            }
            let f = (p - i0 as f64) as f32;
            let (v0, v1) = (self.luma_ring[ri_i(i0)], self.luma_ring[ri_i(i0 + 1)]);
            let y = sign * (v0 + (v1 - v0) * f - sign * blank) * yscale;
            if ec {
                self.ec.y[x] = y;
            }
            let (mut r, mut g, mut bl) = (y, y, y);
            if col {
                let pc = p + cdel;
                let j0 = pc as i64;
                let fc = (pc - j0 as f64) as f32;
                let (c0, c1) = (self.chroma_ring[ri_i(j0)], self.chroma_ring[ri_i(j0 + 1)]);
                let c = (c0 + (c1 - c0) * fc) * rot * k_uv;
                let (mut u, mut v) = (-c.re, -c.im);
                if pal {
                    if pal_v {
                        v = -v;
                    }
                    let cur = Cf32::new(u, v);
                    let avg = (cur + self.prev_uv[x]) * 0.5; // PAL-D: hue errors cancel between lines
                    self.prev_uv[x] = cur;
                    u = avg.re;
                    v = avg.im;
                }
                r = y + 1.140 * v;
                g = y - 0.395 * u - 0.581 * v;
                bl = y + 2.032 * u;
            }
            let q = |z: f32| (z * 255.0).clamp(0.0, 255.0) as u8;
            px.copy_from_slice(&[q(r), q(g), q(bl), 0xff]);
        }
        if ec {
            self.ec.finish_row(row, k, self.fields_seen);
        }
        if dn {
            self.dn.row(row);
        }
        if rep {
            self.mend_rows(k, hit);
        }
        if self.line_sink.is_some() {
            let done = if rep { k + 1 - MEND_LAG } else { k + 1 };
            self.emit_lines(done.max(0) as usize);
        }
    }

    /// The line sink: writes the field rows below `upto` (and the in-between lines they complete) into the picture
    /// and hands on the rows written. The same lines `deliver` builds, so the finished picture is unchanged.
    fn emit_lines(&mut self, upto: usize) {
        let Some(sink) = self.line_sink.as_mut() else {
            return;
        };
        if !self.o.fields || self.cur_field < 0 {
            return;
        }
        let (w, act) = (self.o.width, self.std_.active);
        let upto = upto.min(act);
        let upper = self.cur_field == 1;
        let f = if self.cur_field == 0 {
            &self.field_a
        } else {
            &self.field_b
        };
        let rowb = w * 4;
        let (mut y0, mut y1) = (usize::MAX, 0usize);
        if self.o.smooth_lines {
            let which = self.cur_field as usize;
            let weave = self.o.still_weave;
            if weave {
                self.sw.rows(which, f, w, upto);
            }
            let weave = weave && self.sw.ready(which, w * act, self.fields_seen);
            let g = if which == 0 {
                &self.field_b
            } else {
                &self.field_a
            };
            for r in self.own_done..upto {
                let line = own_line(&mut self.frame, f, upper, w, r);
                (y0, y1) = (y0.min(line), y1.max(line + 1));
            }
            self.own_done = self.own_done.max(upto);
            let ready = if !upper || upto >= act {
                upto
            } else {
                upto.saturating_sub(1)
            };
            for r in self.between_done..ready {
                let wr = weave.then(|| weave_row(&self.sw, which, g, upper, w, act, r));
                let line = between_line(&mut self.frame, f, upper, w, act, r, wr);
                (y0, y1) = (y0.min(line), y1.max(line + 1));
            }
            self.between_done = self.between_done.max(ready);
        } else {
            for r in self.own_done..upto {
                self.frame[2 * r * rowb..(2 * r + 1) * rowb]
                    .copy_from_slice(&f[r * rowb..(r + 1) * rowb]);
                self.frame[(2 * r + 1) * rowb..(2 * r + 2) * rowb]
                    .copy_from_slice(&f[r * rowb..(r + 1) * rowb]);
                (y0, y1) = (y0.min(2 * r), y1.max(2 * r + 2));
            }
            self.own_done = self.own_done.max(upto);
        }
        if y1 > y0 {
            sink(&Lines {
                data: &self.frame,
                width: w,
                height: 2 * act,
                y0,
                y1,
                std: self.std_,
            });
        }
    }

    /// Sparkle repair: up to 3 badly hit rows in a row are redrawn from the good rows above and below them in the
    /// same field (blended by distance), once the row below has come in.
    fn mend_rows(&mut self, k: i64, hit: bool) {
        if self.mend_field != self.fields_seen || self.mend_cur != self.cur_field {
            self.mend_field = self.fields_seen;
            self.mend_cur = self.cur_field;
            self.bad_from = -1;
        }
        if hit {
            if self.bad_from < 0 {
                self.bad_from = k;
            }
            return;
        }
        if self.bad_from >= 1 && k - self.bad_from <= 3 {
            let rowb = self.o.width * 4;
            let buf = if self.cur_field == 0 {
                &mut self.field_a
            } else {
                &mut self.field_b
            };
            let top = (self.bad_from - 1) as usize * rowb;
            let bot = k as usize * rowb;
            let span = (k - (self.bad_from - 1)) as u32;
            for r in self.bad_from..k {
                let wb = (r - (self.bad_from - 1)) as u32;
                let wt = span - wb;
                let dst = r as usize * rowb;
                for x in 0..rowb {
                    let v =
                        (u32::from(buf[top + x]) * wt + u32::from(buf[bot + x]) * wb + span / 2)
                            / span;
                    buf[dst + x] = v as u8;
                }
                self.lines_kept += 1;
            }
        }
        self.bad_from = -1;
    }

    /// The line's picture (and a little either side) touches data lost on the way (MARK_LOST).
    fn over_lost(&self, ls: f64) -> bool {
        let fs = self.fs;
        let a0 = self.std_.a0_us * 1e-6 * fs;
        let aw = self.std_.aw_us * 1e-6 * fs;
        let (s0, s1) = ((ls + a0) as i64 - 16, (ls + a0 + aw) as i64 + 16);
        let n = self.n as i64;
        if s1 >= n || n - s0 > MASK as i64 - 32 {
            return false;
        }
        (s0..s1).any(|i| self.bad_ring[ri_i(i)] == MARK_LOST)
    }

    /// Sparkle repair: each run of marked samples in the line's picture becomes a straight line between the points
    /// either side (luma and chroma). True when the line is still badly hit.
    fn patch_line(&mut self, ls: f64) -> bool {
        let fs = self.fs;
        let a0 = self.std_.a0_us * 1e-6 * fs;
        let aw = self.std_.aw_us * 1e-6 * fs;
        let s0 = (ls + a0) as i64 - 4;
        let s1 = (ls + a0 + aw) as i64 + 4;
        let n = self.n as i64;
        if s1 + 16 >= n || n - s0 > MASK as i64 - 32 {
            return false;
        }
        const KBACK: i64 = 3;
        const KFWD: i64 = 8;
        const KMAXRUN: i64 = 64;
        let mut lost = 0i64;
        let mut too_long = false;
        let mut i = s0;
        while i < s1 {
            if self.bad_ring[ri_i(i)] == 0 {
                i += 1;
                continue;
            }
            let mut j = i;
            while j < s1 + KFWD && self.bad_ring[ri_i(j)] != 0 {
                j += 1;
            }
            lost += j - i;
            let (a, b) = (i - KBACK, j + KFWD); // patch [a, b): anchors a - 1 and b
            if b - a <= KMAXRUN {
                let (la, lb) = (self.luma_ring[ri_i(a - 1)], self.luma_ring[ri_i(b)]);
                let (ca, cb) = (self.chroma_ring[ri_i(a - 1)], self.chroma_ring[ri_i(b)]);
                let inv = 1.0 / (b - a + 1) as f32;
                for q in a..b {
                    let t = (q - a + 1) as f32 * inv;
                    self.luma_ring[ri_i(q)] = la + (lb - la) * t;
                    self.chroma_ring[ri_i(q)] = ca + (cb - ca) * t;
                }
                self.clicks_repaired += 1;
            } else {
                too_long = true;
            }
            i = j;
        }
        too_long || lost as f64 > 0.08 * aw
    }

    fn ring_mean(&self, from: f64, to: f64) -> Option<f32> {
        let (i0, i1) = (from as i64, to as i64);
        if i1 >= self.n as i64 || self.n as i64 - i0 > MASK as i64 {
            return None;
        }
        let s: f32 = (i0..i1).map(|i| self.luma_ring[ri_i(i)]).sum();
        Some(self.sign * s / (i1 - i0) as f32)
    }

    /// Sync-gated levels: tip from the middle of the hsync pulse, blanking from the back porch.
    fn measure_levels(&mut self, ls: f64) {
        let us = 1e-6 * self.fs;
        let (Some(t), Some(b)) = (
            self.ring_mean(ls + 1.2 * us, ls + 3.6 * us),
            self.ring_mean(ls + 5.8 * us, ls + 8.8 * us),
        ) else {
            return;
        };
        if b - t < 0.05 {
            return;
        }
        let a = if self.gated_lines < 64 {
            0.1
        } else {
            1.0 / 64.0
        };
        self.tip += a * (t - self.tip);
        self.blank += a * (b - self.blank);
        self.thr = 0.5 * (self.tip + self.blank);
        self.gated_lines += 1;
    }

    /// A finished picture to the sink. kind: 0 = smooth field, 1 = field doubled, 2 = two fields woven.
    fn deliver(&mut self, kind: u8, a_is_b: bool, upper: bool) {
        self.frames_out += 1;
        let Some(sink) = self.sink.as_mut() else {
            return;
        };
        let (w, act) = (self.o.width, self.std_.active);
        let (a, b) = if a_is_b {
            (&self.field_b, &self.field_a)
        } else {
            (&self.field_a, &self.field_b)
        };
        // with a line sink the picture is already built, row by row (emit_lines flushed the field's rest)
        let built = self.line_sink.is_some() && kind != 2;
        let which = usize::from(upper);
        let weave =
            kind == 0 && self.o.still_weave && self.sw.ready(which, w * act, self.fields_seen);
        match kind {
            _ if built => {}
            0 => build_field(
                &mut self.frame,
                a,
                upper,
                w,
                act,
                weave.then_some((&self.sw, b)),
            ),
            1 => build_pair(&mut self.frame, a, a, w, act),
            _ => build_pair(&mut self.frame, a, b, w, act),
        }
        sink(&Frame {
            data: &self.frame,
            width: w,
            height: 2 * act,
            std: self.std_,
        });
    }

    fn close_line(&mut self, next_start: f64) {
        let vs = self.line_low as f64 > 0.5 * self.t;
        if vs && !self.prev_line_vsync && self.line_has_longrun {
            // field start: phase of the broad-pulse start inside this line
            let mut ph = (self.line_longrun_start as f64 - self.line_start) / self.t;
            ph -= (ph + 0.25).floor(); // -> [-0.25, 0.75)
            let odd = ph.abs() < 0.25;
            let kind = if self.o.smooth_lines { 0 } else { 1 };
            if self.line_sink.is_some() {
                self.emit_lines(self.std_.active); // the rest of the field
            }
            if self.cur_field >= 0 && self.o.denoise {
                self.dn.field_end();
            }
            if self.cur_field >= 0 && self.o.still_weave {
                let (which, w, act) = (self.cur_field as usize, self.o.width, self.std_.active);
                let f = if which == 0 {
                    &self.field_a
                } else {
                    &self.field_b
                };
                self.sw.rows(which, f, w, act);
            }
            if self.cur_field == 0 {
                self.have_a = true;
                if self.o.fields {
                    self.deliver(kind, false, false); // A is the lower field (measured)
                }
            }
            if self.cur_field == 1 {
                self.have_b = true;
                if self.o.fields {
                    self.deliver(kind, true, true);
                }
            }
            if !self.o.fields && self.have_a && self.have_b {
                self.deliver(2, true, false); // B is the upper field (measured): it goes on the even lines
                self.have_a = false;
                self.have_b = false;
            }
            if self.cur_field >= 0 {
                self.sw.field_end(self.cur_field as usize, self.fields_seen);
            }
            self.cur_field = if odd { 0 } else { 1 };
            self.field_line0 = self.line_idx as i64;
            self.fields_seen += 1;
            self.own_done = 0;
            self.between_done = 0;
            if odd {
                self.have_b = false; // a frame is A then B
            }
        }
        self.prev_line_vsync = vs;
        self.line_idx += 1;
        self.line_low = 0;
        self.line_has_longrun = false;
        self.line_start = next_start;
    }

    fn on_hsync(&mut self, edge: f64) {
        if self.line_start < 0.0 {
            self.line_start = edge;
            return;
        }
        let pred = self.line_start + self.t;
        if (edge - pred).abs() <= 0.08 * self.t {
            let ns = 0.6 * edge + 0.4 * pred;
            self.t = 0.995 * self.t + 0.005 * (ns - self.line_start);
            self.miss_run = 0;
            self.stray_run = 0;
            self.count_line(true);
            let ls = self.line_start;
            self.render_line(ls, true);
            self.close_line(ns);
            self.check_lost();
            return;
        }
        // an hsync-width pulse off the grid: noise, an equalising pulse, or the picture has jumped
        if self.last_stray >= 0.0 && (edge - self.last_stray - self.t).abs() < 0.03 * self.t {
            self.stray_run += 1;
        } else {
            self.stray_run = 1;
        }
        self.last_stray = edge;
        if self.stray_run >= 6 && self.miss_run >= 4 {
            self.rephases += 1;
            log::debug!(
                "video: re-phased the line grid by {:.1} us",
                (edge - self.line_start) / self.fs * 1e6
            );
            self.line_start = edge;
            self.line_low = 0;
            self.line_has_longrun = false;
            self.stray_run = 0;
            self.miss_run = 0;
        }
    }
}

/// Two fields (or one twice) interleaved into a frame: `a` on the even lines, `b` on the odd.
fn build_pair(out: &mut [u8], a: &[u8], b: &[u8], w: usize, act: usize) {
    let rowb = w * 4;
    for r in 0..act {
        out[2 * r * rowb..(2 * r + 1) * rowb].copy_from_slice(&a[r * rowb..(r + 1) * rowb]);
        out[(2 * r + 1) * rowb..(2 * r + 2) * rowb].copy_from_slice(&b[r * rowb..(r + 1) * rowb]);
    }
}

/// Smooth lines: field `f` at its own lines, the lines between from the field lines above (p) and below (q),
/// averaged along whichever of 5 directions matches best (diagonal edges stay clean).
/// With `weave` (the motion maps and the other field), still parts take the other field's real line.
fn build_field(
    out: &mut [u8],
    f: &[u8],
    upper: bool,
    w: usize,
    act: usize,
    weave: Option<(&crate::still_weave::Weave, &[u8])>,
) {
    for r in 0..act {
        own_line(out, f, upper, w, r);
    }
    let which = usize::from(upper);
    for r in 0..act {
        let wr = weave.map(|(sw, g)| weave_row(sw, which, g, upper, w, act, r));
        between_line(out, f, upper, w, act, r, wr);
    }
}

/// What still weave needs for the line between at field row `r` of field `which` (`g`: the other field).
fn weave_row<'a>(
    sw: &'a crate::still_weave::Weave,
    which: usize,
    g: &'a [u8],
    upper: bool,
    w: usize,
    act: usize,
    r: usize,
) -> crate::still_weave::WeaveRow<'a> {
    let rp = if upper { r } else { r.saturating_sub(1) };
    let rq = if upper { (r + 1).min(act - 1) } else { r };
    let (mf, mg) = (&sw.mot[which], &sw.mot[1 - which]);
    crate::still_weave::WeaveRow {
        g: &g[r * w * 4..(r + 1) * w * 4],
        m1: &mf[rp * w..(rp + 1) * w],
        m2: &mf[rq * w..(rq + 1) * w],
        m3: &mg[r * w..(r + 1) * w],
    }
}

/// Field row `r` at its own picture line; returns the line.
fn own_line(out: &mut [u8], f: &[u8], upper: bool, w: usize, r: usize) -> usize {
    let rowb = w * 4;
    let line = 2 * r + usize::from(!upper);
    out[line * rowb..(line + 1) * rowb].copy_from_slice(&f[r * rowb..(r + 1) * rowb]);
    line
}

/// The picture line between field rows (upper: r and r + 1; lower: r - 1 and r); returns the line. Each pixel is
/// the average of the two rows along whichever of five slants (-2..=2 pixels) matches best, straight down
/// preferred; the first best wins on a tie.
fn between_line(
    out: &mut [u8],
    f: &[u8],
    upper: bool,
    w: usize,
    act: usize,
    r: usize,
    weave: Option<crate::still_weave::WeaveRow>,
) -> usize {
    let rowb = w * 4;
    let line = if upper { 2 * r + 1 } else { 2 * r };
    let rp = if upper { r } else { r.saturating_sub(1) };
    let rq = if upper { (r + 1).min(act - 1) } else { r };
    let p = &f[rp * rowb..(rp + 1) * rowb];
    let q = &f[rq * rowb..(rq + 1) * rowb];
    let dst = &mut out[line * rowb..(line + 1) * rowb];
    // brightness of each pixel of the two rows, once (R + 2G + B)
    let mut lp = [0i32; MAX_W];
    let mut lq = [0i32; MAX_W];
    let lum = |px: &[u8]| i32::from(px[0]) + 2 * i32::from(px[1]) + i32::from(px[2]);
    for (x, (a, b)) in p
        .as_chunks::<4>()
        .0
        .iter()
        .zip(q.as_chunks::<4>().0)
        .enumerate()
        .take(MAX_W)
    {
        lp[x] = lum(a);
        lq[x] = lum(b);
    }
    let pick = |x: usize, d: i32| -> i32 {
        let (xp, xq) = (x as i32 + d, x as i32 - d);
        (lp[xp as usize] - lq[xq as usize]).abs() + if d != 0 { 24 + 8 * d.abs() } else { 0 }
    };
    for x in 0..w.min(MAX_W) {
        let (mut best, mut bc) = (0i32, i32::MAX);
        if x >= 2 && x + 2 < w {
            for d in -2..=2 {
                let c = pick(x, d);
                if c < bc {
                    bc = c;
                    best = d;
                }
            }
        } else {
            for d in -2..=2i32 {
                let (xp, xq) = (x as i32 + d, x as i32 - d);
                if xp < 0 || xp >= w as i32 || xq < 0 || xq >= w as i32 {
                    continue;
                }
                let c = pick(x, d);
                if c < bc {
                    bc = c;
                    best = d;
                }
            }
        }
        let (ia, ib) = (
            (x as i32 + best) as usize * 4,
            (x as i32 - best) as usize * 4,
        );
        let (a, b) = (&p[ia..ia + 4], &q[ib..ib + 4]);
        let o = &mut dst[x * 4..x * 4 + 4];
        for k in 0..4 {
            o[k] = ((u16::from(a[k]) + u16::from(b[k]) + 1) >> 1) as u8;
        }
    }
    if let Some(wr) = weave {
        let mut m = Vec::with_capacity(w);
        wr.apply(dst, &mut m);
    }
    line
}

/// The widest picture the decoder draws (`DecoderOpts::width`).
const MAX_W: usize = 1024;

/// The track half's values the filter half uses (two-core: as of a few blocks ago).
#[derive(Clone, Copy)]
pub(crate) struct Published {
    /// Line period (samples).
    pub t: f64,
    /// Sync depth (blank - tip).
    pub depth: f32,
    /// NTSC comb brightness on.
    pub comb: bool,
    pub std: &'static VideoStd,
}

/// One sample out of the filter half: the sync path after its median, the brightness, the colour signal before
/// mixing.
#[derive(Clone, Copy)]
pub(crate) struct Filtered {
    pub m: f32,
    pub luma: f32,
    pub cin: f32,
}

/// The filter half: the per-sample filters (sync, brightness, comb, adaptive comb). Everything it keeps is its own;
/// of the track half it only uses `Published`.
pub(crate) struct FilterHalf {
    fs: f64,
    pub(crate) adaptive: bool,
    lp_sync: Biquad,
    lp_luma: Biquad,
    lp_luma2: Biquad,
    lp_wide: Biquad,
    bp_chroma: Biquad,
    lp_vert: Biquad,
    luma_notch: Biquad,
    luma_notch_w: Biquad,
    med_a: f32,
    med_b: f32,
    vdiff: f32,
    cfade: f32,
    csrc: f32,
    nf: u64,
    std_done: Option<&'static VideoStd>,
    wide_ring: Box<[f32; RING]>,
    lf_ring: Box<[f32; RING]>,
    d_ring: Box<[f32; RING]>,
}

impl FilterHalf {
    fn new(fs: f64, lp_luma: Biquad, lp_luma2: Biquad, lp_wide: Biquad, adaptive: bool) -> Self {
        FilterHalf {
            fs,
            adaptive,
            lp_sync: Biquad::lowpass(1.0e6, fs, Q_BUTTERWORTH),
            lp_luma,
            lp_luma2,
            lp_wide,
            bp_chroma: Biquad::default(),
            lp_vert: Biquad::lowpass(1.0e6, fs, Q_BUTTERWORTH),
            luma_notch: Biquad::default(),
            luma_notch_w: Biquad::default(),
            med_a: 0.0,
            med_b: 0.0,
            vdiff: 0.0,
            cfade: 0.0,
            csrc: 0.0,
            nf: 0,
            std_done: None,
            wide_ring: ring(0.0),
            lf_ring: ring(0.0),
            d_ring: ring(0.0),
        }
    }

    /// One discriminator sample (MHz) through the filters.
    #[inline(always)]
    pub(crate) fn sample(&mut self, d: f32, p: Published) -> Filtered {
        if Some(p.std) != self.std_done {
            // a new video standard (acquisition): the filters at its subcarrier
            let fsc = subcarrier(p.std);
            // the subcarrier out of the picture (also the B/W herringbone)
            self.luma_notch
                .set_coefficients(&Biquad::notch(fsc, self.fs, 1.5));
            self.luma_notch_w
                .set_coefficients(&Biquad::notch(fsc, self.fs, 1.5));
            // comb: the colour band of the line difference
            self.bp_chroma
                .set_coefficients(&Biquad::bandpass(fsc, self.fs, 1.0));
            self.std_done = Some(p.std);
        }
        let n = self.nf;
        self.nf += 1;
        // sync path: 1 MHz LP + 3-point median
        let s = self.lp_sync.run(d);
        let m = self
            .med_a
            .min(self.med_b)
            .max(self.med_a.max(self.med_b).min(s));
        self.med_b = self.med_a;
        self.med_a = s;
        let luma = if p.comb {
            // NTSC colour flips phase from one line to the next. Half the difference with the same point one line
            // earlier is colour plus vertical detail; band-passing it at the subcarrier leaves the colour, and the
            // brightness is the wide signal minus that. No notch, so no ringing.
            let w = self.lp_wide.run(d);
            self.wide_ring[ri(n)] = w;
            let mut wp = w;
            let qpos = n as f64 - p.t;
            if qpos > 1.0 {
                let q0 = qpos as i64;
                let fr = (qpos - q0 as f64) as f32;
                let (a, b) = (self.wide_ring[ri_i(q0)], self.wide_ring[ri_i(q0 + 1)]);
                wp = a + (b - a) * fr;
            }
            let mut l = w - self.bp_chroma.run(0.5 * (w - wp));
            let lf = self.lp_vert.run(w);
            self.lf_ring[ri(n)] = lf;
            let ln = self.luma_notch_w.run(w);
            self.cfade = 0.0;
            self.d_ring[ri(n)] = d;
            self.csrc = d;
            if self.adaptive && qpos > 1.0 {
                // how different the line before is, below the colour band, in sync depths; past ~0.25 fall back,
                // fully by ~0.6
                let q0 = qpos as i64;
                let fr = (qpos - q0 as f64) as f32;
                let (pa, pb) = (self.lf_ring[ri_i(q0)], self.lf_ring[ri_i(q0 + 1)]);
                let dv = (lf - (pa + (pb - pa) * fr)).abs();
                self.vdiff += (dv - self.vdiff) * 0.35;
                let depth = p.depth.max(0.2);
                self.cfade = ((self.vdiff / depth - 0.25) / 0.35).clamp(0.0, 1.0);
                l += (ln - l) * self.cfade;
                // and the colour combed too: keeps the colour, cancels brightness detail that continues down
                let (da, db) = (self.d_ring[ri_i(q0)], self.d_ring[ri_i(q0 + 1)]);
                self.csrc = 0.5 * (d - (da + (db - da) * fr));
            }
            l
        } else {
            let l = self.lp_luma.run(d);
            let l = self.lp_luma2.run(l);
            self.luma_notch.run(l)
        };
        // (cfade and csrc keep their last values in classic mode, as upstream's members do)
        let cin = (if p.comb { self.csrc } else { d }) * (1.0 - self.cfade);
        Filtered { m, luma, cin }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remainder_matches_c() {
        assert!((remainder(7.0, 2.0 * PI) - (7.0 - 2.0 * PI)).abs() < 1e-12);
        assert!((remainder(-4.0, 2.0 * PI) - (-4.0 + 2.0 * PI)).abs() < 1e-12);
        assert_eq!(remainder(1.0, 2.0 * PI), 1.0);
    }

    #[test]
    fn between_line_matches_reference() {
        let (w, act) = (720usize, 240usize);
        let mut rng = 0x9e37_79b9_7f4a_7c15u64;
        let f: Vec<u8> = (0..w * act * 4)
            .map(|_| {
                rng ^= rng << 13;
                rng ^= rng >> 7;
                rng ^= rng << 17;
                // mostly smooth with some edges, so every slant gets picked
                ((rng >> 56) as u8) & if rng & 3 == 0 { 0xff } else { 0x1f }
            })
            .collect();
        for upper in [false, true] {
            let (mut a, mut b) = (vec![0u8; w * act * 8], vec![0u8; w * act * 8]);
            for r in 0..act {
                assert_eq!(
                    between_line(&mut a, &f, upper, w, act, r, None),
                    between_line_ref(&mut b, &f, upper, w, act, r)
                );
            }
            assert!(a == b, "upper {upper}");
        }
    }

    /// The picture line between field rows (upper: r and r + 1; lower: r - 1 and r); returns the line.
    fn between_line_ref(
        out: &mut [u8],
        f: &[u8],
        upper: bool,
        w: usize,
        act: usize,
        r: usize,
    ) -> usize {
        let rowb = w * 4;
        let lum = |px: &[u8]| i32::from(px[0]) + 2 * i32::from(px[1]) + i32::from(px[2]);
        let line = if upper { 2 * r + 1 } else { 2 * r };
        let rp = if upper { r } else { r.saturating_sub(1) };
        let rq = if upper { (r + 1).min(act - 1) } else { r };
        let p = &f[rp * rowb..(rp + 1) * rowb];
        let q = &f[rq * rowb..(rq + 1) * rowb];
        let dst = &mut out[line * rowb..(line + 1) * rowb];
        for x in 0..w as i32 {
            let (mut best, mut bc) = (0i32, i32::MAX);
            for d in -2..=2 {
                let (xp, xq) = (x + d, x - d);
                if xp < 0 || xp >= w as i32 || xq < 0 || xq >= w as i32 {
                    continue;
                }
                let c = (lum(&p[xp as usize * 4..]) - lum(&q[xq as usize * 4..])).abs()
                    + if d != 0 { 24 + 8 * d.abs() } else { 0 }; // prefer straight down
                if c < bc {
                    bc = c;
                    best = d;
                }
            }
            let a = &p[(x + best) as usize * 4..(x + best) as usize * 4 + 4];
            let b = &q[(x - best) as usize * 4..(x - best) as usize * 4 + 4];
            for k in 0..4 {
                dst[x as usize * 4 + k] = ((u16::from(a[k]) + u16::from(b[k]) + 1) >> 1) as u8;
            }
        }
        line
    }

    #[test]
    fn build_pair_interleaves() {
        let (w, act) = (2, 2);
        let a = vec![1u8; w * act * 4];
        let b = vec![2u8; w * act * 4];
        let mut out = vec![0u8; w * act * 2 * 4];
        build_pair(&mut out, &a, &b, w, act);
        assert_eq!(out[0], 1);
        assert_eq!(out[w * 4], 2);
    }
}
