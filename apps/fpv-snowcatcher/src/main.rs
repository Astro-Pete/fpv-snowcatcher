//! fpv-snowcatcher: desktop analog FPV receiver and DVR.
//!
//! `live` shows the picture full screen; `record` saves raw IQ; `probe`, `channels`, `bringup` help with setup.

// Windows: a windowed program, so double-clicking it opens no console window (see `console`)
#![cfg_attr(windows, windows_subsystem = "windows")]

use anyhow::Result;
use clap::{Parser, Subcommand};
use fpv_dsp::channels::{Band, Channel};
use rtl8822b::adapters::LinkSpeed;

mod adapters;
mod awake;
mod gpu_picture;
mod live;
mod meter;
mod picture;
mod record;
mod settings;

#[derive(Parser)]
#[command(version, about = "Analog FPV receiver and DVR for RTL8812BU adapters")]
struct Cli {
    /// No command (as when the app is double-clicked): the live view.
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// List connected RTL8812BU adapters and the USB link each is on.
    Probe,
    /// List the analog FPV bands and channels.
    Channels,
    /// Decoder speed test: decodes a synthetic 40 MS/s NTSC signal with the live settings, no adapter, no window,
    /// and reports how many times faster than real time it ran (needs well over 1x to keep up live).
    Bench {
        #[arg(long, default_value_t = 4.0)]
        seconds: f64,
        /// Share of blocks (%) replaced by stand-ins, as the live app does for data lost on the way.
        #[arg(long, default_value_t = 0.0)]
        lost: f64,
    },
    /// Scans the band and lists the channels with a signal (no window).
    Scan,
    /// Times channel changes: starts on FROM, then switches to TO and back, reporting how long each takes to
    /// show a locked picture again (no window).
    TuneTest {
        #[arg(default_value = "R1")]
        from: String,
        #[arg(default_value = "R8")]
        to: String,
        #[arg(long, default_value_t = 3)]
        rounds: u32,
    },
    /// Driver development: bring the adapter up with the Rust driver, as far as it is ported.
    /// RTL8822B_TRACE=file logs every USB transfer (compare with scripts/trace-diff.py).
    Bringup {
        /// Stop after: firmware, mac, info, full.
        #[arg(long, default_value = "info")]
        stage: String,
        /// Wi-Fi channel number (primary 20 MHz channel; 180 = 5900 MHz, central 182 at 40 MHz).
        #[arg(long, default_value_t = 180)]
        channel: u8,
        /// Bandwidth in MHz: 20, 40 or 80.
        #[arg(long, default_value_t = 40)]
        bw: u32,
    },
    /// The live engine (radio, demodulator, decoder: as `live` runs it) with no window, for SECONDS: how many
    /// banks are lost, without the window's drawing (compare with the live log and the USB test).
    EngineTest {
        /// Channel, e.g. R8.
        #[arg(default_value = "R8")]
        channel: String,
        #[arg(long, default_value_t = 20)]
        seconds: u64,
    },
    /// Windows: the live picture in a plain Direct3D 11 window (as PlayRX draws it), for SECONDS of streaming,
    /// then the data blocks lost: a test against the live window.
    D3dTest {
        /// Channel, e.g. R8.
        #[arg(default_value = "R8")]
        channel: String,
        #[arg(long, default_value_t = 30)]
        seconds: u64,
    },
    /// Record raw IQ with the Rust driver and streamer (40 MS/s, path A) to OUT.cs16 + OUT.json.
    Record {
        /// The transmitter's frequency in MHz, e.g. 5917 for R8.
        mhz: u32,
        /// Capture name, e.g. captures/r8_rust (writes captures/r8_rust.cs16 and .json).
        out: std::path::PathBuf,
        /// Seconds to record (each is ~160 MB).
        #[arg(long, default_value_t = 5.0)]
        seconds: f64,
        /// Fixed gain in dB (IGI = 0x50 - dB / 0.95).
        #[arg(long, default_value_t = 30)]
        gain_db: u32,
        /// Tune to the grid point nearest the transmitter instead of ~6 MHz below it (does not decode: the chip's
        /// DC filter eats FM video near its centre).
        #[arg(long)]
        centre: bool,
        /// Stream without saving anything: a USB test (no window, no disk) that reports dropped and stray data.
        #[arg(long)]
        discard: bool,
        /// Also write the second antenna (path B) to `<out>-b.cs16`, recorded at the same moments.
        #[arg(long)]
        path_b: bool,
    },
    /// Live view, full screen on any display. Keys: F full screen, H overlay, arrows channel / band, Q quit.
    Live {
        /// Channel to watch, e.g. R8 (default: the channel used last time).
        channel: Option<String>,
        /// Fixed gain in dB (default: as set in the app, 30 at first).
        #[arg(long)]
        gain_db: Option<u32>,
        /// Start in full screen.
        #[arg(long)]
        fullscreen: bool,
        /// Don't wait for the display's refresh (lowest delay; the picture may tear). Always so on a Mac.
        #[arg(long)]
        no_vsync: bool,
        /// Mac: wait for the display's refresh (no tearing, but up to about 25 ms more delay).
        #[arg(long, conflicts_with = "no_vsync")]
        vsync: bool,
        /// Quit after this many seconds of streaming and log the data blocks lost (a test of the window).
        #[arg(long)]
        seconds: Option<u64>,
        /// Decode but never send the picture to the graphics card (a test of the drawing's cost).
        #[arg(long)]
        no_video: bool,
    },
}

fn main() {
    #[cfg(windows)]
    console::attach();
    // a panic goes into the log too (on Windows, double-clicked, there is no console to see it in)
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        log::error!("{info}");
        default_hook(info);
    }));
    let r = run();
    if let Err(e) = &r {
        eprintln!("error: {e:#}");
        log::error!("{e:#}");
        #[cfg(windows)]
        console::show_error(&format!("{e:#}"));
    }
    #[cfg(windows)]
    console::done();
    if r.is_err() {
        std::process::exit(1);
    }
}

/// Windows: the program is a windowed one (no console window when double-clicked). Run from a command prompt, it
/// writes into that prompt's window; started with a command but no prompt (a shortcut), it opens a console of its
/// own and waits for Enter at the end, so the output can be read. Errors with no console go in a message box.
#[cfg(windows)]
mod console {
    use std::sync::atomic::{AtomicU8, Ordering};
    use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
    use windows_sys::Win32::System::Console::{
        ATTACH_PARENT_PROCESS, AllocConsole, AttachConsole, GetStdHandle, STD_OUTPUT_HANDLE,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};

    /// 0: no console; 1: the prompt's (or output redirected); 2: our own.
    static KIND: AtomicU8 = AtomicU8::new(0);

    pub fn attach() {
        unsafe {
            let h = GetStdHandle(STD_OUTPUT_HANDLE);
            // output redirected to a file or pipe (leave it), or a prompt to write into
            let redirected = !h.is_null() && h != INVALID_HANDLE_VALUE;
            let kind = if redirected || AttachConsole(ATTACH_PARENT_PROCESS) != 0 {
                1
            } else if std::env::args_os().len() > 1 && AllocConsole() != 0 {
                2
            } else {
                0
            };
            KIND.store(kind, Ordering::Relaxed);
            if kind == 1 && h.is_null() {
                // (the prompt has already printed its next prompt line: start on a fresh line)
                println!();
            }
        }
    }

    pub fn show_error(msg: &str) {
        if KIND.load(Ordering::Relaxed) != 0 {
            return;
        }
        let w = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
        let (text, title) = (w(msg), w("FPV_Snowcatcher"));
        unsafe {
            MessageBoxW(
                std::ptr::null_mut(),
                text.as_ptr(),
                title.as_ptr(),
                MB_OK | MB_ICONERROR,
            );
        }
    }

    /// Our own console closes with the program: keep it until Enter.
    pub fn done() {
        if KIND.load(Ordering::Relaxed) == 2 {
            println!("\nPress Enter to close.");
            let _ = std::io::stdin().read_line(&mut String::new());
        }
    }
}

fn run() -> Result<()> {
    init_log();
    let command = Cli::parse().command.unwrap_or(Command::Live {
        channel: None,
        gain_db: None,
        fullscreen: false,
        no_vsync: false,
        vsync: false,
        seconds: None,
        no_video: false,
    });
    settings::Settings::load().apply_adapter_ids();
    match command {
        Command::Probe => probe(),
        Command::Bringup { stage, channel, bw } => {
            use rtl8822b::Stage;
            let st = match stage.as_str() {
                "firmware" => Stage::Firmware,
                "mac" => Stage::MacCfg,
                "info" => Stage::GeneralInfo,
                "full" => Stage::Full,
                s => anyhow::bail!("unknown stage {s}"),
            };
            let t0 = std::time::Instant::now();
            let mut dev = rtl8822b::Device::open(None)?;
            dev.bring_up(st, channel, bw)?;
            println!(
                "bring-up to {stage}: ok in {:.2} s ({}, rfe {})",
                t0.elapsed().as_secs_f64(),
                if dev.chip.usb.superspeed {
                    "USB 3"
                } else {
                    "USB 2"
                },
                dev.rfe
            );
            Ok(())
        }
        Command::Record {
            mhz,
            out,
            seconds,
            gain_db,
            centre,
            discard,
            path_b,
        } => record::run(mhz, &out, seconds, gain_db, centre, discard, path_b),
        Command::Bench { seconds, lost } => bench(seconds, lost),
        Command::Channels => {
            for band in Band::ALL {
                let list: Vec<String> = (1..=8)
                    .filter_map(|n| Channel::new(band, n))
                    .map(|c| format!("{c} {}", c.mhz()))
                    .collect();
                println!("{:<9} {}", band.name(), list.join("  "));
            }
            Ok(())
        }
        Command::Live {
            channel,
            gain_db,
            fullscreen,
            no_vsync,
            vsync,
            seconds,
            no_video,
        } => {
            let c = match channel {
                Some(ch) => Some(
                    Channel::parse(&ch).ok_or_else(|| anyhow::anyhow!("unknown channel {ch}"))?,
                ),
                None => None,
            };
            live::run(live::Options {
                channel: c,
                gain_db,
                fullscreen,
                vsync: if cfg!(target_os = "macos") {
                    vsync
                } else {
                    !no_vsync
                },
                seconds,
                no_video,
            })
        }
        Command::TuneTest { from, to, rounds } => tune_test(&from, &to, rounds),
        Command::Scan => scan_cmd(),
        Command::EngineTest { channel, seconds } => engine_test(&channel, seconds),
        Command::D3dTest { channel, seconds } => {
            let ch = Channel::parse(&channel)
                .ok_or_else(|| anyhow::anyhow!("unknown channel {channel}"))?;
            fpv_d3d::window_test(u32::from(ch.mhz()), seconds)
        }
    }
}

fn engine_test(channel: &str, seconds: u64) -> Result<()> {
    use fpv_radio::{Live, LiveConfig, RadioState};
    use std::time::{Duration, Instant};
    let ch = Channel::parse(channel).ok_or_else(|| anyhow::anyhow!("unknown channel {channel}"))?;
    // the same work as the live window gives it: field pictures and rows, both taken and thrown away
    let mut live = Live::start(
        LiveConfig {
            tx_mhz: u32::from(ch.mhz()),
            gain_db: 30,
            antennas: fpv_radio::Antennas::Both,
            decoder: fpv_dsp::decoder::DecoderOpts {
                repair: true,
                smooth_lines: true,
                ..Default::default()
            },
            frontend: fpv_dsp::frontend::FrontEndOpts {
                channel_filter: true,
            },
            on_lines: Some(std::sync::Arc::new(|_: &fpv_dsp::decoder::Lines| {})),
        },
        std::sync::Arc::new(|_: &fpv_dsp::decoder::Frame| {}),
    );
    let t0 = Instant::now();
    while live.status().state != RadioState::Streaming {
        anyhow::ensure!(
            t0.elapsed() < Duration::from_secs(15),
            "no stream: {:?}",
            live.status().state
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    let start = live.status();
    let t = Instant::now();
    let mut next = Duration::from_secs(5);
    let line = |st: &fpv_radio::LiveStatus| {
        format!(
            "lock {:.2} colour {}, {:.1} dBFS | banks {} filled {} queue {} restarts {} | DSP load {:.0}%",
            st.decoder.lock_recent,
            st.decoder.colour,
            st.power_dbfs,
            st.banks,
            st.filled,
            st.queue_drops,
            st.restarts,
            st.dsp_load * 100.0
        )
    };
    while t.elapsed() < Duration::from_secs(seconds) {
        std::thread::sleep(Duration::from_millis(50));
        if t.elapsed() >= next {
            log::info!("engine test: {}", line(&live.status()));
            next += Duration::from_secs(5);
        }
    }
    let end = live.status();
    let secs = t.elapsed().as_secs_f64();
    log::info!(
        "engine test: {secs:.1} s, no window: {} banks, {} lost ({:.1} a second), {} restarts | {}",
        end.banks - start.banks,
        end.filled - start.filled,
        (end.filled - start.filled) as f64 / secs,
        end.restarts - start.restarts,
        line(&end)
    );
    live.stop();
    Ok(())
}

fn scan_cmd() -> Result<()> {
    use fpv_radio::{Live, LiveConfig, RadioState};
    use std::time::{Duration, Instant};
    let mut live = Live::start(
        LiveConfig {
            tx_mhz: 5658,
            gain_db: 30,
            antennas: fpv_radio::Antennas::Both,
            decoder: fpv_dsp::decoder::DecoderOpts::default(),
            frontend: fpv_dsp::frontend::FrontEndOpts {
                channel_filter: true,
            },
            on_lines: None,
        },
        std::sync::Arc::new(|_: &fpv_dsp::decoder::Frame| {}),
    );
    let t0 = Instant::now();
    while live.status().state != RadioState::Streaming {
        anyhow::ensure!(
            t0.elapsed() < Duration::from_secs(10),
            "no stream: {:?}",
            live.status().state
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    for auto in [false, true] {
        let seq = live.status().scan.map_or(0, |r| r.seq);
        live.scan(auto);
        let t = Instant::now();
        let r = loop {
            if let Some(r) = live.status().scan.filter(|r| r.seq > seq) {
                break r;
            }
            anyhow::ensure!(t.elapsed() < Duration::from_secs(15), "scan timed out");
            std::thread::sleep(Duration::from_millis(5));
        };
        println!(
            "{} in {} ms: best {}, tuned {}",
            if auto { "auto tune" } else { "scan" },
            r.millis,
            r.best.map_or("none".into(), |c| c.to_string()),
            r.tuned.map_or("-".into(), |c| c.to_string())
        );
        if !auto {
            let mut v = r.channels.clone();
            v.sort_by(|a, b| b.peak_db.total_cmp(&a.peak_db));
            for c in v.iter().take(8) {
                println!(
                    "  {:>3} {} MHz {:5.1} dB (peak {:5.1}), moves {:4.1} dB{}",
                    c.channel.to_string(),
                    c.channel.mhz(),
                    c.level_db,
                    c.peak_db,
                    c.spread_db,
                    if c.video_like() {
                        "  <- video-like"
                    } else if c.busy() {
                        "  (bursty: Wi-Fi?)"
                    } else {
                        ""
                    }
                );
            }
            let quiet: Vec<f32> = v[8..].iter().map(|c| c.peak_db).collect();
            println!(
                "  the other {} channels: {:.1} .. {:.1} dB",
                quiet.len(),
                quiet.iter().cloned().fold(f32::MAX, f32::min),
                quiet.iter().cloned().fold(f32::MIN, f32::max)
            );
        }
    }
    // after the auto tune: is there a picture?
    let t = Instant::now();
    while t.elapsed() < Duration::from_secs(3) && live.status().decoder.lock_recent < 0.9 {
        std::thread::sleep(Duration::from_millis(10));
    }
    let st = live.status();
    println!(
        "after auto tune: {} MHz, lock {:.2} after {:.0} ms, colour {}",
        st.tx_mhz,
        st.decoder.lock_recent,
        t.elapsed().as_secs_f64() * 1e3,
        st.decoder.colour
    );
    live.stop();
    Ok(())
}

fn tune_test(from: &str, to: &str, rounds: u32) -> Result<()> {
    use fpv_radio::{Live, LiveConfig, RadioState};
    use std::time::{Duration, Instant};
    let parse = |c: &str| Channel::parse(c).ok_or_else(|| anyhow::anyhow!("unknown channel {c}"));
    let (a, b) = (parse(from)?, parse(to)?);
    let mut live = Live::start(
        LiveConfig {
            tx_mhz: u32::from(a.mhz()),
            gain_db: 30,
            antennas: fpv_radio::Antennas::Both,
            decoder: fpv_dsp::decoder::DecoderOpts::default(),
            frontend: fpv_dsp::frontend::FrontEndOpts {
                channel_filter: true,
            },
            on_lines: None,
        },
        std::sync::Arc::new(|_: &fpv_dsp::decoder::Frame| {}),
    );
    // first start: wait for streaming
    let t0 = Instant::now();
    while live.status().state != RadioState::Streaming {
        anyhow::ensure!(
            t0.elapsed() < Duration::from_secs(10),
            "no stream: {:?}",
            live.status().state
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    println!(
        "first start on {a}: streaming after {:.0} ms",
        t0.elapsed().as_secs_f64() * 1e3
    );
    std::thread::sleep(Duration::from_secs(2));
    for i in 0..rounds * 2 {
        let c = if i % 2 == 0 { b } else { a };
        let frames0 = live.status().decoder.frames;
        let t = Instant::now();
        live.retune(u32::from(c.mhz()));
        // wait for the stream to stop, then restart on the new channel
        let (mut t_stream, mut t_lock) = (None, None);
        while t.elapsed() < Duration::from_secs(4) {
            let st = live.status();
            if t_stream.is_none()
                && st.tx_mhz == u32::from(c.mhz())
                && st.state == RadioState::Streaming
            {
                t_stream = Some(t.elapsed());
            }
            if t_stream.is_some()
                && t_lock.is_none()
                && st.decoder.frames > frames0 + 1
                && st.decoder.lock_recent > 0.9
            {
                t_lock = Some(t.elapsed());
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        let st = live.status();
        let ms = |d: Option<Duration>| {
            d.map_or("-".into(), |d| format!("{:.0} ms", d.as_secs_f64() * 1e3))
        };
        println!(
            "{c} ({} MHz): streaming after {}, locked picture after {} | {:.1} dBFS, carrier {}, lock {:.2}, restarts {}",
            c.mhz(),
            ms(t_stream),
            ms(t_lock),
            st.power_dbfs,
            if st.carrier_found {
                format!("{:+.2} MHz", st.offset_hz / 1e6)
            } else {
                "not found".into()
            },
            st.decoder.lock_recent,
            st.restarts
        );
    }
    live.stop();
    Ok(())
}

/// Logs to a file the user can send, and to the terminal too when there is one. The file is
/// `fpv-snowcatcher.log` next to the program (on Windows: in `dist\FPV_Snowcatcher\`), or, where that folder
/// cannot be written (inside a Mac app bundle), `~/Library/Application Support/FPV_Snowcatcher/` /
/// `%LOCALAPPDATA%\FPV_Snowcatcher\data\`. It starts afresh each run.
fn init_log() {
    use std::io::{IsTerminal, Write};
    struct Tee {
        file: std::fs::File,
        term: bool,
    }
    impl Write for Tee {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            if self.term {
                let _ = std::io::stderr().write_all(b);
            }
            self.file.write_all(b)?;
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            self.file.flush()
        }
    }
    let mut b = env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info"));
    b.format_timestamp_millis();
    let beside_exe = std::env::current_exe()
        .ok()
        .and_then(|e| e.parent().map(|d| d.to_path_buf()))
        .filter(|d| !d.ends_with("Contents/MacOS"));
    let app_data = directories::ProjectDirs::from("", "", "FPV_Snowcatcher")
        .map(|d| d.data_local_dir().to_path_buf());
    let mut path = None;
    for dir in [beside_exe, app_data].into_iter().flatten() {
        let _ = std::fs::create_dir_all(&dir);
        let p = dir.join("fpv-snowcatcher.log");
        if let Ok(file) = std::fs::File::create(&p) {
            b.target(env_logger::Target::Pipe(Box::new(Tee {
                file,
                term: std::io::stderr().is_terminal(),
            })));
            path = Some(p);
            break;
        }
    }
    b.init();
    if let Some(p) = path {
        log::info!("log file: {}", p.display());
    }
    log::info!(
        "FPV_Snowcatcher {} ({})",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS
    );
}

/// See `Command::Bench`. The signal: NTSC lines (sync, blanking, a luminance ramp, a colour burst) with vertical
/// sync every 262.5 lines, frequency-modulated at the levels seen from a real transmitter (sync tip -6 MHz,
/// blanking -2.3 MHz, white +4 MHz) on a carrier 7 MHz above the centre, plus a little noise.
fn bench(seconds: f64, lost_pct: f64) -> Result<()> {
    use fpv_dsp::{Cf32, DecoderOpts, FrontEnd, FrontEndOpts};
    use std::time::{Duration, Instant};
    const FS: f64 = 40e6;
    const BLOCK: usize = 8192;
    let line_s = 63.555e-6;
    // as the live view decodes by default, so the figure is the whole live workload
    let opts = DecoderOpts {
        repair: true,
        smooth_lines: true,
        denoise: true,
        edge_colour: true,
        still_weave: false,
        ..Default::default()
    };
    // as live: the front end demodulates; the decoder (on two threads: its filter half here, its track half on a
    // second thread) builds the picture row by row for the window
    let mut fe = FrontEnd::new(
        FS,
        7e6,
        None,
        opts,
        FrontEndOpts {
            channel_filter: true,
        },
    );
    let mut dec = fpv_dsp::Decoder::new(
        fe.fs_demod(),
        Some(Box::new(|_: &fpv_dsp::decoder::Frame| {})),
        opts,
    );
    dec.set_line_sink(Some(Box::new(|_: &fpv_dsp::decoder::Lines| {})));
    let mut dec = dec.two_core();
    let (mut phase, mut t) = (0f64, 0f64);
    let mut rng = 0x2545_f491_4f6c_dd1du64;
    let mut buf = vec![Cf32::new(0.0, 0.0); BLOCK];
    // the second antenna (as live, both are combined): the same signal a sample later, turned, its own noise
    let mut buf_b = vec![Cf32::new(0.0, 0.0); BLOCK];
    let mut comb = fpv_dsp::Combiner::new(fpv_dsp::Antennas::Both);
    let mut mixed = vec![Cf32::new(0.0, 0.0); BLOCK];
    let mut prev_clean = Cf32::new(0.0, 0.0);
    let turn_b = Cf32::from_polar(1.0, 0.8);
    let total = (seconds * FS) as usize;
    let mut busy_demod = Duration::ZERO;
    let (mut disc, mut bad) = (Vec::new(), Vec::new());
    let mut done = 0;
    let (mut lost_acc, mut n_lost) = (0.0f64, 0u64);
    while done < total {
        lost_acc += lost_pct / 100.0;
        let stand_in = lost_acc >= 1.0;
        if stand_in {
            lost_acc -= 1.0;
            n_lost += 1;
        }
        for (x, xb) in buf.iter_mut().zip(buf_b.iter_mut()) {
            let line = (t / line_s).floor();
            let u = (t - line * line_s) / line_s; // 0..1 across the line
            let in_field = line % 262.5;
            let mhz = if in_field < 3.0 {
                if u < 0.43 || (0.5..0.93).contains(&u) {
                    -6.0
                } else {
                    -2.3
                } // broad pulses
            } else if u < 0.074 {
                -6.0 // sync
            } else if u < 0.17 {
                // back porch with a 3.58 MHz burst
                -2.3 + if (0.09..0.13).contains(&u) {
                    0.6 * (2.0 * std::f64::consts::PI * 3.579545e6 * t).sin()
                } else {
                    0.0
                }
            } else if u < 0.98 {
                -1.0 + 5.0 * (u - 0.17) / 0.81 // ramp up to white
            } else {
                -2.3
            };
            phase += 2.0 * std::f64::consts::PI * (7e6 + mhz * 1e6) / FS;
            if phase > std::f64::consts::PI {
                phase -= 2.0 * std::f64::consts::PI;
            }
            rng ^= rng << 13;
            rng ^= rng >> 7;
            rng ^= rng << 17;
            let n = ((rng >> 40) as f32 / (1u64 << 24) as f32 - 0.5) * 60.0;
            let nb = ((rng >> 8 & 0xFF_FFFF) as f32 / (1u64 << 24) as f32 - 0.5) * 60.0;
            let clean = Cf32::new(1200.0 * phase.cos() as f32, 1200.0 * phase.sin() as f32);
            *x = clean + Cf32::new(n, -n);
            *xb = prev_clean * turn_b + Cf32::new(nb, nb);
            prev_clean = clean;
            t += 1.0 / FS;
        }
        if stand_in {
            let last = buf[0];
            fe.stand_in(last, &mut buf);
        }
        // the stages timed apart: demodulation (filters, FM discriminator), then the video decoder's two halves
        let t0 = Instant::now();
        comb.combine(&buf, &buf_b, &mut mixed);
        std::mem::swap(&mut buf, &mut mixed);
        fe.demod(&buf, &mut disc, Some(&mut bad));
        busy_demod += t0.elapsed();
        dec.decode(&disc, Some(bad.as_slice()).filter(|b| !b.is_empty()));
        done += BLOCK;
    }
    let st = dec.finish();
    let (busy_filter, busy_track) = dec.busy();
    let secs = done as f64 / FS;
    let (demod, filter, track) = (
        busy_demod.as_secs_f64() / secs,
        busy_filter.as_secs_f64() / secs,
        busy_track.as_secs_f64() / secs,
    );
    // live, the three stages run on three cores: the busiest one sets the pace
    let x = 1.0 / demod.max(filter).max(track);
    let msg = format!(
        "bench: {secs:.1} s of 40 MS/s signal: demod {:.0}% + decoder {:.0}% + {:.0}% of a core; on three cores \
         {x:.2}x real time (one core {:.2}x), {} lock {:.0}%, {} fields{}",
        100.0 * demod,
        100.0 * filter,
        100.0 * track,
        1.0 / (demod + filter + track),
        st.std_name,
        if st.lines > 0 {
            100.0 * st.lines_locked as f64 / st.lines as f64
        } else {
            0.0
        },
        st.fields,
        if n_lost > 0 {
            format!(", {n_lost} blocks stood in")
        } else {
            String::new()
        }
    );
    log::info!("{msg}");
    println!("{msg}");
    if x < 1.3 {
        println!("too slow to keep up live on this computer (it needs about 1.3x or more)");
    } else {
        println!("fast enough to keep up live");
    }
    Ok(())
}

fn probe() -> Result<()> {
    let found = rtl8822b::check_all()?;
    if found.is_empty() {
        println!("No USB Wi-Fi adapter found. Any adapter with an RTL8812BU chip works, such as:");
        for a in rtl8822b::SUPPORTED_ADAPTERS {
            println!("  {:04x}:{:04x}  {}", a.vendor_id, a.product_id, a.name);
        }
        return Ok(());
    }
    for c in &found {
        println!(
            "{:04x}:{:04x}  {}  ({})",
            c.vendor_id,
            c.product_id,
            c.name,
            match c.speed {
                LinkSpeed::Usb3 => "USB 3",
                LinkSpeed::Usb2OrSlower => "USB 2",
                LinkSpeed::Unknown => "USB speed unknown",
            }
        );
        println!("  {}", adapters::verdict_text(c).0);
    }
    Ok(())
}
