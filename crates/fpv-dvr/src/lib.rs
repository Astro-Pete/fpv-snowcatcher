//! Recording.
//!
//! - [`capture`]: raw IQ captures (`NAME.cs16` + `NAME.json`), the format wsdr_probe, fpvDROID and kp_replay use.
//!   These are the test fixtures for porting the decoder, and an optional "radio DVR".
//! - `video` (Phase 4): H.264 recording of the decoded picture into a crash-safe container.

pub mod capture;
