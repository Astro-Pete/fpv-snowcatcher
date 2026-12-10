//! Recording.
//!
//! - [`capture`]: raw IQ captures (`NAME.cs16` + `NAME.json`), the format wsdr_probe, fpvDROID and kp_replay use.
//!   These are the test fixtures for porting the decoder, and an optional "radio DVR".
//! - [`video`]: H.264 recording of the decoded picture into crash-safe fragmented MP4 ([`mp4`]).

pub mod capture;
pub mod mp4;
pub mod video;

pub use video::{Quality, Recorder, RecorderStats};
