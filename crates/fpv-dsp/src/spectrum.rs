//! Power spectrum and analog-video signal finding (kepyur `spectrum.cpp`, the scanner's DSP half).

use crate::Cf32;
use crate::channels::{Band, Channel};
use crate::decoder::DecoderOpts;
use crate::frontend::{FrontEnd, FrontEndOpts};
use std::f64::consts::PI;

/// Radix-2 forward FFT in place; `x.len()` a power of two. (Upstream's own, so spectra match it.)
pub fn fft_inplace(x: &mut [Cf32]) {
    let n = x.len();
    let mut j = 0usize;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j ^= bit;
        if i < j {
            x.swap(i, j);
        }
    }
    let mut len = 2;
    while len <= n {
        let a = -2.0 * PI / len as f64;
        let wl = Cf32::new(a.cos() as f32, a.sin() as f32);
        for i in (0..n).step_by(len) {
            let mut w = Cf32::new(1.0, 0.0);
            for k in 0..len / 2 {
                let u = x[i + k];
                let v = x[i + k + len / 2] * w;
                x[i + k] = u + v;
                x[i + k + len / 2] = u - v;
                w *= wl;
            }
        }
        len <<= 1;
    }
}

/// Averaged power spectrum, fftshifted (bin 0 = -fs/2), in dB. Hann window, 50 % overlap.
pub struct Psd {
    n: usize,
    win: Vec<f32>,
    buf: Vec<Cf32>,
    tmp: Vec<Cf32>,
    acc: Vec<f64>,
    fill: usize,
    frames: usize,
}

impl Psd {
    pub fn new(n: usize) -> Self {
        let win = (0..n)
            .map(|i| (0.5 - 0.5 * (2.0 * PI * i as f64 / n as f64).cos()) as f32)
            .collect();
        Psd {
            n,
            win,
            buf: vec![Cf32::new(0.0, 0.0); n],
            tmp: vec![Cf32::new(0.0, 0.0); n],
            acc: vec![0.0; n],
            fill: 0,
            frames: 0,
        }
    }

    pub fn reset(&mut self) {
        self.acc.fill(0.0);
        self.fill = 0;
        self.frames = 0;
    }

    pub fn frames(&self) -> usize {
        self.frames
    }

    pub fn size(&self) -> usize {
        self.n
    }

    /// Any count; leftovers carry to the next call.
    pub fn add(&mut self, x: &[Cf32]) {
        for &s in x {
            self.buf[self.fill] = s;
            self.fill += 1;
            if self.fill < self.n {
                continue;
            }
            for k in 0..self.n {
                self.tmp[k] = self.buf[k] * self.win[k];
            }
            fft_inplace(&mut self.tmp);
            for k in 0..self.n {
                self.acc[k] += f64::from(self.tmp[k].norm_sqr());
            }
            self.frames += 1;
            self.buf.copy_within(self.n / 2.., 0); // 50 % overlap
            self.fill = self.n / 2;
        }
    }

    pub fn db(&self) -> Vec<f32> {
        let norm = if self.frames > 0 {
            1.0 / self.frames as f64
        } else {
            1.0
        };
        (0..self.n)
            .map(|k| {
                let src = (k + self.n / 2) % self.n; // fftshift
                (10.0 * (self.acc[src] * norm + 1e-20).log10()) as f32
            })
            .collect()
    }
}

/// Signal to noise (dB) of a video carrier at `carrier_hz` from the centre, from a spectrum as `Psd::db` gives it
/// (fftshifted, across `fs`): the mean power within +-`half_hz` of the carrier over the noise floor (a low
/// percentile of the usable part: clear of the chip's DC notch and the band edges, the carrier taking less than
/// half of it).
pub fn snr_db(db: &[f32], fs: f64, carrier_hz: f64, half_hz: f64) -> f32 {
    let n = db.len();
    if n < 16 {
        return 0.0;
    }
    let bin_hz = fs / n as f64;
    let bin = |hz: f64| {
        ((hz / bin_hz) + n as f64 / 2.0)
            .round()
            .clamp(0.0, n as f64 - 1.0) as usize
    };
    let lin = |d: f32| 10f64.powf(f64::from(d) / 10.0);
    let edge = 0.45 * fs;
    let mut usable: Vec<f32> = (bin(-edge)..=bin(edge))
        .filter(|&k| ((k as f64 - n as f64 / 2.0) * bin_hz).abs() > 0.6e6)
        .map(|k| db[k])
        .collect();
    if usable.is_empty() {
        return 0.0;
    }
    usable.sort_unstable_by(f32::total_cmp);
    let floor = lin(usable[usable.len() / 5]);
    let (a, b) = (
        bin((carrier_hz - half_hz).max(-edge)),
        bin((carrier_hz + half_hz).min(edge)),
    );
    let sig = db[a..=b].iter().map(|&d| lin(d)).sum::<f64>() / (b - a + 1) as f64;
    (10.0 * (sig / floor).log10()).max(0.0) as f32
}

/// A hump in the spectrum that looks like an FM video carrier (3.5..24 MHz wide at floor + 6 dB).
#[derive(Debug, Clone, Copy)]
pub struct Hump {
    /// Centroid, relative to the stream centre.
    pub offset_hz: f64,
    pub width_hz: f64,
    pub peak_db: f32,
    pub snr_db: f32,
}

fn median_of(v: &mut [f32], at: usize) -> f32 {
    *v.select_nth_unstable_by(at, f32::total_cmp).1
}

/// Humps fully inside +-`edge_hz` of the centre.
pub fn find_humps(db: &[f32], fs: f64, edge_hz: f64) -> Vec<Hump> {
    let n = db.len();
    let bin = fs / n as f64;
    // median-smooth (kills the DC line and narrow carriers), then floor = lower quartile of the smoothed spectrum
    let hw = 2.max((0.3e6 / bin) as usize); // ~0.6 MHz window
    let mut win = Vec::with_capacity(2 * hw + 1);
    let sm: Vec<f32> = (0..n)
        .map(|i| {
            win.clear();
            win.extend_from_slice(&db[i.saturating_sub(hw)..=(i + hw).min(n - 1)]);
            let mid = win.len() / 2;
            median_of(&mut win, mid)
        })
        .collect();
    let mut sorted = sm.clone();
    let floor = median_of(&mut sorted, n / 4);
    let thr = floor + 6.0;
    let off = |k: usize| (k as f64 - (n / 2) as f64) * bin;
    let mut out = Vec::new();
    let mut i = 0;
    while i < n {
        if sm[i] <= thr {
            i += 1;
            continue;
        }
        let mut j = i;
        while j < n && sm[j] > thr {
            j += 1;
        }
        let (f0, f1) = (off(i), off(j - 1));
        let width = f1 - f0 + bin;
        if (3.5e6..=24e6).contains(&width) && f0 > -edge_hz && f1 < edge_hz {
            let (mut sw, mut sf, mut pk) = (0.0f64, 0.0f64, -1e9f32);
            for (k, &v) in sm.iter().enumerate().take(j).skip(i) {
                let p = 10f64.powf(f64::from(v - floor) / 10.0);
                sw += p;
                sf += p * off(k);
                pk = pk.max(v);
            }
            out.push(Hump {
                offset_hz: sf / sw,
                width_hz: width,
                peak_db: pk,
                snr_db: pk - floor,
            });
        }
        i = j;
    }
    out
}

/// Is there analog video at this offset?
#[derive(Debug, Clone, Copy)]
pub struct VideoCheck {
    pub video: bool,
    pub std_name: &'static str,
    /// Locked fraction of lines at the end.
    pub lock: f32,
    /// Sync tip to white estimate.
    pub dev_mhz: f32,
}

/// Runs a front end and decoder over the samples.
pub fn check_video(x: &[Cf32], fs: f64, offset_hz: f64) -> VideoCheck {
    let mut fe = FrontEnd::new(
        fs,
        offset_hz,
        None,
        DecoderOpts::default(),
        FrontEndOpts::default(),
    );
    fe.feed(x);
    let s = fe.stats();
    VideoCheck {
        video: s.acquisitions > 0 && s.lines > 200 && s.lock_recent > 0.6,
        std_name: s.std_name,
        lock: s.lock_recent,
        dev_mhz: 3.5 * (s.blank - s.tip),
    }
}

/// The nearest standard channel within `max_off_mhz` (Raceband first on ties).
pub fn nearest_channel(mhz: f64, max_off_mhz: f64) -> Option<Channel> {
    let order = [
        Band::Raceband,
        Band::Fatshark,
        Band::BoscamA,
        Band::BoscamB,
        Band::BoscamE,
        Band::Lowband,
    ];
    let mut best = None;
    let mut bd = max_off_mhz;
    for band in order {
        for c in Channel::all().filter(|c| c.band == band) {
            let d = (f64::from(c.mhz()) - mhz).abs();
            if d < bd - 0.01 {
                bd = d;
                best = Some(c);
            }
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fft_finds_a_tone() {
        let n = 1024;
        let mut x: Vec<Cf32> = (0..n)
            .map(|i| Cf32::from_polar(1.0, (2.0 * PI * 100.0 * i as f64 / n as f64) as f32))
            .collect();
        fft_inplace(&mut x);
        let peak = (0..n)
            .max_by(|&a, &b| x[a].norm().total_cmp(&x[b].norm()))
            .unwrap();
        assert_eq!(peak, 100);
    }

    #[test]
    fn nearest_prefers_raceband() {
        assert_eq!(nearest_channel(5917.1, 6.0).unwrap().to_string(), "R8");
        assert_eq!(nearest_channel(5880.0, 6.0).unwrap().to_string(), "R7"); // F8 is also 5880
        assert!(nearest_channel(6100.0, 6.0).is_none());
    }
}
