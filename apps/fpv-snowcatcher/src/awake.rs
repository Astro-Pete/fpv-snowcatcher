//! Keeps the display (and the computer) from going to sleep while there is a live picture: flying by the screen,
//! a display that blanks after a few idle minutes would be dangerous. Released again when the picture goes.

/// Holds the keep-awake request while it lives (or until `set(false)`).
pub struct KeepAwake {
    on: bool,
    #[cfg(target_os = "macos")]
    id: u32,
}

impl KeepAwake {
    pub fn new() -> Self {
        KeepAwake {
            on: false,
            #[cfg(target_os = "macos")]
            id: 0,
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

#[cfg(not(any(target_os = "macos", windows)))]
mod sys {
    pub fn set(_k: &mut super::KeepAwake, _on: bool) -> bool {
        true
    }
}
