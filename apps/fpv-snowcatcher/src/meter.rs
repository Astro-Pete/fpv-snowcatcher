//! The signal meter (signal to noise, with its last 30 seconds), the low-signal alarm, and the spectrum views.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use eframe::egui::{self, Align2, Color32, FontId, Pos2, Rect, Stroke, Vec2};
use fpv_dsp::channels::Channel;
use fpv_radio::LiveSpectrum;

/// Signal to noise (dB) at which the picture starts to sparkle (amber) and is about to break up (red): measured
/// on a capture with noise added (lock held to ~10 dB, gone below ~5).
pub const GOOD_DB: f32 = 15.0;
pub const DEFAULT_ALARM_DB: f32 = 9.0;
/// The meter's full scale.
const TOP_DB: f32 = 40.0;
/// The history kept and how often it is sampled.
const HISTORY: Duration = Duration::from_secs(30);
const SAMPLE: Duration = Duration::from_millis(200);
/// The alarm arms once the signal has been this far above its level for ARM_FOR, sounds once a second while it
/// is below for more than TRIGGER_AFTER, at most MAX_BEEPS times until the signal is good again.
const ARM_MARGIN_DB: f32 = 3.0;
const ARM_FOR: Duration = Duration::from_secs(2);
const TRIGGER_AFTER: Duration = Duration::from_millis(300);
const BEEP_EVERY: Duration = Duration::from_secs(1);
const MAX_BEEPS: u32 = 10;

const GREEN: Color32 = Color32::from_rgb(80, 220, 120);
const AMBER: Color32 = Color32::from_rgb(255, 180, 60);
const RED: Color32 = Color32::from_rgb(255, 70, 60);

fn colour_for(db: f32, alarm_db: f32) -> Color32 {
    if db >= GOOD_DB.max(alarm_db + 3.0) {
        GREEN
    } else if db >= alarm_db {
        AMBER
    } else {
        RED
    }
}

#[derive(Default)]
pub struct Meter {
    history: VecDeque<(Instant, f32)>,
    t_sample: Option<Instant>,
    armed: bool,
    good_since: Option<Instant>,
    weak_since: Option<Instant>,
    beeps: u32,
    last_beep: Option<Instant>,
    /// The alarm is sounding (for the window's warning).
    pub sounding: bool,
}

impl Meter {
    /// Once a frame: records the history and runs the alarm. `snr`: None when there is no carrier; `streaming`:
    /// the radio is receiving (a lost signal while streaming counts as weak, a stopped radio doesn't).
    pub fn update(&mut self, snr: Option<f32>, streaming: bool, alarm_on: bool, alarm_db: f32) {
        self.update_at(Instant::now(), snr, streaming, alarm_on, alarm_db);
    }

    /// As `update`, at `now`; returns whether it beeped.
    fn update_at(
        &mut self,
        now: Instant,
        snr: Option<f32>,
        streaming: bool,
        alarm_on: bool,
        alarm_db: f32,
    ) -> bool {
        if self.t_sample.is_none_or(|t| now - t >= SAMPLE) {
            self.t_sample = Some(now);
            self.history.push_back((now, snr.unwrap_or(0.0)));
            while self
                .history
                .front()
                .is_some_and(|&(t, _)| now - t > HISTORY)
            {
                self.history.pop_front();
            }
        }
        let level = snr.unwrap_or(0.0);
        // arming: a good signal for a moment
        if level >= alarm_db + ARM_MARGIN_DB {
            let since = *self.good_since.get_or_insert(now);
            if now - since >= ARM_FOR {
                if !self.armed {
                    log::info!("signal alarm armed ({alarm_db:.0} dB)");
                }
                self.armed = true;
                self.beeps = 0;
            }
        } else {
            self.good_since = None;
        }
        let weak = streaming && level < alarm_db;
        if !weak {
            self.weak_since = None;
            self.sounding = false;
            return false;
        }
        let since = *self.weak_since.get_or_insert(now);
        if !(alarm_on && self.armed) || now - since < TRIGGER_AFTER {
            return false;
        }
        if self.beeps >= MAX_BEEPS {
            // gone quiet until the signal is good again
            self.sounding = false;
            self.armed = false;
            return false;
        }
        self.sounding = true;
        if self.last_beep.is_none_or(|t| now - t >= BEEP_EVERY) {
            self.last_beep = Some(now);
            if self.beeps == 0 {
                log::warn!("signal alarm: signal to noise {level:.1} dB (under {alarm_db:.0})");
            }
            self.beeps += 1;
            #[cfg(not(test))]
            beep();
            return true;
        }
        false
    }

    /// The meter: a bar with the figure, and the last 30 seconds under it.
    pub fn draw(&self, p: &egui::Painter, rect: Rect, snr: Option<f32>, alarm_db: f32) {
        p.rect_filled(rect.expand(6.0), 6.0, Color32::from_black_alpha(150));
        let bar = Rect::from_min_size(rect.min, Vec2::new(rect.width(), 12.0));
        p.rect_filled(bar, 3.0, Color32::from_gray(45));
        let level = snr.unwrap_or(0.0);
        let frac = (level / TOP_DB).clamp(0.0, 1.0);
        let fill = Rect::from_min_size(bar.min, Vec2::new(bar.width() * frac, bar.height()));
        p.rect_filled(fill, 3.0, colour_for(level, alarm_db));
        // the alarm level
        let ax = bar.min.x + bar.width() * (alarm_db / TOP_DB).clamp(0.0, 1.0);
        p.line_segment(
            [
                Pos2::new(ax, bar.min.y - 2.0),
                Pos2::new(ax, bar.max.y + 2.0),
            ],
            Stroke::new(1.5, Color32::WHITE),
        );
        let label = match snr {
            Some(s) => format!("signal {s:.0} dB"),
            None => "no signal".to_string(),
        };
        p.text(
            Pos2::new(bar.center().x, bar.max.y + 2.0),
            Align2::CENTER_TOP,
            label,
            FontId::proportional(13.0),
            Color32::WHITE,
        );
        // history
        let h = Rect::from_min_max(Pos2::new(rect.min.x, bar.max.y + 18.0), rect.max);
        if h.height() < 8.0 || self.history.len() < 2 {
            return;
        }
        let now = Instant::now();
        let x = |t: Instant| {
            h.max.x - h.width() * ((now - t).as_secs_f32() / HISTORY.as_secs_f32()).min(1.0)
        };
        let y = |d: f32| h.max.y - h.height() * (d / TOP_DB).clamp(0.0, 1.0);
        p.line_segment(
            [
                Pos2::new(h.min.x, y(alarm_db)),
                Pos2::new(h.max.x, y(alarm_db)),
            ],
            Stroke::new(1.0, Color32::from_white_alpha(70)),
        );
        for w in self.history.iter().collect::<Vec<_>>().windows(2) {
            let (a, b) = (w[0], w[1]);
            p.line_segment(
                [Pos2::new(x(a.0), y(a.1)), Pos2::new(x(b.0), y(b.1))],
                Stroke::new(1.5, colour_for(b.1, alarm_db)),
            );
        }
    }
}

/// The system's alert sound.
pub fn beep() {
    #[cfg(target_os = "macos")]
    {
        #[link(name = "AppKit", kind = "framework")]
        unsafe extern "C" {
            fn NSBeep();
        }
        unsafe { NSBeep() };
    }
    #[cfg(windows)]
    unsafe {
        windows_sys::Win32::System::Diagnostics::Debug::MessageBeep(
            windows_sys::Win32::UI::WindowsAndMessaging::MB_ICONEXCLAMATION,
        );
    }
    // Linux: the desktop's warning sound where libcanberra's player is installed (Ubuntu, most desktops);
    // silently nothing where it is not
    #[cfg(target_os = "linux")]
    {
        let _ = std::process::Command::new("canberra-gtk-play")
            .args(["--id=dialog-warning", "--description=FPV_Snowcatcher"])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .map(|mut c| std::thread::spawn(move || c.wait()));
    }
}

/// Lays out a plot: frequency (MHz) across, dB up, with a grid. Returns the area inside the axes.
fn axes(
    p: &egui::Painter,
    rect: Rect,
    (f0, f1, f_step): (f32, f32, f32),
    (d0, d1, d_step): (f32, f32, f32),
    d_label: &str,
) -> Rect {
    let plot = Rect::from_min_max(
        rect.min + Vec2::new(44.0, 6.0),
        rect.max - Vec2::new(8.0, 22.0),
    );
    p.rect_filled(plot, 2.0, Color32::from_gray(18));
    let grid = Stroke::new(1.0, Color32::from_gray(45));
    let small = FontId::proportional(11.0);
    let mut f = (f0 / f_step).ceil() * f_step;
    while f <= f1 {
        let x = plot.min.x + plot.width() * (f - f0) / (f1 - f0);
        p.line_segment([Pos2::new(x, plot.min.y), Pos2::new(x, plot.max.y)], grid);
        p.text(
            Pos2::new(x, plot.max.y + 3.0),
            Align2::CENTER_TOP,
            format!("{f:.0}"),
            small.clone(),
            Color32::GRAY,
        );
        f += f_step;
    }
    let mut d = (d0 / d_step).ceil() * d_step;
    while d <= d1 {
        let y = plot.max.y - plot.height() * (d - d0) / (d1 - d0);
        p.line_segment([Pos2::new(plot.min.x, y), Pos2::new(plot.max.x, y)], grid);
        p.text(
            Pos2::new(plot.min.x - 4.0, y),
            Align2::RIGHT_CENTER,
            format!("{d:.0}"),
            small.clone(),
            Color32::GRAY,
        );
        d += d_step;
    }
    p.text(
        Pos2::new(rect.min.x, rect.min.y),
        Align2::LEFT_TOP,
        d_label,
        small,
        Color32::GRAY,
    );
    plot
}

/// Marks a channel on a plot: a dashed line and its name, highlighted if it is the one tuned.
fn mark_channel(p: &egui::Painter, plot: Rect, x: f32, name: &str, tuned: bool, row: usize) {
    let c = if tuned {
        Color32::from_rgb(255, 215, 0)
    } else {
        Color32::from_rgb(120, 160, 255)
    };
    let s = Stroke::new(if tuned { 2.0 } else { 1.0 }, c.gamma_multiply(0.7));
    p.extend(egui::Shape::dashed_line(
        &[Pos2::new(x, plot.min.y), Pos2::new(x, plot.max.y)],
        s,
        4.0,
        4.0,
    ));
    p.text(
        Pos2::new(x + 2.0, plot.min.y + 2.0 + 13.0 * row as f32),
        Align2::LEFT_TOP,
        name,
        FontId::proportional(11.0),
        c,
    );
}

/// The live view: what the adapter sees now, the channels in view marked.
pub fn live_plot(ui: &mut egui::Ui, sp: &LiveSpectrum, tuned: Channel) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(640.0, 260.0), egui::Sense::hover());
    let p = ui.painter_at(rect);
    let half = (sp.fs / 2e6) as f32;
    let c = sp.centre_mhz as f32;
    let (f0, f1) = (c - half, c + half);
    let mut sorted = sp.db.clone();
    sorted.sort_unstable_by(f32::total_cmp);
    let floor = sorted.get(sorted.len() / 5).copied().unwrap_or(-80.0);
    let top = sorted.last().copied().unwrap_or(0.0);
    let d0 = (floor / 10.0).floor() * 10.0 - 10.0;
    let d1 = ((top / 10.0).ceil() * 10.0 + 5.0).max(d0 + 30.0);
    let plot = axes(&p, rect, (f0, f1, 5.0), (d0, d1, 10.0), "dB (full scale 0)");
    let x = |mhz: f32| plot.min.x + plot.width() * (mhz - f0) / (f1 - f0);
    let y = |d: f32| plot.max.y - plot.height() * ((d - d0) / (d1 - d0)).clamp(0.0, 1.0);
    let mut row = 0;
    for ch in Channel::all() {
        let f = f32::from(ch.mhz());
        if f > f0 + 0.5 && f < f1 - 0.5 {
            mark_channel(&p, plot, x(f), &ch.to_string(), ch == tuned, row % 3);
            row += 1;
        }
    }
    let n = sp.db.len();
    let pts: Vec<Pos2> = sp
        .db
        .iter()
        .enumerate()
        .map(|(k, &d)| Pos2::new(x(f0 + (f1 - f0) * k as f32 / n as f32), y(d)))
        .collect();
    let mut fill = pts.clone();
    fill.push(Pos2::new(plot.max.x, plot.max.y));
    fill.push(Pos2::new(plot.min.x, plot.max.y));
    p.add(egui::Shape::line(pts, Stroke::new(1.5, GREEN)));
    if let Some(cr) = sp.carrier_hz {
        let fx = x(c + (cr / 1e6) as f32);
        let b = plot.max.y - 2.0;
        p.add(egui::Shape::convex_polygon(
            vec![
                Pos2::new(fx, b - 8.0),
                Pos2::new(fx - 5.0, b),
                Pos2::new(fx + 5.0, b),
            ],
            Color32::WHITE,
            Stroke::NONE,
        ));
        p.text(
            Pos2::new(fx + 8.0, b),
            Align2::LEFT_BOTTOM,
            "video",
            FontId::proportional(11.0),
            Color32::WHITE,
        );
    }
    p.text(
        Pos2::new(plot.max.x - 4.0, plot.min.y + 2.0),
        Align2::RIGHT_TOP,
        format!("{f0:.0}–{f1:.0} MHz"),
        FontId::proportional(11.0),
        Color32::GRAY,
    );
}

/// The band view: the whole band from the last scan, in dB above the noise floor, peaks named.
pub fn band_plot(ui: &mut egui::Ui, band: &[(f32, f32)], tuned: Channel) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(640.0, 260.0), egui::Sense::hover());
    let p = ui.painter_at(rect);
    let (f0, f1) = (
        band.first().map_or(5630.0, |b| b.0),
        band.last().map_or(5960.0, |b| b.0),
    );
    let top = band
        .iter()
        .filter(|b| !b.1.is_nan())
        .map(|b| b.1)
        .fold(0.0f32, f32::max);
    let d1 = ((top / 10.0).ceil() * 10.0).max(30.0);
    let plot = axes(
        &p,
        rect,
        (f0, f1, 25.0),
        (0.0, d1, 10.0),
        "dB above the noise",
    );
    let x = |mhz: f32| plot.min.x + plot.width() * (mhz - f0) / (f1 - f0);
    let y = |d: f32| plot.max.y - plot.height() * (d / d1).clamp(0.0, 1.0);
    mark_channel(
        &p,
        plot,
        x(f32::from(tuned.mhz())),
        &tuned.to_string(),
        true,
        0,
    );
    // the trace, broken where no step looked
    let mut run: Vec<Pos2> = Vec::new();
    let flush = |run: &mut Vec<Pos2>| {
        if run.len() > 1 {
            p.add(egui::Shape::line(
                std::mem::take(run),
                Stroke::new(1.5, GREEN),
            ));
        }
        run.clear();
    };
    for &(f, d) in band {
        if d.is_nan() {
            flush(&mut run);
        } else {
            run.push(Pos2::new(x(f), y(d.max(0.0))));
        }
    }
    flush(&mut run);
    // name the peaks: the strongest point within 10 MHz, at least 8 dB up, labelled with the nearest channel
    let mut named: Vec<f32> = Vec::new();
    let mut peaks: Vec<(f32, f32)> = band.iter().copied().filter(|b| b.1 >= 8.0).collect();
    peaks.sort_unstable_by(|a, b| b.1.total_cmp(&a.1));
    for (f, d) in peaks {
        if named.iter().any(|&g| (g - f).abs() < 10.0) || named.len() >= 8 {
            continue;
        }
        named.push(f);
        let name = fpv_dsp::spectrum::nearest_channel(f64::from(f), 3.0)
            .map_or(format!("{f:.0}"), |c| c.to_string());
        p.text(
            Pos2::new(x(f), y(d) - 2.0),
            Align2::CENTER_BOTTOM,
            name,
            FontId::proportional(11.0),
            Color32::WHITE,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Feeds a signal level for `secs` at 20 updates a second; returns the beeps.
    fn feed(m: &mut Meter, t: &mut Instant, secs: f32, snr: Option<f32>, on: bool) -> u32 {
        let mut n = 0;
        for _ in 0..(secs * 20.0) as usize {
            *t += Duration::from_millis(50);
            n += u32::from(m.update_at(*t, snr, true, on, 9.0));
        }
        n
    }

    #[test]
    fn alarm_needs_a_good_signal_first_then_beeps_ten_times() {
        let mut m = Meter::default();
        let mut t = Instant::now();
        // weak from the start (quad still far, or switched on late): no alarm
        assert_eq!(feed(&mut m, &mut t, 3.0, Some(5.0), true), 0);
        // good for 3 s arms it; then weak: a beep a second, ten at most
        assert_eq!(feed(&mut m, &mut t, 3.0, Some(25.0), true), 0);
        assert_eq!(feed(&mut m, &mut t, 5.0, Some(6.0), true), 5);
        assert!(m.sounding);
        assert_eq!(feed(&mut m, &mut t, 20.0, None, true), 5);
        assert!(!m.sounding);
        // good again: armed again
        assert_eq!(feed(&mut m, &mut t, 3.0, Some(20.0), true), 0);
        assert_eq!(feed(&mut m, &mut t, 1.0, Some(4.0), true), 1);
        // switched off in the settings: silent
        let mut m = Meter::default();
        feed(&mut m, &mut t, 3.0, Some(25.0), false);
        assert_eq!(feed(&mut m, &mut t, 3.0, Some(4.0), false), 0);
    }
}
