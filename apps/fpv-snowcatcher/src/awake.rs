//! Keeps the display (and the computer) from going to sleep while there is a live picture: flying by the screen,
//! a display that blanks after a few idle minutes would be dangerous. Released again when the picture goes.

/// Holds the keep-awake request while it lives (or until `set(false)`).
pub struct KeepAwake {
    on: bool,
    #[cfg(target_os = "macos")]
    id: u32,
    #[cfg(target_os = "linux")]
    worker: Option<std::sync::mpsc::Sender<bool>>,
}

impl KeepAwake {
    pub fn new() -> Self {
        KeepAwake {
            on: false,
            #[cfg(target_os = "macos")]
            id: 0,
            #[cfg(target_os = "linux")]
            worker: None,
        }
    }

    pub fn set(&mut self, on: bool) {
        if on == self.on {
            return;
        }
        self.on = on;
        if sys::set(self, on) {
            log::info!(
                "keep awake: {}",
                if on {
                    "on (display stays on while there is a picture)"
                } else {
                    "off"
                }
            );
        } else {
            log::warn!("keep awake: could not {}", if on { "set" } else { "clear" });
        }
    }
}

impl Drop for KeepAwake {
    fn drop(&mut self) {
        self.set(false);
    }
}

#[cfg(target_os = "macos")]
mod sys {
    use std::ffi::{c_char, c_void};

    type CFStringRef = *const c_void;
    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFStringCreateWithCString(
            alloc: *const c_void,
            s: *const c_char,
            encoding: u32,
        ) -> CFStringRef;
        fn CFRelease(cf: *const c_void);
    }
    #[link(name = "IOKit", kind = "framework")]
    unsafe extern "C" {
        fn IOPMAssertionCreateWithName(
            kind: CFStringRef,
            level: u32,
            name: CFStringRef,
            id: *mut u32,
        ) -> i32;
        fn IOPMAssertionRelease(id: u32) -> i32;
    }
    const UTF8: u32 = 0x0800_0100;
    const LEVEL_ON: u32 = 255;

    pub fn set(k: &mut super::KeepAwake, on: bool) -> bool {
        unsafe {
            if !on {
                if k.id == 0 {
                    return true;
                }
                let ok = IOPMAssertionRelease(k.id) == 0;
                k.id = 0;
                return ok;
            }
            let kind = CFStringCreateWithCString(
                std::ptr::null(),
                c"PreventUserIdleDisplaySleep".as_ptr(),
                UTF8,
            );
            let name = CFStringCreateWithCString(
                std::ptr::null(),
                c"FPV_Snowcatcher: live picture".as_ptr(),
                UTF8,
            );
            if kind.is_null() || name.is_null() {
                return false;
            }
            let mut id = 0u32;
            let r = IOPMAssertionCreateWithName(kind, LEVEL_ON, name, &mut id);
            CFRelease(kind);
            CFRelease(name);
            if r == 0 {
                k.id = id;
            }
            r == 0
        }
    }
}

#[cfg(windows)]
mod sys {
    use windows_sys::Win32::System::Power::{
        ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED, SetThreadExecutionState,
    };

    /// (The state belongs to the calling thread: the window's, which lives as long as the app.)
    pub fn set(_k: &mut super::KeepAwake, on: bool) -> bool {
        let flags = if on {
            ES_CONTINUOUS | ES_DISPLAY_REQUIRED | ES_SYSTEM_REQUIRED
        } else {
            ES_CONTINUOUS
        };
        unsafe { SetThreadExecutionState(flags) != 0 }
    }
}

/// Linux: asked over D-Bus, from a thread of its own (a desktop that does not answer must not hold up the window).
/// Each request lasts while the thread's bus connection or file descriptor is held:
/// - GNOME (Ubuntu): org.gnome.SessionManager, idle and suspend;
/// - KDE, Xfce, LXQt and others: org.freedesktop.ScreenSaver;
/// - systemd-logind: an idle and sleep inhibitor (a file descriptor, released when closed).
///
/// Raspberry Pi OS's own screen blanking listens to none of these: Raspberry Pi Configuration > Display turns it off.
#[cfg(target_os = "linux")]
mod sys {
    use std::sync::mpsc;
    use zbus::blocking::Connection;

    const WHO: &str = "FPV_Snowcatcher";
    const WHY: &str = "Live FPV picture";

    pub fn set(k: &mut super::KeepAwake, on: bool) -> bool {
        if k.worker.is_none() {
            let (tx, rx) = mpsc::channel();
            if std::thread::Builder::new()
                .name("keep-awake".into())
                .spawn(move || worker(rx))
                .is_err()
            {
                return false;
            }
            k.worker = Some(tx);
        }
        k.worker.as_ref().is_some_and(|w| w.send(on).is_ok())
    }

    #[derive(Default)]
    struct Held {
        session: Option<Connection>,
        gnome: Option<u32>,
        saver: Option<u32>,
        logind: Option<zbus::zvariant::OwnedFd>,
    }

    fn worker(rx: mpsc::Receiver<bool>) {
        let mut held = Held::default();
        for on in rx {
            if on {
                take(&mut held);
            } else {
                release(&mut held);
            }
        }
        release(&mut held);
    }

    fn take(h: &mut Held) {
        release(h);
        let mut got = Vec::new();
        if let Ok(c) = Connection::session() {
            // 8 = idle, 4 = suspend
            if let Ok(m) = c.call_method(
                Some("org.gnome.SessionManager"),
                "/org/gnome/SessionManager",
                Some("org.gnome.SessionManager"),
                "Inhibit",
                &(WHO, 0u32, WHY, 12u32),
            ) && let Ok(cookie) = m.body().deserialize::<u32>()
            {
                h.gnome = Some(cookie);
                got.push("GNOME");
            }
            if let Ok(m) = c.call_method(
                Some("org.freedesktop.ScreenSaver"),
                "/org/freedesktop/ScreenSaver",
                Some("org.freedesktop.ScreenSaver"),
                "Inhibit",
                &(WHO, WHY),
            ) && let Ok(cookie) = m.body().deserialize::<u32>()
            {
                h.saver = Some(cookie);
                got.push("screen saver");
            }
            h.session = Some(c);
        }
        if let Ok(c) = Connection::system()
            && let Ok(m) = c.call_method(
                Some("org.freedesktop.login1"),
                "/org/freedesktop/login1",
                Some("org.freedesktop.login1.Manager"),
                "Inhibit",
                &("idle:sleep", WHO, WHY, "block"),
            )
            && let Ok(fd) = m.body().deserialize::<zbus::zvariant::OwnedFd>()
        {
            h.logind = Some(fd);
            got.push("logind");
        }
        if got.is_empty() {
            log::warn!("keep awake: no desktop service answered (the screen may still blank)");
        } else {
            log::info!("keep awake: held by {}", got.join(", "));
        }
    }

    fn release(h: &mut Held) {
        if let Some(c) = &h.session {
            if let Some(cookie) = h.gnome.take() {
                let _ = c.call_method(
                    Some("org.gnome.SessionManager"),
                    "/org/gnome/SessionManager",
                    Some("org.gnome.SessionManager"),
                    "Uninhibit",
                    &(cookie,),
                );
            }
            if let Some(cookie) = h.saver.take() {
                let _ = c.call_method(
                    Some("org.freedesktop.ScreenSaver"),
                    "/org/freedesktop/ScreenSaver",
                    Some("org.freedesktop.ScreenSaver"),
                    "UnInhibit",
                    &(cookie,),
                );
            }
        }
        h.session = None;
        h.logind = None; // closing the descriptor ends logind's inhibitor
    }
}

#[cfg(not(any(target_os = "macos", windows, target_os = "linux")))]
mod sys {
    pub fn set(_k: &mut super::KeepAwake, _on: bool) -> bool {
        true
    }
}
