//! Userspace bring-up of the Realtek RTL8822B ("Jaguar2"), the chip in RTL8812BU USB adapters.
//!
//! Port of the 8822B subset of OpenIPC/devourer (upstream commit `80f0284`, as pinned by wifi-sdr):
//! `src/jaguar2/*` (8822B parts), `UsbTransport`, `UsbOpen`, `RtlAdapter`, `WiFiDriver`, `PhyTableLoader`, `LaCapture`.
//!
//! Status: Phase 2. Full RX bring-up (`Device::bring_up`), matching devourer's register writes in order (TX power
//! and thermal TX tracking are left out). Not yet ported: the USB 2 <-> 3 switch (`usbmode`).
//! - `usb`: open / reset / claim, register access over vendor control transfers, bulk OUT
//! - `power`, `fw`, `mac`, `efuse`: power-on, firmware download, MAC / USB config, efuse map
//! - `hal`, `iqk`, `tables`: PHY tables (generated from the upstream C arrays), RF set-up, channel, calibrations

pub mod adapters;
pub mod chip;
pub mod device;
pub mod efuse;
pub mod fw;
pub mod hal;
pub mod identify;
pub mod iqk;
pub mod mac;
pub mod power;
pub mod tables;
pub mod usb;

pub use adapters::{SUPPORTED_ADAPTERS, SupportedAdapter, lookup};
pub use chip::{Chip, Error};
pub use device::{Device, Stage};
pub use identify::{
    Candidate, InUse, Verdict, check_all, chip_name, in_use, parse_id, set_user_ids, user_ids,
};
pub use usb::{Usb, UsbError};
