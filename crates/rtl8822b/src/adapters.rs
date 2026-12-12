//! Which USB adapters carry an RTL8822B, and finding them on the bus.
//!
//! IDs from wifi-sdr's README / `src/session.h` alias table and fpvDROID's README.
//! The RTL8812AU (`0bda:8812`) is deliberately absent: it has no LA block and cannot stream IQ.

/// A USB adapter known (or expected) to be an RTL8812BU.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SupportedAdapter {
    pub vendor_id: u16,
    pub product_id: u16,
    pub name: &'static str,
    /// Confirmed working, by an upstream project or with this app.
    pub tested: bool,
}

pub const SUPPORTED_ADAPTERS: &[SupportedAdapter] = &[
    SupportedAdapter {
        vendor_id: 0x0bda,
        product_id: 0xb812,
        name: "RTL8812BU (Realtek ID)",
        tested: true,
    },
    SupportedAdapter {
        vendor_id: 0x2357,
        product_id: 0x0115,
        name: "TP-Link Archer T4U v3",
        tested: true,
    },
    SupportedAdapter {
        vendor_id: 0x2357,
        product_id: 0x012d,
        name: "TP-Link Archer T3U",
        tested: true,
    },
    SupportedAdapter {
        vendor_id: 0x2357,
        product_id: 0x0138,
        name: "TP-Link Archer T3U Plus",
        tested: true,
    },
    // two separate external antennas; chip id 0x0a, same cut as the T3U Plus
    SupportedAdapter {
        vendor_id: 0x2357,
        product_id: 0x0116,
        name: "TP-Link Archer T5U Plus",
        tested: true,
    },
];

/// Look up a vendor/product pair.
pub fn lookup(vendor_id: u16, product_id: u16) -> Option<&'static SupportedAdapter> {
    SUPPORTED_ADAPTERS
        .iter()
        .find(|a| a.vendor_id == vendor_id && a.product_id == product_id)
}

/// The USB link an adapter is on. Streaming video needs `Super` (USB 3); at `High` (USB 2) only 20 MS/s or less.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkSpeed {
    Usb2OrSlower,
    Usb3,
    Unknown,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_the_t4u_v3_and_not_the_8812au() {
        assert_eq!(
            lookup(0x2357, 0x0115).unwrap().name,
            "TP-Link Archer T4U v3"
        );
        assert!(lookup(0x0bda, 0x8812).is_none());
    }
}
