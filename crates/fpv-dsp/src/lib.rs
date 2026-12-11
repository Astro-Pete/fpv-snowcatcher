//! Analog FPV video decoder: FM-modulated PAL/NTSC composite video in, RGB frames out.
//!
//! Phase 1 port of kepyur's decoder as shipped in PlayRX v0.9.3.43 (`native/dsp/video.cpp`, `spectrum.cpp`), the
//! code that made the reference frames, so Rust output can be checked against it frame by frame. Pure DSP: no
//! I/O, no threads.
//!
//!   IQ --[`FrontEnd`]--> discriminator (MHz) --[`Decoder`]--> frames
//!
//! fpvDROID's later decoder (DC restore, line separator, picture filters, two-path diversity) comes after this.

pub mod biquad;
pub mod channels;
pub mod decoder;
pub mod denoise;
pub mod diversity;
pub mod edge_colour;
pub mod frontend;
pub mod spectrum;
pub mod standard;
pub mod still_weave;
pub mod two_core;

pub use decoder::{
    Decoder, DecoderOpts, DecoderStats, Frame, FrameSink, LineSink, Lines, MARK_LOST, NTSC, PAL,
    VideoStd,
};
pub use diversity::{Antennas, Combiner, DiversityStats};
pub use frontend::{FrontEnd, FrontEndOpts};
pub use num_complex::Complex32 as Cf32;
