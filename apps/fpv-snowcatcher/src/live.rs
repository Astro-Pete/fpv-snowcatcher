//! `fpv-snowcatcher live`: the live view. Full screen on any display, a hideable overlay, keyboard control.
//!
//! Keys: F or F11 full screen, Esc leave full screen, H overlay, Up / Down channel, Left / Right band, Q quit.
//!
//! Each picture row goes to the GPU as soon as it is decoded (the rows below it still show the previous field), and
//! the window is repainted at once with one frame queued at the display: what is on screen is at most about one
//! display refresh behind the radio, not a whole field. When no new picture has come for a while, or the radio is
//! restarting, the picture is dimmed behind a large warning so that a stall never looks like a frozen scene.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::Result;
use eframe::egui::{self, Align2, Color32, FontId, Key, Pos2, Rect, TextureOptions, Vec2};
use fpv_dsp::channels::{Band, Channel};
use fpv_dsp::decoder::{DecoderOpts, Frame, Lines};
use fpv_dsp::frontend::FrontEndOpts;
use fpv_radio::{Live, LiveConfig, RadioState};

/// No new picture for this long: show NO SIGNAL.
const STALE: Duration = Duration::from_millis(250);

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
}

pub struct Options {
    pub channel: Channel,
    pub gain_db: u32,
    pub fullscreen: bool,
    pub vsync: bool,
}

struct App {
    live: Live,
    latest: Arc<Mutex<Latest>>,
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
}

pub fn run(o: Options) -> Result<()> {
    let viewport = egui::ViewportBuilder::default()
        .with_title("FPV_Snowcatcher")
        .with_inner_size([960.0, 720.0])
        .with_fullscreen(o.fullscreen);
    let mut wgpu = eframe::egui_wgpu::WgpuConfiguration::default();
    wgpu.surface = eframe::egui_wgpu::SurfaceConfig {
        present_mode: if o.vsync {
            eframe::wgpu::PresentMode::AutoVsync
        } else {
            eframe::wgpu::PresentMode::AutoNoVsync
        },
        desired_maximum_frame_latency: Some(1),
    };
    let native = eframe::NativeOptions {
        viewport,
        renderer: eframe::Renderer::Wgpu,
        wgpu_options: wgpu,
        ..Default::default()
    };
    let (channel, gain_db, fullscreen) = (o.channel, o.gain_db, o.fullscreen);
    eframe::run_native(
        "fpv-snowcatcher",
        native,
        Box::new(move |cc| {
            let latest = Arc::new(Mutex::new(Latest::default()));
            let ctx = cc.egui_ctx.clone();
            let frame_latest = latest.clone();
            let on_frame = Arc::new(move |_: &Frame| frame_latest.lock().unwrap().fields += 1);
            // each finished row goes straight into the shared picture; the next repaint uploads the new rows
            let lines_latest = latest.clone();
            let on_lines = Arc::new(move |li: &Lines| {
                {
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
                }
                ctx.request_repaint();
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
            Ok(Box::new(App {
                live,
                latest,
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
            }))
        }),
    )
    .map_err(|e| anyhow::anyhow!("window: {e}"))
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
    }

    fn upload(&mut self, ctx: &egui::Context) {
        let mut l = self.latest.lock().unwrap();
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
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let (f, esc, h, up, down, left, right, q) = ctx.input(|i| {
            (
                i.key_pressed(Key::F) || i.key_pressed(Key::F11),
                i.key_pressed(Key::Escape),
                i.key_pressed(Key::H),
                i.key_pressed(Key::ArrowUp),
                i.key_pressed(Key::ArrowDown),
                i.key_pressed(Key::ArrowLeft),
                i.key_pressed(Key::ArrowRight),
                i.key_pressed(Key::Q),
            )
        });
        if f || (esc && self.fullscreen) {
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
        if q {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        self.upload(ctx);
        if self.log_t.elapsed() >= Duration::from_secs(2) {
            self.log_t = Instant::now();
            let st = self.live.status();
            log::info!(
                "live: {:?} {} lock {:.2} colour {} | {:.0} fps, line age {:.2} ms, {:.0} rows/repaint | {:.1} dBFS, carrier {:+.2} MHz | banks {} drops {} queue {} restarts {}",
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
                st.restarts
            );
        }
        // status text and the stale check need a repaint now and then even with no pictures
        ctx.request_repaint_after(Duration::from_millis(100));
    }

    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        [0.0, 0.0, 0.0, 1.0]
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let full = ui.max_rect();
        let p = ui.painter();
        p.rect_filled(full, 0.0, Color32::BLACK);
        let st = self.live.status();
        let stale = self.shown_at.is_none_or(|t| t.elapsed() > STALE);
        let live = st.state == RadioState::Streaming && !stale;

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

        if !live {
            let msg = match &st.state {
                RadioState::Streaming => "NO SIGNAL".to_string(),
                RadioState::Restarting(_) => "RESTARTING".to_string(),
                RadioState::Starting(s) => format!("STARTING\n{s}"),
                RadioState::Error(e) => format!("NOT RECEIVING\n{e}"),
            };
            let size = (full.height() / 12.0).clamp(18.0, 72.0);
            p.text(
                full.center(),
                Align2::CENTER_CENTER,
                msg,
                FontId::proportional(size),
                Color32::from_rgb(255, 80, 60),
            );
        }

        if self.overlay {
            let d = &st.decoder;
            let lock = if d.acquiring {
                "searching".to_string()
            } else {
                format!("lock {:.0}%", d.lock_recent * 100.0)
            };
            let text = format!(
                "{} {} MHz   chip {} MHz{}   gain {} dB\n{} {}  colour {}  {:.0} fps  line age {:.1} ms ({:.0} rows/repaint)\nsignal {:.1} dBFS  drops {} (queue {})  restarts {}\nF full screen  H overlay  ↑↓ channel  ←→ band  Q quit",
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
                self.rows_per_upload,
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
            p.text(
                pos,
                Align2::LEFT_TOP,
                text,
                font,
                Color32::from_rgb(120, 255, 140),
            );
        }
    }
}
