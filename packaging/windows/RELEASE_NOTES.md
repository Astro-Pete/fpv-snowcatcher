Analog 5.8 GHz FPV drone video on a Mac or Windows PC, from an RTL8812BU USB Wi-Fi adapter: live, full screen and low latency, with a built-in DVR.

### Windows download

**FPV_Snowcatcher-…-windows-x64.zip** below is ready to run: no Rust or build tools needed.

1. Unzip it, e.g. to `C:\FPV_Snowcatcher`.
2. Give the adapter the **WinUSB** driver once, with [Zadig](https://zadig.akeo.ie) or by accepting the driver install in [PlayRX](https://github.com/scerstt/PlayRX/releases/tag/v0.9.3.43).
3. Plug the adapter into a **USB 3** port, power the drone, and double-click `fpv-snowcatcher.exe`. If SmartScreen warns about an unrecognised app: **More info**, then **Run anyway**.

Needs Windows 10 or 11 (64-bit) and a processor with AVX2 (any Ryzen, Intel Core from 2013 on, Intel N100). The zip includes `README.txt` and the user guide PDF.

### macOS

Build the app from source: `scripts/build-macos-app.sh --install` (see the [README](https://github.com/Astro-Pete/fpv-snowcatcher#macos)).

### In this release

- Live view: colour PAL and NTSC, drawn line by line, full screen on any display.
- DVR: H.264 MP4 at High, Medium or Low quality, to any folder or drive.
- Scan of all 48 channels, Auto tune, and channel changes in about 0.15 s.
- Recovery from USB pauses, stream faults and a lost signal.

The zip contains Realtek's RTL8822B firmware from linux-firmware, redistributed unmodified under Realtek's licence (included); it is not covered by the GPL.
