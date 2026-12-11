//! Receiver orchestration: owns the `wsdr` receiver and the `fpv-dsp` decoder, runs them on their own threads, and
//! handles scanning, gain control and the 40 -> 20 MS/s fallback.
//!
//! Port of fpvDROID `native/radio` (commit `565a8b6`), without the HDZero parts: `radio`, `combine`,
//! `blind_spot_repair`, `gain_control`, `fallback_policy`, `scan`, `sweep`, `frame_gate`, `thread_placement`.
//!
//! Status: Phase 3. `live`: the live receiver (radio thread with restarts, DSP thread with carrier search). Scan,
//! gain control, diversity and the rate fallback are still to come.

pub mod live;
pub mod scan;

pub use fpv_dsp::diversity::{Antennas, DiversityStats};
pub use live::{DecodeOpts, Live, LiveConfig, LiveSpectrum, LiveStatus, RadioState};
pub use scan::{ChannelLevel, ScanResult};
