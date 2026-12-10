//! RBJ biquad sections (kepyur `video.cpp` `Biquad`). Designed in f64, run in f32, as upstream.

use std::f64::consts::PI;

#[derive(Debug, Clone, Copy)]
pub struct Biquad {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
    z1: f32,
    z2: f32,
}

impl Default for Biquad {
    fn default() -> Self {
        Biquad {
            b0: 1.0,
            b1: 0.0,
            b2: 0.0,
            a1: 0.0,
            a2: 0.0,
            z1: 0.0,
            z2: 0.0,
        }
    }
}

impl Biquad {
    /// Low-pass at `fc`, quality `q` (0.7071 for Butterworth).
    pub fn lowpass(fc: f64, fs: f64, q: f64) -> Self {
        let w = 2.0 * PI * fc / fs;
        let (c, s) = (w.cos(), w.sin());
        let al = s / (2.0 * q);
        let a0 = 1.0 + al;
        let b0 = ((1.0 - c) / 2.0 / a0) as f32;
        Biquad {
            b0,
            b1: ((1.0 - c) / a0) as f32,
            b2: b0,
            a1: (-2.0 * c / a0) as f32,
            a2: ((1.0 - al) / a0) as f32,
            z1: 0.0,
            z2: 0.0,
        }
    }

    /// Band-pass, 0 dB at `fc`.
    pub fn bandpass(fc: f64, fs: f64, q: f64) -> Self {
        let w = 2.0 * PI * fc / fs;
        let (c, al) = (w.cos(), w.sin() / (2.0 * q));
        let a0 = 1.0 + al;
        Biquad {
            b0: (al / a0) as f32,
            b1: 0.0,
            b2: (-al / a0) as f32,
            a1: (-2.0 * c / a0) as f32,
            a2: ((1.0 - al) / a0) as f32,
            z1: 0.0,
            z2: 0.0,
        }
    }

    /// Notch at `fc`.
    pub fn notch(fc: f64, fs: f64, q: f64) -> Self {
        let w = 2.0 * PI * fc / fs;
        let (c, al) = (w.cos(), w.sin() / (2.0 * q));
        let a0 = 1.0 + al;
        let b0 = (1.0 / a0) as f32;
        let b1 = (-2.0 * c / a0) as f32;
        Biquad {
            b0,
            b1,
            b2: b0,
            a1: b1,
            a2: ((1.0 - al) / a0) as f32,
            z1: 0.0,
            z2: 0.0,
        }
    }

    /// Replaces the coefficients, keeping the state (upstream re-designs a running filter in place).
    pub fn set_coefficients(&mut self, other: &Biquad) {
        self.b0 = other.b0;
        self.b1 = other.b1;
        self.b2 = other.b2;
        self.a1 = other.a1;
        self.a2 = other.a2;
    }

    #[inline(always)]
    pub fn run(&mut self, x: f32) -> f32 {
        let y = self.b0 * x + self.z1;
        self.z1 = self.b1 * x - self.a1 * y + self.z2;
        self.z2 = self.b2 * x - self.a2 * y;
        y
    }
}

/// Group delay at low frequency (impulse centroid, samples) of up to three sections in series.
pub(crate) fn group_delay(mut a: Biquad, mut b: Option<Biquad>, mut c: Option<Biquad>) -> f64 {
    let (mut s, mut sw) = (0.0f64, 0.0f64);
    for i in 0..2048 {
        let mut x = if i == 0 { 1.0f32 } else { 0.0 };
        x = a.run(x);
        if let Some(b) = b.as_mut() {
            x = b.run(x);
        }
        if let Some(c) = c.as_mut() {
            x = c.run(x);
        }
        s += f64::from(x);
        sw += f64::from(x) * f64::from(i);
    }
    if s != 0.0 { sw / s } else { 0.0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lowpass_has_unity_dc_gain() {
        let mut f = Biquad::lowpass(1e6, 20e6, std::f64::consts::FRAC_1_SQRT_2);
        let mut y = 0.0;
        for _ in 0..1000 {
            y = f.run(1.0);
        }
        assert!((y - 1.0).abs() < 1e-4);
    }

    #[test]
    fn notch_kills_its_frequency() {
        let (fs, fc) = (20e6, 315e6 / 88.0);
        let mut f = Biquad::notch(fc, fs, 1.5);
        let mut peak = 0.0f32;
        for i in 0..20000 {
            let y = f.run((2.0 * PI * fc / fs * f64::from(i)).sin() as f32);
            if i > 10000 {
                peak = peak.max(y.abs());
            }
        }
        assert!(peak < 0.01, "{peak}");
    }
}
