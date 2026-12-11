//! The app's window on Windows: egui on winit, painted with [`Painter`] (Direct3D 11). Frames go up when egui asks
//! for a repaint (new picture rows ask at once), at most once a display refresh unless `paced` is off, and each is
//! presented without waiting for the display, as in PlayRX's low-latency window.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use egui::{ViewportBuilder, ViewportEvent, ViewportId, ViewportInfo};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Threading::WaitForSingleObjectEx;
use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use winit::window::{Window, WindowId};

use crate::painter::{Painter, buffer_for};

/// What the window runs each frame: the app's logic, then its UI over the whole window.
pub trait FrameApp {
    fn logic(&mut self, ctx: &egui::Context);
    fn ui(&mut self, ui: &mut egui::Ui);
}

type Make = Box<dyn FnOnce(egui::Context) -> Box<dyn FrameApp>>;

struct Running {
    window: Arc<Window>,
    state: egui_winit::State,
    painter: Painter,
    app: Box<dyn FrameApp>,
    info: ViewportInfo,
}

struct Host {
    ctx: egui::Context,
    viewport: ViewportBuilder,
    make: Option<Make>,
    run: Option<Running>,
    /// The earliest repaint egui asked for.
    due: Arc<Mutex<Option<Instant>>>,
    period: Duration,
    paced: bool,
    last: Instant,
    error: Option<anyhow::Error>,
}

/// Run the window until it closes. `make` builds the app once the window and Direct3D are up; if they cannot be
/// made, `make` is never called and the error comes back (`Err` with the app not started).
pub fn run_egui(
    viewport: ViewportBuilder,
    paced: bool,
    make: impl FnOnce(egui::Context) -> Box<dyn FrameApp> + 'static,
) -> Result<()> {
    let event_loop = EventLoop::<()>::with_user_event()
        .build()
        .context("event loop")?;
    let proxy: EventLoopProxy<()> = event_loop.create_proxy();
    let ctx = egui::Context::default();
    let due: Arc<Mutex<Option<Instant>>> = Arc::new(Mutex::new(None));
    {
        let due = due.clone();
        ctx.set_request_repaint_callback(move |info| {
            let at = Instant::now() + info.delay;
            let mut d = due.lock().unwrap();
            if d.is_none_or(|x| at < x) {
                *d = Some(at);
                drop(d);
                let _ = proxy.send_event(());
            }
        });
    }
    let mut host = Host {
        ctx,
        viewport,
        make: Some(Box::new(make)),
        run: None,
        due,
        period: Duration::from_micros(16_667),
        paced,
        last: Instant::now(),
        error: None,
    };
    event_loop.run_app(&mut host).context("event loop")?;
    // the app (and the radio with it) stops here, before the window's graphics go
    drop(host.run.take());
    host.error.map_or(Ok(()), Err)
}

impl Host {
    fn start(&mut self, el: &ActiveEventLoop) -> Result<()> {
        let window = Arc::new(egui_winit::create_window(&self.ctx, el, &self.viewport)?);
        let hwnd = match window.window_handle()?.as_raw() {
            RawWindowHandle::Win32(h) => HWND(h.hwnd.get() as *mut _),
            _ => anyhow::bail!("not a Win32 window"),
        };
        let size = window.inner_size();
        let [bw, bh] = buffer_for(size.width, size.height);
        let painter = Painter::new(hwnd, bw, bh)?;
        if let Some(m) = window.current_monitor()
            && let Some(mhz) = m.refresh_rate_millihertz()
            && mhz >= 20_000
        {
            self.period = Duration::from_nanos(1_000_000_000_000 / u64::from(mhz));
        }
        log::info!(
            "window: {} x {} px (drawn at {bw} x {bh}), display {:.1} Hz, {}",
            size.width,
            size.height,
            1.0 / self.period.as_secs_f64(),
            if self.paced {
                "one frame a refresh"
            } else {
                "a frame for every repaint"
            }
        );
        let state = egui_winit::State::new(
            self.ctx.clone(),
            ViewportId::ROOT,
            &window,
            Some(window.scale_factor() as f32),
            None,
            Some(painter.max_texture_side()),
        );
        let mut info = ViewportInfo::default();
        egui_winit::update_viewport_info(&mut info, &self.ctx, &window, true);
        let app = (self.make.take().context("started twice")?)(self.ctx.clone());
        self.run = Some(Running {
            window,
            state,
            painter,
            app,
            info,
        });
        *self.due.lock().unwrap() = Some(Instant::now());
        Ok(())
    }

    fn frame(&mut self, el: &ActiveEventLoop) -> Result<()> {
        let Some(r) = self.run.as_mut() else {
            return Ok(());
        };
        // a free place in the swap chain (at most one frame queued)
        unsafe { WaitForSingleObjectEx(r.painter.wait, 100, true) };
        *self.due.lock().unwrap() = None;
        egui_winit::update_viewport_info(&mut r.info, &self.ctx, &r.window, false);
        let mut input = r.state.take_egui_input(&r.window);
        input.viewports = std::iter::once((ViewportId::ROOT, r.info.clone())).collect();
        let app = &mut r.app;
        let out = self.ctx.run_ui(input, |ui| {
            app.logic(ui.ctx());
            app.ui(ui);
        });
        r.state
            .handle_platform_output(&r.window, out.platform_output);
        for (id, deltas) in &out.textures_delta.set {
            for d in deltas {
                r.painter.set_texture(*id, d)?;
            }
        }
        let prims = self.ctx.tessellate(out.shapes, out.pixels_per_point);
        let ws = r.window.inner_size();
        r.painter
            .paint(&prims, out.pixels_per_point, [ws.width, ws.height])?;
        for id in &out.textures_delta.free {
            r.painter.free_texture(*id);
        }
        self.last = Instant::now();
        r.info.events.clear();
        if let Some(vo) = out.viewport_output.get(&ViewportId::ROOT) {
            let mut actions = Vec::new();
            egui_winit::process_viewport_commands(
                &self.ctx,
                &mut r.info,
                vo.commands.iter().cloned(),
                &r.window,
                &mut actions,
            );
            if r.info.events.contains(&ViewportEvent::Close) {
                el.exit();
            }
        }
        Ok(())
    }

    fn fail(&mut self, el: &ActiveEventLoop, e: anyhow::Error) {
        log::error!("window: {e:#}");
        self.error = Some(e);
        el.exit();
    }
}

impl ApplicationHandler for Host {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        if self.run.is_none()
            && self.make.is_some()
            && let Err(e) = self.start(el)
        {
            self.fail(el, e);
        }
    }

    fn user_event(&mut self, _el: &ActiveEventLoop, _event: ()) {}

    fn window_event(&mut self, el: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        let Some(r) = self.run.as_mut() else {
            return;
        };
        match &event {
            WindowEvent::CloseRequested => {
                // one more frame so the app sees the close (and arms its exit watchdog), then out
                r.info.events.push(ViewportEvent::Close);
                if let Err(e) = self.frame(el) {
                    log::warn!("window: last frame: {e:#}");
                }
                el.exit();
                return;
            }
            WindowEvent::RedrawRequested => {
                if let Err(e) = self.frame(el) {
                    self.fail(el, e);
                }
                return;
            }
            WindowEvent::Resized(s) if s.width == 0 || s.height == 0 => {} // minimised
            WindowEvent::Resized(s) => {
                let [bw, bh] = buffer_for(s.width, s.height);
                if bw != r.painter.buffer_size()[0] || bh != r.painter.buffer_size()[1] {
                    log::info!(
                        "window: {} x {} px (drawn at {bw} x {bh})",
                        s.width,
                        s.height
                    );
                }
                if let Err(e) = r.painter.resize(bw, bh) {
                    self.fail(el, e);
                    return;
                }
                *self.due.lock().unwrap() = Some(Instant::now());
            }
            _ => {}
        }
        let resp = r.state.on_window_event(&r.window, &event);
        if resp.repaint {
            *self.due.lock().unwrap() = Some(Instant::now());
        }
    }

    fn about_to_wait(&mut self, el: &ActiveEventLoop) {
        let Some(r) = self.run.as_ref() else {
            return;
        };
        let Some(due) = *self.due.lock().unwrap() else {
            el.set_control_flow(ControlFlow::Wait);
            return;
        };
        let due = if self.paced {
            due.max(self.last + self.period)
        } else {
            due
        };
        if Instant::now() >= due {
            r.window.request_redraw();
            el.set_control_flow(ControlFlow::Wait);
        } else {
            el.set_control_flow(ControlFlow::WaitUntil(due));
        }
    }
}
