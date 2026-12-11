//! Noise reduction (PlayRX's AnalogRX "denoise", `video.cpp` `denoise_row` / `denoise_field_end`).
//!
//! Each freshly drawn row is compared with the same row of the previous field of the same kind (what was shown
//! last time). Where a pixel barely changed (OSD text, sky, a parked quad) the two are blended, so the noise
//! averages out over several pictures; where it changed (motion) the new pixel is shown as it is, so there are no
//! trails. Brightness and colour are judged each on its own (colour is far noisier on a weak signal, and the eye
//! forgives it lagging a little), and where the brightness moved the colour follows at once. The thresholds follow
//! the picture's own noise, measured from the differences seen in the last field. Only pictures already shown are
//! used: no delay.

/// The weight of the new value where nothing moved: the noise averages over about 7 pictures.
const MIN_WEIGHT: f32 = 0.25;

pub struct Denoise {
    /// The row as it was shown last field (RGBA).
    pub(crate) prev: Vec<u8>,
    hist: [u32; 256],
    chist: [u32; 256],
    px: u64,
    blend: u64,
    /// The picture's noise (brightness and colour, 0..255 steps).
    noise: f32,
    cnoise: f32,
    /// The fraction of the last field that was blended.
    still: f32,
}

impl Default for Denoise {
    fn default() -> Self {
        Denoise {
            prev: Vec::new(),
            hist: [0; 256],
            chist: [0; 256],
            px: 0,
            blend: 0,
            noise: 3.0,
            cnoise: 8.0,
            still: 0.0,
        }
    }
}

impl Denoise {
    /// Keeps the row as it is now (last field's), before it is drawn again.
    pub(crate) fn keep(&mut self, row: &[u8]) {
        self.prev.clear();
        self.prev.extend_from_slice(row);
    }

    /// Blends the freshly drawn `row` (RGBA) with the kept one where they barely differ.
    ///
    /// Each channel comes out as `prev + ac (cur - prev) + (ay - ac) dY`, which is upstream's blend of brightness
    /// (weight `ay`) and colour (weight `ac`) written per channel, in integers (brightness x256, weights /256) so the
    /// compiler can use the vector unit. Where a pixel moved both weights are 1 and it comes out as drawn.
    pub(crate) fn row(&mut self, row: &mut [u8]) {
        if self.prev.len() != row.len() {
            return;
        }
        let w_min = (MIN_WEIGHT * 256.0) as i32;
        let thresholds = |noise: f32| {
            let t1 = (1.5 * noise * 256.0) as i32;
            let t2 = ((3.5 * noise * 256.0) as i32).max(t1 + 1);
            (t1, t2, ((256 - w_min) << 16) / (t2 - t1))
        };
        let (ty1, ty2, ky) = thresholds(self.noise);
        let (tc1, tc2, kc) = thresholds(self.cnoise);
        let weight =
            |d: i32, t1: i32, t2: i32, k: i32| w_min + (((d.min(t2) - t1).max(0) * k) >> 16);
        let (cur, _) = row.as_chunks_mut::<4>();
        let (prev, _) = self.prev.as_chunks::<4>();
        // the noise estimate, from every 4th pixel as drawn
        for (c, p) in cur.iter().zip(prev).step_by(4) {
            let (_, dy, dc) = diff(c, p);
            self.hist[((dy >> 6) as usize).min(255)] += 1;
            self.chist[((dc >> 7) as usize).min(255)] += 1;
        }
        let mut blended = 0u32;
        for (c, p) in cur.iter_mut().zip(prev) {
            let (d_y, dy, dc) = diff(c, p);
            let ay = weight(dy, ty1, ty2, ky);
            let ac = weight(dc, tc1, tc2, kc).max(ay);
            blended += u32::from(ac < 256);
            let common = (ay - ac) * d_y; // x65536
            for k in 0..3 {
                let (cx, px) = (i32::from(c[k]), i32::from(p[k]));
                let v = px + ((ac * (cx - px) * 256 + common + 32768) >> 16);
                c[k] = v.clamp(0, 255) as u8;
            }
        }
        self.px += cur.len() as u64;
        self.blend += u64::from(blended);
    }

    /// At each field's end: the noise from the differences seen. A still part of the picture differs by |noise|,
    /// whose 25th percentile is ~0.34 sigma; motion only pushes the percentile up, so this errs high in a busy
    /// picture (capped: a little less denoise there, never long trails).
    pub(crate) fn field_end(&mut self) {
        let sy = hist_sigma(&self.hist, 0.25, 1.0, 8.0);
        let sc = hist_sigma(&self.chist, 0.5, 2.0, 64.0);
        if let Some(s) = sy {
            self.noise += 0.25 * (s - self.noise);
            self.still = if self.px > 0 {
                self.blend as f32 / self.px as f32
            } else {
                0.0
            };
        }
        if let Some(s) = sc {
            self.cnoise += 0.25 * (s - self.cnoise);
        }
        self.hist = [0; 256];
        self.chist = [0; 256];
        self.px = 0;
        self.blend = 0;
    }

    /// The picture's estimated noise (brightness, 0..255 steps) and the fraction of the last field blended.
    pub fn stats(&self) -> (f32, f32) {
        (self.noise, self.still)
    }
}

/// The brightness change (x256, signed), its size, and the colour change's size (x256) between a pixel and the
/// same pixel last field.
#[inline(always)]
fn diff(c: &[u8; 4], p: &[u8; 4]) -> (i32, i32, i32) {
    let (dr, dg, db) = (
        i32::from(c[0]) - i32::from(p[0]),
        i32::from(c[1]) - i32::from(p[1]),
        i32::from(c[2]) - i32::from(p[2]),
    );
    let d_y = 77 * dr + 150 * dg + 29 * db;
    let dc = (db * 256 - d_y).abs().max((dr * 256 - d_y).abs());
    (d_y, d_y.abs(), dc)
}

fn hist_sigma(h: &[u32; 256], per_bin: f32, lo: f32, hi: f32) -> Option<f32> {
    let tot: u64 = h.iter().map(|&n| u64::from(n)).sum();
    if tot < 2_500 {
        return None;
    }
    let mut c = 0u64;
    let mut p = 0;
    while p < 255 {
        c += u64::from(h[p]);
        if c * 4 >= tot {
            break;
        }
        p += 1;
    }
    Some(((p as f32 + 0.5) * per_bin / 0.34).clamp(lo, hi))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A grey row with noise, drawn again and again: the noise shrinks where it is still, a moved edge is kept.
    #[test]
    fn still_noise_shrinks_and_motion_is_kept() {
        let w = 20_000; // one long row: enough pixels for the noise estimate
        let mut d = Denoise::default();
        let mut seed = 1u32;
        let mut rnd = || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 8) as f32 / (1u32 << 24) as f32 - 0.5
        };
        let mut shown = vec![0u8; w * 4];
        let (mut err_in, mut err_out) = (0.0f32, 0.0f32);
        for field in 0..60 {
            let mut row = vec![0u8; w * 4];
            for x in 0..w {
                // left half still grey 120; right half changes each field (motion)
                let base = if x < w / 2 {
                    120.0
                } else if field % 2 == 0 {
                    40.0
                } else {
                    220.0
                };
                let v = (base + 20.0 * rnd()).clamp(0.0, 255.0) as u8;
                row[x * 4..x * 4 + 4].copy_from_slice(&[v, v, v, 255]);
            }
            let raw = row.clone();
            d.keep(&shown);
            d.row(&mut row);
            d.field_end();
            if field >= 30 {
                for x in 0..w / 2 {
                    err_in += (f32::from(raw[x * 4]) - 120.0).powi(2);
                    err_out += (f32::from(row[x * 4]) - 120.0).powi(2);
                }
                // the moving half follows at once
                for x in w / 2 + 4..w {
                    assert!((i32::from(row[x * 4]) - i32::from(raw[x * 4])).abs() <= 2);
                }
            }
            shown = row;
        }
        eprintln!("noise power {:.2} of the raw", err_out / err_in);
        assert!(err_out < err_in * 0.5, "noise {err_in} -> {err_out}");
        let (_, still) = d.stats();
        assert!(still > 0.3, "{still}");
    }
}

#[cfg(test)]
mod speed {
    #[test]
    #[ignore]
    fn one_second_of_rows() {
        let mut d = super::Denoise::default();
        let prev: Vec<u8> = (0..720 * 4).map(|i| (i * 7 % 251) as u8).collect();
        let mut row: Vec<u8> = (0..720 * 4).map(|i| (i * 7 % 251 + i % 5) as u8).collect();
        let t = std::time::Instant::now();
        for _ in 0..(120 * 240) {
            d.keep(&prev);
            d.row(&mut row);
        }
        eprintln!("one second of rows: {:?}", t.elapsed());
    }
}
