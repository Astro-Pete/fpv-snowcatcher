//! PAL and NTSC timing constants (upstream `video_std.h` holds the decoder's full set; ported in Phase 1).

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VideoStandard {
    Pal,
    Ntsc,
}

impl VideoStandard {
    /// Duration of one line in seconds.
    pub fn line_period_s(self) -> f64 {
        match self {
            VideoStandard::Pal => 64e-6,
            VideoStandard::Ntsc => 1.0 / 15_734.264,
        }
    }

    pub fn lines_per_frame(self) -> u16 {
        match self {
            VideoStandard::Pal => 625,
            VideoStandard::Ntsc => 525,
        }
    }

    /// Fields (half-frames) per second.
    pub fn field_rate_hz(self) -> f64 {
        match self {
            VideoStandard::Pal => 50.0,
            VideoStandard::Ntsc => 60_000.0 / 1001.0,
        }
    }

    /// Colour subcarrier frequency.
    pub fn colour_subcarrier_hz(self) -> f64 {
        match self {
            VideoStandard::Pal => 4_433_618.75,
            VideoStandard::Ntsc => 3_579_545.454_545,
        }
    }

    /// Visible picture size after deinterlacing (what the DVR records).
    pub fn active_size(self) -> (u32, u32) {
        match self {
            VideoStandard::Pal => (720, 576),
            VideoStandard::Ntsc => (720, 480),
        }
    }

    /// Samples per line at a given sample rate (2560 for PAL at 40 MS/s).
    pub fn samples_per_line(self, sample_rate_hz: f64) -> f64 {
        self.line_period_s() * sample_rate_hz
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_counts_are_consistent() {
        for s in [VideoStandard::Pal, VideoStandard::Ntsc] {
            let lines_per_s = 1.0 / s.line_period_s();
            let expected = f64::from(s.lines_per_frame()) * s.field_rate_hz() / 2.0;
            assert!((lines_per_s - expected).abs() < 1.0, "{s:?}");
        }
        assert_eq!(VideoStandard::Pal.samples_per_line(40e6), 2560.0);
    }
}
