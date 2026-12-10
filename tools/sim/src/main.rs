//! sim: synthetic signals for testing without hardware.
//!
//! Phase 0: a plain tone, to exercise the capture format. Phase 1 adds FM-modulated PAL/NTSC test cards
//! (port of fpvDROID `kp_gen` / `sim_receiver`).

use anyhow::Result;
use clap::{Parser, Subcommand};
use fpv_dsp::Cf32;
use fpv_dvr::capture::{CaptureMeta, Cs16Writer};
use std::path::PathBuf;

#[derive(Parser)]
#[command(version, about = "Synthetic IQ signal generator")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Write a complex tone to OUT.cs16 + OUT.json.
    Tone {
        out: PathBuf,
        #[arg(long, default_value_t = 1e6)]
        offset_hz: f64,
        #[arg(long, default_value_t = 40e6)]
        sample_rate: f64,
        #[arg(long, default_value_t = 0.1)]
        seconds: f64,
    },
}

fn main() -> Result<()> {
    match Cli::parse().command {
        Command::Tone {
            out,
            offset_hz,
            sample_rate,
            seconds,
        } => {
            let out = out.with_extension("cs16");
            let total = (seconds * sample_rate) as u64;
            let mut w = Cs16Writer::create(&out)?;
            let step = 2.0 * std::f64::consts::PI * offset_hz / sample_rate;
            let mut block = Vec::with_capacity(1 << 16);
            let mut n = 0u64;
            while n < total {
                block.clear();
                let end = (n + (1 << 16)).min(total);
                block.extend((n..end).map(|k| Cf32::from_polar(0.5, (step * k as f64) as f32)));
                w.write(&block)?;
                n = end;
            }
            w.finish(CaptureMeta {
                format: "cs16".into(),
                sample_rate,
                shift_hz: Some(offset_hz),
                source: Some("sim tone".into()),
                ..Default::default()
            })?;
            println!("wrote {} ({total} samples)", out.display());
            Ok(())
        }
    }
}
