//! `fpv-snowcatcher record`: raw IQ capture with the Rust driver and streamer, in the C++ wsdr_probe format
//! (int16 I, Q interleaved, the 12-bit LA value << 4; a .json beside it).

use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::Path;
use std::sync::mpsc;
use std::time::Instant;

use anyhow::{Context, Result, bail};
use wsdr::{BANK_SAMPLES, LaRingCfg, StreamCfg, la_i, la_q};

pub fn run(
    mhz: u32,
    out: &Path,
    seconds: f64,
    gain_db: u32,
    centre: bool,
    discard: bool,
    path_b: bool,
) -> Result<()> {
    if !(seconds > 0.0 && seconds < 3600.0) {
        bail!("--seconds must be between 0 and 3600");
    }
    // the chip's centre on the 5 MHz grid (central channel at 40 MHz = primary + 2)
    let off = if centre { 0 } else { 6 };
    let grid = (mhz as i32 - 5000 - off + 2) / 5;
    let primary = u8::try_from(grid - 2).context("frequency out of range")?;
    let centre_mhz = 5000 + 5 * grid;
    let igi = (0x50 - (gain_db as i32 * 100 + 47) / 95).clamp(0x1c, 0x50) as u8;
    log::info!(
        "transmitter {mhz} MHz, chip centre {centre_mhz} MHz (offset {} MHz), gain {gain_db} dB (IGI 0x{igi:02x}), {seconds} s -> {}",
        mhz as i32 - centre_mhz,
        if discard {
            "nowhere (USB test)".to_string()
        } else {
            format!("{}.cs16", out.display())
        }
    );

    let t0 = Instant::now();
    let mut dev = rtl8822b::Device::open(None)?;
    if !dev.chip.usb.superspeed {
        bail!("the adapter is on USB 2: 40 MS/s needs USB 3 (replug it into a USB 3 port)");
    }
    dev.bring_up(rtl8822b::Stage::Full, primary, 40)?;
    log::info!("adapter up in {:.2} s", t0.elapsed().as_secs_f64());
    let fw_path = rtl8822b::fw::find_firmware().context("rtw8822b_fw.bin not found")?;
    let prologue = wsdr::cpu::vendor_prologue(&std::fs::read(&fw_path)?)?;

    let cfg = StreamCfg {
        la: LaRingCfg {
            rate_sel: 1,
            dma_type: wsdr::la::DMA_BOTH_PATHS,
            igi: Some(igi),
            no_cca: true,
            dfir: 40,
            ..Default::default()
        },
        // the live engine's settings for this OS, so a USB test here says how the live view will stream
        depth: fpv_radio::live::stream_tuning().0,
        max_drop_burst: fpv_radio::live::stream_tuning().1,
        ride_out_banks: fpv_radio::live::stream_tuning().2,
        ..Default::default()
    };
    let fs = cfg.fs();
    let want = (seconds * fs / BANK_SAMPLES as f64).round() as u64;

    // The stream callback only hands banks on; a writer thread converts and writes them (a file write can stall
    // longer than the chip's deadline).
    let cs16 = out.with_extension("cs16");
    if !discard && let Some(dir) = cs16.parent() {
        std::fs::create_dir_all(dir).ok();
    }
    let file = if discard {
        None
    } else {
        Some(File::create(&cs16).with_context(|| format!("creating {}", cs16.display()))?)
    };
    // the second antenna (path B, the same 24 bits up in each word) to `<out>-b.cs16`, written alongside
    let cs16_b = path_b.then(|| {
        let mut p = out.as_os_str().to_owned();
        p.push("-b.cs16");
        std::path::PathBuf::from(p)
    });
    let file_b = match (&cs16_b, discard) {
        (Some(p), false) => {
            Some(File::create(p).with_context(|| format!("creating {}", p.display()))?)
        }
        _ => None,
    };
    let (tx, rx) = mpsc::sync_channel::<Vec<u8>>(2048);
    let writer = std::thread::spawn(move || -> std::io::Result<(u64, f64, f64)> {
        let mut w = file.map(|f| BufWriter::with_capacity(1 << 22, f));
        let mut wb = file_b.map(|f| BufWriter::with_capacity(1 << 22, f));
        let mut iq = vec![0u8; BANK_SAMPLES * 4];
        let mut iqb = vec![0u8; BANK_SAMPLES * 4];
        let (mut n, mut e2, mut e2b) = (0u64, 0f64, 0f64);
        for bank in rx {
            for (i, word) in bank.as_chunks::<8>().0.iter().enumerate() {
                let w64 = u64::from_le_bytes(*word);
                let (si, sq) = (la_i(w64) * 16, la_q(w64) * 16);
                e2 += f64::from(si * si + sq * sq);
                iq[4 * i..4 * i + 2].copy_from_slice(&(si as i16).to_le_bytes());
                iq[4 * i + 2..4 * i + 4].copy_from_slice(&(sq as i16).to_le_bytes());
                let (bi, bq) = (la_i(w64 >> 24) * 16, la_q(w64 >> 24) * 16);
                e2b += f64::from(bi * bi + bq * bq);
                iqb[4 * i..4 * i + 2].copy_from_slice(&(bi as i16).to_le_bytes());
                iqb[4 * i + 2..4 * i + 4].copy_from_slice(&(bq as i16).to_le_bytes());
            }
            if let Some(w) = w.as_mut() {
                w.write_all(&iq)?;
            }
            if let Some(w) = wb.as_mut() {
                w.write_all(&iqb)?;
            }
            n += BANK_SAMPLES as u64;
        }
        if let Some(w) = w.as_mut() {
            w.flush()?;
        }
        if let Some(w) = wb.as_mut() {
            w.flush()?;
        }
        Ok((n, e2, e2b))
    });

    fpv_radio::live::radio_thread_priority();
    let mut got = 0u64;
    let mut overflow = false;
    let st = wsdr::stream::run(
        &dev.chip.usb,
        &cfg,
        &prologue,
        |bank, _| {
            if tx.try_send(bank.to_vec()).is_err() {
                overflow = true;
                return false;
            }
            got += 1;
            got < want
        },
        None,
    );
    drop(tx);
    let (samples, e2, e2b) = writer.join().expect("writer thread")?;
    let rms_of = |e: f64| {
        if samples > 0 {
            (e / (2.0 * samples as f64)).sqrt()
        } else {
            0.0
        }
    };
    let (rms, rms_b) = (rms_of(e2), rms_of(e2b));
    if let Some(p) = &cs16_b {
        log::info!(
            "antenna B -> {}: rms {rms_b:.1} (antenna A {rms:.1}, B is {:+.1} dB against A)",
            p.display(),
            20.0 * (rms_b / rms.max(1e-9)).log10()
        );
    }

    log::info!(
        "stream: {} banks ({} samples, {:.3} s) in {:.3} s wall; strays {} stale {} (windows mended {}) held samples {} unwritten {} dropped {} skipped {} mended {} retries {}; late max {:.1} us, ship max {:.1} us, end max {:.1} us; rms {rms:.1}",
        st.banks,
        samples,
        samples as f64 / fs,
        st.wall_s,
        st.strays,
        st.stale,
        st.repaired,
        st.repeats,
        st.unwritten,
        st.mid_drops + st.start_late_skips,
        st.skipped,
        st.mended,
        st.start_retries,
        st.late_max_us,
        st.ship_max_us,
        st.end_max_us
    );
    if discard {
        if !st.error.is_empty() {
            log::warn!("stream ended early: {}", st.error);
        }
        return Ok(());
    }
    let meta = serde_json::json!({
        "format": "cs16",
        "layout": "int16 I,Q interleaved, 12-bit LA value << 4",
        "sample_rate": fs,
        "chip": "RTL8822B",
        "path": "A",
        "dma": wsdr::la::DMA_BOTH_PATHS,
        "channel": primary,
        "centre_hz": f64::from(centre_mhz) * 1e6,
        "igi": igi,
        "source": "fpv-snowcatcher record (Rust driver)",
        "result": {
            "banks": st.banks, "samples": samples, "wall_s": st.wall_s, "strays": st.strays, "stale": st.stale,
            "dropped": st.mid_drops + st.start_late_skips, "skipped": st.skipped, "mended": st.mended,
            "start_retries": st.start_retries, "late_max_us": st.late_max_us, "ship_max_us": st.ship_max_us,
            "end_max_us": st.end_max_us, "rms": rms, "error": st.error,
        }
    });
    std::fs::write(
        out.with_extension("json"),
        serde_json::to_string(&meta)? + "\n",
    )?;
    if overflow {
        bail!("the file writer fell behind (disk too slow?)");
    }
    if !st.error.is_empty() {
        bail!("stream stopped: {}", st.error);
    }
    Ok(())
}
