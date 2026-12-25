# FPV_Snowcatcher (Rust analog FPV decoder): Project Plan

A desktop app for macOS and Windows (Linux as a bonus). It receives **analog 5.8 GHz FPV video** with a cheap
**RTL8812BU USB Wi-Fi adapter** used as a software-defined radio, decodes the PAL/NTSC picture in software,
shows it full screen (TV or laptop) with low latency, and **records it to a video file (DVR)**.

The whole thing is written in Rust. It is a port of the open-source C++ projects that proved the technique, and
it will be released under the same licence: **GPL-2.0-only**.

---

## 1. Where the code comes from

All upstream projects are cloned into `upstream/` (reference only, not part of our build; ~3.9 GB because of
devourer's reference trees). The commits we port from:

| Project | Commit | What we take from it | Licence |
|---|---|---|---|
| [OpenIPC/devourer](https://github.com/OpenIPC/devourer), as pinned in wifi-sdr | `80f0284` (2026-12-01) | Chip bring-up for the RTL8822B only (Jaguar2): USB transport, power sequence, firmware download, MAC/PHY/RF init, PHY tables, tuning, gain. | GPL-2.0-only |
| [gilankpam/wifi-sdr](https://github.com/gilankpam/wifi-sdr), branch used by fpvDROID | `6b70d22` (2026-12-01) | The SDR trick: logic-analyser (LA) ring, on-chip MIPS streamer program, C2H bulk-IN reassembly, `Receiver` (open, tune, stream, restart on fault). | GPL-2.0-only |
| [snokvist/wifi-sdr](https://github.com/snokvist/wifi-sdr) (original) | `71a9941` (2026-12-09) | Research notes (FINDINGS, c2h-wedge, USB 3 mode switch). Reference only. | GPL-2.0-only |
| [Auburn/fpvDROID](https://github.com/Auburn/fpvDROID) | `565a8b6` (2026-12-09) | **Main DSP and radio reference.** Analog decoder (`native/dsp`), diversity, blind-spot repair, DC restore, line separator, gain control, scan, fallback policy, recording format, tests. | GPL-2.0 (stated in README; no LICENSE file) |
| [gilankpam/kepyur](https://github.com/gilankpam/kepyur) | `bd401c4` (2026-12-08) | The base fpvDROID forked from. Cross-check and history only. | GPL-2.0 |
| [scerstt/PlayRX](https://github.com/scerstt/PlayRX) | `5499ebb` (2026-12-04) | **Desktop reference:** Mac/Windows USB handling, Windows low-latency line-by-line drawing, thread priority (MMCSS), several adapters. It has **no recording**, so our DVR is new. | GPL-2.0 |

Rough amount of C++ to port (analog path only; HDZero digital left out):

| Area | Source | Size |
|---|---|---|
| RTL8822B driver subset | devourer `src/jaguar2` (8822B parts), `UsbTransport`, `UsbOpen`, `RtlAdapter`, `WiFiDriver`, `PhyTableLoader`, `LaCapture` | ~10–12k lines, plus about 20k lines of generated tables and a firmware blob (these become data, not hand-ported code) |
| SDR streamer | wifi-sdr `src/` core (`rtlreg`, `session`, `la88xx`, `cpu88xx`, `c2h88xx`, `stream88xx`, `receiver`, `usbmode`) plus the `fw/*.S` on-chip programs | ~2.6k lines, plus MIPS assembly |
| Analog DSP | fpvDROID `native/dsp` (excluding `hdz/`, `digital`, `wifi`) | ~4k lines |
| Radio orchestration | fpvDROID `native/radio` (excluding `hdz_*`) | ~4k lines |
| Tests | fpvDROID `native/tests` (decoder, weak signal, DC restore, scan) | ~4k lines |

---

## 2. Target architecture (Cargo workspace)

```
FPV_Snowcatcher/
├─ crates/
│  ├─ rtl8822b/      chip bring-up: USB transport, power-on, firmware, MAC/PHY/RF init, tune, gain
│  ├─ wsdr/          LA ring, on-chip streamer upload, C2H reassembly, Receiver (BankMeta, faults, restart)
│  ├─ fpv-dsp/       pure DSP, no I/O: channel filter, FM demod, sync, lines, colour, comb, deinterlace, diversity, spectrum
│  ├─ fpv-radio/     orchestration: threads, scan/sweep, gain control, 40→20 MS/s fallback, frame gate
│  └─ fpv-dvr/       video encoder + crash-safe muxer, raw IQ recorder (.cs16 + .json, kp_replay compatible)
├─ apps/
│  └─ fpv-snowcatcher/        desktop app: winit + wgpu + egui, full screen, channel picker, spectrum, stats, record
├─ tools/
│  ├─ replay/        CLI: decode a .cs16 capture to PNG frames or MP4 (testing and regression)
│  └─ sim/           CLI: synthetic PAL/NTSC FM signal generator (tests without hardware)
├─ firmware/         on-chip MIPS .S sources + prebuilt .bin, and the script to rebuild them
└─ upstream/         reference clones (git-ignored)
```

Data flow:

```
USB bulk-IN (≈160 MB/s at 40 MS/s, USB 3)
  └─ wsdr: reassemble 64 KiB banks → check gaps and staleness → IQ banks (paths A + B)
      └─ fpv-dsp: [combine A+B] → channel filter → FM discriminator → DC/blind-spot repair
                  → sync levels → horizontal/vertical sync → line hold → burst lock → luma/chroma → comb
                  → picture lines
          ├─ live view: upload each line as it is ready → wgpu texture → screen (low latency)
          └─ DVR: whole frames → bounded queue (drops frames for the recording, never stalls the live view)
                  → H.264 encoder → crash-safe MP4/MKV
```

Main crate choices (each is confirmed by a short trial in its phase):

| Need | Choice | Why / fallback |
|---|---|---|
| USB | **`nusb`** (pure Rust; IOKit on Mac, WinUSB on Windows) | No libusb needed. Fallback: **`rusb`** (libusb, the same library upstream uses, proven by PlayRX on Mac and Windows). |
| DSP | `num-complex`, hand-written filters (direct ports of `biquad.h`, `vec.h`), `rustfft` for the spectrum | Keep the maths identical to upstream so output can be compared. |
| Threads | `std::thread` + `crossbeam-channel`, platform priority (MMCSS on Windows, QoS class on Mac) | Mirror upstream thread placement. |
| Display/UI | `winit` + `wgpu` + `egui` | Cross-platform full screen; line-by-line texture updates. |
| Video encode | **`openh264`** (software; Cisco binary is BSD-licensed) | Portable, enough for 720×576 at 50 fps. Later: VideoToolbox / Media Foundation hardware encode. |
| Container | Fragmented MP4 or Matroska (crate chosen in Phase 4) | Must survive a crash or power cut without losing the file. |
| Benchmarks/tests | `criterion`, built-in `cargo test` | |

---

## 3. Phases

The core method: **the upstream C++ build is our oracle.** Every Rust piece is checked against the C++ code on
the same inputs (same IQ recordings, same register writes) before we move on. This turns "port 20k lines of
radio code" into a series of small, checkable steps.

### Phase 0: Hardware check and reference baseline (adapter day)

1. Plug the adapter into a **USB 3** port (directly, or through a good USB 3 hub).
2. Quickest check: open https://gilankpam.github.io/kepyur/ in Chrome or Edge (WebUSB), power the drone and confirm a picture.
3. Build **PlayRX** on the Mac (`upstream/PlayRX/docs/INSTALL-MAC.md`) and confirm the live picture. This is the
   benchmark for latency and quality.
4. Build the C++ reference tools on the Mac: wifi-sdr (`wsdr_probe`) and fpvDROID's desktop tools (`kp_replay`,
   `kp_live`, `kp_sim`). The on-chip programs need `mipsel` binutils (Homebrew), or we take prebuilt ones.
5. **Record test captures** (`.cs16` + `.json`): drone on the bench and at range, strong and weak signal, PAL and NTSC
   if the camera switches, two or three channels, 5–10 s each. At 40 MS/s each path is ~160 MB/s, so clips stay short.
   These are the test fixtures for everything after this. Keep them out of git (shared folder or Git LFS).
6. `git init`, add `LICENSE` (GPL-2.0), a `NOTICE` crediting every upstream project, and `.gitignore` (`upstream/`,
   `target/`, captures).

**Done when:** the hardware works on this Mac, the reference tools build, and we have a set of real captures.

### Phase 1: DSP port, offline (no hardware needed)

> **Status (2026-12-10): core decoder ported.** `fpv-dsp` now has the front end, decoder (NTSC/PAL, comb and
> classic luma, colour, sparkle repair, adaptive comb, smooth lines) and spectrum scanner, ported from PlayRX
> v0.9.3.43's kepyur DSP. On `captures/r8_beside` the Rust output matches the C++ reference frames to within 1
> level per pixel (mean PSNR 93.5 dB, all 295 frames) with identical lock statistics, at 2.5x real time (C++: 2.8x).
> Check with `replay decode CAPTURE --frames OUT` then `replay compare OUT CAPTURE.frames.rgb0`.
> Still to port: denoise, edge colour, still weave, widescreen signal, line sink, then fpvDROID's improvements.

Port `fpv-dsp` plus the `replay` and `sim` CLIs. Work from recordings only, in this order, comparing the Rust
output with the C++ `kp_replay` output after each step:

1. IQ file reader, channel filter, FM discriminator (`channel_filter`, `demod`). Compare the demodulated waveform sample by sample.
2. Sync levels, horizontal and vertical sync, line hold, field rhythm → **first black-and-white picture**.
3. DC restore and blind-spot repair (the chip's ~5–6 µs DC filter undone).
4. Colour: burst lock, `filter_colour`, PAL and NTSC chroma → **colour picture**.
5. Line separator (comb), deinterlace, picture filters (sparkle repair, smoothing).
6. Two-path diversity (`combine`: Combine / Best / Off).
7. Spectrum.
8. Port the upstream unit tests (`decoder_tests`, `weak_signal_tests`, `dc_restore_tests`) to Rust.

**Done when:** on every capture, Rust frames match C++ frames within a small tolerance (PSNR threshold in a test);
the decoder runs at **≥ 1.5× real time at 40 MS/s** on this Mac (criterion benchmark); `cargo test` is green.

### Phase 2: Driver and streamer port (`rtl8822b` + `wsdr`)

> **Status (2026-12-10): driver and streamer ported; the all-Rust chain decodes the quad.** `rtl8822b` brings the
> adapter up (power-on, firmware, MAC / USB config, PHY tables, kfree, TRX mode, channel, LCK, IQK, RFE / BF init,
> coex, RX enable) and `wsdr` runs the LA ring + on-chip streamer and reassembles the banks. Checked against the C++
> driver by USB trace (`tools/usbtrace`, `scripts/trace-diff.py`): every register write matches in order except the
> 22 TX-power writes we skip on purpose; two read-modify-write values differ only because the chip read back
> different state (RF 0x00 gain bits, 0x1D upper nibble). `fpv-snowcatcher record MHZ OUT` streamed 1 s at 40 MS/s with 0
> strays, stale or dropped banks and the C++ timing (ship max 179 us). A 5 s capture of R8 recorded
> this way (`captures/r8_rust`) decodes NTSC, 96.6% of lines locked, colour on, 295 frames, 0 losses, and the Rust
> and C++ decoders agree on it (mean PSNR 95.6 dB, largest pixel difference 1). Not yet done: the USB 2 -> 3 switch (`usbmode`; the adapter already sits on USB 3 after a reset),
> the restarting receiver (`receiver.cpp`, with the live app), live gain, both-path (dma 4) capture.

Hardest part: undocumented chip registers, so we copy behaviour exactly. Steps, each tested on the adapter:

1. Find, open and claim the adapter (Realtek `0bda:b812`, T4U v3 `2357:0115`, T3U `2357:012d`, T3U Plus `2357:0138`);
   register read and write; USB 3 mode switch (`request_usb3`).
2. Power-on sequence, firmware download, MAC init.
3. PHY/RF init from the tables (generated into Rust by a build script from the upstream C arrays), tuning, fixed-gain mode.
4. LA ring set-up, load the MIPS streamer, C2H bulk-IN with **many transfers in flight** (needed for 160 MB/s).
5. Bank reassembly, gap and staleness checks, `BankMeta` (gain per bank), restart on fault, 40 → 20 MS/s fallback.

**Check method:** add a register-write log to the C++ build and to the Rust build, run both, and **diff the
sequences**. They must match apart from timing. Then record a `.cs16` with the Rust driver and decode it with the
C++ `kp_replay`.

**Done when:** 60 s continuous at 40 MS/s with zero faults on the Mac **and** on a Windows PC (WinUSB through Zadig);
Rust captures decode correctly in both Rust and C++.

### Phase 3: Live app MVP (`fpv-snowcatcher`), first flight

> **Status (2026-12-10): first live picture.** `fpv-snowcatcher live R8` runs the radio thread (bring-up, stream, restart
> on faults, reopen after repeated ones) and the DSP thread (carrier search, repeated until a carrier is found;
> demod + decode) in `fpv-radio::live`, and shows each field in an eframe (winit + wgpu + egui) window: 4:3 full
> screen (F), overlay (H), channel / band on the arrow keys (quick retune: `Device::retune` = the channel registers plus wifi-sdr's RF18 re-latch, no new bring-up; `fpv-snowcatcher tune-test`: R1 -> R8 in 13 ms, streaming again in ~42 ms, locked picture in ~145 ms), NO SIGNAL /
> RESTARTING over a dimmed picture. First run on the quad: NTSC, lock 96 %, colour, 60 fps, 0 dropped banks;
> 0.2 ms from a finished field to the GPU upload, 1 frame queued at the display. Rows now go to the GPU as they are decoded
> (`Decoder::set_line_sink`; `replay decode --check-lines` proves the rows add up to each picture exactly, in every
> mode): live, 0.2-0.6 ms from a row decoded to the GPU, ~250-370 rows per repaint. To do: measure glass-to-glass delay (LED + 240 fps camera), thread priorities, gain control, an on-screen channel picker, test on
> Windows and on the TV.

> **Performance (2026-12-11), for slower PCs** (an old 4-core i7 managed only 1.14x and lost ~37 % of the data live):
> the speed test (`bench`) now builds the picture as the window does (it skipped that, ~20 % of the decoder's work);
> smooth lines' slant search computes each pixel's brightness once (same output); the channel filter runs tap by tap
> over all outputs so it vectorises (bit-identical); and the decoder runs on **two threads** (`fpv_dsp::two_core`, as
> PlayRX's two-core patch: the per-sample filters on the decode thread, the rest on a second, the filter half using the
> track half's line period / levels / standard as of 4 blocks earlier, so the output is the same from run to run;
> 49-55 dB against one-thread decoding, differing only in single pixels of the interpolated lines). Live, the
> demodulator stands in for lost banks only while it keeps up (otherwise falling behind fed itself), and its load
> counts the stand-ins. Mac speed test: 3.0x -> 5.6x real time (demod 16 %, decoder 13 % + 18 %). Windows has no
> console window now (a windowed program that attaches to a command prompt's console when run from one).

- Pipeline: receiver → DSP → display, each on its own thread with set priority.
- **Low-latency display:** upload each line as soon as it is decoded (as PlayRX's low-latency mode does), present
  mode Immediate/Mailbox, no extra frame buffering; full screen on any display (TV).
- Controls: band and channel picker (Raceband, Fatshark, Boscam A/B/E, Lowband), auto PAL/NTSC, gain (auto or fixed),
  diversity mode, keyboard shortcuts (F11 full screen, channel up and down, R to record).
- Small on-screen overlay that can be hidden: signal strength, sample rate, dropped banks, **"NO SIGNAL /
  RESTARTING" warning** (the adapter restarts must never look like a frozen picture).
- Latency measurement: an LED on the drone filmed with a 240 fps phone camera (upstream's method). Plus an in-app readout of line age.

**Done when:** you can fly with it indoors on the TV; latency **≤ 35 ms not counting the TV**, about PlayRX's level.

### Phase 4: DVR

> **Status (2026-12-10): recording works.** `fpv_dvr::video::Recorder`: OpenH264 (built from source) on its own
> thread behind an 8-picture queue (drops, never blocks the live view); fragmented MP4 (`fpv_dvr::mp4`), one fragment
> per second (key picture each second), so a `kill -9` loses only the last second (tested); 4:3 aspect stored (8:9
> NTSC, 16:15 PAL); files split before 3.9 GB (FAT32 cards); stops with a message below 150 MB free or when the disk
> goes. Quality High 8 / Medium 4 / Low 2 Mb/s (3.6 / 1.8 / 0.9 GB per hour). In the app: R or the Record button,
> quality menu, folder chooser (any disk: internal, USB, SD card; default `Movies/FPV DVR`), free space shown,
> blinking REC with time and size; settings kept in the config folder. `replay decode --record DIR` records a
> capture. To do: auto-record on signal, raw IQ recording from the app, playback check of a long recording in
> QuickTime.

- **Record button / R key**, and an **auto-record option** that starts on signal and stops after N seconds without signal
  (like goggles).
- Encoding on its own thread with a **bounded queue**: if the computer is too slow, the recording drops frames; the live
  picture is never delayed.
- H.264 at native resolution (720×576 PAL / 720×480 NTSC), 50/60 fps after deinterlacing, in a **crash-safe file**
  (fragmented MP4 or MKV): a crash, unplugged adapter or flat battery keeps everything recorded so far.
- File names with date, time and channel (`FPV_2026-12-10_14-03-22_R1.mp4`); choosable folder (default
  `Movies/FPV DVR` on Mac, `Videos\FPV DVR` on Windows); free-space check and warning.
- Options: record with or without the overlay; **raw IQ recording** (kp_replay-compatible `.cs16`) for re-decoding later
  with a better decoder, with a clear warning about its size (~10 GB per minute).
- Later: hardware encoding (VideoToolbox on Mac, Media Foundation on Windows) to save CPU on small mini PCs.

**Done when:** a 30-minute recording plays in VLC and QuickTime, a file survives killing the app mid-recording, and
recording causes no measurable increase in live latency.

### Phase 5: Extras (in rough order of value)

- Band scan (done 2026-12-10, `fpv_radio::scan`): quick retunes across all 48 channels in ~1.3 s, each channel
  measured over 24 slices of 0.2 ms; Wi-Fi is told apart by its bursts (level moves 4-45 dB vs ~1 dB for a video
  transmitter). Scan panel (S): every channel by band, coloured strong video / weak video / bursty Wi-Fi / quiet,
  click to tune. Auto tune (A): only a strong (>= 15 dB) continuous signal, like a quad near the receiver.
  `fpv-snowcatcher scan` from the command line. Spectrum view (G) done in 0.2.0; a waterfall is still to do.
- Two adapters at once (more diversity or two pilots), following PlayRX.
- HDZero digital decoding (upstream has it; would need its own port).

### Phase 6: Open-source release

- GitHub repository, GPL-2.0-only, `NOTICE` with upstream credits and commits, README with supported adapters and set-up.
- GitHub Actions builds for macOS (Apple silicon), Windows and Linux; tests run on the recorded fixtures (a small trimmed set).
- Windows: Zadig/WinUSB guide or a bundled driver installer. Mac: signed and notarised app if possible.
- Before release, settle the firmware question (below).

---

## 4. Risks and open questions

| Risk | Impact | Mitigation |
|---|---|---|
| **Driver bring-up** is reverse-engineered register work | Highest. A wrong write means no samples or a locked chip. | Register-log diffing against C++; small steps; C++ kept as the oracle. |
| **USB throughput** (160 MB/s continuous) with `nusb` on Mac/Windows | Dropped banks, 20 MS/s fallback | Many queued transfers; fall back to `rusb`/libusb (proven by PlayRX). Some USB 3 controllers and hubs are bad (upstream notes); test ports and hubs. |
| **Adapter restarts / USB lock-ups** (upstream reports some ports wedge every few seconds to minutes) | A frozen picture mid-flight | Clear on-screen warning, fast restart, test each computer and port before flying. |
| **Firmware licence:** the RTL8822B firmware is Realtek's, not GPL | Release blocker | Load `rtw8822b_fw.bin` (as in linux-firmware, which has a redistribution licence), bundle it with that licence file or fetch it on first run. Decide before Phase 6. |
| **On-chip MIPS programs** need a MIPS assembler | Build friction | Commit the `.S` sources (GPL requires the source) **and** prebuilt `.bin`; rebuild script optional. |
| **Upstream moves fast** (commits daily) | We port a moving target | Port from the pinned commits above; review upstream changes at the end of each phase and pull in fixes on purpose. |
| fpvDROID has no LICENSE file (README says GPL-2.0) | Small | Credit it fully; the combined work is GPL-2.0-only through wifi-sdr and devourer anyway. Could ask the author to add one. |
| Intel Macs untested upstream (PlayRX targets Apple silicon) | Unknown | Test early if an Intel Mac matters. |
| TV input lag | Adds 10–100 ms | Use TV Game Mode; the overlay shows our part of the latency so the two can be told apart. |

Legal and safety note (UK): receiving your own drone's video is fine. Flying by video feed needs an observer under CAA
rules. A laptop screen is a single point of failure, so test the app's fault behaviour on the ground first.

---

## 5. Status and to-do list

Released: v0.1.0, v0.1.1, v0.2.0 (2026-12-11), v0.3.0 and v0.3.1 (2026-12-12), v0.4.0 (2026-12-18, Linux), v0.4.1 (2026-12-25, Mac latency), with ready-made Windows, macOS and Linux downloads built by GitHub
Actions from a `v*` tag. Tested on an M-series Mac, a Ryzen 7 mini PC (Windows 11) and an older Intel i7 with a
GTX 1060 (Windows 10).

New in v0.3.0: adapters recognised by their chip (`rtl8822b::identify`: SYS_CFG2 = 0x0a), the Find adapters
window, and adding an adapter by USB ID. Tested on the Mac with a T5U Plus hidden from the known list. On Windows 10 and the Mac with
both TP-Link adapters, switching between them while streaming, and the driver fix and undo on Windows 10. Not yet tried with another chip plugged in.
Windows driver: `fix-windows-driver` makes its own WinUSB package with a better feature score, because Windows' built-in
netrtwlanu.inf (2019) ties with Zadig's (2012) and wins by date.

New in v0.4.0: Linux (x64 and arm64, built on Ubuntu 22.04). Tested on Ubuntu 26.04 live USB (i7 + GTX 1060, nouveau)
and a Raspberry Pi 5 8 GB (Raspberry Pi OS Bookworm). setup-linux.sh: udev rule (uaccess, plugdev), rtw88_8822bu /
88x2bu blacklisted, menu entry; --remove, --check, --id; tested in CI. OpenGL (glow) is the Linux default: Vulkan
froze every few seconds on nouveau (FIFO present) and drew broken menus on the Pi's V3DV. Pi 5: bench 1.28x with one
antenna (demod 77%, decoder 57% + 78%); live DSP load 107-163% with both: only just usable with one antenna.

New in v0.4.1: Mac latency. egui copied its textures before waiting for the display's next free frame, so rows were
32-37 ms old when shown; line age (taken before the wait) read 0.25 ms and hid it. Rows are now copied in a wgpu paint
callback, after the wait (`gpu_picture`), and frames are not held to the refresh on a Mac: held, macOS shows them 28 ms
late whenever it composites the window, in full screen too (its choice). Filmed at 240 fps, light to first change:
59 -> 30 ms (window), 27 ms (full screen). Windows (waits first) and Linux (OpenGL) not measured. A ~2 s spell at
28 ms about 15 s after starting full screen was seen in tests, cause unknown.

To do in a later update (none are needed now):

- **Raspberry Pi 5 speed** (needs about 1.3x more): a build for its Cortex-A76 (`-C target-cpu=cortex-a76`, separate
  from the generic arm64 one); lighter decoder defaults when the speed test is close; one antenna automatically when
  two cannot keep up (useful on slow PCs too); a 20 MHz capture, if the streamer delivers 20 MS/s at 20 MHz bandwidth
  (half the demodulation, but the carrier must sit within +-10 MHz of the tuned channel). An AI accelerator (Hailo)
  cannot help: it runs only quantised neural networks.

- **Next version: MediaTek MT7921AU adapters** (0e8d:7961, many Wi-Fi 6 sticks), once there is one to test with.
  By the projects' own documentation (not tested here) it streams 14-bit IQ continuously over USB 3: up to 80 MS/s,
  or 40 MS/s from both aerials, tuning 5005-5995 MHz.
  - Start from Kismet's userspace driver (github.com/kismetwireless/userspace-wifi, `SDR.md`; macOS and Linux, no
    kernel driver) and Mtk79ICAP (github.com/MtkWifiRev/Mtk79ICAP), which found the capture path and patches the
    firmware as it loads. Check their licences and the firmware's before using any of it.
  - First step: a clean 40 MS/s recording at 5.8 GHz on the Mac, put through the existing decoder.
  - Then a second receiver type beside `rtl8822b` (bring-up, tuning, gain, streaming); the decoder, DVR and window
    stay as they are. Windows is the least certain part: no one has published it, and it would go through WinUSB.
  - Not suitable: MT7925 (snapshots with gaps), MT7612U (no IQ path).
- **Keep the previous session's log.** Each start replaces `fpv-snowcatcher.log`, so opening the app again loses
  the log of a test session. Rename the old one to `fpv-snowcatcher.previous.log` at start-up.
- **Still weave on slower PCs.** It pushed the i7's decoding to 101% of real time and froze the picture now and then,
  so it is off by default. Could switch itself off when the decoding falls behind.
- **Build for CPUs without AVX2**, only if someone needs it (older Celeron, Pentium, Atom).
- **Watch:** the picture once dropped about 1.5 s after a whole-band scan and came back by itself after 5 s; and
  the Mac once lost ~750 data blocks a minute into a run with the quad off. Neither seen again so far.
- Waterfall view under the spectrum.
- Measure glass-to-glass delay (LED and a 240 fps camera).
- Hardware video encoding for the DVR (VideoToolbox, Media Foundation) to save CPU on small PCs.
- Signed and notarised Mac app, if an Apple developer account is ever used.
- Two adapters at once; HDZero digital decoding (both from upstream, both large).
