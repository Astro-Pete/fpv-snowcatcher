//! Windows: the bulk-IN reads queued straight to WinUSB, as libusb does in PlayRX.
//!
//! nusb hands every completed read to a Windows thread-pool callback, which then wakes the reading thread. Here
//! each read carries its own event, with the low bit of `OVERLAPPED::hEvent` set so that Windows does not post its
//! completion to nusb's completion port at all; the reading thread waits on the head read's event itself
//! (wifi-sdr's `InOrderReader`, which reaps libusb's completions in the same thread). nusb still opens the device,
//! does every control transfer and sets the pipe's RAW_IO policy (its `Endpoint` is held for that).

use std::collections::VecDeque;
use std::ptr::null_mut;
use std::time::Duration;

use nusb::Endpoint;
use nusb::transfer::{Bulk, In};
use windows_sys::Win32::Devices::Usb::{
    MAXIMUM_TRANSFER_SIZE, RAW_IO, WINUSB_INTERFACE_HANDLE, WinUsb_AbortPipe,
    WinUsb_GetOverlappedResult, WinUsb_GetPipePolicy, WinUsb_ReadPipe,
};
use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_IO_PENDING, GetLastError, HANDLE, WAIT_OBJECT_0,
};
use windows_sys::Win32::System::IO::OVERLAPPED;
use windows_sys::Win32::System::Threading::{CreateEventW, ResetEvent, WaitForSingleObject};

struct Slot {
    buf: Box<[u8]>,
    /// Boxed: Windows holds its address while the read is in flight.
    ov: Box<OVERLAPPED>,
    event: HANDLE,
    busy: bool,
    len: u32,
    ok: bool,
}

pub struct WinReader {
    h: WINUSB_INTERFACE_HANDLE,
    ep: u8,
    full: usize,
    slots: Vec<Slot>,
    fifo: VecDeque<usize>,
    head_ready: bool,
    submit_errors: u32,
    _endpoint: Endpoint<Bulk, In>,
}

impl WinReader {
    pub fn new(h: WINUSB_INTERFACE_HANDLE, endpoint: Endpoint<Bulk, In>, full: usize) -> Self {
        let ep = endpoint.endpoint_address();
        let mut raw: u8 = 0;
        let mut n = 1u32;
        let raw_ok =
            unsafe { WinUsb_GetPipePolicy(h, ep, RAW_IO, &mut n, (&mut raw as *mut u8).cast()) }
                != 0;
        let mut max: u32 = 0;
        let mut n = 4u32;
        let max_ok = unsafe {
            WinUsb_GetPipePolicy(
                h,
                ep,
                MAXIMUM_TRANSFER_SIZE,
                &mut n,
                (&mut max as *mut u32).cast(),
            )
        } != 0;
        log::info!(
            "usb: direct WinUSB reads on 0x{ep:02x} ({full} bytes each); RAW_IO {}, max transfer {}",
            if raw_ok {
                raw.to_string()
            } else {
                "unknown".into()
            },
            if max_ok {
                max.to_string()
            } else {
                "unknown".into()
            },
        );
        WinReader {
            h,
            ep,
            full,
            slots: Vec::new(),
            fifo: VecDeque::new(),
            head_ready: false,
            submit_errors: 0,
            _endpoint: endpoint,
        }
    }

    fn submit(&mut self, i: usize) {
        let s = &mut self.slots[i];
        unsafe {
            ResetEvent(s.event);
            *s.ov = std::mem::zeroed();
        }
        // the low bit keeps the completion off nusb's completion port
        s.ov.hEvent = (s.event as usize | 1) as HANDLE;
        let r = unsafe {
            WinUsb_ReadPipe(
                self.h,
                self.ep,
                s.buf.as_mut_ptr(),
                s.buf.len() as u32,
                null_mut(),
                &*s.ov,
            )
        };
        if r == 0 {
            let e = unsafe { GetLastError() };
            if e != ERROR_IO_PENDING {
                self.submit_errors += 1;
                if self.submit_errors <= 4 {
                    log::warn!("usb: WinUSB read failed to start (error {e})");
                }
                s.busy = false;
                s.ok = false;
                s.len = 0;
                return;
            }
        }
        s.busy = true;
    }

    pub fn start(&mut self, depth: usize) {
        while self.slots.len() < depth {
            let event = unsafe { CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) };
            if event.is_null() {
                log::warn!(
                    "usb: could not create an event: {} reads queued",
                    self.slots.len()
                );
                break;
            }
            self.slots.push(Slot {
                buf: vec![0u8; self.full].into_boxed_slice(),
                ov: Box::new(unsafe { std::mem::zeroed() }),
                event,
                busy: false,
                len: 0,
                ok: false,
            });
        }
        for i in 0..self.slots.len().min(depth) {
            if !self.slots[i].busy {
                self.submit(i);
            }
            self.fifo.push_back(i);
        }
    }

    /// Waits for the head read; false on timeout.
    pub fn next(&mut self, timeout: Duration) -> bool {
        if self.head_ready {
            return true;
        }
        let Some(&i) = self.fifo.front() else {
            return false;
        };
        let s = &mut self.slots[i];
        if s.busy {
            let ms = timeout.as_millis().min(u128::from(u32::MAX - 1)) as u32;
            if unsafe { WaitForSingleObject(s.event, ms) } != WAIT_OBJECT_0 {
                return false;
            }
            let mut n = 0u32;
            s.ok = unsafe { WinUsb_GetOverlappedResult(self.h, &*s.ov, &mut n, 0) } != 0;
            s.len = n;
            s.busy = false;
        }
        self.head_ready = true;
        true
    }

    pub fn head(&self) -> (&[u8], bool) {
        let s = &self.slots[*self.fifo.front().expect("no head read")];
        (&s.buf[..(s.len as usize).min(s.buf.len())], s.ok)
    }

    /// Queues the head read again at the tail.
    pub fn release(&mut self) {
        if self.head_ready {
            self.head_ready = false;
            let i = self.fifo.pop_front().expect("no head read");
            self.submit(i);
            self.fifo.push_back(i);
        }
    }

    pub fn stop(&mut self) {
        self.head_ready = false;
        self.fifo.clear();
        unsafe { WinUsb_AbortPipe(self.h, self.ep) };
        for s in &mut self.slots {
            if s.busy && unsafe { WaitForSingleObject(s.event, 1000) } == WAIT_OBJECT_0 {
                let mut n = 0u32;
                unsafe { WinUsb_GetOverlappedResult(self.h, &*s.ov, &mut n, 0) };
                s.busy = false;
            }
        }
    }
}

impl Drop for WinReader {
    fn drop(&mut self) {
        self.stop();
        if self.slots.iter().any(|s| s.busy) {
            // Windows may still write into a read that would not end: leave its memory be
            log::warn!("usb: a WinUSB read did not end; its buffers are left allocated");
            std::mem::forget(std::mem::take(&mut self.slots));
            return;
        }
        for s in &self.slots {
            unsafe { CloseHandle(s.event) };
        }
    }
}
