//! Samples the chip's capture failed to write, found and filled in.
//!
//! On a host slow to collect (a Windows PC where each bank took ~330 us to leave the chip, against ~180 us on a
//! Mac) the logic analyser loses writes into its bank buffer while the bank before is still shipping, and two
//! kinds of hole come back in the stream (a 2 s capture from that PC, ~143 a bank; a Mac capture, none):
//!  - held: near the end of the bank a sample is the one before it again (the write repeated, the real sample
//!    lost), up to every other sample over the last ~700;
//!  - unwritten: in the first ~400 samples a sample is the one this buffer held two banks ago (the write lost,
//!    the old value left).
//!
//! Either is a sample from the wrong moment, and each is a burst of wrong phase: a bright dash in the picture,
//! thousands a second. The time base is kept (a hole is one sample, not a slip), so a hole is filled from the
//! good samples either side: magnitude in a straight line, phase turning at the rate of the good samples just
//! before (the carrier, ~1 rad a sample here, so a hole of two or three turns past half a circle: the rate picks
//! the right number of turns). On the Windows capture this took the glitches from ~38 a bank to 0.1 and the
//! picture from dashed to clean.
//!
//! With both receive paths in the stream (`DMA_BOTH_PATHS`), a lost write loses the whole word, so path B (bits
//! 24..47) is filled at the same places the same way, for antenna diversity.

/// How far into a bank an unwritten sample is looked for.
pub const HEAD: usize = 1024;
/// Good steps the local phase rate is taken from, and how far back they are looked for.
const RATE_STEPS: usize = 8;
const RATE_BACK: usize = 64;

const IQ_MASK: u64 = 0xFF_FFFF;
/// Where each path's I/Q sits in a word: path A low, path B above it.
const PATHS: [u32; 2] = [0, 24];

/// Found and filled in one bank.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HoleCount {
    pub held: u32,
    pub unwritten: u32,
}

/// The state kept between banks: what each of the chip's two bank buffers held last time.
pub struct Holes {
    head: [Vec<u32>; 2],
    head_valid: [bool; 2],
    bad: Vec<bool>,
    /// The last phase rate found, per path.
    rate: [f32; 2],
}

impl Default for Holes {
    fn default() -> Self {
        Self::new()
    }
}

#[inline]
fn word(bank: &[u8], i: usize) -> u64 {
    u64::from_le_bytes(bank[8 * i..8 * i + 8].try_into().unwrap())
}

/// Path `sh`'s I/Q (shift 0: A, 24: B).
#[inline]
fn iq(w: u64, sh: u32) -> (f32, f32) {
    (crate::la_i(w >> sh) as f32, crate::la_q(w >> sh) as f32)
}

impl Holes {
    pub fn new() -> Self {
        Self {
            head: [vec![0; HEAD], vec![0; HEAD]],
            head_valid: [false; 2],
            bad: Vec::new(),
            rate: [0.0; 2],
        }
    }

    /// Forget what buffer `buf` held (its bank was dropped unread).
    pub fn forget(&mut self, buf: usize) {
        self.head_valid[buf] = false;
    }

    /// Finds and fills the holes in `bank` (LA words, 8 bytes each, path A I/Q in the low 24 bits; other bits kept),
    /// which came from the chip's bank buffer `buf` (0 or 1).
    pub fn mend(&mut self, bank: &mut [u8], buf: usize) -> HoleCount {
        let n = bank.len() / 8;
        let mut c = HoleCount::default();
        self.bad.clear();
        self.bad.resize(n, false);
        let mut prev = u32::MAX;
        let head = HEAD.min(n);
        let valid = self.head_valid[buf];
        for i in 0..n {
            let a = (word(bank, i) & IQ_MASK) as u32;
            if i > 0 && a == prev {
                self.bad[i] = true;
                c.held += 1;
            } else if i < head && valid && a == self.head[buf][i] {
                self.bad[i] = true;
                c.unwritten += 1;
            }
            if i < head {
                self.head[buf][i] = a;
            }
            prev = a;
        }
        self.head_valid[buf] = true;
        if c.held + c.unwritten == 0 {
            return c;
        }
        let mut i = 0;
        while i < n {
            if !self.bad[i] {
                i += 1;
                continue;
            }
            let s = i;
            let mut e = s;
            while e < n && self.bad[e] {
                e += 1;
            }
            for (path, &sh) in PATHS.iter().enumerate() {
                self.fill(bank, s, e, path, sh);
            }
            i = e;
        }
        c
    }

    /// The local phase rate (radians a sample) from the good steps just before `p`, else the last one found.
    fn rate_before(&mut self, bank: &[u8], p: usize, path: usize, sh: u32) -> f32 {
        let (mut re, mut im, mut got) = (0f32, 0f32, 0);
        let mut k = p;
        while k > 0 && p - k < RATE_BACK && got < RATE_STEPS {
            if !self.bad[k] && !self.bad[k - 1] {
                let (ai, aq) = iq(word(bank, k - 1), sh);
                let (bi, bq) = iq(word(bank, k), sh);
                // b * conj(a), each step's turn weighted by its magnitude
                re += bi * ai + bq * aq;
                im += bq * ai - bi * aq;
                got += 1;
            }
            k -= 1;
        }
        if got > 0 && (re != 0.0 || im != 0.0) {
            self.rate[path] = im.atan2(re);
        }
        self.rate[path]
    }

    /// Fills samples s..e (all holes) from the good samples either side.
    fn fill(&mut self, bank: &mut [u8], s: usize, e: usize, path: usize, sh: u32) {
        let n = bank.len() / 8;
        let put = |bank: &mut [u8], j: usize, mag: f32, ph: f32| {
            let (sn, cs) = ph.sin_cos();
            let i = (mag * cs).round().clamp(-2048.0, 2047.0) as i32;
            let q = (mag * sn).round().clamp(-2048.0, 2047.0) as i32;
            let v = (i as u64 & 0xFFF) | ((q as u64 & 0xFFF) << 12);
            let w = (word(bank, j) & !(IQ_MASK << sh)) | (v << sh);
            bank[8 * j..8 * j + 8].copy_from_slice(&w.to_le_bytes());
        };
        if s == 0 {
            // nothing good before: carry the first good sample back at the last rate
            if e >= n {
                return;
            }
            let (ei, eq) = iq(word(bank, e), sh);
            let (m, a) = (ei.hypot(eq), eq.atan2(ei));
            for j in 0..e {
                put(bank, j, m, a - self.rate[path] * (e - j) as f32);
            }
            return;
        }
        let p = s - 1;
        let rate = self.rate_before(bank, p, path, sh);
        let (pi, pq) = iq(word(bank, p), sh);
        let (m0, a0) = (pi.hypot(pq), pq.atan2(pi));
        if e >= n {
            // to the end of the bank: carried on at the rate
            for j in s..n {
                put(bank, j, m0, a0 + rate * (j - p) as f32);
            }
            return;
        }
        let (ei, eq) = iq(word(bank, e), sh);
        let m1 = ei.hypot(eq);
        let g = (e - p) as f32;
        // the turn from p to e as measured (within half a circle), plus the whole turns the rate says it made
        let raw = (eq * pi - ei * pq).atan2(ei * pi + eq * pq);
        let tau = std::f32::consts::TAU;
        let total = raw + tau * ((g * rate - raw) / tau).round();
        for j in s..e {
            let t = (j - p) as f32 / g;
            put(bank, j, m0 + (m1 - m0) * t, a0 + total * t);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pack(i: i32, q: i32) -> u64 {
        (0xAB << 24) | (i as u64 & 0xFFF) | ((q as u64 & 0xFFF) << 12)
    }

    /// A carrier turning 1.1 rad a sample, magnitude 1000, as a bank of n words.
    fn carrier(n: usize, phase0: f32) -> Vec<u8> {
        let mut b = vec![0u8; 8 * n];
        for k in 0..n {
            let ph = phase0 + 1.1 * k as f32;
            let w = pack(
                (1000.0 * ph.cos()).round() as i32,
                (1000.0 * ph.sin()).round() as i32,
            );
            b[8 * k..8 * k + 8].copy_from_slice(&w.to_le_bytes());
        }
        b
    }

    fn err(a: &[u8], b: &[u8]) -> i32 {
        (0..a.len() / 8)
            .map(|k| {
                let (x, y) = (word(a, k), word(b, k));
                (crate::la_i(x) - crate::la_i(y))
                    .abs()
                    .max((crate::la_q(x) - crate::la_q(y)).abs())
            })
            .max()
            .unwrap()
    }

    #[test]
    fn clean_bank_untouched() {
        let mut h = Holes::new();
        let good = carrier(4096, 0.0);
        let mut b = good.clone();
        assert_eq!(h.mend(&mut b, 0), HoleCount::default());
        assert_eq!(b, good);
    }

    #[test]
    fn held_samples_filled() {
        let mut h = Holes::new();
        let good = carrier(4096, 0.3);
        let mut b = good.clone();
        // every other sample held over the tail, and a run of three
        for k in (3600..4000).step_by(2) {
            b.copy_within(8 * (k - 1)..8 * k, 8 * k);
        }
        b.copy_within(8 * 3000..8 * 3001, 8 * 3001);
        b.copy_within(8 * 3000..8 * 3001, 8 * 3002);
        b.copy_within(8 * 3000..8 * 3001, 8 * 3003);
        let c = h.mend(&mut b, 0);
        assert_eq!(c.held, 203);
        assert!(err(&b, &good) <= 3, "max error {}", err(&b, &good));
        // path B's bits kept
        assert_eq!(word(&b, 3601) >> 24, 0xAB);
    }

    #[test]
    fn unwritten_samples_filled() {
        let mut h = Holes::new();
        let old = carrier(4096, 2.0);
        let mut o = old.clone();
        h.mend(&mut o, 1);
        let good = carrier(4096, 0.7);
        let mut b = good.clone();
        for k in [5usize, 6, 40, 200, 201, 202, 900] {
            b[8 * k..8 * k + 8].copy_from_slice(&old[8 * k..8 * k + 8]);
        }
        // a buffer not seen before has nothing to compare with
        let mut b0 = b.clone();
        let mut h0 = Holes::new();
        assert_eq!(h0.mend(&mut b0, 1).unwritten, 0);
        let c = h.mend(&mut b, 1);
        assert_eq!(c.unwritten, 7);
        assert!(err(&b, &good) <= 3, "max error {}", err(&b, &good));
    }
}
