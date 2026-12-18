//! USB transport: open and claim the adapter, register access over EP0, bulk OUT.
//!
//! Port of devourer `UsbOpen.cpp` (find_wifi_interface, claim_interface_then_reset) and the synchronous paths of
//! `UsbTransport` (ctrl_read / ctrl_write / write_bytes / write32_wide). Realtek's register protocol: vendor request
//! 0x05, wValue = address bits 15..0, wIndex = address bits 31..16, data little-endian.
//!
//! Every transfer can be logged in the format of `tools/usbtrace` (the C++ reference's trace), so a Rust bring-up
//! can be diffed line by line against devourer's: set `RTL8822B_TRACE=path`.

use nusb::transfer::{Buffer, Bulk, ControlIn, ControlOut, ControlType, Out, Recipient};
use nusb::{Endpoint, Interface, MaybeFuture};
use std::fmt::Write as _;
use std::fs::File;
use std::io::{BufWriter, Write};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// devourer `USB_TIMEOUT`.
const TIMEOUT: Duration = Duration::from_millis(500);
const REQ: u8 = 0x05;
/// Bytes of data shown per trace line before the hash (usbtrace's default `USBTRACE_MAX`).
const TRACE_MAX: usize = 64;

#[derive(Debug, thiserror::Error)]
pub enum UsbError {
    #[error(
        "no RTL8812BU adapter found. Plug one into a USB 3 port; Find adapters (in the settings, O) lists what is plugged in and what can be used"
    )]
    NotFound,
    /// The user's own ID, with another chip in it.
    #[error("{0} cannot be used: {1}")]
    NotUsable(String, String),
    /// Not a known adapter, and the system keeps it from being asked (Windows: its Wi-Fi driver; Linux: no access).
    #[error("no RTL8812BU adapter found. {0} may be one, {how}", how = MAYBE_ONE)]
    MaybeWrongDriver(String),
    /// Linux: the device file cannot be opened (no udev rule yet).
    #[error("{}", LINUX_SETUP)]
    NoAccess,
    #[error("adapter in use by another program ({0})")]
    Busy(String),
    #[error(
        "Windows is using its Wi-Fi driver for the adapter. Close this app and double-click fix-windows-driver.cmd in its folder: it gives the adapter the WinUSB driver (user guide, section 4.3)"
    )]
    WrongDriver,
    /// After the USB 3 switch: the adapter comes back as a new device (USB 3 is a different port to Windows), and
    /// Windows chooses its driver again, by date if two match equally well: Zadig's (2012) loses to its Wi-Fi driver.
    #[error(
        "the adapter switched to USB 3, and Windows gave it the Wi-Fi driver again (it prefers it to Zadig's). Leave the adapter plugged in, close this app and double-click fix-windows-driver.cmd in its folder: that makes WinUSB stay (user guide, section 4.3)"
    )]
    WrongDriverUsb3,
    /// After the USB 3 switch: it left USB 2 and never came back, so the USB 3 link did not come up.
    #[error(
        "the adapter left USB 2 to switch to USB 3 and has not come back: this USB port, or a cable or hub in between, may not carry USB 3. Unplug the adapter, wait 10 seconds and plug it straight into another USB 3 port (user guide, section 6.2)"
    )]
    LostOnSwitch,
    #[error("USB: {0}")]
    Usb(String),
    #[error("register read 0x{addr:04x} failed: {why}")]
    Read { addr: u32, why: String },
    #[error("adapter not responding")]
    Dead,
}

pub type Result<T> = std::result::Result<T, UsbError>;

/// Linux: what to do when the app may not open an adapter.
pub const LINUX_SETUP: &str = "Linux does not let this app use the adapter yet. Close the app, open a terminal in its folder and run ./setup-linux.sh, then unplug the adapter and plug it back in (README.txt in that folder)";

#[cfg(windows)]
const MAYBE_ONE: &str = "but Windows is using its Wi-Fi driver. If it is the adapter for this app (not the one this PC gets its internet from), give it the WinUSB driver: close this app and double-click fix-windows-driver.cmd in its folder (user guide, section 4.3)";
#[cfg(not(windows))]
const MAYBE_ONE: &str = "but this app may not use it yet. If it is the adapter for this app, close the app, open a terminal in its folder and run ./setup-linux.sh, then unplug the adapter and plug it back in (README.txt in that folder)";

/// Linux: the error for a device file the user may not open.
pub(crate) fn no_access(e: &str) -> bool {
    cfg!(target_os = "linux") && (e.contains("Permission denied") || e.contains("os error 13"))
}

/// The outcome of asking the adapter to move from USB 2 to USB 3 (wifi-sdr `Usb3Switch`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Usb3Switch {
    NotNeeded,
    Unsupported,
    AlreadyTried,
    Requested,
    Failed,
}

/// A USB ID and since when it has been on the bus.
type Here = ((u16, u16), Option<Instant>);

/// Which adapters were asked to switch to USB 3, so that each is asked once each time it is plugged in.
///
/// Never over and over: on a link that cannot hold USB 3 (port, cable, hub, power) the chip keeps dropping off and
/// coming back, and on Windows every return reloads the driver, which can make the whole PC sluggish. So it is asked
/// again only after it has been away from the bus (a replug), not sooner than `ASK_GAP`, at most `ASK_RECENT` times in
/// `ASK_WINDOW` (enough for someone trying one port after another) and `ASK_MAX` times a run.
#[derive(Default)]
struct Asked {
    all: Vec<AskedOne>,
    /// The adapters on the bus at the last look, and since when (None: already there at the first look).
    here: Option<Vec<Here>>,
}

struct AskedOne {
    id: (u16, u16),
    /// When it was asked.
    at: Vec<Instant>,
    /// Off the bus at some time since it was asked (and the app had stopped waiting for it).
    away: bool,
    /// It did not come back within the wait, and has not been seen since.
    lost: bool,
}

/// Time on the bus before it is asked: just plugged in, the chip and Windows' driver are still starting.
const SETTLE: Duration = Duration::from_secs(3);
const ASK_GAP: Duration = Duration::from_secs(10);
const ASK_WINDOW: Duration = Duration::from_secs(120);
const ASK_RECENT: usize = 4;
const ASK_MAX: usize = 20;

impl Asked {
    /// The adapters on the bus now.
    fn seen(&mut self, present: &[(u16, u16)], now: Instant) {
        let before = self.here.take();
        let since = |id: &(u16, u16)| match &before {
            None => None,
            Some(b) => b.iter().find(|h| h.0 == *id).map_or(Some(now), |h| h.1),
        };
        self.here = Some(present.iter().map(|id| (*id, since(id))).collect());
        for a in &mut self.all {
            if present.contains(&a.id) {
                a.lost = false;
            } else {
                a.away = true;
            }
        }
    }

    /// How long it has been on the bus, if the app saw it arrive.
    fn age(&self, id: (u16, u16), now: Instant) -> Option<Duration> {
        let h = self.here.as_ref()?.iter().find(|h| h.0 == id)?;
        Some(now.duration_since(h.1?))
    }

    /// Whether to ask this one now; if so, it counts as asked.
    fn ask(&mut self, id: (u16, u16), now: Instant) -> bool {
        let Some(a) = self.all.iter_mut().find(|a| a.id == id) else {
            self.all.push(AskedOne {
                id,
                at: vec![now],
                away: false,
                lost: false,
            });
            return true;
        };
        let within = |d| a.at.iter().filter(|&&t| now.duration_since(t) < d).count();
        if !a.away
            || a.at.len() >= ASK_MAX
            || within(ASK_GAP) > 0
            || within(ASK_WINDOW) >= ASK_RECENT
        {
            return false;
        }
        a.at.push(now);
        a.away = false;
        true
    }

    fn set_lost(&mut self, id: (u16, u16)) {
        for a in self.all.iter_mut().filter(|a| a.id == id) {
            a.lost = true;
        }
    }

    fn any_lost(&self) -> bool {
        self.all.iter().any(|a| a.lost)
    }
}

/// Opening or claiming failed. On Windows nusb says "incompatible driver" when the adapter still has Realtek's
/// Wi-Fi driver rather than WinUSB.
fn busy<E: std::fmt::Display>(e: E) -> UsbError {
    let e = e.to_string();
    if e.contains("incompatible driver") {
        UsbError::WrongDriver
    } else if no_access(&e) {
        UsbError::NoAccess
    } else {
        UsbError::Busy(e)
    }
}

fn usb<E: std::fmt::Display>(e: E) -> UsbError {
    UsbError::Usb(e.to_string())
}

/// A trace of the USB traffic in `tools/usbtrace` format.
struct Trace {
    out: BufWriter<File>,
}

impl Trace {
    fn hex(s: &mut String, d: &[u8]) {
        if d.is_empty() {
            s.push('-');
            return;
        }
        for b in &d[..d.len().min(TRACE_MAX)] {
            let _ = write!(s, "{b:02x}");
        }
        if d.len() > TRACE_MAX {
            let mut h: u64 = 1_469_598_103_934_665_603;
            for &b in d {
                h = (h ^ u64::from(b)).wrapping_mul(1_099_511_628_211);
            }
            let _ = write!(s, "...#{h:016x}");
        }
    }

    fn line(&mut self, l: &str) {
        let _ = writeln!(self.out, "{l}");
    }
}

/// An opened, claimed adapter.
pub struct Usb {
    iface: Interface,
    bulk_out: Mutex<Vec<(u8, Endpoint<Bulk, Out>)>>,
    pub superspeed: bool,
    /// Bulk OUT endpoints in descriptor order (devourer `usb_info().bulk_out_eps`).
    pub bulk_out_eps: Vec<u8>,
    pub vid: u16,
    pub pid: u16,
    trace: Option<Mutex<Trace>>,
    fail_run: Mutex<u32>,
}

impl Usb {
    /// Opens the first supported adapter (or `vid:pid`), resets it (devourer default) and claims its vendor
    /// interface. An adapter on USB 2 is asked to switch to USB 3 (it starts on USB 2 after plugging in, and only
    /// Realtek's own driver, or this, moves it): it drops off the bus and comes back as a USB 3 device, which is
    /// then opened. `RTL8822B_NO_USB3_SWITCH` turns that off.
    pub fn open(want: Option<(u16, u16)>) -> Result<Self> {
        // Asked once each time it is plugged in (see `Asked`)
        static ASKED: Mutex<Asked> = Mutex::new(Asked {
            all: Vec::new(),
            here: None,
        });
        if let Ok(all) = nusb::list_devices().wait() {
            let present: Vec<_> = all.map(|d| (d.vendor_id(), d.product_id())).collect();
            ASKED.lock().unwrap().seen(&present, Instant::now());
        }
        let u = Self::open_once(want).map_err(|e| match e {
            UsbError::NotFound if ASKED.lock().unwrap().any_lost() => UsbError::LostOnSwitch,
            e => e,
        })?;
        let id = (u.vid, u.pid);
        if u.superspeed || std::env::var_os("RTL8822B_NO_USB3_SWITCH").is_some() {
            return Ok(u);
        }
        if !ASKED.lock().unwrap().ask(id, Instant::now()) {
            return Ok(u);
        }
        let age = ASKED.lock().unwrap().age(id, Instant::now());
        match age {
            Some(age) => {
                log::info!("usb: plugged in {} ms ago", age.as_millis());
                std::thread::sleep(SETTLE.saturating_sub(age));
            }
            None => log::info!("usb: it was plugged in before the app looked"),
        }
        // One forced retry if it was already tried (by Realtek's driver, say) or comes back on USB 2, as PlayRX does
        let mut u = u;
        let mut forced = false;
        loop {
            let mut r = u.request_usb3(forced);
            log::info!(
                "usb: on USB 2, asked to switch to USB 3{}: {r:?}",
                if forced { " (forced)" } else { "" }
            );
            if r == Usb3Switch::AlreadyTried {
                forced = true;
                r = u.request_usb3(true);
                log::info!("usb: switch to USB 3 (forced): {r:?}");
            }
            if r != Usb3Switch::Requested {
                return Ok(u);
            }
            drop(u);
            u = match Self::wait_back(id) {
                Err(UsbError::LostOnSwitch) => {
                    ASKED.lock().unwrap().set_lost(id);
                    return Err(UsbError::LostOnSwitch);
                }
                r => r?,
            };
            if u.superspeed || forced {
                return Ok(u);
            }
            forced = true;
            std::thread::sleep(Duration::from_secs(1));
        }
    }

    /// On the bus now? And if so, on USB 3?
    fn on_bus(id: (u16, u16)) -> Option<bool> {
        let d = nusb::list_devices()
            .wait()
            .ok()?
            .find(|d| (d.vendor_id(), d.product_id()) == id)?;
        Some(matches!(
            d.speed(),
            Some(nusb::Speed::Super | nusb::Speed::SuperPlus)
        ))
    }

    /// After the switch it drops off the bus and comes back on a new port number. Windows also loads the driver
    /// again, and opening it too early can catch it half way, so wait as PlayRX does: at least 2 s, up to 12 s; and
    /// 5 s before believing that it stayed on USB 2.
    fn wait_back(id: (u16, u16)) -> Result<Self> {
        const FIRST: Duration = Duration::from_secs(2);
        const USB2: Duration = Duration::from_secs(5);
        const LAST: Duration = Duration::from_secs(12);
        let t0 = Instant::now();
        let mut was = Some(false);
        let mut next = FIRST;
        loop {
            let now = Self::on_bus(id);
            if now != was {
                let what = match now {
                    None => "left the bus",
                    Some(true) => "on the bus, USB 3",
                    Some(false) => "on the bus, USB 2",
                };
                log::info!("usb: after {} ms: {what}", t0.elapsed().as_millis());
                was = now;
            }
            let t = t0.elapsed();
            if t < next || (now == Some(false) && t < USB2) {
                std::thread::sleep(Duration::from_millis(100));
                continue;
            }
            match Self::open_once(Some(id)) {
                Ok(u) => {
                    log::info!(
                        "usb: back after {} ms, {}",
                        t0.elapsed().as_millis(),
                        if u.superspeed { "USB 3" } else { "still USB 2" }
                    );
                    return Ok(u);
                }
                Err(UsbError::WrongDriver) if t > LAST => {
                    log::warn!("usb: back on USB 3 with Windows' Wi-Fi driver, not WinUSB");
                    return Err(UsbError::WrongDriverUsb3);
                }
                Err(UsbError::NotFound) if t > LAST => {
                    log::warn!("usb: asked to switch to USB 3, left the bus and has not come back");
                    return Err(UsbError::LostOnSwitch);
                }
                Err(e) if t > LAST => return Err(e),
                Err(_) => next = t0.elapsed() + Duration::from_millis(500),
            }
        }
    }

    /// The USB 2 -> 3 switch: wifi-sdr `usbmode.cpp` `switch_mode` (halmac set_usb_mode_88xx: PAD_CTRL2
    /// USB23_SW_MODE = 2, plus rtw88's 0x10C3 write), then NO_PDN_CHIPOFF, after which the chip disconnects.
    fn request_usb3(&self, force: bool) -> Usb3Switch {
        let go = || -> Result<Usb3Switch> {
            if self.r8(0xff)? == 0x20 {
                return Ok(Usb3Switch::NotNeeded); // (0x20: running at USB 3)
            }
            let mut pad = self.r32(0xc4)?;
            if pad & ((3 << 18) | (1 << 20)) == 0 {
                return Ok(Usb3Switch::Unsupported); // USB23_SW_MODE / USB3_USB2_TRANSITION
            }
            if (pad >> 18) & 3 == 2 && !force {
                return Ok(Usb3Switch::AlreadyTried);
            }
            self.w8(0x10c3, self.r8(0x10c3)? & !1);
            pad = (pad & !(3 << 18)) | (2 << 18) | (1 << 16); // mode U3, RSM_EN
            self.w32(0xc4, pad);
            self.w8(0xc5, 4);
            self.w16(0x04, self.r16(0x04)? | (1 << 9)); // SYS_PW_CTRL: APFM_OFFMAC
            std::thread::sleep(Duration::from_millis(1));
            pad = self.r32(0xc4)?;
            self.w32(0xc4, pad | (1 << 17)); // NO_PDN_CHIPOFF: the device disconnects (may not complete)
            Ok(Usb3Switch::Requested)
        };
        go().unwrap_or_else(|e| {
            log::warn!("usb: USB 3 switch failed: {e}");
            Usb3Switch::Failed
        })
    }

    fn open_once(want: Option<(u16, u16)>) -> Result<Self> {
        use crate::identify::{NoPick, Verdict, chip_name};
        let mut all = nusb::list_devices().wait().map_err(usb)?;
        let mut info = match want {
            Some((v, p)) => all
                .find(|d| d.vendor_id() == v && d.product_id() == p)
                .ok_or(UsbError::NotFound)?,
            None => crate::identify::pick(all.collect()).map_err(|e| match e {
                NoPick::Nothing => UsbError::NotFound,
                NoPick::OtherDriver(d) => UsbError::MaybeWrongDriver(d),
                NoPick::NotUsable(d, v) => UsbError::NotUsable(
                    d,
                    match v {
                        Verdict::OtherChip(id) => match chip_name(id) {
                            Some(n) => format!("it has an {n} chip, not an RTL8812BU"),
                            None => format!("its chip (id 0x{id:02x}) is not an RTL8812BU"),
                        },
                        _ => "it is not a Realtek Wi-Fi adapter".into(),
                    },
                ),
            })?,
        };
        let (vid, pid) = (info.vendor_id(), info.product_id());
        let find = |(bus, chain): &(String, Vec<u8>)| -> Result<Option<nusb::DeviceInfo>> {
            Ok(nusb::list_devices().wait().map_err(usb)?.find(|d| {
                (d.vendor_id(), d.product_id()) == (vid, pid)
                    && d.bus_id() == bus
                    && d.port_chain() == chain.as_slice()
            }))
        };
        let mut dev = info.open().wait().map_err(busy)?;
        // devourer resets the adapter before bring-up (claim, reset, re-claim). nusb: a reset device must be dropped
        // and opened again (macOS re-enumerates it), so: reset, then find the same port again and reopen.
        // WinUSB cannot reset a device (and the bring-up power-cycles the chip anyway), so not on Windows
        if !cfg!(windows) && std::env::var_os("RTL8822B_NO_RESET").is_none() {
            let port = (info.bus_id().to_string(), info.port_chain().to_vec());
            match dev.reset().wait() {
                Err(e) => log::warn!("USB reset failed: {e} (continuing without)"),
                Ok(()) => {
                    drop(dev);
                    let t0 = Instant::now();
                    loop {
                        std::thread::sleep(Duration::from_millis(50));
                        if let Some(i) = find(&port)?
                            && let Ok(d) = i.open().wait()
                        {
                            info = i;
                            dev = d;
                            break;
                        }
                        if t0.elapsed() > Duration::from_secs(5) {
                            return Err(UsbError::Usb(
                                "adapter did not come back after the USB reset".into(),
                            ));
                        }
                    }
                    log::debug!("usb: reset, reopened after {} ms", t0.elapsed().as_millis());
                }
            }
        }
        let iface_no = Self::find_wifi_interface(&dev);
        let bulk_out_eps = Self::bulk_out_eps(&dev, iface_no);
        let iface = dev
            .detach_and_claim_interface(iface_no)
            .wait()
            .map_err(busy)?;
        // superspeed: from the bulk IN packet size like wifi-sdr's fallback (1024 only at SuperSpeed), the speed
        // the OS reports when it gives one
        let superspeed = match info.speed() {
            Some(s) => matches!(s, nusb::Speed::Super | nusb::Speed::SuperPlus),
            None => Self::bulk_in_mps(&dev) >= 1024,
        };
        let trace = std::env::var_os("RTL8822B_TRACE")
            .map(|p| {
                File::create(&p).map(|f| {
                    Mutex::new(Trace {
                        out: BufWriter::new(f),
                    })
                })
            })
            .transpose()
            .map_err(usb)?;
        log::info!(
            "usb: {vid:04x}:{pid:04x} interface {iface_no}, {}",
            if superspeed {
                "USB 3 (SuperSpeed)"
            } else {
                "USB 2"
            }
        );
        crate::identify::set_in_use(Some(crate::InUse {
            vendor_id: vid,
            product_id: pid,
            name: crate::identify::name_of(&info),
            usb3: superspeed,
            port: (info.bus_id().to_string(), info.port_chain().to_vec()),
        }));
        Ok(Usb {
            iface,
            bulk_out: Mutex::new(Vec::new()),
            superspeed,
            bulk_out_eps,
            vid,
            pid,
            trace,
            fail_run: Mutex::new(0),
        })
    }

    /// The vendor-class interface with both a bulk IN and a bulk OUT endpoint (devourer `find_wifi_interface`).
    pub(crate) fn find_wifi_interface(dev: &nusb::Device) -> u8 {
        use nusb::descriptors::TransferType;
        for cfg in dev.configurations() {
            for alt in cfg.interface_alt_settings() {
                if alt.alternate_setting() != 0 || alt.class() != 0xff {
                    continue;
                }
                let bulk = |dir_in: bool| {
                    alt.endpoints().any(|e| {
                        e.transfer_type() == TransferType::Bulk
                            && (e.address() & 0x80 != 0) == dir_in
                    })
                };
                if bulk(true) && bulk(false) {
                    return alt.interface_number();
                }
            }
        }
        0
    }

    fn bulk_out_eps(dev: &nusb::Device, iface: u8) -> Vec<u8> {
        use nusb::descriptors::TransferType;
        dev.active_configuration()
            .ok()
            .and_then(|c| {
                c.interface_alt_settings()
                    .find(|a| a.interface_number() == iface && a.alternate_setting() == 0)
                    .map(|a| {
                        a.endpoints()
                            .filter(|e| {
                                e.transfer_type() == TransferType::Bulk && e.address() & 0x80 == 0
                            })
                            .map(|e| e.address())
                            .collect()
                    })
            })
            .unwrap_or_default()
    }

    /// devourer `first_bulk_out_ep` (0x02 when none were found).
    pub fn first_bulk_out_ep(&self) -> u8 {
        self.bulk_out_eps.first().copied().unwrap_or(0x02)
    }

    fn bulk_in_mps(dev: &nusb::Device) -> usize {
        dev.active_configuration()
            .ok()
            .and_then(|c| {
                c.interface_alt_settings()
                    .flat_map(|a| a.endpoints().collect::<Vec<_>>())
                    .find(|e| e.address() == 0x84)
                    .map(|e| e.max_packet_size())
            })
            .unwrap_or(0)
    }

    pub fn interface(&self) -> &Interface {
        &self.iface
    }

    fn trace(&self, f: impl FnOnce(&mut String)) {
        if let Some(t) = &self.trace {
            let mut s = String::with_capacity(96);
            f(&mut s);
            t.lock().unwrap().line(&s);
        }
    }

    pub fn trace_flush(&self) {
        if let Some(t) = &self.trace {
            let _ = t.lock().unwrap().out.flush();
        }
    }

    fn failed(&self) -> Result<()> {
        let mut r = self.fail_run.lock().unwrap();
        *r += 1;
        if *r >= 32 {
            Err(UsbError::Dead)
        } else {
            Ok(())
        }
    }

    /// Raw vendor read of `len` bytes at a 32-bit address. Retries with devourer's back-off.
    pub fn read_bytes(&self, addr: u32, len: usize) -> Result<Vec<u8>> {
        const BACKOFF_MS: [u64; 5] = [0, 1, 5, 20, 100];
        let mut why = String::new();
        for (attempt, &ms) in BACKOFF_MS.iter().enumerate() {
            if ms > 0 {
                std::thread::sleep(Duration::from_millis(ms));
            }
            let r = self
                .iface
                .control_in(
                    ControlIn {
                        control_type: ControlType::Vendor,
                        recipient: Recipient::Device,
                        request: REQ,
                        value: addr as u16,
                        index: (addr >> 16) as u16,
                        length: len as u16,
                    },
                    TIMEOUT,
                )
                .wait();
            match r {
                Ok(d) if d.len() == len => {
                    self.trace(|s| {
                        let _ = write!(s, "R {:04x} {:04x} {len} ", addr & 0xffff, addr >> 16);
                        Trace::hex(s, &d);
                    });
                    if attempt > 0 {
                        log::warn!("read 0x{addr:04x} ok on retry {attempt}");
                    }
                    *self.fail_run.lock().unwrap() = 0;
                    return Ok(d);
                }
                Ok(d) => why = format!("short read ({} of {len})", d.len()),
                Err(e) => {
                    why = e.to_string();
                    if matches!(e, nusb::transfer::TransferError::Disconnected) {
                        break;
                    }
                }
            }
            if attempt == 0 {
                log::warn!("read 0x{addr:04x} failed: {why}, retrying");
            }
        }
        self.failed()?;
        Err(UsbError::Read { addr, why })
    }

    /// Raw vendor write at a 32-bit address. A failed write is logged, not retried (devourer, non-Windows).
    pub fn write_bytes(&self, addr: u32, data: &[u8]) -> bool {
        let r = self
            .iface
            .control_out(
                ControlOut {
                    control_type: ControlType::Vendor,
                    recipient: Recipient::Device,
                    request: REQ,
                    value: addr as u16,
                    index: (addr >> 16) as u16,
                    data,
                },
                TIMEOUT,
            )
            .wait();
        self.trace(|s| {
            let _ = write!(s, "W {:04x} {:04x} ", addr & 0xffff, addr >> 16);
            Trace::hex(s, data);
            if r.is_err() {
                s.push_str(" rc=-1");
            }
        });
        match r {
            Ok(()) => {
                *self.fail_run.lock().unwrap() = 0;
                true
            }
            Err(e) => {
                log::warn!("write 0x{addr:04x} ({} bytes) failed: {e}", data.len());
                let _ = self.failed();
                false
            }
        }
    }

    /// Synchronous bulk OUT (firmware pages, H2C packets).
    pub fn bulk_write(&self, ep: u8, data: &[u8]) -> bool {
        let mut eps = self.bulk_out.lock().unwrap();
        if !eps.iter().any(|(a, _)| *a == ep) {
            match self.iface.endpoint::<Bulk, Out>(ep) {
                Ok(e) => eps.push((ep, e)),
                Err(e) => {
                    log::error!("bulk OUT endpoint 0x{ep:02x}: {e}");
                    return false;
                }
            }
        }
        let e = &mut eps.iter_mut().find(|(a, _)| *a == ep).unwrap().1;
        let mut buf = Buffer::new(data.len());
        buf.extend_from_slice(data);
        let c = e.transfer_blocking(buf, Duration::from_millis(1000));
        let ok = c.status.is_ok() && c.actual_len == data.len();
        self.trace(|s| {
            let _ = write!(s, "B {ep:02x} {} {} ", data.len(), if ok { 0 } else { -1 });
            Trace::hex(s, data);
        });
        if !ok {
            log::warn!(
                "bulk OUT 0x{ep:02x} ({} bytes) failed: {:?}",
                data.len(),
                c.status
            );
        }
        ok
    }

    pub fn r8(&self, addr: u16) -> Result<u8> {
        Ok(self.read_bytes(u32::from(addr), 1)?[0])
    }
    pub fn r16(&self, addr: u16) -> Result<u16> {
        let d = self.read_bytes(u32::from(addr), 2)?;
        Ok(u16::from_le_bytes([d[0], d[1]]))
    }
    pub fn r32(&self, addr: u16) -> Result<u32> {
        self.r32_wide(u32::from(addr))
    }
    pub fn r32_wide(&self, addr: u32) -> Result<u32> {
        let d = self.read_bytes(addr, 4)?;
        Ok(u32::from_le_bytes([d[0], d[1], d[2], d[3]]))
    }
    pub fn w8(&self, addr: u16, v: u8) -> bool {
        self.write_bytes(u32::from(addr), &[v])
    }
    pub fn w16(&self, addr: u16, v: u16) -> bool {
        self.write_bytes(u32::from(addr), &v.to_le_bytes())
    }
    pub fn w32(&self, addr: u16, v: u32) -> bool {
        self.write_bytes(u32::from(addr), &v.to_le_bytes())
    }
    pub fn w32_wide(&self, addr: u32, v: u32) -> bool {
        self.write_bytes(addr, &v.to_le_bytes())
    }
}

impl Drop for Usb {
    fn drop(&mut self) {
        crate::identify::set_in_use(None);
        self.trace_flush();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: (u16, u16) = (0x2357, 0x0116);
    const B: (u16, u16) = (0x2357, 0x0138);

    #[test]
    fn usb3_is_asked_once_for_each_time_it_is_plugged_in() {
        let t0 = Instant::now();
        let at = |s| t0 + Duration::from_secs(s);
        let mut a = Asked::default();
        a.seen(&[A], at(0));
        assert!(a.ask(A, at(0)));
        // still there on USB 2: never again
        for s in 1..100 {
            a.seen(&[A], at(s));
            assert!(!a.ask(A, at(s)));
        }
        // another adapter is asked itself
        assert!(a.ask(B, at(100)));
        // replugged: once more
        a.seen(&[B], at(100));
        a.seen(&[A, B], at(101));
        assert!(a.ask(A, at(101)));
        a.seen(&[A, B], at(150));
        assert!(!a.ask(A, at(150)));
    }

    #[test]
    fn usb3_asking_cannot_become_a_loop() {
        let t0 = Instant::now();
        let mut a = Asked::default();
        // a chip that drops off and comes back every second
        let mut count = |from: u64, to: u64| {
            (from..to)
                .filter(|&s| {
                    let t = t0 + Duration::from_secs(s);
                    a.seen(&[], t);
                    a.seen(&[A], t);
                    a.ask(A, t)
                })
                .count()
        };
        assert_eq!(count(0, 120), ASK_RECENT);
        assert_eq!(count(120, 7200), ASK_MAX - ASK_RECENT);
    }

    #[test]
    fn usb3_is_asked_at_each_port_someone_tries() {
        let t0 = Instant::now();
        let mut a = Asked::default();
        for port in 0..10 {
            let t = t0 + Duration::from_secs(port * 40);
            a.seen(&[], t);
            a.seen(&[A], t);
            assert!(a.ask(A, t));
        }
    }

    #[test]
    fn lost_on_the_switch_until_seen_again() {
        let mut a = Asked::default();
        assert!(a.ask(A, Instant::now()));
        assert!(!a.any_lost());
        a.set_lost(A);
        a.seen(&[B], Instant::now());
        assert!(a.any_lost());
        a.seen(&[A], Instant::now());
        assert!(!a.any_lost());
    }

    #[test]
    fn knows_how_long_ago_it_was_plugged_in() {
        let t0 = Instant::now();
        let at = |s| t0 + Duration::from_secs(s);
        let mut a = Asked::default();
        a.seen(&[A], at(0)); // there before the app: not known
        a.seen(&[A], at(2));
        assert_eq!(a.age(A, at(2)), None);
        a.seen(&[], at(4));
        assert_eq!(a.age(A, at(4)), None);
        a.seen(&[A], at(6));
        a.seen(&[A], at(8));
        assert_eq!(a.age(A, at(9)), Some(Duration::from_secs(3)));
    }
}
