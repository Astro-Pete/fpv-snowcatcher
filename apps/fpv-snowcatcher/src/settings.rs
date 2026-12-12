//! Settings kept between runs: the recording folder and quality, the last channel, the picture adjustments, the
//! decoding switches, the gain, auto-record and the pre-record buffer, and the screenshot format.
//!
//! Stored as JSON in the platform's config folder (macOS: `~/Library/Application Support/FPV_Snowcatcher`,
//! Windows: `%APPDATA%\FPV_Snowcatcher\config`).

use std::path::PathBuf;

use fpv_dvr::Quality;
use serde::{Deserialize, Serialize};

use crate::picture::Adjust;

/// Which of the adapter's two antennas the picture comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Antenna {
    First,
    Second,
    /// Both, combined (diversity).
    #[default]
    Both,
}

impl Antenna {
    pub fn radio(self) -> fpv_radio::Antennas {
        match self {
            Antenna::First => fpv_radio::Antennas::A,
            Antenna::Second => fpv_radio::Antennas::B,
            Antenna::Both => fpv_radio::Antennas::Both,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ShotFormat {
    #[default]
    Png,
    Jpg,
}

impl ShotFormat {
    pub fn ext(self) -> &'static str {
        match self {
            ShotFormat::Png => "png",
            ShotFormat::Jpg => "jpg",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Where recordings go.
    pub record_dir: PathBuf,
    pub quality: Quality,
    /// The channel last tuned to (e.g. "R8").
    pub channel: String,
    pub picture: Adjust,
    /// Smooth (bilinear) scaling of the picture to the window; off: sharp pixels.
    pub smooth_scaling: bool,
    /// Decoding switches (see `fpv_radio::DecodeOpts`).
    pub sparkle_repair: bool,
    pub adaptive_comb: bool,
    pub smooth_lines: bool,
    /// Noise reduction: still parts of the picture blended with the last picture.
    pub noise_reduction: bool,
    /// Clean OSD colour: the colour fringes beside OSD text faded out.
    pub clean_osd_colour: bool,
    /// Still weave: full vertical detail where nothing moves (with smooth lines).
    pub still_weave: bool,
    /// The receiver's fixed gain, dB.
    pub gain_db: u32,
    pub antenna: Antenna,
    /// Show the signal meter (M).
    pub show_meter: bool,
    /// Sound the low-signal alarm under `alarm_db` of signal to noise.
    pub alarm: bool,
    pub alarm_db: f32,
    /// Start recording when a picture appears, stop a few seconds after it goes.
    pub auto_record: bool,
    /// Seconds of picture before the record button kept in the recording (0: off).
    pub preroll_secs: u32,
    pub shot_format: ShotFormat,
    /// The user's own adapter IDs ("2357:0116"), first choice first (Find adapters).
    pub adapter_ids: Vec<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            record_dir: default_record_dir(),
            quality: Quality::High,
            channel: "R8".into(),
            picture: Adjust::default(),
            smooth_scaling: true,
            sparkle_repair: true,
            adaptive_comb: false,
            smooth_lines: true,
            noise_reduction: true,
            clean_osd_colour: true,
            still_weave: false, // froze the picture now and then on an older i7 PC
            gain_db: 30,
            antenna: Antenna::Both,
            show_meter: true,
            alarm: false,
            alarm_db: crate::meter::DEFAULT_ALARM_DB,
            auto_record: false,
            preroll_secs: 0,
            shot_format: ShotFormat::Png,
            adapter_ids: Vec::new(),
        }
    }
}

/// `Movies/FPV DVR` on a Mac, `Videos\FPV DVR` on Windows (the home folder if neither is known).
pub fn default_record_dir() -> PathBuf {
    let base = directories::UserDirs::new()
        .and_then(|u| {
            u.video_dir()
                .map(|p| p.to_path_buf())
                .or_else(|| Some(u.home_dir().to_path_buf()))
        })
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("FPV DVR")
}

fn file() -> Option<PathBuf> {
    directories::ProjectDirs::from("", "", "FPV_Snowcatcher")
        .map(|d| d.config_dir().join("settings.json"))
}

impl Settings {
    /// Tells the driver the user's adapter IDs.
    pub fn apply_adapter_ids(&self) {
        rtl8822b::set_user_ids(
            self.adapter_ids
                .iter()
                .filter_map(|s| rtl8822b::parse_id(s))
                .collect(),
        );
    }

    pub fn load() -> Settings {
        file()
            .and_then(|f| std::fs::read(f).ok())
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) {
        let Some(f) = file() else { return };
        if let Some(d) = f.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        match serde_json::to_vec_pretty(self) {
            Ok(b) => {
                if let Err(e) = std::fs::write(&f, b) {
                    log::warn!("saving settings to {}: {e}", f.display());
                }
            }
            Err(e) => log::warn!("settings: {e}"),
        }
    }
}
