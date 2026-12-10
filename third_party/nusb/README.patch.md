# nusb 0.2.9, patched

Upstream: https://github.com/kevinmehall/nusb, version 0.2.9 from crates.io (MIT OR Apache-2.0, see LICENSE-MIT
and LICENSE-APACHE). FPV_Snowcatcher adds one method, `Interface::winusb_handle()` (Windows only, in
`src/device.rs`), so `wsdr` can queue its bulk-IN reads straight to WinUSB as libusb does. Nothing else changed.
