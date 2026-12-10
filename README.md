# FPV_Snowcatcher

Receive **analog 5.8 GHz FPV drone video** on a Mac or Windows PC with a cheap **RTL8812BU USB Wi-Fi adapter**
used as a software-defined radio. The PAL/NTSC picture is decoded in software, shown full screen with low latency
(on a TV or laptop) and **recorded to video files (DVR)**.

A Rust port of [fpvDROID](https://github.com/Auburn/fpvDROID), [wifi-sdr](https://github.com/snokvist/wifi-sdr) and
[devourer](https://github.com/OpenIPC/devourer); see `NOTICE.md`. Licence: GPL-2.0-only.

> **Status: Phase 0, skeleton.** It does not receive video yet. See [PLAN.md](PLAN.md).

## Hardware

- An RTL8812BU adapter: **TP-Link Archer T4U v3** (`2357:0115`), Archer T3U (`2357:012d`), Archer T3U Plus
  (`2357:0138`, untested) or Realtek's own ID (`0bda:b812`). **RTL8812AU adapters do not work.**
- A **USB 3** port (≈160 MB/s per adapter). Use a good USB 3 hub if you need one.
- Windows only: replace the adapter's driver with WinUSB once, using [Zadig](https://zadig.akeo.ie/).

## Build

```sh
cargo build --release
cargo test
```

## What works now

```sh
cargo run -p fpv-snowcatcher -- probe                  # find adapters and show whether each is on USB 3
cargo run -p fpv-snowcatcher -- channels               # band/channel table
cargo run -p sim -- tone /tmp/tone            # write a test capture (tone.cs16 + tone.json)
cargo run -p replay -- info /tmp/tone.cs16    # inspect any .cs16 capture, including ones from upstream tools
```

## Layout

| Path | What |
|---|---|
| `crates/rtl8822b` | Chip bring-up (port of devourer, 8822B subset) |
| `crates/wsdr` | The adapter as an SDR (port of wifi-sdr) |
| `crates/fpv-dsp` | Analog video decoder (port of fpvDROID `native/dsp`) |
| `crates/fpv-radio` | Threads, scan, gain, fallback (port of fpvDROID `native/radio`) |
| `crates/fpv-dvr` | Recording: IQ captures now, video in Phase 4 |
| `apps/fpv-snowcatcher` | The desktop app |
| `tools/replay`, `tools/sim` | Offline decode and test-signal tools |
| `firmware/` | On-chip programs (Phase 2) |
| `upstream/` | Reference clones of the C++ projects (git-ignored) |
