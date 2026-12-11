//! Band scan: where the transmitters are.
//!
//! The chip sees 40 MHz at a time. The scan steps its centre across the analog FPV channels (quick retunes, no
//! bring-up), takes a few milliseconds of samples at each step and measures, for every channel in view, how far the
//! spectrum around it stands above the noise floor. Each channel is measured 4 to 16 MHz from the centre: clear of
//! the chip's DC notch and of the band edges.

use fpv_dsp::Cf32;
use fpv_dsp::channels::Channel;
use fpv_dsp::spectrum::Psd;

/// A channel counts as "signal" this far above the floor.
pub const SIGNAL_DB: f32 = 6.0;
/// Measured this far from the centre (MHz), at the least / most.
const NEAR: i32 = 4;
const FAR: i32 = 16;
/// Average over +-this around the channel (MHz): the middle of an FM video carrier.
const HALF_WIDTH: f64 = 2.0;
/// FFT size of the measurement.
pub const FFT: usize = 512;

#[derive(Debug, Clone, Copy)]
pub struct ChannelLevel {
    pub channel: Channel,
    /// dB above the noise floor (0 when nothing is there): the level it keeps through the whole measurement.
    pub level_db: f32,
    /// How much the level moved between 0.2 ms slices (dB). An FM video transmitter is steady (~1 dB); Wi-Fi
    /// comes in bursts and moves far more.
    pub spread_db: f32,
    /// The level at its strongest moments (dB above the floor): shows bursty signals (Wi-Fi) too.
    pub peak_db: f32,
}

impl ChannelLevel {
    /// Something is there.
    pub fn signal(&self) -> bool {
        self.level_db >= SIGNAL_DB
    }

    /// Something is there and it is steady, as a video transmitter is (not bursty Wi-Fi).
    pub fn video_like(&self) -> bool {
        self.signal() && self.spread_db <= STEADY_DB
    }

    /// What auto tune takes: a strong, continuous signal, like a quad close to the receiver.
    pub fn strong(&self) -> bool {
        self.video_like() && self.level_db >= STRONG_DB
    }

    /// Busy with something bursty (most likely Wi-Fi): a poor channel to fly on.
    pub fn busy(&self) -> bool {
        !self.video_like() && self.peak_db >= SIGNAL_DB
    }
}

/// Auto tune only takes a channel this far above the floor, and steady (a quad near the receiver: ~30-40 dB).
pub const STRONG_DB: f32 = 15.0;

/// An FPV transmitter's level moves less than this between slices (measured: ~1.3 dB; Wi-Fi: 4 to 45 dB).
pub const STEADY_DB: f32 = 3.0;

#[derive(Debug, Clone)]
pub struct ScanResult {
    /// Every channel, in band order.
    pub channels: Vec<ChannelLevel>,
    /// The strongest strong, continuous channel (what auto tune takes), if any.
    pub best: Option<Channel>,
    /// For an auto tune: the channel tuned to (None: nothing found, the old channel kept).
    pub tuned: Option<Channel>,
    pub auto: bool,
    /// Counts scans, so a viewer can tell a new result.
    pub seq: u64,
    pub millis: u32,
    /// The whole band as the scan saw it: (MHz, dB above the noise floor), in steps of `BAND_STEP_MHZ`; NaN where
    /// no step looked.
    pub band: Vec<(f32, f32)>,
}

/// The band spectrum's span and resolution (MHz).
pub const BAND_LO_MHZ: f32 = 5630.0;
pub const BAND_HI_MHZ: f32 = 5960.0;
pub const BAND_STEP_MHZ: f32 = 0.25;

/// An empty band spectrum (NaN everywhere).
pub fn empty_band() -> Vec<(f32, f32)> {
    let n = ((BAND_HI_MHZ - BAND_LO_MHZ) / BAND_STEP_MHZ) as usize + 1;
    (0..n)
        .map(|k| (BAND_LO_MHZ + k as f32 * BAND_STEP_MHZ, f32::NAN))
        .collect()
}

/// The chip centres (MHz, on the 5 MHz grid) that together see every channel at 4..16 MHz above the centre.
pub fn plan() -> Vec<i32> {
    let mut f: Vec<i32> = Channel::all().map(|c| i32::from(c.mhz())).collect();
    f.sort_unstable();
    f.dedup();
    let mut centres = Vec::new();
    let mut covered_to = i32::MIN;
    for x in f {
        if x <= covered_to {
            continue;
        }
        // the highest grid point that still has x at least NEAR above it
        let c = 5 * ((x - NEAR).div_euclid(5));
        centres.push(c);
        covered_to = c + FAR;
    }
    centres
}

/// One channel as seen from one step.
#[derive(Debug, Clone, Copy)]
pub struct Reading {
    pub mhz: u16,
    pub level_db: f32,
    pub spread_db: f32,
    pub peak_db: f32,
}

/// Collects one step's slices (one bank each) and turns them into channel readings.
pub struct Measure {
    psd: Psd,
    slices: Vec<Vec<f32>>,
}

impl Default for Measure {
    fn default() -> Self {
        Measure {
            psd: Psd::new(FFT),
            slices: Vec::new(),
        }
    }
}

impl Measure {
    pub fn reset(&mut self) {
        self.slices.clear();
    }

    /// One slice (a bank: 8192 samples).
    pub fn add(&mut self, x: &[Cf32]) {
        self.psd.reset();
        self.psd.add(x);
        self.slices.push(self.psd.db());
    }

    pub fn frames(&self) -> usize {
        self.slices.len()
    }

    /// Adds this step's view (2..18 MHz above `centre_mhz`, dB above its floor) into a band spectrum
    /// (`empty_band`), keeping the higher value where steps overlap.
    pub fn add_to_band(&self, centre_mhz: i32, fs: f64, band: &mut [(f32, f32)]) {
        if self.slices.is_empty() {
            return;
        }
        let n = self.slices[0].len();
        let bin_hz = fs / n as f64;
        let lin = |d: f32| 10f64.powf(f64::from(d) / 10.0);
        let avg: Vec<f64> = (0..n)
            .map(|k| self.slices.iter().map(|s| lin(s[k])).sum::<f64>() / self.slices.len() as f64)
            .collect();
        let at = |hz: f64| {
            ((hz / bin_hz) + n as f64 / 2.0)
                .round()
                .clamp(0.0, n as f64 - 1.0) as usize
        };
        let mut usable: Vec<f64> =
            avg[at(-f64::from(FAR) * 1e6)..=at(f64::from(FAR) * 1e6)].to_vec();
        usable.sort_unstable_by(f64::total_cmp);
        let floor = usable[usable.len() / 5].max(1e-30);
        for (mhz, v) in band.iter_mut() {
            let off = f64::from(*mhz) - f64::from(centre_mhz);
            if !(2.0..=18.0).contains(&off) {
                continue;
            }
            // the bins within this point's step
            let (a, b) = (
                at((off - f64::from(BAND_STEP_MHZ) / 2.0) * 1e6),
                at((off + f64::from(BAND_STEP_MHZ) / 2.0) * 1e6),
            );
            let p = avg[a..=b].iter().sum::<f64>() / (b - a + 1) as f64;
            let d = (10.0 * (p / floor).log10()) as f32;
            if v.is_nan() || d > *v {
                *v = d;
            }
        }
    }

    /// Every channel 4..16 MHz above `centre_mhz`.
    pub fn levels(&self, centre_mhz: i32, fs: f64) -> Vec<Reading> {
        if self.slices.is_empty() {
            return Vec::new();
        }
        let n = self.slices[0].len();
        let bin_hz = fs / n as f64;
        let bin = |hz: f64| {
            ((hz / bin_hz) + n as f64 / 2.0)
                .round()
                .clamp(0.0, n as f64 - 1.0) as usize
        };
        let lin = |d: f32| 10f64.powf(f64::from(d) / 10.0);
        // the average spectrum, and its floor: a low percentile of the usable part
        let avg: Vec<f32> = (0..n)
            .map(|k| {
                let p =
                    self.slices.iter().map(|s| lin(s[k])).sum::<f64>() / self.slices.len() as f64;
                (10.0 * p.log10()) as f32
            })
            .collect();
        let mut usable: Vec<f32> =
            avg[bin(-f64::from(FAR) * 1e6)..=bin(f64::from(FAR) * 1e6)].to_vec();
        usable.sort_unstable_by(f32::total_cmp);
        let floor = usable[usable.len() / 5];
        let mut out = Vec::new();
        for c in Channel::all() {
            let off = i32::from(c.mhz()) - centre_mhz;
            if !(NEAR..=FAR).contains(&off) {
                continue;
            }
            let (a, b) = (
                bin((f64::from(off) - HALF_WIDTH) * 1e6),
                bin((f64::from(off) + HALF_WIDTH) * 1e6),
            );
            // the window's mean power in each slice, dB
            let mut per: Vec<f32> = self
                .slices
                .iter()
                .map(|s| {
                    (10.0
                        * (s[a..=b].iter().map(|&d| lin(d)).sum::<f64>() / (b - a + 1) as f64)
                            .log10()) as f32
                })
                .collect();
            per.sort_unstable_by(f32::total_cmp);
            // the level it keeps (a low percentile: Wi-Fi's gaps pull it down), and how much it moves
            let keep = per[per.len() / 5];
            let peak = per[per.len() - 1 - per.len() / 10];
            let spread = peak - per[per.len() / 10];
            out.push(Reading {
                mhz: c.mhz(),
                level_db: (keep - floor).max(0.0),
                spread_db: spread,
                peak_db: (peak - floor).max(0.0),
            });
        }
        out
    }
}

/// Builds the result from every step's readings (a channel seen in two steps keeps the stronger reading).
pub fn result(
    readings: &[Reading],
    band: Vec<(f32, f32)>,
    auto: bool,
    seq: u64,
    millis: u32,
) -> ScanResult {
    let channels: Vec<ChannelLevel> = Channel::all()
        .map(|c| {
            let r = readings
                .iter()
                .filter(|r| r.mhz == c.mhz())
                .max_by(|a, b| a.level_db.total_cmp(&b.level_db));
            ChannelLevel {
                channel: c,
                level_db: r.map_or(0.0, |r| r.level_db),
                spread_db: r.map_or(0.0, |r| r.spread_db),
                peak_db: r.map_or(0.0, |r| r.peak_db),
            }
        })
        .collect();
    let best = channels
        .iter()
        .filter(|c| c.strong())
        .max_by(|a, b| a.level_db.total_cmp(&b.level_db))
        .map(|c| c.channel);
    ScanResult {
        channels,
        best,
        tuned: None,
        auto,
        seq,
        millis,
        band,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plan_covers_every_channel() {
        let p = plan();
        for c in Channel::all() {
            let f = i32::from(c.mhz());
            assert!(
                p.iter().any(|&x| (NEAR..=FAR).contains(&(f - x))),
                "{c} {f} MHz not covered by {p:?}"
            );
        }
        assert!(p.iter().all(|c| c % 5 == 0));
        assert!(p.len() < 40, "{} steps", p.len());
    }

    #[test]
    fn finds_a_tone() {
        // a strong signal 7 MHz above a 5910 centre: R8 (5917)
        let fs = 40e6;
        let mut m = Measure::default();
        let mut x = Vec::new();
        let mut seed = 1u32;
        for i in 0..200_000 {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
            let noise = (f32::from((seed >> 16) as u16) / 65535.0 - 0.5) * 0.1;
            let ph = 2.0 * std::f64::consts::PI * 7e6 * i as f64 / fs;
            x.push(Cf32::new(ph.cos() as f32 + noise, ph.sin() as f32 - noise));
        }
        for b in x.chunks(8192) {
            m.add(b);
        }
        let l = m.levels(5910, fs);
        let r8 = l.iter().find(|r| r.mhz == 5917).unwrap();
        assert!(r8.level_db > 20.0 && r8.spread_db < STEADY_DB, "{l:?}");
        let mut band = empty_band();
        m.add_to_band(5910, fs, &mut band);
        let peak = band
            .iter()
            .filter(|p| !p.1.is_nan())
            .max_by(|a, b| a.1.total_cmp(&b.1))
            .unwrap();
        assert!((peak.0 - 5917.0).abs() < 0.5 && peak.1 > 20.0, "{peak:?}");
        let r = result(&l, band, false, 1, 0);
        assert_eq!(r.best.map(|c| c.to_string()), Some("R8".into()));
    }
}
