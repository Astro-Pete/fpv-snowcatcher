//! The "Find adapters" window: what is plugged in, what each one's chip is, which the app uses, and the user's own
//! adapter IDs.

use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::{Duration, Instant};

use eframe::egui::{self, Align2, Color32, RichText};
use rtl8822b::adapters::LinkSpeed;
use rtl8822b::{Candidate, Verdict};

const GOOD: Color32 = Color32::from_rgb(110, 220, 120);
const WARN: Color32 = Color32::from_rgb(250, 190, 80);
const BAD: Color32 = Color32::from_rgb(240, 120, 110);

pub fn id_text((v, p): (u16, u16)) -> String {
    format!("{v:04x}:{p:04x}")
}

/// What a check found, in words; and whether the adapter can be used.
pub fn verdict_text(c: &Candidate) -> (String, bool) {
    match &c.verdict {
        Verdict::InUse => ("works: in use by this app now".into(), true),
        Verdict::Compatible => (
            match c.speed {
                LinkSpeed::Usb2OrSlower => {
                    "works: RTL8812BU chip (on USB 2 now; the app switches it to USB 3)".into()
                }
                _ => "works: RTL8812BU chip".into(),
            },
            true,
        ),
        Verdict::OtherChip(id) => (
            match rtl8822b::chip_name(*id) {
                Some(n) => format!("cannot be used: {n} chip, not RTL8812BU"),
                None => format!("cannot be used: another chip (id 0x{id:02x}), not RTL8812BU"),
            },
            false,
        ),
        Verdict::NotRealtek => ("cannot be used: not a Realtek Wi-Fi chip".into(), false),
        Verdict::OtherDriver(_) if cfg!(windows) => (
            "cannot check: Windows is using its Wi-Fi driver. If this is the adapter for this app, not the one this \
             PC gets its internet from, close the app and double-click \
             fix-windows-driver.cmd in its folder (user guide, section 4.3)"
                .into(),
            false,
        ),
        Verdict::OtherDriver(_) => (
            "cannot check: this app may not use it yet. If this is the adapter for this app, close the app, open a \
             terminal in its folder and run ./setup-linux.sh, then unplug the adapter and plug it back in"
                .into(),
            false,
        ),
        Verdict::Busy(_) => (
            "cannot check: another program is using it. Close that program, then search again".into(),
            false,
        ),
    }
}

/// What the window asks the app to do.
#[derive(Default)]
pub struct Asked {
    /// The user's IDs changed: save them and look them up from now on.
    pub ids: Option<Vec<String>>,
    /// Open the adapter again (another one was chosen).
    pub reopen: bool,
}

#[derive(Default)]
pub struct AdaptersWindow {
    pub open: bool,
    found: Option<Result<Vec<Candidate>, String>>,
    rx: Option<Receiver<Result<Vec<Candidate>, String>>>,
    /// Search again at this time (after a change of adapter).
    again: Option<Instant>,
    text: String,
    typing: bool,
    note: Option<(bool, String)>,
}

impl AdaptersWindow {
    pub fn show_and_search(&mut self) {
        self.open = true;
        self.note = None;
        self.search();
    }

    /// The ID box has the keyboard.
    pub fn typing(&self) -> bool {
        self.open && self.typing
    }

    fn search(&mut self) {
        if self.rx.is_some() {
            return;
        }
        let (tx, rx) = channel();
        // (asking a device that does not answer takes up to half a second: not in the window's thread)
        std::thread::spawn(move || {
            let _ = tx.send(rtl8822b::check_all().map_err(|e| e.to_string()));
        });
        self.rx = Some(rx);
    }

    /// `busy`: no change of adapter now (recording).
    pub fn ui(&mut self, ctx: &egui::Context, ids: &[String], busy: bool) -> Asked {
        let mut asked = Asked::default();
        if let Some(rx) = &self.rx {
            match rx.try_recv() {
                Ok(r) => {
                    self.found = Some(r);
                    self.rx = None;
                }
                Err(TryRecvError::Disconnected) => self.rx = None,
                Err(TryRecvError::Empty) => ctx.request_repaint_after(Duration::from_millis(100)),
            }
        }
        if self.again.is_some_and(|t| Instant::now() >= t) {
            self.again = None;
            self.search();
        }
        let mut open = self.open;
        egui::Window::new("Find adapters")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_width(460.0)
            .anchor(Align2::CENTER_TOP, [0.0, 90.0])
            .frame(
                egui::Frame::new()
                    .fill(Color32::from_black_alpha(235))
                    .corner_radius(8)
                    .inner_margin(14),
            )
            .show(ctx, |ui| {
                ui.set_width(460.0);
                let now = rtl8822b::in_use();
                match &now {
                    Some(u) => ui.label(format!(
                        "Using {} ({}), {}",
                        u.name,
                        id_text((u.vendor_id, u.product_id)),
                        if u.usb3 { "USB 3" } else { "USB 2" }
                    )),
                    None => ui.label("No adapter in use."),
                };
                ui.label(
                    RichText::new("Any USB Wi-Fi adapter with an RTL8812BU chip works. The app finds one by itself.")
                        .weak(),
                );
                ui.separator();
                match &self.found {
                    None => {
                        ui.label("Searching…");
                    }
                    Some(Err(e)) => {
                        ui.colored_label(BAD, format!("Could not list the USB devices: {e}"));
                    }
                    Some(Ok(v)) if v.is_empty() => {
                        ui.label("No USB Wi-Fi adapter is plugged in.");
                    }
                    Some(Ok(v)) => {
                        for c in v {
                            let id = (c.vendor_id, c.product_id);
                            let using = now
                                .as_ref()
                                .is_some_and(|u| (u.vendor_id, u.product_id) == id);
                            let (text, good) = verdict_text(c);
                            ui.horizontal(|ui| {
                                ui.strong(&c.name);
                                ui.monospace(id_text(id));
                                if good && !using && c.verdict == Verdict::Compatible {
                                    let b = ui.add_enabled(!busy, egui::Button::new("Use this one"));
                                    if b.on_disabled_hover_text("Stop the recording first").clicked() {
                                        let t = id_text(id);
                                        let mut l = vec![t.clone()];
                                        l.extend(ids.iter().filter(|x| **x != t).cloned());
                                        asked.ids = Some(l);
                                        asked.reopen = true;
                                        self.note = Some((true, format!("Changing to {}…", c.name)));
                                        self.again = Some(Instant::now() + Duration::from_secs(6));
                                    }
                                }
                            });
                            let colour = match c.verdict {
                                _ if good => GOOD,
                                Verdict::OtherDriver(_) | Verdict::Busy(_) => WARN,
                                _ => BAD,
                            };
                            ui.colored_label(colour, text);
                            ui.add_space(6.0);
                        }
                    }
                }
                if ui
                    .add_enabled(self.rx.is_none(), egui::Button::new("Search again"))
                    .clicked()
                {
                    self.search();
                }
                ui.separator();
                ui.label("Add an adapter by its USB ID")
                    .on_hover_text("Only needed if the search misses it. macOS: System Information > USB. Windows: Device Manager > the adapter > Properties > Details > Hardware Ids");
                ui.horizontal(|ui| {
                    let t = ui.add(
                        egui::TextEdit::singleline(&mut self.text)
                            .hint_text("2357:0116")
                            .desired_width(240.0),
                    );
                    self.typing = t.has_focus();
                    let enter = t.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    if ui.button("Add").clicked() || enter {
                        match rtl8822b::parse_id(&self.text) {
                            Some(id) => {
                                let id = id_text(id);
                                if !ids.contains(&id) {
                                    let mut l = ids.to_vec();
                                    l.push(id.clone());
                                    asked.ids = Some(l);
                                }
                                self.note = Some((
                                    true,
                                    format!("Added {id}. The app still checks its chip before using it."),
                                ));
                                self.text.clear();
                                self.again = Some(Instant::now());
                            }
                            None => {
                                self.note = Some((
                                    false,
                                    "That is not a USB ID. It looks like 2357:0116 or VID_2357&PID_0116.".into(),
                                ));
                            }
                        }
                    }
                });
                if let Some((good, n)) = &self.note {
                    ui.colored_label(if *good { GOOD } else { BAD }, n);
                }
                if !ids.is_empty() {
                    ui.add_space(4.0);
                    ui.label("Looked for first:");
                    for id in ids {
                        ui.horizontal(|ui| {
                            ui.monospace(id);
                            if ui.small_button("Remove").clicked() {
                                asked.ids = Some(ids.iter().filter(|x| *x != id).cloned().collect());
                                self.note = None;
                            }
                        });
                    }
                }
            });
        self.open = open && self.open;
        asked
    }
}
