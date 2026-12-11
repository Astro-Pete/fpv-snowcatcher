//! IQ -> DC removal -> mixer -> [halfband /2 at 40 MS/s] -> [channel filter] -> FM discriminator -> [`Decoder`].
//!
//! Port of kepyur `FrontEnd` (`video.cpp`, PlayRX v0.9.3.43). Block-wise, so the inner loops vectorise.

use crate::Cf32;
use crate::decoder::{Decoder, DecoderOpts, DecoderStats, FrameSink, MARK_LOST};
use std::f64::consts::PI;

const HB: usize = 23; // halfband taps
const H: usize = HB - 1; // history in front of each chunk
const TAB: usize = 4096; // mixer table / chunk length
const CH: usize = 31; // channel filter taps

/// Branch-free atan2 (the polynomial upstream uses), so the discriminator loop vectorises.
#[inline(always)]
pub(crate) fn atan2_bf(y: f32, x: f32) -> f32 {
    let (ax, ay) = (x.abs(), y.abs());
    let (mx, mn) = if ax > ay { (ax, ay) } else { (ay, ax) };
    let a = mn / (mx + 1e-20);
    let s = a * a;
    let mut r = ((-0.046_496_475 * s + 0.159_314_22) * s - 0.327_622_76) * s * a + a;
    r = if ay > ax {
        std::f32::consts::FRAC_PI_2 - r
    } else {
        r
    };
    r = if x < 0.0 { std::f32::consts::PI - r } else { r };
    if y < 0.0 { -r } else { r }
}

/// Settings of the part before the decoder.
#[derive(Debug, Clone, Copy, Default)]
pub struct FrontEndOpts {
    /// Cut the signal to about +-7 MHz around the carrier before the discriminator (fewer sparkles near the edge
    /// of range; ~0.75 us of delay). Upstream `PictureOpts::channel_filter`.
    pub channel_filter: bool,
}

pub struct FrontEnd {
    fs_in: f64,
    fs_out: f64,
    shift: f64,
    decimate: bool,
    opts: FrontEndOpts,
    h: [f32; HB],
    tr: Vec<f32>,
    ti: Vec<f32>,
    step_n: Cf32,
    rot: Cf32,
    dc: Cf32,
    prev: Cf32,
    wr: Vec<f32>,
    wi: Vec<f32>,
    yr: Vec<f32>,
    yi: Vec<f32>,
    xr: Vec<f32>,
    xi: Vec<f32>,
    phase: usize,
    ch: [f32; CH],
    cr: Vec<f32>,
    ci: Vec<f32>,
    env: Vec<f32>,
    pref: f32,
    dbuf: Vec<f32>,
    bad: Vec<u8>,
    dec: Decoder,
    /// The next block demodulated stands in for lost data: all its output marked MARK_LOST.
    lost_next: bool,
    /// Output samples still to mark MARK_LOST at the start of the next blocks (the filters' tails).
    lost_tail: usize,
}

/// Discriminator samples after a stand-in still marked lost: the channel and halfband filters' settling (~3 us).
const LOST_TAIL: usize = 64;

impl FrontEnd {
    /// `fs_in`: 40e6 (decimated to 20 MS/s) or 20e6. `shift_hz`: carrier offset from the stream centre.
    pub fn new(
        fs_in: f64,
        shift_hz: f64,
        sink: Option<FrameSink>,
        o: DecoderOpts,
        fo: FrontEndOpts,
    ) -> Self {
        let decimate = fs_in >= 40e6;
        let fs_out = if decimate { fs_in / 2.0 } else { fs_in };
        let mut h = [0f32; HB];
        for (i, hv) in h.iter_mut().enumerate() {
            let k = i as i32 - (HB / 2) as i32;
            let w = 0.5 - 0.5 * (2.0 * PI * (i as f64 + 0.5) / HB as f64).cos();
            *hv = if k == 0 {
                0.5
            } else {
                ((PI * f64::from(k) / 2.0).sin() / (PI * f64::from(k)) * w) as f32
            };
        }
        // channel filter: windowed sinc (Hamming), -6 dB at 7.2 MHz, flat to ~6 MHz, stop past ~8.5 MHz
        let mut ch = [0f32; CH];
        {
            let fc = (7.2e6f64).min(0.45 * fs_out) / fs_out;
            let mut taps = [0f64; CH];
            let mut sum = 0.0;
            for (i, t) in taps.iter_mut().enumerate() {
                let k = i as i32 - (CH / 2) as i32;
                let w = 0.54 - 0.46 * (2.0 * PI * i as f64 / (CH - 1) as f64).cos();
                let hv = if k == 0 {
                    2.0 * fc
                } else {
                    (2.0 * PI * fc * f64::from(k)).sin() / (PI * f64::from(k))
                };
                *t = hv * w;
                sum += hv * w;
            }
            for (c, t) in ch.iter_mut().zip(taps) {
                *c = ((t as f32) as f64 / sum) as f32;
            }
        }
        let mut fe = FrontEnd {
            fs_in,
            fs_out,
            shift: 0.0,
            decimate,
            opts: fo,
            h,
            tr: vec![0.0; TAB],
            ti: vec![0.0; TAB],
            step_n: Cf32::new(1.0, 0.0),
            rot: Cf32::new(1.0, 0.0),
            dc: Cf32::new(0.0, 0.0),
            prev: Cf32::new(1.0, 0.0),
            wr: vec![0.0; H + TAB],
            wi: vec![0.0; H + TAB],
            yr: Vec::with_capacity(TAB),
            yi: Vec::with_capacity(TAB),
            xr: Vec::with_capacity(TAB),
            xi: Vec::with_capacity(TAB),
            phase: 0,
            ch,
            cr: vec![0.0; CH - 1],
            ci: vec![0.0; CH - 1],
            env: Vec::new(),
            pref: 0.0,
            dbuf: Vec::new(),
            bad: Vec::new(),
            lost_next: false,
            lost_tail: 0,
            dec: Decoder::new(fs_out, sink, o),
        };
        fe.set_shift(shift_hz);
        fe
    }

    /// Carrier offset from the stream centre (Hz) to bring to 0.
    pub fn set_shift(&mut self, s: f64) {
        self.shift = s;
        for i in 0..TAB {
            let a = -2.0 * PI * s / self.fs_in * i as f64;
            self.tr[i] = a.cos() as f32;
            self.ti[i] = a.sin() as f32;
        }
        let a = -2.0 * PI * s / self.fs_in * TAB as f64;
        self.step_n = Cf32::new(a.cos() as f32, a.sin() as f32);
        self.rot = Cf32::new(1.0, 0.0);
    }

    pub fn shift(&self) -> f64 {
        self.shift
    }

    /// Sample rate of the discriminator output and the decoder.
    pub fn fs_demod(&self) -> f64 {
        self.fs_out
    }

    pub fn set_options(&mut self, fo: FrontEndOpts) {
        self.opts = fo;
    }

    pub fn stats(&self) -> DecoderStats {
        self.dec.stats()
    }

    pub fn decoder_mut(&mut self) -> &mut Decoder {
        &mut self.dec
    }

    /// Demodulate and decode.
    pub fn feed(&mut self, xs: &[Cf32]) {
        let mut out = std::mem::take(&mut self.dbuf);
        let mut bad = std::mem::take(&mut self.bad);
        let want_bad = self.dec.opts().repair;
        self.demod(xs, &mut out, want_bad.then_some(&mut bad));
        self.dec.decode(
            &out,
            want_bad.then_some(bad.as_slice()).filter(|b| !b.is_empty()),
        );
        self.dbuf = out;
        self.bad = bad;
    }

    /// A stand-in for a block of samples lost on the way (the stream dropped it): the carrier at its own frequency
    /// carried on from `last`, the sample before the hole, into `buf`. The timing runs on through it; and when the
    /// block is demodulated next (with marks: sparkle repair), its output is marked MARK_LOST, so the decoder keeps
    /// the previous picture's rows there rather than drawing flat lines.
    pub fn stand_in(&mut self, last: Cf32, buf: &mut [Cf32]) {
        let step = Cf32::from_polar(1.0, (2.0 * PI * self.shift / self.fs_in) as f32);
        let mut z = if last.norm() > 0.0 {
            last
        } else {
            Cf32::new(1.0, 0.0)
        };
        for s in buf.iter_mut() {
            z *= step;
            *s = z;
        }
        self.lost_next = true;
    }

    /// The first half: IQ -> discriminator output (MHz, at `fs_demod`). With `bad` (sparkle repair), each output
    /// sample is marked 1 where the carrier's envelope collapsed with a phase slip (an FM click), and MARK_LOST
    /// over a stand-in (`stand_in`).
    pub fn demod(&mut self, xs: &[Cf32], out: &mut Vec<f32>, mut bad: Option<&mut Vec<u8>>) {
        self.demod_iq(xs, out, bad.as_deref_mut());
        let lost = std::mem::take(&mut self.lost_next);
        if lost {
            self.lost_tail = LOST_TAIL;
        }
        if let Some(b) = bad {
            let n = if lost {
                b.len()
            } else {
                self.lost_tail.min(b.len())
            };
            for m in &mut b[..n] {
                *m = MARK_LOST;
            }
            if !lost {
                self.lost_tail -= n;
            }
        }
    }

    fn demod_iq(&mut self, mut xs: &[Cf32], out: &mut Vec<f32>, mut bad: Option<&mut Vec<u8>>) {
        out.clear();
        let rep = bad.is_some();
        self.env.clear();
        if let Some(b) = bad.as_deref_mut() {
            b.clear();
        }
        let k = (self.fs_out / (2.0 * PI) / 1e6) as f32; // rad/sample -> MHz
        while !xs.is_empty() {
            let m = xs.len().min(TAB);
            let chunk = &xs[..m];
            // DC: block mean, smoothed across blocks (the adapter's DC line)
            // (8 partial sums: one serial chain of adds would wait on itself; upstream's -ffast-math reorders too)
            let (mut ar, mut ai) = ([0f32; 8], [0f32; 8]);
            let (whole, rest) = chunk.as_chunks::<8>();
            for c in whole {
                for l in 0..8 {
                    ar[l] += c[l].re;
                    ai[l] += c[l].im;
                }
            }
            for (l, x) in rest.iter().enumerate() {
                ar[l] += x.re;
                ai[l] += x.im;
            }
            let (sr, si) = (ar.iter().sum::<f32>(), ai.iter().sum::<f32>());
            self.dc += (Cf32::new(sr / m as f32, si / m as f32) - self.dc) * 0.3;
            let (dr, di) = (self.dc.re, self.dc.im);
            let (pr, pi) = (self.rot.re, self.rot.im);
            {
                let (wr, wi) = (&mut self.wr[H..H + m], &mut self.wi[H..H + m]);
                let (tr, ti) = (&self.tr[..m], &self.ti[..m]);
                for i in 0..m {
                    let (xr, xi) = (chunk[i].re - dr, chunk[i].im - di);
                    let (cr, ci) = (pr * tr[i] - pi * ti[i], pr * ti[i] + pi * tr[i]); // rot * step^i
                    wr[i] = xr * cr - xi * ci;
                    wi[i] = xr * ci + xi * cr;
                }
            }
            self.rot *= self.step_n;
            if m < TAB {
                // a short chunk: the next one starts at step^m, not step^TAB
                self.rot = Cf32::new(pr, pi) * Cf32::new(self.tr[m], self.ti[m]);
            }
            self.rot /= self.rot.norm();

            // halfband /2 (or pass through)
            self.yr.clear();
            self.yi.clear();
            if self.decimate {
                let j0 = self.phase;
                let nout = if m > j0 { (m - 1 - j0) / 2 + 1 } else { 0 };
                // Polyphase: output j = 0.5 * centre sample + the even taps over the samples of the window's parity.
                // Split into the two parities first, then run each tap over all outputs (contiguous, so it
                // vectorises; each output still sums in upstream's order: centre, then taps 0, 2, 4, ...).
                let he: [f32; HB / 2 + 1] = std::array::from_fn(|i| self.h[2 * i]);
                let span = nout + HB / 2;
                for (x, w) in [(&mut self.xr, &self.wr), (&mut self.xi, &self.wi)] {
                    x.clear();
                    x.extend(w[j0..].iter().step_by(2).take(span));
                }
                for (c, w) in [(&mut self.yr, &self.wr), (&mut self.yi, &self.wi)] {
                    c.clear();
                    c.extend(
                        w[j0 + HB / 2..]
                            .iter()
                            .step_by(2)
                            .take(nout)
                            .map(|&v| 0.5 * v),
                    );
                }
                for (i, &h) in he.iter().enumerate() {
                    for (y, &x) in self.yr.iter_mut().zip(&self.xr[i..i + nout]) {
                        *y += h * x;
                    }
                    for (y, &x) in self.yi.iter_mut().zip(&self.xi[i..i + nout]) {
                        *y += h * x;
                    }
                }
                self.phase = j0 + 2 * nout - m;
                self.wr.copy_within(m..m + H, 0);
                self.wi.copy_within(m..m + H, 0);
            } else {
                self.yr.extend_from_slice(&self.wr[H..H + m]);
                self.yi.extend_from_slice(&self.wi[H..H + m]);
            }
            let ny = self.yr.len();

            // channel filter: history always kept, so switching it on mid-stream is clean
            {
                const C: usize = CH - 1;
                self.cr.truncate(C);
                self.ci.truncate(C);
                self.cr.extend_from_slice(&self.yr);
                self.ci.extend_from_slice(&self.yi);
                if self.opts.channel_filter {
                    // Each tap over all outputs (contiguous, so it vectorises); each output still sums in the same
                    // order (centre, then taps 0, 1, 2, ...), so the result is the same to the bit.
                    let (r, q, c) = (&self.cr, &self.ci, &self.ch);
                    for (y, x) in [(&mut self.yr, r), (&mut self.yi, q)] {
                        let cc = c[CH / 2];
                        for (yj, &xj) in y.iter_mut().zip(&x[CH / 2..CH / 2 + ny]) {
                            *yj = cc * xj;
                        }
                        for t in 0..CH / 2 {
                            let ct = c[t];
                            let (lo, hi) = (&x[t..t + ny], &x[CH - 1 - t..CH - 1 - t + ny]);
                            for ((yj, &a), &b) in y.iter_mut().zip(lo).zip(hi) {
                                *yj += ct * (a + b);
                            }
                        }
                    }
                }
                if ny > 0 {
                    self.cr.copy_within(ny..ny + C, 0);
                    self.ci.copy_within(ny..ny + C, 0);
                }
                self.cr.truncate(C);
                self.ci.truncate(C);
            }

            // discriminator
            if ny > 0 {
                let (yr, yi) = (&self.yr, &self.yi);
                let (lr, li) = (self.prev.re, self.prev.im);
                let o0 = out.len();
                out.resize(o0 + ny, 0.0);
                let d = &mut out[o0..];
                d[0] = atan2_bf(yi[0] * lr - yr[0] * li, yr[0] * lr + yi[0] * li) * k;
                for (dj, ((r1, r0), (i1, i0))) in d[1..].iter_mut().zip(
                    yr[1..]
                        .iter()
                        .zip(&yr[..ny - 1])
                        .zip(yi[1..].iter().zip(&yi[..ny - 1])),
                ) {
                    let re = r1 * r0 + i1 * i0;
                    let im = i1 * r0 - r1 * i0;
                    *dj = atan2_bf(im, re) * k;
                }
                self.prev = Cf32::new(yr[ny - 1], yi[ny - 1]);
            }
            if rep {
                self.env
                    .extend(self.yr.iter().zip(&self.yi).map(|(r, i)| r * r + i * i));
            }
            xs = &xs[m..];
        }

        // sparkle repair: a click is where the envelope drops under KDIP of its recent level AND the phase slips
        // about a whole turn across the dip. Echo dips with no slip are picture, and are left alone.
        if let Some(bad) = bad
            && !self.env.is_empty()
        {
            const KDIP: f32 = 0.12; // -9 dB
            const KWIDEN: usize = 2;
            const KSLIP: f64 = 0.7; // turns
            let m = self.env.iter().map(|&e| f64::from(e)).sum::<f64>() / self.env.len() as f64;
            self.pref = if self.pref <= 0.0 {
                m as f32
            } else {
                self.pref + 0.1 * (m as f32 - self.pref)
            };
            let thr = KDIP * self.pref;
            let n = self.env.len().min(out.len());
            let turns = 1e6 / self.fs_out;
            bad.clear();
            bad.resize(out.len(), 0);
            let mut i = 0;
            while i < n {
                if self.env[i] >= thr {
                    i += 1;
                    continue;
                }
                let mut j = i;
                while j < n && self.env[j] < thr {
                    j += 1;
                }
                let a = i.saturating_sub(KWIDEN);
                let b = n.min(j + KWIDEN);
                let mut click = true; // at the very edge of this call it can't be told: treat it as one
                if a >= 3 && b + 3 <= n {
                    let base =
                        (out[a - 1] + out[a - 2] + out[a - 3] + out[b] + out[b + 1] + out[b + 2])
                            / 6.0;
                    let area: f64 = out[a..b].iter().map(|&v| f64::from(v - base)).sum();
                    click = (area * turns).abs() > KSLIP;
                }
                if click {
                    bad[a..b].fill(1);
                }
                i = j;
            }
        }
    }

    /// The second half: discriminator output -> frames.
    pub fn decode(&mut self, d: &[f32], bad: Option<&[u8]>) {
        self.dec.decode(d, bad);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn atan2_is_close() {
        for &(y, x) in &[
            (0.3f32, 0.9f32),
            (-1.0, 0.1),
            (0.5, -0.5),
            (-0.2, -3.0),
            (1.0, 0.0),
        ] {
            // a 7th-order fit: about 2e-4 rad worst case, far below the picture's noise
            assert!((atan2_bf(y, x) - y.atan2(x)).abs() < 3e-4, "{y} {x}");
        }
    }

    #[test]
    fn discriminator_reads_a_tone_as_its_frequency() {
        // a carrier 2 MHz above the centre, shifted down by 2 MHz, reads 0 MHz; unshifted, it reads 2 MHz
        let fs = 40e6;
        let tone: Vec<Cf32> = (0..40_000)
            .map(|n| Cf32::from_polar(100.0, (2.0 * PI * 2e6 / fs * n as f64) as f32))
            .collect();
        for (shift, expect) in [(0.0, 2.0f32), (2e6, 0.0)] {
            let mut fe = FrontEnd::new(
                fs,
                shift,
                None,
                DecoderOpts::default(),
                FrontEndOpts::default(),
            );
            let mut out = Vec::new();
            fe.demod(&tone, &mut out, None);
            assert_eq!(out.len(), 20_000);
            let tail = &out[1000..];
            let mean = tail.iter().sum::<f32>() / tail.len() as f32;
            assert!((mean - expect).abs() < 0.01, "shift {shift}: {mean}");
        }
    }
}
