//! Still weave (PlayRX's AnalogRX "still weave", `video.cpp` `build_field` / `field_motion`).
//!
//! With smooth lines, the picture lines between a field's own lines are interpolated. Where nothing has moved, the
//! line between is the other field's real line instead (the field just before this one: already shown), so OSD
//! text and anything else holding still get full vertical detail. Motion is each field's brightness change against
//! the same field a frame earlier; past `STILL` the interpolation takes over, fully by `MOVING`, so moving things
//! never comb.
//!
//! Upstream measures a field's motion when the field ends. Here it is measured row by row as each row is final
//! (the live window draws lines as they arrive), which gives the same maps.

/// Motion (brightness steps) under which a pixel weaves, and from which it is fully interpolated.
pub const STILL: i32 = 10;
pub const MOVING: i32 = 26;

#[derive(Default)]
pub struct Weave {
    /// Each field's brightness a frame ago (A = 0, B = 1), and its motion since.
    prev: [Vec<u8>; 2],
    pub(crate) mot: [Vec<u8>; 2],
    /// `fields_seen` when each field last ended: weave only with the field just before.
    seen: [u64; 2],
    /// Rows of the current field whose motion is measured.
    pub(crate) done: usize,
    y: Vec<u8>,
}

impl Weave {
    pub fn new() -> Self {
        Weave {
            seen: [u64::MAX; 2],
            ..Default::default()
        }
    }

    /// Measures the motion of rows `done..upto` of field `which` (`f`: its RGBA rows, `w` wide).
    pub(crate) fn rows(&mut self, which: usize, f: &[u8], w: usize, upto: usize) {
        let n = f.len() / 4;
        if self.prev[which].len() != n {
            // new size: nothing to compare with yet, everything counts as moving
            self.prev[which] = vec![0; n];
            self.mot[which] = vec![255; n];
        }
        self.y.resize(w, 0);
        for r in self.done..upto {
            let row = &f[r * w * 4..(r + 1) * w * 4];
            for (y, px) in self.y.iter_mut().zip(row.as_chunks::<4>().0) {
                *y = ((u32::from(px[0]) * 77 + u32::from(px[1]) * 150 + u32::from(px[2]) * 29) >> 8)
                    as u8;
            }
            let prev = &mut self.prev[which][r * w..(r + 1) * w];
            let mot = &mut self.mot[which][r * w..(r + 1) * w];
            // how far outside the range of the earlier pixel and its two neighbours: the line timing wobbles by a
            // fraction of a pixel, and a still sharp edge (OSD text) must not count as moving because of that
            let motion = |p: u8, q: u8, r: u8, y: u8| {
                let (lo, hi) = (p.min(q).min(r), p.max(q).max(r));
                y.saturating_sub(hi).max(lo.saturating_sub(y))
            };
            mot[0] = motion(prev[0], prev[0], prev[1.min(w - 1)], self.y[0]);
            for x in 1..w - 1 {
                mot[x] = motion(prev[x - 1], prev[x], prev[x + 1], self.y[x]);
            }
            if w > 1 {
                mot[w - 1] = motion(prev[w - 2], prev[w - 1], prev[w - 1], self.y[w - 1]);
            }
            prev.copy_from_slice(&self.y);
        }
        self.done = self.done.max(upto);
    }

    /// Field `which` has ended (`fields_seen` as it ended).
    pub(crate) fn field_end(&mut self, which: usize, fields_seen: u64) {
        self.seen[which] = fields_seen;
        self.done = 0;
    }

    /// The other field can be woven into field `which` (`fields_seen`: the current field's count).
    pub(crate) fn ready(&self, which: usize, n: usize, fields_seen: u64) -> bool {
        let other = 1 - which;
        self.mot[0].len() == n
            && self.mot[1].len() == n
            && self.seen[other].wrapping_add(1) == fields_seen
    }
}

/// What a line between needs to weave: the other field's row there, and the motion of this field's rows above and
/// below it and of the other field's row.
pub(crate) struct WeaveRow<'a> {
    pub g: &'a [u8],
    pub m1: &'a [u8],
    pub m2: &'a [u8],
    pub m3: &'a [u8],
}

impl WeaveRow<'_> {
    /// Blends the interpolated `dst` row towards the other field's row where nothing moved.
    pub(crate) fn apply(&self, dst: &mut [u8], m: &mut Vec<u8>) {
        let w = self.m1.len();
        // the most motion at each pixel, then over it and its two neighbours
        m.clear();
        m.extend(
            self.m1
                .iter()
                .zip(self.m2)
                .zip(self.m3)
                .map(|((a, b), c)| *a.max(b).max(c)),
        );
        for (x, o) in dst.as_chunks_mut::<4>().0.iter_mut().enumerate().take(w) {
            let mm = m[x.saturating_sub(1)].max(m[x]).max(m[(x + 1).min(w - 1)]);
            let t = ((i32::from(mm) - STILL) * 256 / (MOVING - STILL)).clamp(0, 256); // 0 still: weave
            for (c, &g) in o.iter_mut().zip(&self.g[x * 4..x * 4 + 4]) {
                let (e, g) = (i32::from(*c), i32::from(g));
                *c = (g + (((e - g) * t) >> 8)) as u8;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rgba(lum: &[u8]) -> Vec<u8> {
        lum.iter().flat_map(|&v| [v, v, v, 255]).collect()
    }

    /// A still edge that wobbles by a pixel doesn't count as motion; a real change does. Where still, the line
    /// between becomes the other field's line; where moving, the interpolation stays.
    #[test]
    fn still_weaves_and_moving_interpolates() {
        let w = 16;
        let mut sw = Weave::new();
        let edge =
            |at: usize| -> Vec<u8> { (0..w).map(|x| if x < at { 20 } else { 230 }).collect() };
        sw.rows(0, &rgba(&edge(8)), w, 1);
        sw.field_end(0, 0);
        // a frame later the edge is one pixel over: still
        sw.rows(0, &rgba(&edge(9)), w, 1);
        assert!(sw.mot[0].iter().all(|&m| m == 0), "{:?}", sw.mot[0]);
        sw.field_end(0, 2);
        // then the right half goes dark: moving there
        let mut changed = edge(9);
        changed[12..].fill(60);
        sw.rows(0, &rgba(&changed), w, 1);
        assert!(sw.mot[0][..10].iter().all(|&m| m == 0));
        assert!(sw.mot[0][13..].iter().all(|&m| m > MOVING as u8));

        let g = rgba(&[200; 16]);
        let mut dst = rgba(&[100; 16]);
        let m1 = sw.mot[0].clone();
        let zero = vec![0u8; w];
        let wr = WeaveRow {
            g: &g,
            m1: &m1,
            m2: &m1,
            m3: &zero,
        };
        wr.apply(&mut dst, &mut Vec::new());
        assert_eq!(dst[0], 200, "still part not woven");
        assert_eq!(dst[15 * 4], 100, "moving part woven");
    }
}
