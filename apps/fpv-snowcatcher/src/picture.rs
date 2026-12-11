//! Picture adjustments (brightness, contrast, saturation, black and white), applied to the decoded RGBA picture
//! before it is shown, recorded or saved as a screenshot, so all three match.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Adjust {
    /// -0.5 .. 0.5 of full scale, added.
    pub brightness: f32,
    /// 0.5 .. 2, about mid grey.
    pub contrast: f32,
    /// 0 .. 2 (1: as decoded).
    pub saturation: f32,
    /// Black and white: no colour at all, whatever the saturation.
    pub mono: bool,
}

impl Default for Adjust {
    fn default() -> Self {
        Adjust {
            brightness: 0.0,
            contrast: 1.0,
            saturation: 1.0,
            mono: false,
        }
    }
}

impl Adjust {
    /// Back to the picture as decoded, keeping black and white as it was.
    pub fn reset(&mut self) {
        *self = Adjust {
            mono: self.mono,
            ..Adjust::default()
        };
    }
}

/// An `Adjust` ready to apply: a brightness/contrast table and the saturation in 1/256ths.
#[derive(Clone)]
pub struct Prepared {
    lut: [u8; 256],
    /// 256: unchanged.
    sat: i32,
    lut_identity: bool,
}

impl Prepared {
    pub fn new(a: &Adjust) -> Self {
        let mut lut = [0u8; 256];
        for (i, v) in lut.iter_mut().enumerate() {
            let x = (i as f32 - 128.0) * a.contrast + 128.0 + a.brightness * 255.0;
            *v = x.round().clamp(0.0, 255.0) as u8;
        }
        let sat = if a.mono {
            0
        } else {
            (a.saturation.clamp(0.0, 4.0) * 256.0).round() as i32
        };
        Prepared {
            lut_identity: lut.iter().enumerate().all(|(i, &v)| v as usize == i),
            lut,
            sat,
        }
    }

    pub fn is_identity(&self) -> bool {
        self.lut_identity && self.sat == 256
    }

    /// Adjusts RGBA pixels in place (alpha untouched).
    pub fn apply(&self, rgba: &mut [u8]) {
        if self.is_identity() {
            return;
        }
        let (lut, sat) = (&self.lut, self.sat);
        for p in rgba.as_chunks_mut::<4>().0 {
            let (mut r, mut g, mut b) = (i32::from(p[0]), i32::from(p[1]), i32::from(p[2]));
            if sat != 256 {
                // brightness (Rec. 601 weights) kept, colour scaled about it
                let y = (77 * r + 150 * g + 29 * b) >> 8;
                r = (y + (((r - y) * sat) >> 8)).clamp(0, 255);
                g = (y + (((g - y) * sat) >> 8)).clamp(0, 255);
                b = (y + (((b - y) * sat) >> 8)).clamp(0, 255);
            }
            p[0] = lut[r as usize];
            p[1] = lut[g as usize];
            p[2] = lut[b as usize];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity_leaves_pixels() {
        let p = Prepared::new(&Adjust::default());
        assert!(p.is_identity());
        let mut px = vec![10, 200, 30, 255, 0, 0, 0, 255];
        let before = px.clone();
        p.apply(&mut px);
        assert_eq!(px, before);
    }

    #[test]
    fn mono_is_grey_and_brightness_lifts() {
        let p = Prepared::new(&Adjust {
            mono: true,
            ..Adjust::default()
        });
        let mut px = vec![200, 40, 90, 255];
        p.apply(&mut px);
        assert!(px[0] == px[1] && px[1] == px[2] && px[3] == 255, "{px:?}");
        let p = Prepared::new(&Adjust {
            brightness: 0.1,
            ..Adjust::default()
        });
        let mut px = vec![100, 100, 100, 255, 250, 250, 250, 255];
        p.apply(&mut px);
        assert_eq!(&px[..3], &[126, 126, 126]);
        assert_eq!(&px[4..7], &[255, 255, 255]);
    }
}
