//! Antenna diversity: the adapter's two receive paths (two antennas, two receivers on one chip) combined into one
//! signal before demodulation.
//!
//! The chip delivers both paths in every sample word (`DMA_BOTH_PATHS`), path B one sample behind path A (measured
//! on a capture: B[n+1] lines up with A[n], in phase). Both receivers share the chip's oscillator, so the two
//! copies of the drone's signal differ only by a slowly changing gain and phase (the antennas' positions and the
//! reflections around them), while their noise is independent.
//!
//! Maximal-ratio combining: each block, path B is turned into path A's phase and the two are added, each weighted
//! by its own signal level. From the powers PA, PB and the cross-correlation C of a block, with the same noise N in
//! both receivers (same chip, same gain):
//!
//! ```text
//!   PA = SA + N,  PB = SB + N,  |C|^2 = SA * SB   ->   N = (PA + PB - sqrt((PA - PB)^2 + 4 |C|^2)) / 2
//! ```
//!
//! and the weights are sqrt(SA) and sqrt(SB) (signal amplitudes; the noise is equal). With equal signals that is
//! +3 dB of signal to noise; when one antenna fades (the drone behind a wall, an antenna pointing the wrong way) its
//! weight drops towards zero and the other carries the picture. A path with no signal at all gets no weight.

use crate::Cf32;

/// Which antenna the picture comes from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Antennas {
    /// Path A alone (the first antenna).
    A,
    /// Path B alone (the second antenna).
    B,
    /// Both, combined.
    #[default]
    Both,
}

/// How much each antenna is contributing (the last block's figures).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DiversityStats {
    /// Path B's share of the combined signal, 0..1 (0.5: equal).
    pub share_b: f32,
    /// Signal power of each path above the noise, dB against full scale (12-bit samples).
    pub signal_a_db: f32,
    pub signal_b_db: f32,
}

/// Smoothing of the block figures (each block ~0.2 ms): new = (1 - K) old + K block.
const K: f32 = 0.5;

pub struct Combiner {
    pub mode: Antennas,
    last_a: Cf32,
    pa: f32,
    pb: f32,
    c: Cf32,
    started: bool,
    stats: DiversityStats,
}

impl Default for Combiner {
    fn default() -> Self {
        Self::new(Antennas::default())
    }
}

impl Combiner {
    pub fn new(mode: Antennas) -> Self {
        Combiner {
            mode,
            last_a: Cf32::new(0.0, 0.0),
            pa: 0.0,
            pb: 0.0,
            c: Cf32::new(0.0, 0.0),
            started: false,
            stats: DiversityStats::default(),
        }
    }

    pub fn stats(&self) -> DiversityStats {
        self.stats
    }

    /// One block of both paths (as delivered: B one sample behind A) -> `out`, the same length. With `Both`, the
    /// output is path A's timing one sample late (25 ns at 40 MS/s).
    pub fn combine(&mut self, a: &[Cf32], b: &[Cf32], out: &mut [Cf32]) {
        let n = a.len().min(b.len()).min(out.len());
        if n == 0 {
            return;
        }
        match self.mode {
            Antennas::A => {
                out[..n].copy_from_slice(&a[..n]);
                return;
            }
            Antennas::B => {
                out[..n].copy_from_slice(&b[..n]);
                return;
            }
            Antennas::Both => {}
        }
        // A delayed by one sample, to line up with B
        let ad = |k: usize| if k == 0 { self.last_a } else { a[k - 1] };
        let (mut pa, mut pb) = (0f32, 0f32);
        let mut c = Cf32::new(0.0, 0.0);
        for (k, &bk) in b[..n].iter().enumerate() {
            let x = ad(k);
            pa += x.norm_sqr();
            pb += bk.norm_sqr();
            c += x * bk.conj();
        }
        let inv = 1.0 / n as f32;
        let (pa, pb, c) = (pa * inv, pb * inv, c * inv);
        if self.started {
            self.pa += K * (pa - self.pa);
            self.pb += K * (pb - self.pb);
            self.c += (c - self.c) * K;
        } else {
            (self.pa, self.pb, self.c) = (pa, pb, c);
            self.started = true;
        }
        let (pa, pb) = (self.pa, self.pb);
        let cm = self.c.norm();
        let noise = (0.5 * (pa + pb - ((pa - pb) * (pa - pb) + 4.0 * cm * cm).sqrt())).max(0.0);
        let (sa, sb) = ((pa - noise).max(0.0), (pb - noise).max(0.0));
        let (wa, wb) = (sa.sqrt(), sb.sqrt());
        let rot = if cm > 0.0 {
            self.c / cm
        } else {
            Cf32::new(1.0, 0.0)
        };
        // normalised so the output keeps about the level of the inputs (the click detector looks at the envelope)
        let (wa, wb) = if wa + wb > 0.0 {
            (wa / (wa + wb), wb / (wa + wb))
        } else {
            (0.5, 0.5)
        };
        let wbr = rot * wb;
        for (k, o) in out[..n].iter_mut().enumerate() {
            *o = ad(k) * wa + b[k] * wbr;
        }
        self.last_a = a[n - 1];
        let db = |p: f32| 10.0 * (p.max(1e-3) / (2048.0 * 2048.0)).log10();
        self.stats = DiversityStats {
            share_b: wb,
            signal_a_db: db(sa),
            signal_b_db: db(sb),
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A small deterministic noise source (uniform, then summed for a rough Gaussian).
    struct Noise(u64);
    impl Noise {
        fn next(&mut self) -> f32 {
            let mut s = 0.0;
            for _ in 0..4 {
                self.0 ^= self.0 << 13;
                self.0 ^= self.0 >> 7;
                self.0 ^= self.0 << 17;
                s += (self.0 >> 40) as f32 / (1u64 << 24) as f32 - 0.5;
            }
            s
        }
        fn c(&mut self, sd: f32) -> Cf32 {
            Cf32::new(self.next(), self.next()) * (sd * 1.73)
        }
    }

    /// An FM-like carrier at phase step `w` a sample.
    fn carrier(n: usize, w: f32) -> Vec<Cf32> {
        (0..n)
            .map(|k| Cf32::from_polar(1.0, w * k as f32 + 0.3 * (k as f32 * 0.002).sin()))
            .collect()
    }

    /// Signal-to-noise of `out` against the clean signal (best complex gain fitted).
    fn snr_db(out: &[Cf32], clean: &[Cf32]) -> f32 {
        let g = out
            .iter()
            .zip(clean)
            .map(|(o, s)| o * s.conj())
            .sum::<Cf32>()
            / clean.iter().map(|s| s.norm_sqr()).sum::<f32>();
        let (mut sig, mut err) = (0f32, 0f32);
        for (o, s) in out.iter().zip(clean) {
            sig += (s * g).norm_sqr();
            err += (o - s * g).norm_sqr();
        }
        10.0 * (sig / err).log10()
    }

    /// Runs blocks of A and B (B one sample behind, with gain gb and phase pb) through a combiner; returns the SNR
    /// of A alone and of the output (after the first blocks), and the last stats.
    fn run(gb: f32, phase_b: f32, noise_sd: f32) -> (f32, f32, DiversityStats) {
        let n = 8192 * 12;
        let s = carrier(n + 1, 1.1);
        let mut rng = Noise(0x9E37_79B9_7F4A_7C15);
        let a: Vec<Cf32> = (0..n).map(|k| s[k] * 300.0 + rng.c(noise_sd)).collect();
        let rot = Cf32::from_polar(gb * 300.0, phase_b);
        // B[k] carries the signal of A[k-1]
        let b: Vec<Cf32> = (0..n)
            .map(|k| {
                if k == 0 {
                    rng.c(noise_sd)
                } else {
                    s[k - 1] * rot + rng.c(noise_sd)
                }
            })
            .collect();
        let mut cmb = Combiner::new(Antennas::Both);
        let mut out = vec![Cf32::new(0.0, 0.0); n];
        for k in (0..n).step_by(8192) {
            cmb.combine(&a[k..k + 8192], &b[k..k + 8192], &mut out[k..k + 8192]);
        }
        // out[k] lines up with s[k - 1]
        let from = 8192 * 2;
        let snr_a = snr_db(&a[from..], &s[from..n]);
        let snr_c = snr_db(&out[from..], &s[from - 1..n - 1]);
        (snr_a, snr_c, cmb.stats())
    }

    #[test]
    fn equal_antennas_gain_3_db() {
        let (a, c, st) = run(1.0, 2.0, 150.0);
        assert!((c - a - 3.0).abs() < 0.5, "A {a:.2} dB, combined {c:.2} dB");
        assert!((st.share_b - 0.5).abs() < 0.05, "{st:?}");
    }

    #[test]
    fn a_dead_antenna_is_ignored() {
        // B has almost no signal: the output must be as good as A alone, not worse
        let (a, c, st) = run(0.02, -1.0, 150.0);
        assert!(c > a - 0.3, "A {a:.2} dB, combined {c:.2} dB");
        assert!(st.share_b < 0.1, "{st:?}");
        // and the other way round: a strong B carries a weak A
        let (a, c, st) = run(3.0, 0.5, 150.0);
        assert!(c > a + 8.0, "A {a:.2} dB, combined {c:.2} dB");
        assert!(st.share_b > 0.7, "{st:?}");
    }
}
