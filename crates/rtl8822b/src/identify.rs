//! Which of the plugged-in USB adapters can be used, by asking the chip rather than by its USB ID.
//!
//! Realtek's Wi-Fi chips answer one vendor request (a register read) straight after plugging in, before any
//! firmware: SYS_CFG2 (0x00FC) holds the chip id (devourer `WiFiDriver.cpp` `read_chip_id`, from halmac
//! `get_chip_info`). 0x0a is the RTL8822B, the chip in every RTL8812BU adapter, whatever ID its maker gave it. The
//! read changes nothing in the adapter, and only devices that look like USB Wi-Fi adapters are asked.
//!
//! Windows only lets a program talk to an adapter that has the WinUSB driver; one that still has its Wi-Fi driver
//! is listed as such ([`Verdict::OtherDriver`]).

use std::sync::Mutex;
use std::time::Duration;

use nusb::transfer::{ControlIn, ControlType, Recipient, TransferError};
use nusb::{DeviceInfo, MaybeFuture};

use crate::adapters::{LinkSpeed, lookup};

/// SYS_CFG2's chip id on an RTL8822B.
pub const CHIP_8822B: u8 = 0x0a;
/// Read for a moment after a cold plug-in, before the chip settles.
pub(crate) const CHIP_COLD: u8 = 0x50;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// An RTL8822B (RTL8812BU adapter): works with this app.
    Compatible,
    /// The adapter this program has open now.
    InUse,
    /// Another Realtek chip (its id): no IQ capture this app can use.
    OtherChip(u8),
    /// No answer to Realtek's request: another maker's chip.
    NotRealtek,
    /// Windows: it has another driver than WinUSB (the driver's name); Linux: the app may not open it. Either
    /// way it cannot be asked.
    OtherDriver(String),
    /// Another program has it, or it could not be opened.
    Busy(String),
}

/// A plugged-in device that is, or may be, a usable adapter.
#[derive(Debug, Clone)]
pub struct Candidate {
    pub vendor_id: u16,
    pub product_id: u16,
    pub name: String,
    pub speed: LinkSpeed,
    /// One of the user's own IDs (`set_user_ids`).
    pub added: bool,
    pub verdict: Verdict,
}

/// The adapter this program has open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InUse {
    pub vendor_id: u16,
    pub product_id: u16,
    pub name: String,
    pub usb3: bool,
    pub(crate) port: (String, Vec<u8>),
}

static IN_USE: Mutex<Option<InUse>> = Mutex::new(None);
static USER_IDS: Mutex<Vec<(u16, u16)>> = Mutex::new(Vec::new());
/// Devices already asked and found unusable: the app looks for an adapter every second, and need not ask again.
static REJECTED: Mutex<Vec<(Key, Verdict)>> = Mutex::new(Vec::new());
/// One question at a time (the search and the app's list can overlap).
static ASKING: Mutex<()> = Mutex::new(());

type Key = (u16, u16, String, Vec<u8>);

fn key(d: &DeviceInfo) -> Key {
    (
        d.vendor_id(),
        d.product_id(),
        d.bus_id().to_string(),
        d.port_chain().to_vec(),
    )
}

/// The user's own adapter IDs, first choice first: looked for before the built-in list.
pub fn set_user_ids(ids: Vec<(u16, u16)>) {
    *USER_IDS.lock().unwrap() = ids;
}

pub fn user_ids() -> Vec<(u16, u16)> {
    USER_IDS.lock().unwrap().clone()
}

pub fn in_use() -> Option<InUse> {
    IN_USE.lock().unwrap().clone()
}

pub(crate) fn set_in_use(u: Option<InUse>) {
    *IN_USE.lock().unwrap() = u;
}

/// The adapters a Realtek chip id belongs to.
pub fn chip_name(id: u8) -> Option<&'static str> {
    Some(match id {
        0x04 => "RTL8812AU",
        0x05 => "RTL8811AU or RTL8821AU",
        0x08 => "RTL8814AU",
        0x09 => "RTL8811CU or RTL8821CU",
        CHIP_8822B => "RTL8812BU",
        0x13 => "RTL8812CU or RTL8822CU",
        0x16 => "RTL8731BU or RTL8733BU",
        0x17 => "RTL8812EU or RTL8822EU",
        _ => return None,
    })
}

/// A USB ID as people copy it: `2357:0116`, `2357 0116`, `0x2357, 0x0116`, `VID_2357&PID_0116`, or the two lines
/// System Information shows ("USB Vendor ID: 0x2357", "USB Product ID: 0x0116", in either order).
pub fn parse_id(s: &str) -> Option<(u16, u16)> {
    let s = s.to_ascii_lowercase();
    let hex_at = |t: &str| {
        let h: String = t.chars().take_while(char::is_ascii_hexdigit).collect();
        (!h.is_empty() && h.len() <= 4)
            .then(|| u16::from_str_radix(&h, 16).ok())
            .flatten()
    };
    let after = |tag: &str| s.find(tag).and_then(|i| hex_at(&s[i + tag.len()..]));
    let id = if s.contains("vid_") || s.contains("pid_") {
        (after("vid_")?, after("pid_")?)
    } else {
        let labelled = |word: &str| {
            let t = &s[s.find(word)?..];
            hex_at(&t[t.find("0x")? + 2..])
        };
        if let (Some(v), Some(p)) = (labelled("vendor"), labelled("product")) {
            (v, p)
        } else {
            let parts: Vec<&str> = s
                .split(|c: char| !c.is_ascii_alphanumeric())
                .filter(|t| !t.is_empty())
                .map(|t| t.strip_prefix("0x").unwrap_or(t))
                .collect();
            let [v, p] = parts[..] else { return None };
            if !(v.len() == 4 && p.len() == 4) {
                return None;
            }
            (
                u16::from_str_radix(v, 16).ok()?,
                u16::from_str_radix(p, 16).ok()?,
            )
        }
    };
    (id.0 != 0).then_some(id)
}

/// Makers that sell Realtek USB Wi-Fi adapters under their own IDs.
const WIFI_VENDORS: &[u16] = &[
    0x0bda, // Realtek
    0x2357, // TP-Link
    0x0411, // Buffalo
    0x050d, // Belkin
    0x056e, // Elecom
    0x0586, // ZyXEL
    0x0846, // Netgear
    0x0b05, // ASUS
    0x0db0, // MSI
    0x0e66, // Hawking
    0x13b1, // Linksys
    0x2001, // D-Link
    0x2019, // Planex
    0x20f4, // TRENDnet
    0x2c4e, // Mercusys
    0x7392, // Edimax
];

/// Worth asking: a vendor-specific device from a Wi-Fi maker, or one that calls itself Wi-Fi. Keyboards, drives,
/// cameras, sound, hubs, wired network adapters, card readers and Realtek TV sticks are left alone.
fn looks_like_wifi(d: &DeviceInfo) -> bool {
    let words = format!(
        "{} {}",
        d.manufacturer_string().unwrap_or_default(),
        d.product_string().unwrap_or_default()
    )
    .to_ascii_lowercase();
    let classes: Vec<u8> = d.interfaces().map(|i| i.class()).collect();
    wifi_like(d.vendor_id(), d.product_id(), d.class(), &classes, &words)
}

fn wifi_like(vid: u16, pid: u16, class: u8, interfaces: &[u8], words: &str) -> bool {
    const VENDOR: u8 = 0xff;
    const BLUETOOTH: u8 = 0xe0; // (a Wi-Fi and Bluetooth combination has both)
    if class == 0x09 || interfaces.iter().any(|c| !matches!(*c, VENDOR | BLUETOOTH)) {
        return false;
    }
    // (Windows lists no interfaces for a device with a driver of its own)
    if !interfaces.is_empty() && !interfaces.contains(&VENDOR) {
        return false;
    }
    let realtek_other =
        vid == 0x0bda && matches!(pid, 0x0100..=0x03ff | 0x2832 | 0x2838 | 0x8050..=0x815f);
    let other_kind = [
        "ethernet", "gbe", " lan", "card", "reader", "rtl2838", "dvb",
    ]
    .iter()
    .any(|w| words.contains(w));
    if realtek_other || other_kind {
        return false;
    }
    WIFI_VENDORS.contains(&vid)
        || ["802.11", "wlan", "wi-fi", "wifi", "wireless"]
            .iter()
            .any(|w| words.contains(w))
}

/// Windows: the driver that keeps the device from being opened, if it is not WinUSB.
fn other_driver(d: &DeviceInfo) -> Option<String> {
    #[cfg(windows)]
    {
        // (usbccgp: a composite device, whose parts have drivers of their own; opening tells)
        match d.driver() {
            Some(n) if n.eq_ignore_ascii_case("winusb") || n.eq_ignore_ascii_case("usbccgp") => {
                None
            }
            Some(n) => Some(n.to_string()),
            None => Some("none".to_string()),
        }
    }
    #[cfg(not(windows))]
    {
        let _ = d;
        None
    }
}

/// Asks the chip what it is.
fn ask(d: &DeviceInfo) -> Verdict {
    let _one = ASKING.lock().unwrap();
    if let Some(n) = other_driver(d) {
        return Verdict::OtherDriver(n);
    }
    let dev = match d.open().wait() {
        Ok(x) => x,
        Err(e) => return open_failed(&e.to_string()),
    };
    // Windows can only send requests through a claimed interface; elsewhere nothing need be claimed (or taken from
    // the system's own driver)
    #[cfg(windows)]
    let dev = match dev
        .claim_interface(crate::usb::Usb::find_wifi_interface(&dev))
        .wait()
    {
        Ok(x) => x,
        Err(e) => return open_failed(&e.to_string()),
    };
    let mut last = Verdict::OtherChip(CHIP_COLD);
    for _ in 0..8 {
        let r = dev
            .control_in(
                ControlIn {
                    control_type: ControlType::Vendor,
                    recipient: Recipient::Device,
                    request: 0x05,
                    value: crate::mac::REG_SYS_CFG2,
                    index: 0,
                    length: 1,
                },
                Duration::from_millis(300),
            )
            .wait();
        last = match r.as_deref() {
            Ok([CHIP_8822B]) => return Verdict::Compatible,
            Ok([CHIP_COLD]) => Verdict::OtherChip(CHIP_COLD), // settling: ask again
            Ok([id]) => return Verdict::OtherChip(*id),
            Ok(_) | Err(TransferError::Stall | TransferError::Cancelled) => {
                return Verdict::NotRealtek;
            }
            Err(e) => return Verdict::Busy(e.to_string()),
        };
        std::thread::sleep(Duration::from_millis(60));
    }
    last
}

fn open_failed(e: &str) -> Verdict {
    if e.contains("incompatible driver") {
        Verdict::OtherDriver("not WinUSB".into())
    } else if crate::usb::no_access(e) {
        Verdict::OtherDriver("no access".into())
    } else {
        Verdict::Busy(e.to_string())
    }
}

fn speed_of(d: &DeviceInfo) -> LinkSpeed {
    match d.speed() {
        Some(nusb::Speed::Super | nusb::Speed::SuperPlus) => LinkSpeed::Usb3,
        Some(_) => LinkSpeed::Usb2OrSlower,
        None => LinkSpeed::Unknown,
    }
}

/// What to call a device: its name in the list of known adapters, else what it calls itself.
pub(crate) fn name_of(d: &DeviceInfo) -> String {
    lookup(d.vendor_id(), d.product_id())
        .map(|a| a.name.to_string())
        .or_else(|| d.product_string().map(|s| s.trim().to_string()))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "USB adapter".to_string())
}

/// Every plugged-in device that is or may be a usable adapter, each asked what chip it has. Takes a few
/// milliseconds each, up to half a second for one that does not answer.
pub fn check_all() -> Result<Vec<Candidate>, nusb::Error> {
    REJECTED.lock().unwrap().clear();
    let (mine, open) = (user_ids(), in_use());
    let mut v: Vec<Candidate> = nusb::list_devices()
        .wait()?
        .filter_map(|d| {
            let id = (d.vendor_id(), d.product_id());
            let added = mine.contains(&id);
            if !added && lookup(id.0, id.1).is_none() && !looks_like_wifi(&d) {
                return None;
            }
            let ours = open.as_ref().is_some_and(|u| {
                (u.vendor_id, u.product_id) == id
                    && u.port.0 == d.bus_id()
                    && u.port.1 == d.port_chain()
            });
            Some(Candidate {
                vendor_id: id.0,
                product_id: id.1,
                name: name_of(&d),
                speed: speed_of(&d),
                added,
                verdict: if ours { Verdict::InUse } else { ask(&d) },
            })
        })
        .collect();
    v.sort_by_key(|c| match c.verdict {
        Verdict::InUse => 0,
        Verdict::Compatible => 1,
        Verdict::Busy(_) | Verdict::OtherDriver(_) => 2,
        _ => 3,
    });
    Ok(v)
}

/// What [`pick`] found when there is no adapter to use.
pub(crate) enum NoPick {
    /// Nothing that could be one.
    Nothing,
    /// The user's own ID, but another chip.
    NotUsable(String, Verdict),
    /// May be one, but cannot be asked (Windows: its Wi-Fi driver; Linux: no access).
    OtherDriver(String),
}

/// The adapter to open: one of the user's IDs, else a known one, else any whose chip is an RTL8822B.
pub(crate) fn pick(all: Vec<DeviceInfo>) -> Result<DeviceInfo, NoPick> {
    let label = |d: &DeviceInfo| {
        format!(
            "{} ({:04x}:{:04x})",
            name_of(d),
            d.vendor_id(),
            d.product_id()
        )
    };
    let mut why = NoPick::Nothing;
    for (v, p) in user_ids() {
        for d in all
            .iter()
            .filter(|d| (d.vendor_id(), d.product_id()) == (v, p))
        {
            if lookup(v, p).is_some() && other_driver(d).is_none() {
                return Ok(d.clone());
            }
            match ask_once(d) {
                Verdict::Compatible => return Ok(d.clone()),
                Verdict::OtherDriver(_) => why = NoPick::OtherDriver(label(d)),
                // in use: let opening it say so
                Verdict::Busy(_) | Verdict::InUse => return Ok(d.clone()),
                x => why = NoPick::NotUsable(label(d), x),
            }
        }
    }
    let known: Vec<&DeviceInfo> = all
        .iter()
        .filter(|d| lookup(d.vendor_id(), d.product_id()).is_some())
        .collect();
    if let Some(d) = known.iter().find(|d| other_driver(d).is_none()) {
        return Ok((*d).clone());
    }
    for d in all
        .iter()
        .filter(|d| lookup(d.vendor_id(), d.product_id()).is_none() && looks_like_wifi(d))
    {
        match ask_once(d) {
            Verdict::Compatible => {
                log::info!(
                    "usb: {} is not a known adapter, but its chip is an RTL8822B: using it",
                    label(d)
                );
                return Ok(d.clone());
            }
            Verdict::OtherDriver(_) if matches!(why, NoPick::Nothing) => {
                why = NoPick::OtherDriver(label(d));
            }
            _ => {}
        }
    }
    // a known adapter with the wrong driver (Windows): opening it says what to do
    match known.first() {
        Some(d) => Ok((*d).clone()),
        None => Err(why),
    }
}

/// [`ask`], but a device found unusable is not asked again while it stays plugged in there.
fn ask_once(d: &DeviceInfo) -> Verdict {
    let k = key(d);
    if let Some((_, v)) = REJECTED.lock().unwrap().iter().find(|(x, _)| *x == k) {
        return v.clone();
    }
    let v = ask(d);
    if matches!(v, Verdict::OtherChip(_) | Verdict::NotRealtek) {
        log::info!("usb: {:04x}:{:04x} cannot be used: {v:?}", k.0, k.1);
        REJECTED.lock().unwrap().push((k, v.clone()));
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_ids_as_people_paste_them() {
        for s in [
            "2357:0116",
            " 2357 0116 ",
            "0x2357, 0x0116",
            "0x2357:0x0116",
            r"USB\VID_2357&PID_0116&REV_0210",
            "USB Vendor ID: 0x2357\nUSB Product ID: 0x0116",
            "Product ID: 0x0116  Vendor ID: 0x2357 (TP-Link)",
        ] {
            assert_eq!(parse_id(s), Some((0x2357, 0x0116)), "{s:?}");
        }
        for s in [
            "",
            "2357",
            "hello",
            "2357:01167",
            "23:01",
            "0000:0000",
            "2357:zzzz",
            "a:b:c",
        ] {
            assert_eq!(parse_id(s), None, "{s:?}");
        }
    }

    #[test]
    fn asks_wifi_adapters_and_leaves_the_rest_alone() {
        // the T5U Plus as an adapter nobody has heard of, and one from an unknown maker
        assert!(wifi_like(
            0x2357,
            0x0999,
            0,
            &[0xff],
            "realtek 802.11ac nic"
        ));
        assert!(wifi_like(0x1234, 0x5678, 0, &[0xff], "acme 802.11ac wlan"));
        assert!(wifi_like(0x0bda, 0xb82c, 0, &[0xe0, 0xe0, 0xff], "")); // with Bluetooth
        assert!(wifi_like(0x2357, 0x0999, 0, &[], "")); // Windows, its own driver
        // keyboard, drive, hub, wired network, TV stick, serial port, microphone
        assert!(!wifi_like(
            0x0b05,
            0x1866,
            0,
            &[0x03, 0x03],
            "asus keyboard"
        ));
        assert!(!wifi_like(0x0bda, 0x9210, 0, &[0x08], "realtek nvme"));
        assert!(!wifi_like(0x0bda, 0x5411, 0x09, &[0x09], "usb hub"));
        assert!(!wifi_like(
            0x0bda,
            0x8153,
            0,
            &[0xff],
            "realtek usb 10/100/1000 lan"
        ));
        assert!(!wifi_like(0x0bda, 0x2838, 0, &[0xff], "rtl2838uhidir"));
        assert!(!wifi_like(
            0x0403,
            0x6001,
            0,
            &[0xff],
            "ftdi ft232r usb uart"
        ));
        assert!(!wifi_like(
            0x1234,
            0x0001,
            0,
            &[0x01, 0x03],
            "wireless microphone rx"
        ));
    }
}
