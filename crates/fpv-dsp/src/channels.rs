//! Analog 5.8 GHz FPV bands and channels (table from fpvDROID `Settings.kt`).

use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Band {
    Raceband,
    Fatshark,
    BoscamA,
    BoscamB,
    BoscamE,
    Lowband,
}

impl Band {
    /// In picker order (Raceband first: by far the most common).
    pub const ALL: [Band; 6] = [
        Band::Raceband,
        Band::Fatshark,
        Band::BoscamA,
        Band::BoscamB,
        Band::BoscamE,
        Band::Lowband,
    ];

    pub fn letter(self) -> char {
        match self {
            Band::Raceband => 'R',
            Band::Fatshark => 'F',
            Band::BoscamA => 'A',
            Band::BoscamB => 'B',
            Band::BoscamE => 'E',
            Band::Lowband => 'L',
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Band::Raceband => "Raceband",
            Band::Fatshark => "Fatshark",
            Band::BoscamA => "Boscam A",
            Band::BoscamB => "Boscam B",
            Band::BoscamE => "Boscam E",
            Band::Lowband => "Lowband",
        }
    }

    pub fn from_letter(c: char) -> Option<Band> {
        Band::ALL
            .into_iter()
            .find(|b| b.letter() == c.to_ascii_uppercase())
    }

    /// Channel 1..=8 frequencies in MHz.
    pub fn frequencies_mhz(self) -> [u16; 8] {
        match self {
            Band::BoscamA => [5865, 5845, 5825, 5805, 5785, 5765, 5745, 5725],
            Band::BoscamB => [5733, 5752, 5771, 5790, 5809, 5828, 5847, 5866],
            Band::BoscamE => [5705, 5685, 5665, 5645, 5885, 5905, 5925, 5945],
            Band::Fatshark => [5740, 5760, 5780, 5800, 5820, 5840, 5860, 5880],
            Band::Raceband => [5658, 5695, 5732, 5769, 5806, 5843, 5880, 5917],
            Band::Lowband => [5362, 5399, 5436, 5473, 5510, 5547, 5584, 5621],
        }
    }
}

/// One channel, e.g. R1.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Channel {
    pub band: Band,
    /// 1..=8
    pub number: u8,
}

impl Channel {
    pub fn new(band: Band, number: u8) -> Option<Channel> {
        (1..=8)
            .contains(&number)
            .then_some(Channel { band, number })
    }

    pub fn mhz(self) -> u16 {
        self.band.frequencies_mhz()[usize::from(self.number - 1)]
    }

    pub fn hz(self) -> f64 {
        f64::from(self.mhz()) * 1e6
    }

    /// Parse "R1", "f8", ...
    pub fn parse(s: &str) -> Option<Channel> {
        let mut chars = s.trim().chars();
        let band = Band::from_letter(chars.next()?)?;
        let number = chars.as_str().parse().ok()?;
        Channel::new(band, number)
    }

    pub fn all() -> impl Iterator<Item = Channel> {
        Band::ALL
            .into_iter()
            .flat_map(|band| (1..=8).map(move |number| Channel { band, number }))
    }
}

impl fmt::Display for Channel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}{}", self.band.letter(), self.number)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raceband_matches_upstream() {
        let r: Vec<u16> = (1..=8)
            .map(|n| Channel::new(Band::Raceband, n).unwrap().mhz())
            .collect();
        assert_eq!(r, [5658, 5695, 5732, 5769, 5806, 5843, 5880, 5917]);
    }

    #[test]
    fn parses_and_prints() {
        let c = Channel::parse("e8").unwrap();
        assert_eq!(c.mhz(), 5945);
        assert_eq!(c.to_string(), "E8");
        assert!(Channel::parse("R9").is_none());
        assert!(Channel::parse("X1").is_none());
    }

    #[test]
    fn forty_eight_channels_within_band_edges() {
        assert_eq!(Channel::all().count(), 48);
        assert!(Channel::all().all(|c| (5362..=5945).contains(&c.mhz())));
    }
}
