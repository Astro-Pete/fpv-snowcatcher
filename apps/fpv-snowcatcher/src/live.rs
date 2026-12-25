//! `fpv-snowcatcher live`: the live view, with the DVR and the band scan.
//!
//! Keys: R record, P screenshot, C colour / black and white, O settings, G spectrum, M signal meter, S scan, A auto tune, F or F11 full screen,
//! Esc leave full screen / close a panel, H controls and overlay, Up / Down channel, Left / Right band, Q quit.
//! Everything also has a button in the control bar.
//!
//! Each frame shows the newest rows decoded (the rows below them still show the previous field), with one frame queued
//! at the display. In the wgpu window (the Mac's) the rows are copied after the wait for the display, not before
//! (`gpu_picture`), and on a Mac frames don't wait for the refresh at all (`run_eframe`). When no new picture has come for a while, or the radio is
//! restarting, the picture is dimmed behind a large warning so that a stall never looks like a frozen scene.
//!
//! Recording: each finished picture is handed to the DVR's encoder thread (never waited for); see `fpv_dvr::video`.
//! The picture adjustments (`picture`) are applied to the rows as they arrive and to each recorded picture, so the
//! window, the recording and screenshots match.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::Result;
use eframe::egui::{
    self, Align2, Color32, FontId, Key, Pos2, Rect, RichText, Stroke, TextureOptions, Vec2,
};
use fpv_dsp::channels::{Band, Channel};
use fpv_dsp::decoder::{DecoderOpts, Frame, Lines};
use fpv_dsp::frontend::FrontEndOpts;
use fpv_dvr::{Quality, Recorder};
use fpv_radio::{DecodeOpts, Live, LiveConfig, RadioState, ScanResult};

use crate::awake::KeepAwake;
use crate::gpu_picture::{GpuPicture, Latest};
use crate::meter::Meter;
use crate::picture::Prepared;
use crate::settings::{Antenna, Settings, ShotFormat};

/// No new picture for this long: show NO SIGNAL.
const STALE: Duration = Duration::from_millis(250);
/// Messages stay up this long.
const TOAST: Duration = Duration::from_secs(6);

const GREEN: Color32 = Color32::from_rgb(120, 255, 140);
const RED: Color32 = Color32::from_rgb(255, 70, 60);
const AMBER: Color32 = Color32::from_rgb(255, 180, 60);

/// Auto-record: a locked picture for this long starts a recording ...
const AUTO_START: Duration = Duration::from_secs(1);
/// ... and no picture for this long ends it.
const AUTO_STOP: Duration = Duration::from_secs(5);
/// Keep the display awake this long after the picture goes.
const AWAKE_AFTER: Duration = Duration::from_secs(60);
/// Frames not held to the display's refresh start at least this far apart. Shorter gains nothing measurable and costs
/// processor time.
const UNSYNCED_FRAME: Duration = Duration::from_millis(2);
/// Pre-record buffer lengths offered.
const PREROLL_CHOICES: [u32; 4] = [0, 5, 10, 30];

/// A message for the window: its text and colour.
type Note = (String, Color32);

/// The picture adjustments as the decoder's callbacks apply them.
type SharedAdjust = Arc<Mutex<Arc<Prepared>>>;

pub struct Options {
    /// None: the channel used last time.
    pub channel: Option<Channel>,
    /// None: the gain set in the app last time.
    pub gain_db: Option<u32>,
    pub fullscreen: bool,
    pub vsync: bool,
    /// Quit after this many seconds of streaming, logging the banks lost (a timed test of the window).
    pub seconds: Option<u64>,
    /// Decode as usual but never send the picture to the graphics card (a test: is it the drawing?).
    pub no_video: bool,
}

/// Auto-record's state.
#[derive(Default)]
struct Auto {
    /// The recording on now was started by auto-record (so it also ends it).
    started: bool,
    /// The user stopped an auto recording: none again until the picture has gone and come back.
    held: bool,
    /// Since when there has been a picture, or none.
    picture_since: Option<Instant>,
    gone_since: Option<Instant>,
}

struct App {
    live: Live,
    latest: Arc<Mutex<Latest>>,
    /// The DVR, shared with the decoder's picture callback (None if it could not start).
    rec: Arc<Mutex<Option<Recorder>>>,
    adjust: SharedAdjust,
    settings: Settings,
    settings_open: bool,
    /// The spectrum panel, and whether it shows the whole band (from the last scan) instead of the live view.
    spectrum_open: bool,
    adapters: crate::adapters::AdaptersWindow,
    spectrum_band: bool,
    meter: Meter,
    auto: Auto,
    awake: KeepAwake,
    /// When a picture was last shown (for keep-awake).
    picture_at: Option<Instant>,
    /// Screenshots saved on a thread report back here.
    shots: (
        std::sync::mpsc::Sender<Note>,
        std::sync::mpsc::Receiver<Note>,
    ),
    tex: Option<egui::TextureHandle>,
    /// The wgpu window's picture, instead of `tex`.
    gpu: Option<GpuPicture>,
    /// When the last frame began (`UNSYNCED_FRAME`).
    frame_at: Option<Instant>,
    /// Frames drawn since the last log line.
    frames: u32,
    shown_at: Option<Instant>,
    fps: f32,
    shown_fields: u64,
    fps_t: Instant,
    channel: Channel,
    gain_db: u32,
    overlay: bool,
    fullscreen: bool,
    log_t: Instant,
    /// (`Options::seconds`) when streaming began and the lost-bank count then.
    timed: Option<u64>,
    vsync: bool,
    no_video: bool,
    timed_from: Option<(Instant, u64, u64)>,
    /// The scan panel is open.
    scan_open: bool,
    /// The last scan result seen (its seq).
    scan_seen: u64,
    /// Free space on the recording disk, refreshed now and then.
    free: Option<u64>,
    free_t: Option<Instant>,
    toast: Option<(String, Color32, Instant)>,
}

/// What the app starts with, whichever window it runs in.
#[derive(Clone)]
struct Init {
    settings: Settings,
    channel: Channel,
    gain_db: u32,
    fullscreen: bool,
    seconds: Option<u64>,
    vsync: bool,
    no_video: bool,
}

pub fn run(o: Options) -> Result<()> {
    let viewport = egui::ViewportBuilder::default()
        .with_title("FPV_Snowcatcher")
        .with_inner_size([1024.0, 768.0])
        .with_icon(egui::IconData {
            rgba: include_bytes!("../../../assets/icon-256.rgba").to_vec(),
            width: 256,
            height: 256,
        })
        .with_fullscreen(o.fullscreen);
    let mut settings = Settings::load();
    let channel = o
        .channel
        .or_else(|| Channel::parse(&settings.channel))
        .unwrap_or_else(|| Channel::parse("R8").unwrap());
    settings.channel = channel.to_string();
    let gain_db = o.gain_db.unwrap_or(settings.gain_db);
    let init = Init {
        settings,
        channel,
        gain_db,
        fullscreen: o.fullscreen,
        seconds: o.seconds,
        vsync: o.vsync,
        no_video: o.no_video,
    };
    // Windows: the window is drawn with Direct3D 11 (fpv-d3d), which on the AMD mini PC cost the USB stream a
    // fifth of the data the wgpu window did. FPV_RENDERER=wgpu (or glow) keeps the wgpu (or OpenGL) window, and if
    // Direct3D 11 cannot start at all the wgpu window is used.
    #[cfg(windows)]
    if std::env::var_os("FPV_RENDERER").is_none() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let started = Arc::new(AtomicBool::new(false));
        let (i, s) = (init.clone(), started.clone());
        let r = fpv_d3d::run_egui(viewport.clone(), o.vsync, move |ctx| {
            s.store(true, Ordering::Relaxed);
            Box::new(make_app(ctx, i))
        });
        match r {
            Err(e) if !started.load(Ordering::Relaxed) => {
                log::warn!("Direct3D 11 window failed ({e:#}): using the wgpu window instead");
            }
            r => return r,
        }
    }
    run_eframe(viewport, init)
}

fn run_eframe(viewport: egui::ViewportBuilder, init: Init) -> Result<()> {
    // Windows: the graphics API (WGPU_BACKEND set by the user still wins).
    #[cfg(windows)]
    if std::env::var_os("WGPU_BACKEND").is_none() {
        // Vulkan where the driver has it: on the AMD mini PC it cost the USB stream a third of DirectX 12's lost
        // data blocks (window test: 9-13 a second against 25)
        let sys = std::env::var_os("SystemRoot").map_or_else(
            || std::path::PathBuf::from(r"C:\Windows"),
            std::path::PathBuf::from,
        );
        let api = if sys.join(r"System32\vulkan-1.dll").exists() {
            "vulkan"
        } else {
            "dx12"
        };
        log::info!("graphics: {api}");
        // SAFETY: at start-up, before the window or any other thread exists
        unsafe { std::env::set_var("WGPU_BACKEND", api) };
    }
    let mut wgpu = eframe::egui_wgpu::WgpuConfiguration::default();
    if let eframe::egui_wgpu::WgpuSetup::CreateNew(new) = &mut wgpu.wgpu_setup {
        new.device_descriptor = std::sync::Arc::new(device_descriptor);
    }
    // Held to the display's refresh, frames never tear; but macOS then shows them two to three refreshes late in a
    // window, and in full screen too whenever it draws that through the desktop (its choice, and it varies): 28 ms
    // against 4 to 12. So on a Mac they are not held (`vsync` false) unless asked for.
    wgpu.surface = eframe::egui_wgpu::SurfaceConfig {
        present_mode: if init.vsync {
            eframe::wgpu::PresentMode::AutoVsync
        } else {
            eframe::wgpu::PresentMode::AutoNoVsync
        },
        desired_maximum_frame_latency: Some(1),
    };
    // FPV_RENDERER=glow / wgpu: OpenGL or wgpu, whatever the default. The default is wgpu, except on Linux, where
    // OpenGL is the one that worked everywhere: the Raspberry Pi 5's Vulkan driver drew the menus broken, and on a
    // GeForce GTX 1060 with the open nouveau driver (a live Ubuntu USB) the window froze every few seconds waiting
    // for the display, both smooth with OpenGL.
    let glow = match std::env::var("FPV_RENDERER") {
        Ok(v) if v.eq_ignore_ascii_case("glow") => true,
        Ok(v) if v.eq_ignore_ascii_case("wgpu") => false,
        _ => cfg!(target_os = "linux"),
    };
    log::info!("graphics: {}", if glow { "OpenGL (glow)" } else { "wgpu" });
    let native = eframe::NativeOptions {
        viewport,
        renderer: if glow {
            eframe::Renderer::Glow
        } else {
            eframe::Renderer::Wgpu
        },
        glow_options: eframe::egui_glow::GlowConfiguration {
            vsync: init.vsync,
            ..Default::default()
        },
        wgpu_options: wgpu,
        ..Default::default()
    };
    eframe::run_native(
        "fpv-snowcatcher",
        native,
        Box::new(move |cc| {
            let mut app = make_app(cc.egui_ctx.clone(), init);
            app.gpu = cc.wgpu_render_state.clone().map(GpuPicture::new);
            Ok(Box::new(app))
        }),
    )
    .map_err(|e| anyhow::anyhow!("window: {e}"))
}

/// egui-wgpu's device request, but within what the driver has: wgpu's usual limits are more than some drivers give
/// (the Raspberry Pi 5's V3DV Vulkan: 4 colour attachments, not 8), and asking for more fails the window.
fn device_descriptor(adapter: &eframe::wgpu::Adapter) -> eframe::wgpu::DeviceDescriptor<'static> {
    use eframe::wgpu::{Backend, Limits};
    let has = adapter.limits();
    let base = if adapter.get_info().backend == Backend::Gl {
        Limits::downlevel_webgl2_defaults()
    } else {
        Limits::default()
    };
    // a depth buffer as large as the window: up to 8192 for 4K+ displays (as egui-wgpu)
    let want = Limits {
        max_texture_dimension_2d: 8192,
        ..base
    };
    let required_limits = if want.check_limits(&has) {
        want
    } else {
        log::info!(
            "graphics: {} gives less than wgpu's usual limits; using what it has",
            adapter.get_info().name
        );
        Limits {
            max_texture_dimension_2d: has.max_texture_dimension_2d.min(8192),
            ..has
        }
    };
    eframe::wgpu::DeviceDescriptor {
        label: Some("egui wgpu device"),
        required_limits,
        ..Default::default()
    }
}

/// Starts the radio and builds the app; `ctx` is asked to repaint as picture rows come.
fn make_app(ctx: egui::Context, i: Init) -> App {
    // dark whatever the system uses: the panels are drawn over the picture, on black
    ctx.set_theme(egui::Theme::Dark);
    let Init {
        settings,
        channel,
        gain_db,
        fullscreen,
        seconds,
        vsync,
        no_video,
    } = i;
    let latest = Arc::new(Mutex::new(Latest::default()));
    let rec: Arc<Mutex<Option<Recorder>>> = Arc::new(Mutex::new(new_recorder(&settings).ok()));
    let adjust: SharedAdjust = Arc::new(Mutex::new(Arc::new(Prepared::new(&settings.picture))));
    // each finished picture: counted, and handed to the DVR (recording, or its pre-record buffer)
    let (frame_latest, frame_rec, frame_adj) = (latest.clone(), rec.clone(), adjust.clone());
    let on_frame = Arc::new(move |f: &Frame| {
        frame_latest.lock().unwrap().fields += 1;
        let adj = frame_adj.lock().unwrap().clone();
        if let Some(r) = frame_rec.lock().unwrap().as_mut() {
            r.push_with(f.data, f.width, f.height, |b| adj.apply(b));
        }
    });
    // each finished row goes straight into the shared picture (adjusted); the next repaint uploads the new rows
    let (lines_latest, lines_adj) = (latest.clone(), adjust.clone());
    let on_lines = Arc::new(move |li: &Lines| {
        let adj = lines_adj.lock().unwrap().clone();
        let ask = {
            let mut l = lines_latest.lock().unwrap();
            let rowb = li.width * 4;
            if l.rgba.len() != li.data.len() || l.width != li.width {
                l.rgba = li.data.to_vec();
                adj.apply(&mut l.rgba);
                (l.width, l.height) = (li.width, li.height);
                l.dirty = (0, li.height);
            } else {
                l.rgba[li.y0 * rowb..li.y1 * rowb]
                    .copy_from_slice(&li.data[li.y0 * rowb..li.y1 * rowb]);
                adj.apply(&mut l.rgba[li.y0 * rowb..li.y1 * rowb]);
                l.dirty = if l.dirty.0 >= l.dirty.1 {
                    (li.y0, li.y1)
                } else {
                    (l.dirty.0.min(li.y0), l.dirty.1.max(li.y1))
                };
            }
            l.at = Some(Instant::now());
            !std::mem::replace(&mut l.asked, true)
        };
        if ask {
            ctx.request_repaint();
        }
    });
    let live = Live::start(
        LiveConfig {
            tx_mhz: u32::from(channel.mhz()),
            gain_db,
            antennas: settings.antenna.radio(),
            decoder: DecoderOpts {
                repair: settings.sparkle_repair,
                adaptive_comb: settings.adaptive_comb,
                smooth_lines: settings.smooth_lines,
                denoise: settings.noise_reduction,
                edge_colour: settings.clean_osd_colour,
                still_weave: settings.still_weave,
                ..Default::default()
            },
            frontend: FrontEndOpts {
                channel_filter: true,
            },
            on_lines: Some(on_lines),
        },
        on_frame,
    );
    settings.save();
    let failed = rec.lock().unwrap().is_none();
    let mut app = App {
        live,
        latest,
        rec,
        adjust,
        settings,
        settings_open: false,
        spectrum_open: false,
        adapters: Default::default(),
        spectrum_band: false,
        meter: Meter::default(),
        auto: Auto::default(),
        awake: KeepAwake::new(),
        picture_at: None,
        shots: std::sync::mpsc::channel(),
        tex: None,
        gpu: None,
        frame_at: None,
        frames: 0,
        shown_at: None,
        fps: 0.0,
        shown_fields: 0,
        fps_t: Instant::now(),
        channel,
        gain_db,
        overlay: true,
        fullscreen,
        log_t: Instant::now(),
        timed: seconds,
        vsync,
        no_video,
        timed_from: None,
        scan_open: false,
        scan_seen: 0,
        free: None,
        free_t: None,
        toast: None,
    };
    if failed {
        app.say("The recorder could not start (see the log)", RED);
    }
    app
}

/// The DVR with the settings' quality and pre-record buffer.
fn new_recorder(s: &Settings) -> Result<Recorder, String> {
    Recorder::new(s.quality, Duration::from_secs(u64::from(s.preroll_secs))).inspect_err(|e| {
        log::warn!("recorder: {e}");
    })
}

fn gb(b: u64) -> String {
    if b >= 1_000_000_000 {
        format!("{:.1} GB", b as f64 / 1e9)
    } else {
        format!("{:.0} MB", b as f64 / 1e6)
    }
}

fn hms(d: Duration) -> String {
    let s = d.as_secs();
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{:02}:{:02}", s / 60, s % 60)
    }
}

impl App {
    fn step_channel(&mut self, d: i32) {
        let n = (i32::from(self.channel.number) - 1 + d).rem_euclid(8) as u8 + 1;
        self.set_channel(Channel::new(self.channel.band, n).unwrap());
    }

    fn step_band(&mut self, d: i32) {
        let i = Band::ALL
            .iter()
            .position(|&b| b == self.channel.band)
            .unwrap_or(0) as i32;
        let b = Band::ALL[(i + d).rem_euclid(Band::ALL.len() as i32) as usize];
        self.set_channel(Channel::new(b, self.channel.number).unwrap());
    }

    fn set_channel(&mut self, c: Channel) {
        self.channel = c;
        self.live.retune(u32::from(c.mhz()));
        self.settings.channel = c.to_string();
        self.settings.save();
    }

    fn say(&mut self, msg: impl Into<String>, colour: Color32) {
        self.toast = Some((msg.into(), colour, Instant::now()));
    }

    fn recording(&self) -> bool {
        self.rec
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(Recorder::recording)
    }

    /// The R key and the record button.
    fn toggle_record(&mut self) {
        if self.recording() {
            // stopping an auto recording by hand: no new one until the picture has gone and come back
            if self.auto.started {
                self.auto.held = true;
            }
            self.stop_record("Saved");
        } else {
            self.auto.held = false;
            self.start_record(false);
        }
    }

    fn start_record(&mut self, auto: bool) {
        let mut rec = self.rec.lock().unwrap();
        if rec.as_ref().is_none_or(|r| !r.stats().running) {
            // (not started, or its encoder failed: a new one)
            *rec = new_recorder(&self.settings).ok();
        }
        let r = match rec.as_mut() {
            Some(r) => r.start(&self.settings.record_dir, &self.channel.to_string()),
            None => Err("the recorder could not start (see the log)".into()),
        };
        drop(rec);
        match r {
            Ok(()) => {
                self.auto.started = auto;
                let pre = if self.settings.preroll_secs > 0 {
                    format!(", with the {} s before", self.settings.preroll_secs)
                } else {
                    String::new()
                };
                self.say(
                    format!(
                        "{}Recording to {}{pre}",
                        if auto { "Auto-record: " } else { "" },
                        self.settings.record_dir.display()
                    ),
                    GREEN,
                );
            }
            Err(e) => self.say(format!("Cannot record: {e}"), RED),
        }
    }

    fn stop_record(&mut self, what: &str) {
        let st = self.rec.lock().unwrap().as_mut().map(Recorder::stop);
        self.auto.started = false;
        let Some(st) = st else { return };
        let file = st.file.as_ref().map_or(String::new(), |p| {
            p.file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default()
        });
        self.say(format!("{what} {file} ({})", gb(st.bytes)), GREEN);
    }

    /// A new quality or pre-record length: a new DVR (only while not recording).
    fn restart_recorder(&mut self) {
        let mut rec = self.rec.lock().unwrap();
        *rec = None; // (the old encoder thread ends first)
        *rec = new_recorder(&self.settings).ok();
    }

    /// The P key: the picture as shown, at 4:3 with square pixels, saved beside the recordings.
    fn screenshot(&mut self) {
        let (rgba, w, h) = {
            let l = self.latest.lock().unwrap();
            (l.rgba.clone(), l.width, l.height)
        };
        if w == 0 || rgba.len() != w * h * 4 {
            self.say("No picture to save yet", AMBER);
            return;
        }
        let dir = self.settings.record_dir.clone();
        let fmt = self.settings.shot_format;
        let stem = fpv_dvr::video::file_stem(&self.channel.to_string());
        let tx = self.shots.0.clone();
        std::thread::spawn(move || {
            let r = save_shot(&dir, &stem, fmt, rgba, w, h);
            let _ = tx.send(match r {
                Ok(p) => {
                    log::info!("screenshot: {}", p.display());
                    (
                        format!(
                            "Screenshot: {}",
                            p.file_name()
                                .map_or(String::new(), |n| n.to_string_lossy().to_string())
                        ),
                        GREEN,
                    )
                }
                Err(e) => {
                    log::warn!("screenshot: {e}");
                    (format!("Screenshot failed: {e}"), RED)
                }
            });
        });
    }

    /// The picture adjustments changed: the callbacks use them from the next row.
    fn adjust_changed(&mut self) {
        *self.adjust.lock().unwrap() = Arc::new(Prepared::new(&self.settings.picture));
        self.settings.save();
    }

    fn decode_opts_changed(&mut self) {
        self.live.set_decode_opts(DecodeOpts {
            repair: self.settings.sparkle_repair,
            adaptive_comb: self.settings.adaptive_comb,
            smooth_lines: self.settings.smooth_lines,
            denoise: self.settings.noise_reduction,
            edge_colour: self.settings.clean_osd_colour,
            still_weave: self.settings.still_weave,
        });
        self.settings.save();
    }

    /// Auto-record and keep-awake, once a frame.
    fn auto_record(&mut self, st: &fpv_radio::LiveStatus, live: bool) {
        let now = Instant::now();
        let picture = live && !st.decoder.acquiring && st.decoder.lock_recent >= 0.5;
        if picture {
            self.picture_at = Some(now);
            self.auto.gone_since = None;
            self.auto.picture_since.get_or_insert(now);
        } else {
            self.auto.picture_since = None;
            self.auto.gone_since.get_or_insert(now);
        }
        let recording = self.recording();
        let awake = recording || self.picture_at.is_some_and(|t| t.elapsed() < AWAKE_AFTER);
        self.awake.set(awake);
        let gone = self
            .auto
            .gone_since
            .is_some_and(|t| t.elapsed() >= AUTO_STOP);
        if gone {
            self.auto.held = false;
        }
        if !self.settings.auto_record {
            return;
        }
        if recording {
            if self.auto.started && gone {
                self.stop_record("Auto-record: the picture went, saved");
            }
        } else if !self.auto.held
            && self
                .auto
                .picture_since
                .is_some_and(|t| t.elapsed() >= AUTO_START)
        {
            self.start_record(true);
        }
    }

    fn choose_folder(&mut self) {
        let mut d = rfd::FileDialog::new().set_title("Folder for recordings");
        if self.settings.record_dir.exists() {
            d = d.set_directory(&self.settings.record_dir);
        }
        if let Some(p) = d.pick_folder() {
            self.set_folder(p);
        }
    }

    fn set_folder(&mut self, p: PathBuf) {
        self.settings.record_dir = p;
        self.settings.save();
        self.free_t = None;
    }

    fn start_scan(&mut self, auto: bool) {
        if matches!(self.live.status().state, RadioState::Scanning(_)) {
            return;
        }
        self.live.scan(auto);
        if !auto {
            self.scan_open = true;
        }
    }

    /// A new scan result: an auto tune moves to the channel found.
    fn take_scan(&mut self, r: &ScanResult) {
        if r.seq <= self.scan_seen {
            return;
        }
        self.scan_seen = r.seq;
        if !r.auto {
            return;
        }
        match r.tuned {
            Some(c) => {
                self.channel = c;
                self.settings.channel = c.to_string();
                self.settings.save();
                let lvl = r
                    .channels
                    .iter()
                    .find(|l| l.channel == c)
                    .map_or(0.0, |l| l.level_db);
                self.say(
                    format!("Auto tune: {c} ({} MHz), {lvl:.0} dB", c.mhz()),
                    GREEN,
                );
            }
            None => self.say(
                "Auto tune: no strong video signal found. Is the quad on and close by?",
                AMBER,
            ),
        }
    }

    fn upload(&mut self, ctx: &egui::Context) {
        let mut l = self.latest.lock().unwrap();
        l.asked = false;
        let fields = l.fields;
        if let Some(gpu) = &mut self.gpu {
            // the rows themselves are copied as the frame is drawn (`frame_ui`)
            self.shown_at = l.at;
            drop(l);
            if !self.no_video {
                gpu.prepare(&self.latest, self.settings.smooth_scaling);
            }
            self.count_fields(fields);
            return;
        }
        let (y0, y1) = l.dirty;
        if y0 >= y1 || l.width == 0 {
            drop(l);
            self.count_fields(fields);
            return;
        }
        let w = l.width;
        let whole = self
            .tex
            .as_ref()
            .is_none_or(|t| t.resolution() != [w, l.height]);
        let (img, pos) = if whole {
            (
                egui::ColorImage::from_rgba_unmultiplied([w, l.height], &l.rgba),
                [0, 0],
            )
        } else {
            let rows = &l.rgba[y0 * w * 4..y1 * w * 4];
            (
                egui::ColorImage::from_rgba_unmultiplied([w, y1 - y0], rows),
                [0, y0],
            )
        };
        l.taken();
        self.shown_at = l.at;
        drop(l);
        if self.no_video {
            return;
        }
        let opts = if self.settings.smooth_scaling {
            TextureOptions::LINEAR
        } else {
            TextureOptions::NEAREST
        };
        match &mut self.tex {
            Some(t) if !whole => t.set_partial(pos, img, opts),
            Some(t) => t.set(img, opts),
            None => self.tex = Some(ctx.load_texture("video", img, opts)),
        }
        self.count_fields(fields);
    }

    /// How old the newest row is when it is copied for the GPU (ms), and the rows copied per frame, averaged. Not the
    /// time to the screen: the display adds its own.
    fn line_age(&self) -> (f32, f32) {
        let l = self.latest.lock().unwrap();
        (l.age_ms, l.rows_per_upload)
    }

    fn count_fields(&mut self, fields: u64) {
        if self.fps_t.elapsed() >= Duration::from_secs(1) {
            self.fps = (fields - self.shown_fields) as f32 / self.fps_t.elapsed().as_secs_f32();
            self.shown_fields = fields;
            self.fps_t = Instant::now();
        }
    }

    /// The bottom control bar: recording, quality, folder, scan, auto tune, channel.
    fn control_bar(&mut self, ctx: &egui::Context, scanning: bool) {
        let recording = self.recording();
        egui::Area::new(egui::Id::unique("controls"))
            .anchor(Align2::CENTER_BOTTOM, [0.0, -12.0])
            .show(ctx, |ui| {
                egui::Frame::new()
                    .fill(Color32::from_black_alpha(200))
                    .corner_radius(8)
                    .inner_margin(10)
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            // record
                            let (label, fill) = if recording {
                                ("■ Stop (R)", Color32::from_rgb(170, 30, 30))
                            } else {
                                ("⏺ Record (R)", Color32::from_rgb(90, 20, 20))
                            };
                            if ui
                                .add(egui::Button::new(RichText::new(label).strong()).fill(fill))
                                .clicked()
                            {
                                self.toggle_record();
                            }
                            // quality
                            let mut q = self.settings.quality;
                            ui.add_enabled_ui(!recording, |ui| {
                                egui::ComboBox::from_id_salt("quality")
                                    .selected_text(format!("{} quality", q.name()))
                                    .show_ui(ui, |ui| {
                                        for x in Quality::ALL {
                                            ui.selectable_value(
                                                &mut q,
                                                x,
                                                format!(
                                                    "{}: {} Mb/s, ~{:.1} GB per hour",
                                                    x.name(),
                                                    x.bits_per_second() / 1_000_000,
                                                    x.gb_per_hour()
                                                ),
                                            );
                                        }
                                    });
                            });
                            if q != self.settings.quality {
                                self.settings.quality = q;
                                self.settings.save();
                                self.restart_recorder();
                            }
                            if ui
                                .button("📷")
                                .on_hover_text(format!(
                                    "Screenshot (P): the picture as shown, saved as {} beside the recordings",
                                    self.settings.shot_format.ext().to_uppercase()
                                ))
                                .clicked()
                            {
                                self.screenshot();
                            }
                            // folder
                            let dir = &self.settings.record_dir;
                            let name = dir
                                .file_name()
                                .map(|n| n.to_string_lossy().to_string())
                                .unwrap_or_else(|| dir.display().to_string());
                            let free = self.free.map_or(String::new(), |f| format!(" ({} free)", gb(f)));
                            let resp = ui
                                .add_enabled(!recording, egui::Button::new(format!("📁 {name}{free}")))
                                .on_hover_text(format!(
                                    "Recordings go to {}\nClick to choose another folder: this computer, a USB drive or an SD card.",
                                    dir.display()
                                ));
                            if resp.clicked() {
                                self.choose_folder();
                            }
                            ui.separator();
                            if ui
                                .add_enabled(!scanning, egui::Button::new("Scan (S)"))
                                .on_hover_text("Show which channels have a signal; click one to tune to it")
                                .clicked()
                            {
                                self.start_scan(false);
                            }
                            if ui
                                .selectable_label(self.spectrum_open, "Spectrum (G)")
                                .on_hover_text("What the adapter hears: the channels around this one live, or the whole band from a scan")
                                .clicked()
                            {
                                self.spectrum_open = !self.spectrum_open;
                            }
                            if ui
                                .add_enabled(!scanning, egui::Button::new("Auto tune (A)"))
                                .on_hover_text("Tune to the strongest continuous video signal (a quad close by)")
                                .clicked()
                            {
                                self.start_scan(true);
                            }
                            ui.separator();
                            if ui.button("◀").clicked() {
                                self.step_channel(-1);
                            }
                            ui.label(
                                RichText::new(format!("{} {} MHz", self.channel, self.channel.mhz()))
                                    .strong()
                                    .color(Color32::WHITE),
                            );
                            if ui.button("▶").clicked() {
                                self.step_channel(1);
                            }
                            ui.separator();
                            if ui
                                .selectable_label(self.settings_open, "⚙ Settings (O)")
                                .on_hover_text("Picture, decoding, gain, auto-record and pre-record")
                                .clicked()
                            {
                                self.settings_open = !self.settings_open;
                            }
                        });
                    });
            });
    }

    /// The settings panel: picture, decoding, gain, recording and screenshots; everything is remembered.
    fn settings_panel(&mut self, ctx: &egui::Context) {
        let mut open = self.settings_open;
        let recording = self.recording();
        let (mut pic, mut dec, mut gain) = (false, false, None);
        let mut close = false;
        egui::Window::new("Settings")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::RIGHT_TOP, [-12.0, 48.0])
            .frame(
                egui::Frame::new()
                    .fill(Color32::from_black_alpha(225))
                    .corner_radius(8)
                    .inner_margin(12),
            )
            .show(ctx, |ui| {
                // (taller than a small window: it scrolls, above the control bar)
                let room = (ctx.content_rect().height() - 175.0).max(150.0);
                egui::ScrollArea::vertical().max_height(room)
.min_scrolled_height(room).show(ui, |ui| {
                let s = &mut self.settings;
                ui.heading("Picture");
                egui::Grid::new("picture").num_columns(2).show(ui, |ui| {
                    ui.label("Brightness");
                    pic |= ui
                        .add(egui::Slider::new(&mut s.picture.brightness, -0.5..=0.5).show_value(false))
                        .changed();
                    ui.end_row();
                    ui.label("Contrast");
                    pic |= ui
                        .add(egui::Slider::new(&mut s.picture.contrast, 0.5..=2.0).show_value(false))
                        .changed();
                    ui.end_row();
                    ui.label("Saturation");
                    pic |= ui
                        .add_enabled(
                            !s.picture.mono,
                            egui::Slider::new(&mut s.picture.saturation, 0.0..=2.0).show_value(false),
                        )
                        .changed();
                    ui.end_row();
                });
                ui.horizontal(|ui| {
                    pic |= ui
                        .checkbox(&mut s.picture.mono, "Black and white (C)")
                        .on_hover_text("No colour: calmer on a weak signal, where colour turns to noise")
                        .changed();
                    if ui.button("Reset").clicked() {
                        s.picture.reset();
                        pic = true;
                    }
                });
                pic |= ui
                    .checkbox(&mut s.smooth_scaling, "Smooth scaling")
                    .on_hover_text("Smooth the picture as it is enlarged to the window; off: sharp pixels")
                    .changed();
                ui.separator();
                ui.heading("Decoding");
                dec |= ui
                    .checkbox(&mut s.sparkle_repair, "Sparkle repair")
                    .on_hover_text("Patch over the white and black specks a weak signal gives")
                    .changed();
                dec |= ui
                    .checkbox(&mut s.adaptive_comb, "Adaptive comb")
                    .on_hover_text("Cleaner OSD text and horizons; costs a little processor time")
                    .changed();
                dec |= ui
                    .checkbox(&mut s.clean_osd_colour, "Clean OSD colour")
                    .on_hover_text("Removes the coloured fringes beside OSD text and other sharp black-and-white edges")
                    .changed();
                dec |= ui
                    .checkbox(&mut s.noise_reduction, "Noise reduction")
                    .on_hover_text("Calms the noise in still parts of the picture (OSD text, sky) by blending them with the last picture; moving parts are left as they are, so there are no trails")
                    .changed();
                dec |= ui
                    .checkbox(&mut s.smooth_lines, "Smooth lines")
                    .on_hover_text("Fill in the lines between each field along edges, so slopes don't look stepped")
                    .changed();
                ui.add_enabled_ui(s.smooth_lines, |ui| {
                    dec |= ui
                        .checkbox(&mut s.still_weave, "Still weave")
                        .on_hover_text("Where nothing moves (OSD text, a still scene), use the other field's real lines instead of filling in: full detail from top to bottom. Moving parts are filled in as before, so they never comb")
                        .changed();
                });
                ui.horizontal(|ui| {
                    ui.label("Gain");
                    let mut g = self.gain_db;
                    let r = ui.add(egui::Slider::new(&mut g, 0..=48).suffix(" dB"));
                    self.gain_db = g;
                    if r.drag_stopped() || (r.changed() && !r.dragged()) {
                        gain = Some(g);
                    }
                })
                .response
                .on_hover_text("The receiver's gain. Lower it if a quad very close by gives a torn picture; raise it for range");
                let before = self.settings.antenna;
                ui.horizontal(|ui| {
                    ui.label("Antennas");
                    let a = &mut self.settings.antenna;
                    ui.radio_value(a, Antenna::Both, "Both")
                        .on_hover_text("Diversity: the adapter's two antennas combined, each weighted by its signal. Fewer break-ups at range and behind obstacles");
                    ui.radio_value(a, Antenna::First, "1st");
                    ui.radio_value(a, Antenna::Second, "2nd");
                });
                if self.settings.antenna != before {
                    self.live.set_antennas(self.settings.antenna.radio());
                    self.settings.save();
                }
                ui.separator();
                ui.heading("Adapter");
                ui.horizontal(|ui| {
                    ui.label(rtl8822b::in_use().map_or("None in use".to_string(), |u| u.name));
                    if ui
                        .button("Find adapters…")
                        .on_hover_text("See which plugged-in USB Wi-Fi adapters work with this app, choose one, or add one by its USB ID")
                        .clicked()
                    {
                        self.adapters.show_and_search();
                        close = true; // (they would overlap)
                    }
                });
                ui.separator();
                ui.heading("Signal alarm");
                let s = &mut self.settings;
                let mut alarm_changed = ui
                    .checkbox(&mut s.alarm, "Beep when the signal gets weak")
                    .on_hover_text("Sounds once a second (up to 10 times) and flashes LOW SIGNAL when the video's signal falls under the level, after it has been good. A warning to turn back before the picture breaks up")
                    .changed();
                ui.add_enabled_ui(s.alarm, |ui| {
                    ui.horizontal(|ui| {
                        ui.label("Under");
                        alarm_changed |= ui
                            .add(egui::Slider::new(&mut s.alarm_db, 5.0..=20.0).step_by(1.0).suffix(" dB"))
                            .on_hover_text("Signal to noise of the video. Above about 15 dB the picture is clean; it starts to sparkle under about 12 and breaks up under about 6. 9 dB: a few seconds' warning")
                            .changed();
                        if ui.button("Test").clicked() {
                            crate::meter::beep();
                        }
                    });
                });
                if alarm_changed {
                    s.save();
                }
                ui.separator();
                ui.heading("Recording");
                let s = &mut self.settings;
                let auto = ui
                    .checkbox(&mut s.auto_record, "Auto-record")
                    .on_hover_text(
                        "Start recording when a picture appears, stop 5 s after it goes, like goggles. Stopping by hand holds it off until the picture goes and comes back.",
                    )
                    .changed();
                let mut pre = s.preroll_secs;
                ui.add_enabled_ui(!recording, |ui| {
                    ui.horizontal(|ui| {
                        ui.label("Pre-record");
                        egui::ComboBox::from_id_salt("preroll")
                            .selected_text(if pre == 0 {
                                "Off".to_string()
                            } else {
                                format!("{pre} s")
                            })
                            .show_ui(ui, |ui| {
                                for x in PREROLL_CHOICES {
                                    let t = if x == 0 { "Off".to_string() } else { format!("{x} s") };
                                    ui.selectable_value(&mut pre, x, t);
                                }
                            });
                    })
                    .response
                    .on_hover_text(
                        "Keep the last few seconds of picture so a recording starts from before you pressed Record: catch the crash after it happened. The encoder then runs all the time.",
                    );
                });
                ui.horizontal(|ui| {
                    ui.label("Screenshots");
                    ui.radio_value(&mut s.shot_format, ShotFormat::Png, "PNG");
                    ui.radio_value(&mut s.shot_format, ShotFormat::Jpg, "JPG");
                });
                if auto || pre != s.preroll_secs {
                    let restart = pre != s.preroll_secs;
                    s.preroll_secs = pre;
                    s.save();
                    if restart {
                        self.restart_recorder();
                    }
                }
                });
            });
        if pic {
            self.adjust_changed();
            // (the scaling belongs to the texture: a new one, with the whole picture)
            self.tex = None;
            let mut l = self.latest.lock().unwrap();
            l.dirty = (0, l.height);
        }
        if dec {
            self.decode_opts_changed();
        }
        if let Some(g) = gain
            && g != self.settings.gain_db
        {
            self.settings.gain_db = g;
            self.settings.save();
            self.live.set_gain(g);
            self.say(format!("Gain {g} dB"), GREEN);
        }
        if !open {
            self.settings.save(); // (the screenshot format)
        }
        self.settings_open = open && !close;
    }

    /// The scan panel: every channel by band, coloured by what is there; click to tune.
    fn scan_panel(&mut self, ctx: &egui::Context, st: &fpv_radio::LiveStatus) {
        let mut open = self.scan_open;
        let mut pick = None;
        let mut again = false;
        egui::Window::new("Channel scan")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, [0.0, -30.0])
            .show(ctx, |ui| {
                if let RadioState::Scanning(p) = st.state {
                    ui.add(egui::ProgressBar::new(p).text("Scanning…"));
                }
                let Some(r) = &st.scan else {
                    ui.label("Scanning the band…");
                    return;
                };
                ui.label(format!(
                    "Scanned all {} channels in {:.1} s. Click a channel to tune to it.",
                    r.channels.len(),
                    f64::from(r.millis) / 1e3
                ));
                ui.add_space(6.0);
                egui::Grid::new("scan_grid")
                    .spacing([4.0, 4.0])
                    .show(ui, |ui| {
                        for band in Band::ALL {
                            ui.label(RichText::new(band.name()).strong());
                            for l in r.channels.iter().filter(|l| l.channel.band == band) {
                                let c = l.channel;
                                let (fill, note) = if l.strong() {
                                    (
                                        Color32::from_rgb(20, 130, 40),
                                        format!("{:.0} dB", l.level_db),
                                    )
                                } else if l.video_like() {
                                    (
                                        Color32::from_rgb(40, 90, 50),
                                        format!("{:.0} dB", l.level_db),
                                    )
                                } else if l.busy() {
                                    (Color32::from_rgb(120, 80, 20), "Wi-Fi?".to_string())
                                } else {
                                    (Color32::from_gray(40), "-".to_string())
                                };
                                let current = c == self.channel;
                                let text = RichText::new(format!("{c}\n{}\n{note}", c.mhz()))
                                    .size(12.0)
                                    .color(if current {
                                        Color32::YELLOW
                                    } else {
                                        Color32::WHITE
                                    });
                                let b = egui::Button::new(text)
                                    .fill(fill)
                                    .min_size(Vec2::new(64.0, 52.0));
                                let resp = ui.add(b).on_hover_text(format!(
                                    "{c} {} MHz: {:.1} dB steady, {:.1} dB peak, moves {:.1} dB",
                                    c.mhz(),
                                    l.level_db,
                                    l.peak_db,
                                    l.spread_db
                                ));
                                if resp.clicked() {
                                    pick = Some(c);
                                }
                            }
                            ui.end_row();
                        }
                    });
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.colored_label(Color32::from_rgb(60, 200, 80), "■ strong video");
                    ui.colored_label(Color32::from_rgb(80, 150, 90), "■ weak video");
                    ui.colored_label(Color32::from_rgb(220, 150, 40), "■ bursty (likely Wi-Fi)");
                    ui.colored_label(Color32::GRAY, "■ quiet");
                });
                ui.add_space(4.0);
                let scanning = matches!(st.state, RadioState::Scanning(_));
                if ui
                    .add_enabled(!scanning, egui::Button::new("Scan again"))
                    .clicked()
                {
                    again = true;
                }
            });
        self.scan_open = open;
        if let Some(c) = pick {
            self.set_channel(c);
            self.scan_open = false;
        }
        if again {
            self.start_scan(false);
        }
    }
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.pace();
        self.frame_logic(ctx);
    }

    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        [0.0, 0.0, 0.0, 1.0]
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.frame_ui(ui);
    }
}

#[cfg(windows)]
impl fpv_d3d::FrameApp for App {
    fn logic(&mut self, ctx: &egui::Context) {
        self.frame_logic(ctx);
    }

    fn ui(&mut self, ui: &mut egui::Ui) {
        self.frame_ui(ui);
    }
}

impl App {
    /// The wgpu window, not held to the display's refresh: no more frames than are any use.
    fn pace(&mut self) {
        if self.gpu.is_some()
            && !self.vsync
            && let Some(t) = self.frame_at
        {
            // (the picture is copied after this, so waiting here doesn't age it)
            std::thread::sleep(UNSYNCED_FRAME.saturating_sub(t.elapsed()));
        }
        self.frame_at = Some(Instant::now());
    }

    fn frame_logic(&mut self, ctx: &egui::Context) {
        // the single-key controls, but not while an adapter ID is being typed
        let typing = self.adapters.typing();
        let key = |i: &egui::InputState, k: Key| !typing && i.key_pressed(k);
        let (c, o, shot, g, m) = ctx.input(|i| {
            (
                key(i, Key::C),
                key(i, Key::O),
                key(i, Key::P),
                key(i, Key::G),
                key(i, Key::M),
            )
        });
        if g {
            self.spectrum_open = !self.spectrum_open;
        }
        if m {
            self.settings.show_meter = !self.settings.show_meter;
            self.settings.save();
        }
        if c {
            self.settings.picture.mono = !self.settings.picture.mono;
            self.adjust_changed();
            self.say(
                if self.settings.picture.mono {
                    "Black and white (C for colour)"
                } else {
                    "Colour"
                },
                GREEN,
            );
        }
        if o {
            self.settings_open = !self.settings_open;
        }
        if shot {
            self.screenshot();
        }
        let (f, esc, h, up, down, left, right, q, r, s, a) = ctx.input(|i| {
            (
                key(i, Key::F) || key(i, Key::F11),
                i.key_pressed(Key::Escape),
                key(i, Key::H),
                key(i, Key::ArrowUp),
                key(i, Key::ArrowDown),
                key(i, Key::ArrowLeft),
                key(i, Key::ArrowRight),
                key(i, Key::Q),
                key(i, Key::R),
                key(i, Key::S),
                key(i, Key::A),
            )
        });
        if esc && self.adapters.open {
            self.adapters.open = false;
        } else if esc && self.settings_open {
            self.settings_open = false;
        } else if esc && self.spectrum_open {
            self.spectrum_open = false;
        } else if esc && self.scan_open {
            self.scan_open = false;
        } else if f || (esc && self.fullscreen) {
            self.fullscreen = !self.fullscreen && !esc;
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(self.fullscreen));
        }
        if h {
            self.overlay = !self.overlay;
        }
        if up {
            self.step_channel(1);
        }
        if down {
            self.step_channel(-1);
        }
        if right {
            self.step_band(1);
        }
        if left {
            self.step_band(-1);
        }
        if r {
            self.toggle_record();
        }
        if s {
            self.start_scan(false);
        }
        if a {
            self.start_scan(true);
        }
        if q {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            arm_exit_watchdog();
        }
        if ctx.input(|i| i.viewport().close_requested()) {
            arm_exit_watchdog(); // the window's close button
        }
        self.upload(ctx);

        // a recording that stopped by itself (disk full, card pulled): say why
        let stopped = {
            let mut rec = self.rec.lock().unwrap();
            rec.as_mut()
                .and_then(|r| r.take_error().map(|e| (e, r.stats().bytes)))
        };
        if let Some((err, bytes)) = stopped {
            self.auto.started = false;
            self.say(
                format!("Recording stopped: {err} ({} saved)", gb(bytes)),
                RED,
            );
        }
        while let Ok((msg, colour)) = self.shots.1.try_recv() {
            self.say(msg, colour);
        }
        {
            let st = self.live.status();
            let live = st.state == RadioState::Streaming;
            self.auto_record(&st, live);
            self.meter
                .update(st.snr_db, live, self.settings.alarm, self.settings.alarm_db);
        }
        if self
            .free_t
            .is_none_or(|t| t.elapsed() > Duration::from_secs(3))
        {
            self.free_t = Some(Instant::now());
            let d = &self.settings.record_dir;
            // the folder may not exist yet: ask about the nearest one that does
            let mut p = d.as_path();
            while !p.exists() {
                match p.parent() {
                    Some(x) => p = x,
                    None => break,
                }
            }
            self.free = fpv_dvr::video::free_space(p);
        }
        if let Some(r) = self.live.status().scan {
            self.take_scan(&r);
        }

        self.frames += 1;
        if self.log_t.elapsed() >= Duration::from_secs(10) {
            let drawn = self.frames as f32 / self.log_t.elapsed().as_secs_f32();
            self.frames = 0;
            self.log_t = Instant::now();
            let st = self.live.status();
            let (age_ms, rows) = self.line_age();
            log::info!(
                "live: {:?} {} lock {:.2} colour {} | {:.0} fps, line age {:.2} ms, {:.0} rows/repaint, {:.0} repaints/s{} | {:.1} dBFS, carrier {:+.2} MHz | banks {} drops {} queue {} filled {} restarts {} | DSP load {:.0}% | chip thermal {} (start {}), signal recoveries {} | {}",
                st.state,
                st.std_name,
                st.decoder.lock_recent,
                st.decoder.colour,
                self.fps,
                age_ms,
                rows,
                drawn,
                if self.fullscreen { " full screen" } else { "" },
                st.power_dbfs,
                st.offset_hz / 1e6,
                st.banks,
                st.stream_drops,
                st.queue_drops,
                st.filled,
                st.restarts,
                st.dsp_load * 100.0,
                st.thermal.map_or("?".into(), |t| t.0.to_string()),
                st.thermal.map_or("?".into(), |t| t.1.to_string()),
                st.recoveries,
                st.diversity.map_or(
                    format!("antennas {:?}", self.settings.antenna),
                    |d| format!(
                        "antennas both: {:.0}% / {:.0}%, signal {:.1} / {:.1} dB",
                        100.0 * (1.0 - d.share_b),
                        100.0 * d.share_b,
                        d.signal_a_db,
                        d.signal_b_db
                    )
                )
            );
        }
        // status text and the stale check need a repaint now and then even with no pictures
        ctx.request_repaint_after(Duration::from_millis(100));
    }

    fn frame_ui(&mut self, ui: &mut egui::Ui) {
        let full = ui.max_rect();
        let ctx = ui.ctx().clone();
        let st = self.live.status();
        if let Some(secs) = self.timed {
            if self.timed_from.is_none() && st.state == RadioState::Streaming {
                self.timed_from = Some((Instant::now(), st.filled, st.banks));
            }
            if let Some((t0, f0, b0)) = self.timed_from
                && t0.elapsed() >= Duration::from_secs(secs)
            {
                let s = t0.elapsed().as_secs_f64();
                log::info!(
                    "window test: {s:.1} s ({}{}, vsync {}): {} banks, {} lost ({:.1} a second), {} restarts, DSP load {:.0}%",
                    if std::env::var("FPV_RENDERER").is_ok_and(|v| v.eq_ignore_ascii_case("glow")) {
                        "OpenGL".to_string()
                    } else {
                        std::env::var("WGPU_BACKEND").unwrap_or_default()
                    },
                    if self.no_video { ", no video" } else { "" },
                    self.vsync,
                    st.banks - b0,
                    st.filled - f0,
                    (st.filled - f0) as f64 / s,
                    st.restarts,
                    st.dsp_load * 100.0
                );
                self.timed = None;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
        let stale = self.shown_at.is_none_or(|t| t.elapsed() > STALE);
        let live = st.state == RadioState::Streaming && !stale;
        let scanning = matches!(st.state, RadioState::Scanning(_));
        {
            let p = ui.painter();
            p.rect_filled(full, 0.0, Color32::BLACK);

            // the picture, 4:3 and as large as fits
            let tex = match &self.gpu {
                Some(g) => {
                    p.extend(g.copy_rows(&self.latest, full));
                    g.id()
                }
                None => self.tex.as_ref().map(egui::TextureHandle::id),
            };
            if let Some(tex) = tex {
                let (w, h) = (full.width(), full.height());
                let size = if w / h > 4.0 / 3.0 {
                    Vec2::new(h * 4.0 / 3.0, h)
                } else {
                    Vec2::new(w, w * 3.0 / 4.0)
                };
                let r = Rect::from_center_size(full.center(), size);
                let tint = if live {
                    Color32::WHITE
                } else {
                    Color32::from_gray(70)
                };
                p.image(
                    tex,
                    r,
                    Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                    tint,
                );
            }

            if !live && !self.scan_open {
                let (head, detail) = match &st.state {
                    RadioState::Streaming => ("NO SIGNAL".to_string(), String::new()),
                    RadioState::Restarting(_) => ("RESTARTING".to_string(), String::new()),
                    RadioState::Starting(s) => ("STARTING".to_string(), s.clone()),
                    RadioState::Error(e) => ("NOT RECEIVING".to_string(), e.clone()),
                    RadioState::Scanning(p) => {
                        (format!("SCANNING {:.0}%", p * 100.0), String::new())
                    }
                };
                // a big heading, and the reason under it in an ordinary size, both kept inside the window
                let head_size = (full.height() / 12.0).clamp(18.0, 56.0);
                let detail_size = (full.height() / 40.0).clamp(14.0, 20.0);
                let wrap = (full.width() * 0.8).min(720.0);
                let g_head = centred(p, &head, head_size, RED, full.width() * 0.9);
                let g_detail = (!detail.is_empty()).then(|| {
                    centred(
                        p,
                        &detail,
                        detail_size,
                        Color32::from_rgb(255, 215, 210),
                        wrap,
                    )
                });
                let gap = 10.0;
                let h = g_head.size().y + g_detail.as_ref().map_or(0.0, |g| gap + g.size().y);
                let mut y = full.center().y - h / 2.0;
                draw_shadowed(p, Pos2::new(full.center().x, y), &g_head, RED);
                y += g_head.size().y + gap;
                if let Some(g) = g_detail {
                    draw_shadowed(
                        p,
                        Pos2::new(full.center().x, y),
                        &g,
                        Color32::from_rgb(255, 215, 210),
                    );
                }
            }

            // recording: always shown, top right
            if let Some(r) = self.rec.lock().unwrap().as_ref().filter(|r| r.recording()) {
                let s = r.stats();
                let blink = (r.elapsed().as_millis() / 500) % 2 == 0;
                let text = format!(
                    "{}{} REC {}  {}  {}{}",
                    if blink { "⏺" } else { " " },
                    if self.auto.started { " AUTO" } else { "" },
                    hms(r.elapsed()),
                    gb(s.bytes),
                    self.settings.quality.name(),
                    if s.dropped > 0 {
                        format!("  ({} dropped)", s.dropped)
                    } else {
                        String::new()
                    }
                );
                let pos = Pos2::new(full.max.x - 14.0, full.min.y + 12.0);
                let font = FontId::proportional(20.0);
                p.text(
                    pos + Vec2::new(1.0, 1.0),
                    Align2::RIGHT_TOP,
                    &text,
                    font.clone(),
                    Color32::BLACK,
                );
                p.text(pos, Align2::RIGHT_TOP, text, font, RED);
            }

            // a message, middle bottom above the controls
            if let Some((msg, colour, at)) = &self.toast
                && at.elapsed() < TOAST
            {
                let pos = Pos2::new(
                    full.center().x,
                    full.max.y - if self.overlay { 80.0 } else { 30.0 },
                );
                let g = centred(p, msg, 17.0, *colour, (full.width() * 0.8).min(720.0));
                draw_shadowed(p, Pos2::new(pos.x, pos.y - g.size().y), &g, *colour);
            }

            if self.overlay {
                let d = &st.decoder;
                let lock = if d.acquiring {
                    "searching".to_string()
                } else {
                    format!("lock {:.0}%", d.lock_recent * 100.0)
                };
                let ant = match (self.settings.antenna, st.diversity) {
                    (Antenna::Both, Some(dv)) => format!(
                        "   antennas both ({:.0}% / {:.0}%)",
                        100.0 * (1.0 - dv.share_b),
                        100.0 * dv.share_b
                    ),
                    (Antenna::Both, None) => "   antennas both".to_string(),
                    (Antenna::First, _) => "   antenna 1".to_string(),
                    (Antenna::Second, _) => "   antenna 2".to_string(),
                };
                let text = format!(
                    "{} {} MHz   chip {} MHz{}   gain {} dB{ant}\n{} {}  colour {}  {:.0} fps  line age {:.1} ms\nsignal {:.1} dBFS  drops {} (queue {})  restarts {}\nR record  P screenshot  C colour  O settings  G spectrum  M meter  S scan  A auto tune  F full screen  H hide  ↑↓ channel  ←→ band  Q quit",
                    self.channel,
                    self.channel.mhz(),
                    st.centre_mhz,
                    if st.carrier_found {
                        format!(" (carrier {:+.2} MHz)", st.offset_hz / 1e6)
                    } else {
                        String::new()
                    },
                    self.gain_db,
                    if st.std_name.is_empty() {
                        "-"
                    } else {
                        st.std_name
                    },
                    lock,
                    if d.colour { "on" } else { "off" },
                    self.fps,
                    self.line_age().0,
                    st.power_dbfs,
                    st.stream_drops,
                    st.queue_drops,
                    st.restarts,
                );
                let pos = full.min + Vec2::new(12.0, 10.0);
                let font = FontId::monospace(13.0);
                // a shadow keeps it readable on a bright picture
                p.text(
                    pos + Vec2::new(1.0, 1.0),
                    Align2::LEFT_TOP,
                    &text,
                    font.clone(),
                    Color32::BLACK,
                );
                p.text(pos, Align2::LEFT_TOP, text, font, GREEN);
            }

            // the signal meter: top right under the overlay text (and REC), with the overlay or while the alarm
            // sounds
            if ((self.overlay && self.settings.show_meter) || self.meter.sounding)
                && live_or_weak(&st)
            {
                let r = Rect::from_min_size(
                    Pos2::new(full.max.x - 20.0 - 220.0, full.min.y + 92.0),
                    Vec2::new(220.0, 56.0),
                );
                self.meter.draw(p, r, st.snr_db, self.settings.alarm_db);
            }
            if self.meter.sounding {
                let blink = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .is_ok_and(|d| (d.as_millis() / 400) % 2 == 0);
                if blink {
                    p.rect_stroke(
                        full.shrink(4.0),
                        0.0,
                        Stroke::new(6.0, RED),
                        egui::StrokeKind::Inside,
                    );
                    p.text(
                        Pos2::new(full.center().x, full.min.y + 84.0),
                        Align2::CENTER_TOP,
                        "LOW SIGNAL",
                        FontId::proportional(30.0),
                        RED,
                    );
                }
            }
        }
        if self.overlay {
            self.control_bar(&ctx, scanning);
        }
        if self.adapters.open {
            let busy = self.recording();
            let asked = self.adapters.ui(&ctx, &self.settings.adapter_ids, busy);
            if let Some(ids) = asked.ids {
                self.settings.adapter_ids = ids;
                self.settings.apply_adapter_ids();
                self.settings.save();
            }
            if asked.reopen {
                self.live.reopen();
            }
        }
        if self.settings_open {
            self.settings_panel(&ctx);
        }
        if self.scan_open {
            self.scan_panel(&ctx, &st);
        }
        if self.spectrum_open {
            self.spectrum_panel(&ctx, &st, scanning);
        }
    }

    /// The spectrum panel: live (the 40 MHz around the channel) or the whole band from the last scan.
    fn spectrum_panel(&mut self, ctx: &egui::Context, st: &fpv_radio::LiveStatus, scanning: bool) {
        let mut open = self.spectrum_open;
        let mut scan = false;
        egui::Window::new("Spectrum")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_TOP, [0.0, 110.0])
            .frame(
                egui::Frame::new()
                    .fill(Color32::from_black_alpha(225))
                    .corner_radius(8)
                    .inner_margin(12),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut self.spectrum_band, false, "Live")
                        .on_hover_text("The 40 MHz the adapter sees now, around this channel");
                    ui.selectable_value(&mut self.spectrum_band, true, "Whole band")
                        .on_hover_text("Every channel, from the last scan (the picture pauses for about 1.5 s while it scans)");
                    if self.spectrum_band
                        && ui
                            .add_enabled(!scanning, egui::Button::new("Scan now"))
                            .clicked()
                    {
                        scan = true;
                    }
                    if let Some(s) = st.snr_db {
                        ui.label(format!("   video: {s:.0} dB above the noise"));
                    }
                });
                if self.spectrum_band {
                    match st.scan.as_ref().filter(|r| !r.band.is_empty()) {
                        Some(r) => {
                            crate::meter::band_plot(ui, &r.band, self.channel);
                            ui.label(
                                RichText::new(
                                    "From the last scan. Steady humps are video transmitters; Wi-Fi shows as wide, ragged ones.",
                                )
                                .small(),
                            );
                        }
                        None => {
                            ui.label("No scan yet: press Scan now.");
                        }
                    }
                } else {
                    match &st.spectrum {
                        Some(sp) => crate::meter::live_plot(ui, sp, self.channel),
                        None => {
                            ui.label("Waiting for the adapter…");
                        }
                    }
                }
            });
        if scan {
            self.start_scan(false);
            self.scan_open = false;
        }
        self.spectrum_open = open;
    }
}

/// The meter is worth showing: the radio is streaming (a signal or not).
fn live_or_weak(st: &fpv_radio::LiveStatus) -> bool {
    st.state == RadioState::Streaming
}

/// Text laid out centred line by line and wrapped to `wrap` points, so long messages stay inside the window.
fn centred(
    p: &egui::Painter,
    text: &str,
    size: f32,
    colour: Color32,
    wrap: f32,
) -> Arc<egui::Galley> {
    let mut job =
        egui::text::LayoutJob::simple(text.to_owned(), FontId::proportional(size), colour, wrap);
    job.halign = egui::Align::Center;
    p.layout_job(job)
}

/// Draws a centred galley with its top centre at `top`, over a soft dark backing and a drop shadow so it reads on
/// any picture.
fn draw_shadowed(p: &egui::Painter, top: Pos2, g: &Arc<egui::Galley>, colour: Color32) {
    let r = g.rect.translate(top.to_vec2()).expand(8.0);
    p.rect_filled(r, 6.0, Color32::from_black_alpha(140));
    p.galley_with_override_text_color(top + Vec2::new(1.5, 1.5), g.clone(), Color32::BLACK);
    p.galley(top, g.clone(), colour);
}

/// Quitting must always work: if the radio thread is stuck in a USB call (an adapter that keeps dropping off can
/// make each one wait for its timeout), end the program anyway 3 s after the window was asked to close.
fn arm_exit_watchdog() {
    use std::sync::atomic::{AtomicBool, Ordering};
    static ARMED: AtomicBool = AtomicBool::new(false);
    if ARMED.swap(true, Ordering::Relaxed) {
        return;
    }
    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_secs(3));
        log::warn!("the radio did not stop within 3 s of closing: ending the program");
        log::logger().flush();
        std::process::exit(0);
    });
}

impl Drop for App {
    fn drop(&mut self) {
        // finish the file properly on quit
        drop(self.rec.lock().unwrap().take());
    }
}

/// Saves a screenshot: the picture resized to 4:3 with square pixels (640 x 480 NTSC, 768 x 576 PAL).
fn save_shot(
    dir: &std::path::Path,
    stem: &str,
    fmt: ShotFormat,
    rgba: Vec<u8>,
    w: usize,
    h: usize,
) -> Result<std::path::PathBuf, String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("cannot use {}: {e}", dir.display()))?;
    let img = image::RgbaImage::from_raw(w as u32, h as u32, rgba).ok_or("bad picture size")?;
    let (ow, oh) = ((h * 4 / 3) as u32, h as u32);
    let img = image::imageops::resize(&img, ow, oh, image::imageops::FilterType::CatmullRom);
    let mut path = dir.join(format!("{stem}.{}", fmt.ext()));
    let mut n = 2;
    while path.exists() {
        path = dir.join(format!("{stem}_{n}.{}", fmt.ext()));
        n += 1;
    }
    let r = match fmt {
        ShotFormat::Png => img.save_with_format(&path, image::ImageFormat::Png),
        ShotFormat::Jpg => {
            let rgb = image::DynamicImage::ImageRgba8(img).to_rgb8();
            std::fs::File::create(&path)
                .map_err(image::ImageError::IoError)
                .and_then(|f| {
                    let mut wr = std::io::BufWriter::new(f);
                    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut wr, 92)
                        .encode_image(&rgb)
                })
        }
    };
    r.map_err(|e| format!("cannot write {}: {e}", path.display()))?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn screenshots_are_4_3() {
        let dir = std::env::temp_dir().join(format!("fpv-shot-test-{}", std::process::id()));
        let (w, h) = (720, 480);
        let rgba: Vec<u8> = (0..w * h * 4).map(|i| (i % 253) as u8).collect();
        for fmt in [ShotFormat::Png, ShotFormat::Jpg] {
            let p = save_shot(&dir, "FPV_test_R8", fmt, rgba.clone(), w, h).unwrap();
            let img = image::open(&p).unwrap();
            assert_eq!((img.width(), img.height()), (640, 480), "{}", p.display());
        }
        // a second one of the same name gets _2
        let p = save_shot(&dir, "FPV_test_R8", ShotFormat::Png, rgba, w, h).unwrap();
        assert!(p.to_string_lossy().ends_with("FPV_test_R8_2.png"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
