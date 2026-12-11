//! Clean colour at sharp edges (PlayRX's AnalogRX "edge colour", `video.cpp` `edge_colour_row`).
//!
//! Colour travels in a narrow band (about 1.2 MHz), so real colour can't change within a few pixels. The coloured
//! fringes either side of a sharp, strong brightness step (OSD text: white letters with a black outline) are
//! brightness detail mistaken for colour. Where the brightness within +-4 pixels (and just above, in the row
//! before in this field) spans more than half of black-to-white, the colour fades out, fully past 0.8. No delay.

const R: usize = 4;

#[derive(Default)]
pub struct EdgeColour {
    /// The row's brightness (0 black .. 1 white), as drawn.
    pub(crate) y: Vec<f32>,
    /// The lowest and highest brightness within +-1 pixel, for this row and the row above it in this field.
    lo3: Vec<f32>,
    hi3: Vec<f32>,
    up_lo3: Vec<f32>,
    up_hi3: Vec<f32>,
    up_k: i64,
    up_f: u64,
}

impl EdgeColour {
    pub(crate) fn start_row(&mut self, width: usize) {
        self.y.clear();
        self.y.resize(width, 0.0);
    }

    /// Fades the colour of `row` (RGBA) at strong brightness steps; `k`: the row's number in field `field`.
    pub(crate) fn finish_row(&mut self, row: &mut [u8], k: i64, field: u64) {
        let w = self.y.len();
        if w == 0 {
            return;
        }
        // +-1 pixel first; the +-4 window is then three of those, 3 apart
        self.lo3.resize(w, 0.0);
        self.hi3.resize(w, 0.0);
        for x in 0..w {
            let (a, b) = (x.saturating_sub(1), (x + 1).min(w - 1));
            let (p, q, r) = (self.y[a], self.y[x], self.y[b]);
            self.lo3[x] = p.min(q).min(r);
            self.hi3[x] = p.max(q).max(r);
        }
        let up = self.up_k == k - 1 && self.up_f == field && self.up_lo3.len() == w;
        for (x, px) in row.as_chunks_mut::<4>().0.iter_mut().enumerate().take(w) {
            let (a, b) = (x.saturating_sub(R - 1), (x + R - 1).min(w - 1));
            let mut lo = self.lo3[a].min(self.lo3[x]).min(self.lo3[b]);
            let mut hi = self.hi3[a].max(self.hi3[x]).max(self.hi3[b]);
            if up {
                // the steps at the tops and bottoms of letters
                lo = lo.min(self.up_lo3[x]);
                hi = hi.max(self.up_hi3[x]);
            }
            let fade = ((hi - lo - 0.5) / 0.3).clamp(0.0, 1.0);
            if fade <= 0.0 {
                continue;
            }
            let y = self.y[x].clamp(0.0, 1.0) * 255.0;
            let keep = 1.0 - fade;
            for c in &mut px[..3] {
                *c = (y + (f32::from(*c) - y) * keep + 0.5).clamp(0.0, 255.0) as u8;
            }
        }
        std::mem::swap(&mut self.up_lo3, &mut self.lo3);
        std::mem::swap(&mut self.up_hi3, &mut self.hi3);
        self.up_k = k;
        self.up_f = field;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A white letter stroke on black with a coloured fringe: the fringe loses its colour, flat colour away from
    /// the edge keeps it.
    #[test]
    fn fringes_at_sharp_steps_lose_colour() {
        let w = 40;
        let mut e = EdgeColour::default();
        e.start_row(w);
        let mut row = vec![0u8; w * 4];
        for x in 0..w {
            let y = if (18..22).contains(&x) { 1.0 } else { 0.1 };
            e.y[x] = y;
            let v = (y * 255.0) as u8;
            // a red fringe either side of the stroke, and red far from it
            let r = if x == 16 || x == 23 || x < 4 { 200 } else { v };
            row[x * 4..x * 4 + 4].copy_from_slice(&[r, v, v, 255]);
        }
        e.finish_row(&mut row, 10, 1);
        let px = |x: usize| (row[x * 4], row[x * 4 + 1], row[x * 4 + 2]);
        let (r, g, b) = px(16);
        assert!(r == g && g == b, "fringe kept colour: {:?}", px(16));
        assert_eq!(px(1).0, 200, "flat colour lost");
    }
}
