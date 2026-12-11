//! replay: inspect, decode and compare recorded IQ captures offline.
//!
//! `decode` is the Rust counterpart of upstream's `kp_replay`: the same scan, offset choice, chunking and
//! per-second report, so the two can be compared line for line and frame for frame (`compare`).

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use fpv_dsp::spectrum::{Psd, check_video, find_humps, nearest_channel};
use fpv_dsp::{Cf32, DecoderOpts, Frame, FrontEnd, FrontEndOpts};
use fpv_dvr::capture::{CaptureMeta, Cs16Reader, read_meta, sample_count};
use std::fs::File;
use std::io::{BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Instant;

#[derive(Parser)]
#[command(version, about = "Offline tools for .cs16 IQ captures")]
struct Cli {
    /// Log the decoder's messages (acquisitions, lock losses); -v twice for debug.
    #[arg(short, long, action = clap::ArgAction::Count, global = true)]
    verbose: u8,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Show a capture's metadata, length and signal level.
    Info { capture: PathBuf },
    /// Decode a capture: per-second lock report, optional raw frames (RGBX, as kp_replay --frames).
    Decode {
        capture: PathBuf,
        /// Carrier offset from the stream centre (Hz); default: the first hump with video.
        #[arg(long, allow_hyphen_values = true)]
        offset: Option<f64>,
        /// Start this many seconds in.
        #[arg(long, default_value_t = 0.0)]
        start: f64,
        /// Decode only this many seconds (0: all).
        #[arg(long, default_value_t = 0.0)]
        seconds: f64,
        /// Write every frame here, raw RGBX (720 x 480 or 576, 4 bytes per pixel).
        #[arg(long)]
        frames: Option<PathBuf>,
        /// Weave two fields into each frame instead of one picture per field.
        #[arg(long)]
        woven: bool,
        /// Brightness filter: classic (low-pass + notch) instead of comb.
        #[arg(long)]
        classic: bool,
        /// Sparkle repair: FM clicks patched, badly hit lines redrawn.
        #[arg(long)]
        repair: bool,
        /// Adaptive comb: notch where the line before differs (OSD text).
        #[arg(long)]
        adaptive_comb: bool,
        /// Smooth lines: edge-based interpolation instead of doubled lines.
        #[arg(long)]
        smooth: bool,
        /// Noise reduction: still parts blended with the last picture.
        #[arg(long)]
        denoise: bool,
        /// Clean colour at sharp edges (OSD text).
        #[arg(long)]
        edge_colour: bool,
        /// Still weave (with --smooth): the other field's real line where nothing moved.
        #[arg(long)]
        still_weave: bool,
        /// Channel filter: +-7 MHz around the carrier before the discriminator.
        #[arg(long)]
        channel_filter: bool,
        /// Also take the picture row by row (as the live view does) and check it adds up to each finished picture.
        #[arg(long)]
        check_lines: bool,
        /// Two-core decoding: the decoder's filter half and track half on two threads (as the live app does).
        #[arg(long)]
        two_core: bool,
        /// Lose this many 8192-sample banks a second (at random), stood in for as the live engine does: a test of
        /// how lost data looks.
        #[arg(long, default_value_t = 0.0)]
        lose: f64,
        /// With --lose: don't mark the stand-ins lost (the flat lines the decoder drew before).
        #[arg(long)]
        lose_unmarked: bool,
        /// Also record the decoded picture as H.264 MP4 into this folder, as the live DVR does.
        #[arg(long)]
        record: Option<PathBuf>,
        /// Recording quality: high, medium or low.
        #[arg(long, default_value = "high")]
        quality: String,
        /// The second antenna's capture (`record --path-b` writes `<name>-b.cs16`): the two are combined as the
        /// live engine does (antenna diversity).
        #[arg(long)]
        path_b: Option<PathBuf>,
        /// With --path-b: which antenna to use: a, b or both.
        #[arg(long, default_value = "both")]
        antennas: String,
        /// Add independent noise to each antenna (standard deviation per I and Q, in 12-bit sample units): a weak
        /// signal from a strong capture.
        #[arg(long, default_value_t = 0.0)]
        noise: f32,
    },
    /// Fill in the samples the chip's capture failed to write (wsdr::Holes, as the live stream does), into a new
    /// capture. For captures recorded before the stream did this itself.
    Mend { capture: PathBuf, out: PathBuf },
    /// Compare two raw frame files (e.g. the Rust and C++ decoders' output of the same capture).
    Compare {
        a: PathBuf,
        b: PathBuf,
        #[arg(long, default_value_t = 720)]
        width: usize,
        #[arg(long, default_value_t = 480)]
        height: usize,
        /// Write frame N of both files side by side as a PPM image.
        #[arg(long)]
        show: Option<usize>,
        #[arg(long, default_value = "compare.ppm")]
        out: PathBuf,
    },
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    let level = match cli.verbose {
        0 => log::LevelFilter::Warn,
        1 => log::LevelFilter::Info,
        _ => log::LevelFilter::Debug,
    };
    env_logger::Builder::new()
        .filter_level(level)
        .format_timestamp(None)
        .init();
    match cli.command {
        Command::Info { capture } => info(&capture),
        Command::Decode {
            capture,
            offset,
            start,
            seconds,
            frames,
            woven,
            classic,
            repair,
            adaptive_comb,
            smooth,
            denoise,
            edge_colour,
            still_weave,
            channel_filter,
            check_lines,
            two_core,
            lose,
            lose_unmarked,
            record,
            quality,
            path_b,
            antennas,
            noise,
        } => {
            let ant = match antennas.as_str() {
                "a" => fpv_dsp::Antennas::A,
                "b" => fpv_dsp::Antennas::B,
                "both" => fpv_dsp::Antennas::Both,
                _ => anyhow::bail!("antennas: a, b or both"),
            };
            let o = DecoderOpts {
                fields: !woven,
                comb_luma: !classic,
                repair,
                adaptive_comb,
                smooth_lines: smooth,
                denoise,
                edge_colour,
                still_weave,
                ..DecoderOpts::default()
            };
            decode(
                &capture,
                offset,
                start,
                seconds,
                frames.as_deref(),
                o,
                FrontEndOpts { channel_filter },
                (check_lines, two_core),
                (lose, lose_unmarked),
                record.as_deref().map(|d| (d, quality.as_str())),
                (path_b.as_deref(), ant, noise),
            )
        }
        Command::Mend { capture, out } => mend(&capture, &out),
        Command::Compare {
            a,
            b,
            width,
            height,
            show,
            out,
        } => compare(&a, &b, width, height, show, &out),
    }
}

/// The stream's centre frequency: `centre_hz`, or (wsdr_probe) the primary Wi-Fi channel, +2 at 40 MS/s.
fn centre_hz(meta: &CaptureMeta) -> Option<f64> {
    meta.centre_hz.or_else(|| {
        let ch = meta.channel? + if meta.sample_rate >= 40e6 { 2.0 } else { 0.0 };
        Some((5000.0 + 5.0 * ch) * 1e6)
    })
}

fn info(path: &Path) -> Result<()> {
    let meta = read_meta(path)?;
    let n = sample_count(path)?;
    println!("file:        {}", path.display());
    println!("sample rate: {:.3} MS/s", meta.sample_rate / 1e6);
    if let Some(c) = centre_hz(&meta) {
        println!("centre:      {:.3} MHz", c / 1e6);
    }
    if let Some(s) = meta.shift_hz {
        println!("shift:       {:+.3} MHz", s / 1e6);
    }
    if let Some(g) = meta.gain_db {
        println!("gain:        {g} dB");
    }
    println!("samples:     {n} ({:.3} s)", n as f64 / meta.sample_rate);

    let (mut sum, mut peak, mut count) = (0.0f64, 0.0f32, 0u64);
    let mut r = Cs16Reader::open(path)?;
    let mut block = Vec::new();
    while r.read_block(&mut block, 1 << 16)? > 0 {
        for s in &block {
            let p = s.norm_sqr();
            sum += f64::from(p);
            peak = peak.max(p.sqrt());
        }
        count += block.len() as u64;
    }
    if count > 0 {
        println!(
            "mean power:  {:.1} dBFS",
            10.0 * (sum / count as f64).log10()
        );
        println!("peak:        {:.1} dBFS", 20.0 * f64::from(peak).log10());
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn decode(
    path: &Path,
    offset: Option<f64>,
    start: f64,
    seconds: f64,
    frames_out: Option<&Path>,
    o: DecoderOpts,
    fo: FrontEndOpts,
    (check_lines, two_core): (bool, bool),
    (lose, lose_unmarked): (f64, bool),
    record: Option<(&Path, &str)>,
    (path_b, antennas, noise): (Option<&Path>, fpv_dsp::Antennas, f32),
) -> Result<()> {
    let recorder = match record {
        Some((dir, q)) => {
            let q = match q {
                "high" => fpv_dvr::Quality::High,
                "medium" => fpv_dvr::Quality::Medium,
                "low" => fpv_dvr::Quality::Low,
                _ => anyhow::bail!("quality: high, medium or low"),
            };
            let mut r = fpv_dvr::Recorder::new(q, std::time::Duration::ZERO)
                .map_err(|e| anyhow::anyhow!(e))?;
            r.start(dir, &format!("replay-{}", q.name()))
                .map_err(|e| anyhow::anyhow!(e))?;
            Some(Arc::new(Mutex::new(r)))
        }
        None => None,
    };
    let meta = read_meta(path).ok();
    let fs = meta.as_ref().map_or(40e6, |m| m.sample_rate);
    let centre = meta.as_ref().and_then(centre_hz).unwrap_or(f64::NAN);
    // samples as upstream's tools read them: the chip's 12-bit value (int16 / 16)
    let open = || -> Result<Cs16Reader> {
        let mut r = Cs16Reader::open(path)?.with_scale(1.0 / 16.0);
        r.seek_samples((start * fs) as u64)?;
        Ok(r)
    };

    // ---- scanner view: humps in the first 25 ms, a sync check on the first 100 ms ----
    let mut offset = offset;
    {
        let mut r = open()?;
        let want = (0.1 * fs) as usize;
        let mut buf: Vec<Cf32> = Vec::with_capacity(want);
        let mut block = Vec::new();
        while buf.len() < want && r.read_block(&mut block, (want - buf.len()).min(65536))? > 0 {
            buf.extend_from_slice(&block);
        }
        let mut psd = Psd::new(1024);
        psd.add(&buf[..buf.len().min((0.025 * fs) as usize)]);
        let humps = find_humps(&psd.db(), fs, 0.42 * fs);
        eprintln!(
            "scan: {} hump(s) in +-{:.0} MHz around {:.1} MHz",
            humps.len(),
            0.42 * fs / 1e6,
            centre / 1e6
        );
        for h in &humps {
            let vc = check_video(&buf, fs, h.offset_hz);
            let mhz = (centre + h.offset_hz) / 1e6;
            let ch = nearest_channel(mhz, 6.0).map_or("--".to_string(), |c| c.to_string());
            eprintln!(
                "  {:+.2} MHz ({mhz:.1} MHz {ch}) width {:.1} MHz snr {:.1} dB -> {} {} lock {:.2} dev {:.1} MHz",
                h.offset_hz / 1e6,
                h.width_hz / 1e6,
                h.snr_db,
                if vc.video { "VIDEO" } else { "no video" },
                vc.std_name,
                vc.lock,
                vc.dev_mhz
            );
            if offset.is_none() && vc.video {
                offset = Some(h.offset_hz);
            }
        }
    }
    let offset = offset.unwrap_or_else(|| {
        eprintln!("no video found; pass --offset");
        -1e6
    });

    // ---- decode ----
    let size = Arc::new(Mutex::new((0usize, 0usize)));
    let writer: Option<Arc<Mutex<BufWriter<File>>>> = match frames_out {
        Some(p) => Some(Arc::new(Mutex::new(BufWriter::with_capacity(
            1 << 22,
            File::create(p).with_context(|| p.display().to_string())?,
        )))),
        None => None,
    };
    // --check-lines: the picture as rebuilt from the rows the line sink hands on, and (frames, mismatching, rows)
    let rows = Arc::new(Mutex::new((Vec::<u8>::new(), 0u64, 0u64, 0u64)));
    let sink = {
        let (size, writer, rows) = (size.clone(), writer.clone(), rows.clone());
        let recorder = recorder.clone();
        Box::new(move |f: &Frame| {
            if let Some(r) = &recorder {
                // a replay runs faster than real time: wait for the encoder rather than drop pictures
                loop {
                    let before = r.lock().unwrap().stats().dropped;
                    r.lock().unwrap().push(f.data, f.width, f.height);
                    if r.lock().unwrap().stats().dropped == before {
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(16));
                }
                std::thread::sleep(std::time::Duration::from_micros(15_000));
            }
            if check_lines {
                let mut r = rows.lock().unwrap();
                r.1 += 1;
                if r.0 != f.data {
                    r.2 += 1;
                }
            }
            *size.lock().unwrap() = (f.width, f.height);
            if let Some(w) = &writer {
                w.lock().unwrap().write_all(f.data).expect("writing frames");
            }
        })
    };
    // two-core: the front end only demodulates; a decoder of its own runs on two threads
    let (mut fe, mut dec2) = if two_core {
        let fe = FrontEnd::new(fs, offset, None, o, fo);
        let d = fpv_dsp::Decoder::new(fe.fs_demod(), Some(sink), o);
        (fe, Some(d))
    } else {
        (FrontEnd::new(fs, offset, Some(sink), o, fo), None)
    };
    if check_lines {
        let rows = rows.clone();
        dec2.as_mut()
            .unwrap_or_else(|| fe.decoder_mut())
            .set_line_sink(Some(Box::new(move |l: &fpv_dsp::Lines| {
                let mut r = rows.lock().unwrap();
                if r.0.len() != l.data.len() {
                    r.0 = vec![0; l.data.len()];
                }
                let rowb = l.width * 4;
                r.0[l.y0 * rowb..l.y1 * rowb].copy_from_slice(&l.data[l.y0 * rowb..l.y1 * rowb]);
                r.3 += (l.y1 - l.y0) as u64;
            })));
    }
    let mut two = dec2.map(fpv_dsp::Decoder::two_core);
    let total = if seconds > 0.0 {
        (seconds * fs) as u64
    } else {
        u64::MAX
    };
    let mut r = open()?;
    let (mut block, mut dbuf, mut bad) = (Vec::new(), Vec::new(), Vec::new());
    // the second antenna, combined before demodulation
    let mut rb = match path_b {
        Some(p) => {
            let mut r = Cs16Reader::open(p)?.with_scale(1.0 / 16.0);
            r.seek_samples((start * fs) as u64)?;
            Some(r)
        }
        None => None,
    };
    let mut comb = fpv_dsp::Combiner::new(antennas);
    let mut block_b: Vec<fpv_dsp::Cf32> = Vec::new();
    let mut nrng = 0x9E37_79B9_7F4A_7C15u64;
    let mut gauss = move || -> f32 {
        let mut s = 0.0;
        for _ in 0..4 {
            nrng ^= nrng << 13;
            nrng ^= nrng >> 7;
            nrng ^= nrng << 17;
            s += (nrng >> 40) as f32 / (1u64 << 24) as f32 - 0.5;
        }
        s * 1.732
    };
    let (mut share_b, mut n_share) = (0f64, 0u64);
    let mut t_comb = 0f64;
    // the signal to noise, as the live meter measures it
    let mut snr_psd = Psd::new(512);
    let mut n_blocks = 0u64;
    const BANK: usize = 8192;
    let p_lose = lose * BANK as f64 / fs;
    let mut rng = 0x2545_F491_4F6C_DD1Du64;
    let mut last = fpv_dsp::Cf32::new(0.0, 0.0);
    let mut n_lost = 0u64;
    let (mut t_demod, mut t_decode) = (0.0f64, 0.0f64);
    let (mut done, mut next_report, mut last_frames) = (0u64, fs as u64, 0u64);
    let t0 = Instant::now();
    while done < total {
        let chunk = if lose > 0.0 { BANK as u64 } else { 65536 };
        let n = r.read_block(&mut block, (total - done).min(chunk) as usize)?;
        if n == 0 {
            break;
        }
        if noise > 0.0 {
            for x in &mut block[..n] {
                *x += fpv_dsp::Cf32::new(gauss(), gauss()) * noise;
            }
        }
        if let Some(rb) = &mut rb {
            if rb.read_block(&mut block_b, n)? < n {
                break;
            }
            if noise > 0.0 {
                for x in &mut block_b[..n] {
                    *x += fpv_dsp::Cf32::new(gauss(), gauss()) * noise;
                }
            }
            let a = block[..n].to_vec();
            let tc = Instant::now();
            comb.combine(&a, &block_b[..n], &mut block[..n]);
            t_comb += tc.elapsed().as_secs_f64();
            share_b += f64::from(comb.stats().share_b);
            n_share += 1;
        }
        rng ^= rng << 13;
        rng ^= rng >> 7;
        rng ^= rng << 17;
        let lost_now = lose > 0.0 && done > 0 && (rng >> 11) as f64 / (1u64 << 53) as f64 <= p_lose;
        if lost_now {
            fe.stand_in(last, &mut block[..n]);
            n_lost += 1;
        }
        last = block[n - 1];
        n_blocks += 1;
        if n_blocks.is_multiple_of(16) {
            snr_psd.add(&block[..n.min(8192)]);
        }
        let ta = Instant::now();
        fe.demod(&block, &mut dbuf, o.repair.then_some(&mut bad));
        if lose_unmarked {
            for m in &mut bad {
                if *m == fpv_dsp::MARK_LOST {
                    *m = 0;
                }
            }
        }
        let tb = Instant::now();
        let marks = o.repair.then_some(bad.as_slice()).filter(|b| !b.is_empty());
        match &mut two {
            Some(t) => t.decode(&dbuf, marks),
            None => fe.decode(&dbuf, marks),
        }
        t_demod += (tb - ta).as_secs_f64();
        t_decode += tb.elapsed().as_secs_f64();
        done += n as u64;
        if done >= next_report {
            next_report += fs as u64;
            let s = two.as_ref().map_or_else(|| fe.stats(), |t| t.stats());
            eprintln!(
                "t={:5.1}s {} {} lock(recent) {:.2} lines {}/{} fields {} frames +{} acq {} lost {} tip {:.2} blank {:.2} colour {} (burst err {:.2})",
                done as f64 / fs,
                if s.acquiring { "ACQ " } else { "LOCK" },
                s.std_name,
                s.lock_recent,
                s.lines_locked,
                s.lines,
                s.fields,
                s.frames - last_frames,
                s.acquisitions,
                s.losses,
                s.tip,
                s.blank,
                if s.colour { "on" } else { "off" },
                s.burst_err
            );
            last_frames = s.frames;
        }
    }
    let s = match two.take() {
        Some(mut t) => t.finish(), // (every picture delivered)
        None => fe.stats(),
    };
    if let Some(w) = &writer {
        w.lock().unwrap().flush()?;
    }
    let dt = t0.elapsed().as_secs_f64();
    if lose > 0.0 {
        eprintln!(
            "lost {n_lost} banks ({:.1} a second), {} lines kept from the previous picture",
            n_lost as f64 * fs / done.max(1) as f64,
            s.lines_lost
        );
    }
    if n_share > 0 {
        let st = comb.stats();
        eprintln!(
            "antennas {antennas:?}: B's share {:.0}% on average; last block signal A {:.1} dB, B {:.1} dB; combining {:.0} ms per second of IQ",
            100.0 * share_b / n_share as f64,
            st.signal_a_db,
            st.signal_b_db,
            t_comb * 1e3 * fs / done.max(1) as f64
        );
    }
    if snr_psd.frames() > 0 {
        eprintln!(
            "signal to noise (live meter): {:.1} dB",
            fpv_dsp::spectrum::snr_db(&snr_psd.db(), fs, offset, 5e6)
        );
    }
    let (fw, fh) = *size.lock().unwrap();
    let secs = done as f64 / fs;
    eprintln!(
        "done: {secs:.2} s of IQ in {dt:.2} s ({:.1}x realtime), offset {:+.3} MHz, frames {} ({fw}x{fh}), acquisitions {}, losses {}, lines locked {:.1}%",
        secs / dt,
        offset / 1e6,
        s.frames,
        s.acquisitions,
        s.losses,
        if s.lines > 0 {
            100.0 * s.lines_locked as f64 / s.lines as f64
        } else {
            0.0
        }
    );
    drop(fe);
    if let Some(r) = recorder {
        let mut r = Arc::try_unwrap(r)
            .ok()
            .expect("recorder still shared")
            .into_inner()
            .unwrap();
        let st = r.stop();
        eprintln!(
            "recorded {} pictures ({} dropped) into {} file(s), {:.1} MB: {}",
            st.frames,
            st.dropped,
            st.files,
            st.bytes as f64 / 1e6,
            st.file.map(|p| p.display().to_string()).unwrap_or_default()
        );
        if let Some(e) = st.error {
            eprintln!("recording error: {e}");
        }
    }
    if check_lines {
        let r = rows.lock().unwrap();
        eprintln!(
            "check-lines: {} pictures, {} differ from the rows handed on ({} rows handed on)",
            r.1, r.2, r.3
        );
    }
    if s.clicks_repaired > 0 || s.lines_kept > 0 {
        eprintln!(
            "repair: {} clicks patched, {} lines redrawn",
            s.clicks_repaired, s.lines_kept
        );
    }
    if o.denoise {
        eprintln!(
            "noise reduction: noise {:.1} steps, {:.0}% of the last picture blended",
            s.denoise_noise,
            s.denoise_still * 100.0
        );
    }
    eprintln!(
        "cpu per second of IQ: demod {:.0} ms, decode {:.0} ms",
        t_demod / secs * 1e3,
        t_decode / secs * 1e3
    );
    Ok(())
}

fn read_frame(f: &mut File, buf: &mut [u8]) -> Result<bool> {
    let mut got = 0;
    while got < buf.len() {
        let n = f.read(&mut buf[got..])?;
        if n == 0 {
            return Ok(false);
        }
        got += n;
    }
    Ok(true)
}

fn compare(a: &Path, b: &Path, w: usize, h: usize, show: Option<usize>, out: &Path) -> Result<()> {
    let fsz = w * h * 4;
    let (la, lb) = (
        std::fs::metadata(a)?.len() as usize / fsz,
        std::fs::metadata(b)?.len() as usize / fsz,
    );
    println!(
        "frames: {} in {}, {} in {}",
        la,
        a.display(),
        lb,
        b.display()
    );
    if la == 0 || lb == 0 {
        bail!("no frames to compare");
    }
    let (mut fa, mut fb) = (File::open(a)?, File::open(b)?);
    let (mut ba, mut bb) = (vec![0u8; fsz], vec![0u8; fsz]);
    let (mut worst, mut worst_i, mut sum_psnr, mut nf) = (f64::INFINITY, 0usize, 0.0, 0usize);
    let (mut identical, mut max_diff_all) = (0usize, 0u8);
    let mut shown = false;
    for i in 0..la.min(lb) {
        if !read_frame(&mut fa, &mut ba)? || !read_frame(&mut fb, &mut bb)? {
            break;
        }
        let (mut se, mut maxd) = (0u64, 0u8);
        for p in 0..w * h {
            for c in 0..3 {
                let d = ba[p * 4 + c].abs_diff(bb[p * 4 + c]);
                se += u64::from(d) * u64::from(d);
                maxd = maxd.max(d);
            }
        }
        let mse = se as f64 / (w * h * 3) as f64;
        let psnr = if mse == 0.0 {
            99.0
        } else {
            10.0 * (255.0f64 * 255.0 / mse).log10()
        };
        if mse == 0.0 {
            identical += 1;
        }
        max_diff_all = max_diff_all.max(maxd);
        sum_psnr += psnr;
        nf += 1;
        if psnr < worst {
            worst = psnr;
            worst_i = i;
        }
        if show == Some(i) {
            write_side_by_side(out, &ba, &bb, w, h)?;
            shown = true;
        }
    }
    println!(
        "compared {nf} frames: mean PSNR {:.1} dB, worst {worst:.1} dB (frame {worst_i}), {identical} identical, largest pixel difference {max_diff_all}",
        sum_psnr / nf as f64
    );
    if shown {
        println!("wrote {}", out.display());
    }
    Ok(())
}

fn write_side_by_side(out: &Path, a: &[u8], b: &[u8], w: usize, h: usize) -> Result<()> {
    let mut f = BufWriter::new(File::create(out)?);
    writeln!(f, "P6 {} {} 255", 2 * w, h)?;
    for y in 0..h {
        for src in [a, b] {
            for x in 0..w {
                let p = (y * w + x) * 4;
                f.write_all(&src[p..p + 3])?;
            }
        }
    }
    Ok(())
}

/// `replay mend`: the capture's samples through wsdr::Holes a bank (8192 samples) at a time, banks alternating
/// between the chip's two buffers as they do in the stream.
fn mend(path: &std::path::Path, out: &std::path::Path) -> Result<()> {
    use std::io::{Read, Write};
    let n = wsdr::BANK_SAMPLES;
    let mut inp = std::io::BufReader::new(std::fs::File::open(path)?);
    let mut w = std::io::BufWriter::new(std::fs::File::create(out)?);
    let mut raw = vec![0u8; 4 * n];
    let mut bank = vec![0u8; 8 * n];
    let mut holes = wsdr::Holes::new();
    let (mut held, mut unwritten, mut banks) = (0u64, 0u64, 0u64);
    let t0 = std::time::Instant::now();
    let mut busy = std::time::Duration::ZERO;
    loop {
        match inp.read_exact(&mut raw) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(e) => return Err(e.into()),
        }
        for k in 0..n {
            let i = i16::from_le_bytes([raw[4 * k], raw[4 * k + 1]]) >> 4;
            let q = i16::from_le_bytes([raw[4 * k + 2], raw[4 * k + 3]]) >> 4;
            let word = (i as u64 & 0xFFF) | ((q as u64 & 0xFFF) << 12);
            bank[8 * k..8 * k + 8].copy_from_slice(&word.to_le_bytes());
        }
        let t = std::time::Instant::now();
        let c = holes.mend(&mut bank, (banks % 2) as usize);
        busy += t.elapsed();
        held += u64::from(c.held);
        unwritten += u64::from(c.unwritten);
        for k in 0..n {
            let word = u64::from_le_bytes(bank[8 * k..8 * k + 8].try_into().unwrap());
            raw[4 * k..4 * k + 2].copy_from_slice(&((wsdr::la_i(word) as i16) << 4).to_le_bytes());
            raw[4 * k + 2..4 * k + 4]
                .copy_from_slice(&((wsdr::la_q(word) as i16) << 4).to_le_bytes());
        }
        w.write_all(&raw)?;
        banks += 1;
    }
    w.flush()?;
    let meta_in = path.with_extension("json");
    if meta_in.exists() {
        std::fs::copy(&meta_in, out.with_extension("json"))?;
    }
    println!(
        "mend: {banks} banks; held {held} ({:.1} a bank), unwritten {unwritten} ({:.1} a bank); \
         {:.1} us a bank filling in ({:.1}% of a bank's time), {:.2} s in all",
        held as f64 / banks.max(1) as f64,
        unwritten as f64 / banks.max(1) as f64,
        busy.as_secs_f64() * 1e6 / banks.max(1) as f64,
        busy.as_secs_f64() / banks.max(1) as f64 / (n as f64 / 40e6) * 100.0,
        t0.elapsed().as_secs_f64()
    );
    Ok(())
}
