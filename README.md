<p align="center">
  <img src="assets/icon-256.png" width="160" alt="FPV_Snowcatcher icon">
</p>

<h1 align="center">FPV_Snowcatcher</h1>

<p align="center">
  <b>Analog 5.8 GHz FPV drone video on a Mac, Windows PC or Linux computer, from a cheap USB Wi-Fi adapter.</b><br>
  Live, full screen and low latency, with a built-in DVR. No FPV receiver module needed.
</p>

![FPV_Snowcatcher showing a live analog feed from a Mobula6, with its status overlay and control bar](docs/user-guide/assets/live-view.jpg)

FPV_Snowcatcher turns an **RTL8812BU USB Wi-Fi adapter** into an analog FPV video receiver. A small program loaded
onto the adapter's own processor streams the raw 5.8 GHz radio signal to the computer (about 320 MB/s over USB 3),
and the app decodes the PAL or NTSC picture in software, shows it, and records it.

Fly indoors with the picture on a TV from a mini PC or Mac, fly outside with a laptop, or let friends watch while
you fly with goggles.

It is a Rust port of [fpvDROID](https://github.com/Auburn/fpvDROID), which does the same on an Android phone, and of
the projects it builds on (see [Credits](#credits)).

📖 **[User Guide (PDF)](docs/user-guide/FPV_Snowcatcher%20V0.4%20User%20Guide.pdf)**: installing, the
WinUSB driver, Linux, USB 3, every feature and troubleshooting.

## Features

- **Live view**: colour PAL and NTSC at the drone's full 50 or 60 fields a second, drawn line by line as they
  arrive, full screen on any display.
- **DVR**: H.264 MP4 recording at High (8 Mb/s), Medium or Low quality, to any folder, external drive or SD card.
  Crash-safe, split before 4 GB for FAT32 cards, and it never slows the live picture. **Auto-record** starts and
  stops with the picture, and a **pre-record** buffer of up to 30 s catches the moments before you pressed record.
- **Picture controls**: brightness, contrast, saturation, black and white, and smooth or sharp scaling; the decoding
  switches and the gain change while the picture runs. **Screenshots** as PNG or JPG.
- **Two-antenna diversity**: the adapter's two antennas combined, each weighted by its signal, for fewer
  break-ups at range.
- **Spectrum analyser** (G): the 40 MHz around the channel live, or the whole band from a scan, with the
  channels marked, to spot other pilots and Wi-Fi.
- **Signal meter and low-signal alarm**: the video's signal to noise with its last 30 seconds, green, amber or
  red, and an optional beep and LOW SIGNAL warning before the picture breaks up.
- **Noise reduction**: still parts of the picture (OSD text, sky) calmed over several pictures, with no trails
  or delay.
- **Clean OSD colour**: the pink and green fringes beside OSD text removed.
- **Still weave** (optional): full detail from top to bottom on OSD text and anything holding still, with
  moving parts filled in as before.
- **Keeps the screen awake** while there is a picture.
- **Scan**: all 48 channels (Raceband, Fatshark, Boscam A/B/E, Lowband) in about 1.5 s, shown as a grid; Wi-Fi
  networks on the same frequencies are recognised and marked.
- **Auto tune**: jumps to the strongest continuous signal, such as a quad close by.
- **Fast channel changes**: about 0.15 s to a locked picture.
- **Recovery**: rides out USB pauses, restarts a faulty stream within a second, and retunes the adapter if the
  signal vanishes.
- **Mac, Windows and Linux**: a double-click Mac app, a Windows build drawn with Direct3D 11, and Linux builds for
  64-bit PCs and (experimental) the Raspberry Pi 5.

| Recording | Full screen |
|---|---|
| ![Recording with the REC indicator](docs/user-guide/assets/recording.jpg) | ![Full-screen picture only](docs/user-guide/assets/full-screen.jpg) |

<p align="center">
  <img src="docs/user-guide/assets/scan.jpg" width="640" alt="The channel scan grid, with Wi-Fi networks marked"><br>
  <i>Scan: all 48 channels in about 1.2 s. Wi-Fi networks on the same frequencies are marked "Wi-Fi?".</i>
</p>

## Latency

**About 30 ms from a real light changing to the first visible change on screen**, measured on one setup with version
0.4.1: 27 ms in full screen and 30 ms in a window. That is the whole chain: the drone's camera, the radio link, the
app and a MacBook Pro's built-in screen.

| MacBook Pro (M4 Pro), Mobula6 sending NTSC | Average | Range | Light switches |
|---|---|---|---|
| Version 0.4.1, full screen | **27 ms** | 20 to 35 ms | 13 |
| Version 0.4.1, window | **30 ms** | 23 to 38 ms | 13 |
| Version 0.4.0, window | 59 ms | 53 to 67 ms | 9 |

**Why it was 60 ms before:** the Mac app copied the picture and then waited for the display, so the picture was already
old when it was shown. An earlier version of this page put the delay down to the camera and a slow screen; that was
wrong. Version 0.4.1 copies the newest lines at the last moment and no longer waits for the display's refresh. If you
see tearing on a Mac, `live --vsync` brings the wait back, with more delay.

- **Windows and Linux haven't been measured.** They draw in a different way, so the Mac fix doesn't change them.
- **What still adds delay:** the drone's camera sends 60 pictures a second (NTSC), so a change can wait up to 17 ms just
  to be scanned; PAL's 50 pictures a second make that up to 20 ms. A slow screen or a TV that isn't in game mode adds
  more, and a fast 144 to 240 Hz monitor should add less.

The app is **mainly for cinematic flying and spectating, not freestyle or racing**, where every millisecond counts.

How it was measured: an iPhone filmed a blinking light and the app's picture of it together at 240 frames a second
(4.2 ms a frame). The light blinks almost in step with the camera's pictures, so each average could be off by about
8 ms.

## What you need

- **Any RTL8812BU adapter**, with both aerials fitted. The app recognises the chip, so others than these work too
  (Settings > Find adapters shows what is plugged in and whether it can be used):

  | Adapter | USB ID | |
  |---|---|---|
  | TP-Link Archer T3U Plus | 2357:0138 | tested with this app on Mac, Windows and Linux |
  | TP-Link Archer T5U Plus | 2357:0116 | tested with this app on Mac and Windows |
  | TP-Link Archer T4U v3 | 2357:0115 | used by the upstream projects |
  | TP-Link Archer T3U | 2357:012d | used by the upstream projects |
  | Other RTL8812BU adapters | 0bda:b812 | Realtek's own ID |

  <p align="center">
    <img src="docs/user-guide/assets/adapters.jpg" width="320"
         alt="The two tested adapters: TP-Link Archer T5U Plus with two aerials, and Archer T3U Plus with one long aerial">
    <br><sub>The two tested adapters: <b>Archer T5U Plus</b> (left) and <b>Archer T3U Plus</b> (right)</sub>
  </p>

  **RTL8812AU, RTL8812CU and RTL8812EU adapters do not work** (different chips).
- **A USB 3 port.** The adapter starts in USB 2 mode when plugged in; the app switches it to USB 3.
- **A Mac** (Apple silicon tested), **a Windows 10/11 PC or a 64-bit Linux PC** with an AVX2 processor (any Ryzen,
  Intel Core from 2013 on, Intel N100). A **Raspberry Pi 5** runs it too, but only just keeps up (experimental).
- **An analog 5.8 GHz video transmitter** on the drone. Digital systems (DJI, Walksnail, HDZero) are not supported.

Want to check your adapter first? The [kepyur web app](https://gilankpam.github.io/kepyur/) (Chrome or Edge) or
[PlayRX](https://github.com/scerstt/PlayRX/releases/tag/v0.9.3.43) (Windows) show the picture with no build needed.

## Install

### Windows: ready-made download

1. Download **FPV_Snowcatcher-…-windows-x64.zip** from the
   [latest release](https://github.com/Astro-Pete/fpv-snowcatcher/releases/latest) and unzip it, e.g. to
   `C:\FPV_Snowcatcher`.
2. Give the adapter the **WinUSB** driver, once: plug it in and double-click `fix-windows-driver.cmd` in the app's
   folder. It shows the adapter and what it will do, and asks first; no other program is needed. Don't choose the
   adapter the PC gets its internet from: with WinUSB it no longer works as Wi-Fi.
   `undo-windows-driver.cmd` puts Windows back to how it was.
3. Plug the adapter into a **USB 3** port, power the drone and double-click `fpv-snowcatcher.exe`. If SmartScreen
   warns about an unrecognised app: **More info**, then **Run anyway**.

### macOS: ready-made download

1. Download **FPV_Snowcatcher-…-macos-universal.zip** from the
   [latest release](https://github.com/Astro-Pete/fpv-snowcatcher/releases/latest): one app for Apple silicon and
   Intel Macs, macOS 12 or later. Unzip it and drag **FPV_Snowcatcher.app** into Applications.
2. Open it once. It isn't notarized by Apple (no developer account), so macOS blocks it the first time: click
   **Done**, then **System Settings > Privacy & Security > Open Anyway**. Only needed once.
3. Plug the adapter into a USB 3 or USB-C port and power the drone. No driver is needed.

### Linux: ready-made download

1. Download **FPV_Snowcatcher-…-linux-x64.tar.gz** (64-bit PC) or **…-linux-arm64.tar.gz** (Raspberry Pi 5) from
   the [latest release](https://github.com/Astro-Pete/fpv-snowcatcher/releases/latest) and unpack it
   (`tar xzf FPV_Snowcatcher-*-linux-*.tar.gz`). Built on Ubuntu 22.04: runs on Ubuntu 22.04 or newer, Debian 12
   or newer and Raspberry Pi OS (64-bit).
2. Once, in a terminal in that folder: `./setup-linux.sh`. It shows what it will do and asks first: a udev rule
   so you can use the adapters without root, Linux's own RTL8812BU Wi-Fi drivers (`rtw88_8822bu`, `88x2bu`) kept
   off them (other Wi-Fi cards are not affected), and a menu entry. `./setup-linux.sh --remove` undoes all of it.
3. Plug the adapter into a **USB 3** port and start **FPV_Snowcatcher** from the applications menu, or
   `./fpv-snowcatcher`.

**Tested on Linux:**

- **An older Intel Core i7 PC running Ubuntu 26.04 from a live USB stick:** everything worked, including recording
  and screenshots.
- **A Raspberry Pi 5 (8 GB, Raspberry Pi OS):** every feature works, and the picture is just about usable with one
  antenna, but the Pi's processor is only just fast enough, so it stutters now and then. Use one antenna
  (Settings > Antennas), the official 27 W power supply and a cooler (user guide section 5.6).
- **Other 64-bit ARM single-board computers** with faster processor cores than the Pi 5's should work fine (not
  tested yet). Each decoding stage runs on one core, so faster cores matter more than more cores.

All the downloads include the adapter's Realtek firmware, redistributed unmodified under Realtek's licence (included with it;
it is not covered by the GPL), a README and the user guide.

### Building from source

The build scripts download the adapter's Realtek firmware from
[linux-firmware](https://git.kernel.org/pub/scm/linux/kernel/git/firmware/linux-firmware.git) and check its
checksum; it is not kept in this repository.

#### macOS

Needs [Rust](https://rustup.rs) and the Xcode command line tools (`xcode-select --install`).

```sh
git clone https://github.com/Astro-Pete/fpv-snowcatcher
cd fpv-snowcatcher
scripts/build-macos-app.sh --install    # builds FPV_Snowcatcher.app into /Applications (--universal: Intel too)
```

#### Windows 10 / 11

1. Install [Rust](https://rustup.rs) and the
   [Microsoft C++ Build Tools](https://visualstudio.microsoft.com/visual-cpp-build-tools/) with
   **Desktop development with C++**, then restart.
2. Give the adapter the WinUSB driver (step 2 above).
3. Download this repository (**Code > Download ZIP**, or `git clone`), then double-click **`build-windows.cmd`**.
4. Run `dist\FPV_Snowcatcher\fpv-snowcatcher.exe`.

[README-WINDOWS.txt](README-WINDOWS.txt) has the details and the Windows test tools.

#### Linux

Needs [Rust](https://rustup.rs) and the build tools (Ubuntu, Debian, Raspberry Pi OS:
`sudo apt install build-essential pkg-config nasm curl git`).

```sh
git clone https://github.com/Astro-Pete/fpv-snowcatcher
cd fpv-snowcatcher
scripts/build-linux.sh                  # into dist/FPV_Snowcatcher; then ./setup-linux.sh there, once
```

### If the adapter isn't found

Close anything else using it (PlayRX, a kepyur browser tab), **unplug it for five seconds and plug it into a USB 3
port** (blue or marked SS; on a desktop, a rear port; no hub or extension lead), then start the app again.
`fpv-snowcatcher probe` lists the USB Wi-Fi adapters plugged in, their USB link and whether each can be used.

If the adapter keeps dropping out or the picture glitches, mostly on older PCs, the port may not give it enough
power: try a **powered** USB 3 hub (one with its own power supply). It helped a little on one of our older test
PCs, especially with the T5U Plus. An unpowered hub doesn't help, as it shares the one port's power.

## Using it

| Key | Action |
|---|---|
| R | Start or stop recording |
| P | Screenshot |
| C | Black and white on or off |
| O | Settings |
| G | Spectrum |
| M | Signal meter |
| S | Scan all channels |
| A | Auto tune |
| F / F11 | Full screen (Esc leaves it) |
| H | Hide or show the overlay and controls |
| ↑ ↓ | Channel |
| ← → | Band |
| Q | Quit |

Recordings go to **Movies/FPV DVR** (Mac) or **Videos/FPV DVR** (Windows, Linux) unless you choose another folder. The
[User Guide](docs/user-guide/FPV_Snowcatcher%20V0.4%20User%20Guide.pdf) covers everything else.

> Fly safely: follow your local rules for flying by video. In the UK, FPV flying generally needs a competent
> observer next to you.

## How it works

| Path | What |
|---|---|
| `crates/rtl8822b` | Sets up the RTL8822B chip from user space (port of devourer's 8822B code) |
| `crates/wsdr` | Runs the adapter as a radio receiver: the on-chip streamer and the sample stream (port of wifi-sdr) |
| `crates/fpv-dsp` | The analog video decoder: FM demodulation, sync, PAL/NTSC colour (port of fpvDROID `native/dsp`) |
| `crates/fpv-radio` | The live engine: threads, scan, recovery (port of fpvDROID `native/radio`) |
| `crates/fpv-dvr` | Recording: H.264 MP4 video and raw radio captures |
| `crates/fpv-d3d` | The Windows window, drawn with Direct3D 11 |
| `apps/fpv-snowcatcher` | The desktop app |
| `tools/replay`, `tools/sim` | Offline decoding of radio captures, and test signals |
| `firmware/` | The on-chip streamer (GPL source and prebuilt binary) |

The decoder was ported against the original C++ on the same radio recordings: its pictures match to within one
brightness level. [PLAN.md](PLAN.md) is the development plan and record.

Developers: `cargo build --release`, `cargo test`, and `cargo run --release -p fpv-snowcatcher -- --help` for the
command-line tools.

## Credits

FPV_Snowcatcher exists because of these open-source projects, all GPL-2.0:

| Project | What came from it |
|---|---|
| [fpvDROID](https://github.com/Auburn/fpvDROID) | The analog video decoder, radio logic, channel table and capture format |
| [kepyur](https://github.com/gilankpam/kepyur) | The base fpvDROID is built on, and the web app |
| [wifi-sdr](https://github.com/snokvist/wifi-sdr) ([gilankpam's fork](https://github.com/gilankpam/wifi-sdr)) | Raw radio capture from the RTL8812BU and the on-chip streamer |
| [devourer](https://github.com/OpenIPC/devourer) (OpenIPC) | RTL8822B set-up without a Wi-Fi driver |
| [PlayRX](https://github.com/scerstt/PlayRX) | The desktop receiver design: low-latency drawing and USB handling |

Also [OpenH264](https://github.com/cisco/openh264), [egui](https://github.com/emilk/egui),
[nusb](https://github.com/kevinmehall/nusb) and the other Rust libraries in `Cargo.toml`. Exact upstream commits
are in [NOTICE.md](NOTICE.md).

## Licence

GPL-2.0-only; see [LICENSE](LICENSE). The Realtek firmware is Realtek's, under its own licence, and is downloaded at
build time. Not affiliated with Realtek, TP-Link or any of the projects above.
