//! `fpv-snowcatcher live`: the live view, with the DVR and the band scan.
//!
//! Keys: R record, S scan, A auto tune, F or F11 full screen, Esc leave full screen / close the scan, H controls and
//! overlay, Up / Down channel, Left / Right band, Q quit. Everything also has a button in the control bar.
//!
//! Each picture row goes to the GPU as soon as it is decoded (the rows below it still show the previous field), and
//! the window is repainted at once with one frame queued at the display: what is on screen is at most about one
//! display refresh behind the radio, not a whole field. When no new picture has come for a while, or the radio is
//! restarting, the picture is dimmed behind a large warning so that a stall never looks like a frozen scene.
//!
//! Recording: each finished picture is handed to the DVR's encoder thread (never waited for); see `fpv_dvr::video`.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::Result;
use eframe::egui::{
    self, Align2, Color32, FontId, Key, Pos2, Rect, RichText, TextureOptions, Vec2,
};
use fpv_dsp::channels::{Band, Channel};
use fpv_dsp::decoder::{DecoderOpts, Frame, Lines};
use fpv_dsp::frontend::FrontEndOpts;
use fpv_dvr::{Quality, Recorder};
use fpv_radio::{Live, LiveConfig, RadioState, ScanResult};

use crate::settings::Settings;

/// No new picture for this long: show NO SIGNAL.
const STALE: Duration = Duration::from_millis(250);
/// Messages stay up this long.
const TOAST: Duration = Duration::from_secs(6);

const GREEN: Color32 = Color32::from_rgb(120, 255, 140);
const RED: Color32 = Color32::from_rgb(255, 70, 60);
const AMBER: Color32 = Color32::from_rgb(255, 180, 60);

/// The picture as the decoder builds it, row by row, and which rows changed since the last upload.
#[derive(Default)]
struct Latest {
    rgba: Vec<u8>,
    width: usize,
    height: usize,
    /// Rows written since the last upload (y0 >= y1: none).
    dirty: (usize, usize),
    /// When the newest row came.
    at: Option<Instant>,
    /// Whole pictures finished (for the fps readout).
    fields: u64,
    /// A repaint was asked for since the window last took rows (so the decoder asks once a frame, not for every
    /// batch of rows: thousands a second, each taking egui's lock).
    asked: bool,
}

pub struct Options {
    /// None: the channel used last time.
    pub channel: Option<Channel>,
    pub gain_db: u32,
    pub fullscreen: bool,
    pub vsync: bool,
    /// Quit after this many seconds of streaming, logging the banks lost (a timed test of the window).
    pub seconds: Option<u64>,
    /// Decode as usual but never send the picture to the graphics card (a test: is it the drawing?).
    pub no_video: bool,
}

struct App {
    live: Live,
    latest: Arc<Mutex<Latest>>,
    /// The recording, shared with the decoder's picture callback.
    rec: Arc<Mutex<Option<Recorder>>>,
    settings: Settings,
    tex: Option<egui::TextureHandle>,
    shown_at: Option<Instant>,
    /// Newest row finished -> handed to the GPU, averaged (ms).
    age_ms: f32,
    /// Rows uploaded per repaint, averaged.
    rows_per_upload: f32,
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
    let init = Init {
        settings,
        channel,
        gain_db: o.gain_db,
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
    wgpu.surface = eframe::egui_wgpu::SurfaceConfig {
        present_mode: if init.vsync {
            eframe::wgpu::PresentMode::AutoVsync
        } else {
            eframe::wgpu::PresentMode::AutoNoVsync
        },
        desired_maximum_frame_latency: Some(1),
    };
    // FPV_RENDERER=glow: OpenGL instead of wgpu (a comparison on Windows' graphics drivers)
    let glow = std::env::var("FPV_RENDERER").is_ok_and(|v| v.eq_ignore_ascii_case("glow"));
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
        Box::new(move |cc| Ok(Box::new(make_app(cc.egui_ctx.clone(), init)))),
    )
    .map_err(|e| anyhow::anyhow!("window: {e}"))
}

/// Starts the radio and builds the app; `ctx` is asked to repaint as picture rows come.
fn make_app(ctx: egui::Context, i: Init) -> App {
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
    let rec: Arc<Mutex<Option<Recorder>>> = Arc::new(Mutex::new(None));
    // each finished picture: counted, and recorded if a recording is on
    let (frame_latest, frame_rec) = (latest.clone(), rec.clone());
    let on_frame = Arc::new(move |f: &Frame| {
        frame_latest.lock().unwrap().fields += 1;
        if let Some(r) = frame_rec.lock().unwrap().as_mut() {
            r.push(f.data, f.width, f.height);
        }
    });
    // each finished row goes straight into the shared picture; the next repaint uploads the new rows
    let lines_latest = latest.clone();
    let on_lines = Arc::new(move |li: &Lines| {
        let ask = {
            let mut l = lines_latest.lock().unwrap();
            let rowb = li.width * 4;
            if l.rgba.len() != li.data.len() || l.width != li.width {
                l.rgba = li.data.to_vec();
                (l.width, l.height) = (li.width, li.height);
                l.dirty = (0, li.height);
            } else {
                l.rgba[li.y0 * rowb..li.y1 * rowb]
                    .copy_from_slice(&li.data[li.y0 * rowb..li.y1 * rowb]);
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
            decoder: DecoderOpts {
                repair: true,
                smooth_lines: true,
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
    App {
        live,
        latest,
        rec,
        settings,
        tex: None,
        shown_at: None,
        age_ms: 0.0,
        rows_per_upload: 0.0,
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
    }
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
        self.rec.lock().unwrap().is_some()
    }

    fn toggle_record(&mut self) {
        let mut rec = self.rec.lock().unwrap();
        if let Some(r) = rec.take() {
            drop(rec);
            let st = r.stop();
            let file = st.file.as_ref().map_or(String::new(), |p| {
                p.file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_default()
            });
            self.say(format!("Saved {file} ({})", gb(st.bytes)), GREEN);
            return;
        }
        match Recorder::start(
            &self.settings.record_dir,
            &self.channel.to_string(),
            self.settings.quality,
        ) {
            Ok(r) => {
                *rec = Some(r);
                drop(rec);
                self.say(
                    format!("Recording to {}", self.settings.record_dir.display()),
                    GREEN,
                );
            }
            Err(e) => {
                drop(rec);
                self.say(format!("Cannot record: {e}"), RED);
            }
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
        l.dirty = (0, 0);
        let age = l.at.map_or(0.0, |t| t.elapsed().as_secs_f32() * 1000.0);
        self.shown_at = l.at;
        drop(l);
        let avg = |a: f32, x: f32| if a == 0.0 { x } else { 0.95 * a + 0.05 * x };
        self.age_ms = avg(self.age_ms, age);
        self.rows_per_upload = avg(self.rows_per_upload, (y1 - y0) as f32);
        if self.no_video {
            return;
        }
        match &mut self.tex {
            Some(t) if !whole => t.set_partial(pos, img, TextureOptions::LINEAR),
            Some(t) => t.set(img, TextureOptions::LINEAR),
            None => self.tex = Some(ctx.load_texture("video", img, TextureOptions::LINEAR)),
        }
        self.count_fields(fields);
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
                        });
                    });
            });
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
    fn frame_logic(&mut self, ctx: &egui::Context) {
        let (f, esc, h, up, down, left, right, q, r, s, a) = ctx.input(|i| {
            (
                i.key_pressed(Key::F) || i.key_pressed(Key::F11),
                i.key_pressed(Key::Escape),
                i.key_pressed(Key::H),
                i.key_pressed(Key::ArrowUp),
                i.key_pressed(Key::ArrowDown),
                i.key_pressed(Key::ArrowLeft),
                i.key_pressed(Key::ArrowRight),
                i.key_pressed(Key::Q),
                i.key_pressed(Key::R),
                i.key_pressed(Key::S),
                i.key_pressed(Key::A),
            )
        });
        if esc && self.scan_open {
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
            match rec.as_ref().map(|r| r.stats()) {
                Some(s) if !s.running => {
                    let r = rec.take().unwrap();
                    drop(rec);
                    Some((r.stop(), s.error))
                }
                _ => None,
            }
        };
        if let Some((st, err)) = stopped {
            self.say(
                format!(
                    "Recording stopped: {} ({} saved)",
                    err.unwrap_or_else(|| "unknown error".into()),
                    gb(st.bytes)
                ),
                RED,
            );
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

        if self.log_t.elapsed() >= Duration::from_secs(10) {
            self.log_t = Instant::now();
            let st = self.live.status();
            log::info!(
                "live: {:?} {} lock {:.2} colour {} | {:.0} fps, line age {:.2} ms, {:.0} rows/repaint | {:.1} dBFS, carrier {:+.2} MHz | banks {} drops {} queue {} filled {} restarts {} | DSP load {:.0}% | chip thermal {} (start {}), signal recoveries {}",
                st.state,
                st.std_name,
                st.decoder.lock_recent,
                st.decoder.colour,
                self.fps,
                self.age_ms,
                self.rows_per_upload,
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
                st.recoveries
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
            if let Some(t) = &self.tex {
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
                    t.id(),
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
            if let Some(r) = self.rec.lock().unwrap().as_ref() {
                let s = r.stats();
                let blink = (r.elapsed().as_millis() / 500) % 2 == 0;
                let text = format!(
                    "{} REC {}  {}  {}{}",
                    if blink { "⏺" } else { " " },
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
                let text = format!(
                    "{} {} MHz   chip {} MHz{}   gain {} dB\n{} {}  colour {}  {:.0} fps  line age {:.1} ms\nsignal {:.1} dBFS  drops {} (queue {})  restarts {}\nR record  S scan  A auto tune  F full screen  H hide  ↑↓ channel  ←→ band  Q quit",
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
                    self.age_ms,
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
        }
        if self.overlay {
            self.control_bar(&ctx, scanning);
        }
        if self.scan_open {
            self.scan_panel(&ctx, &st);
        }
    }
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
        if let Some(r) = self.rec.lock().unwrap().take() {
            let _ = r.stop();
        }
    }
}
