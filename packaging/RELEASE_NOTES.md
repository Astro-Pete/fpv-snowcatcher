Analog 5.8 GHz FPV drone video on a Mac, Windows PC or Linux computer, from an RTL8812BU USB Wi-Fi adapter: live, full screen and low latency, with a built-in DVR.

### Windows download

**FPV_Snowcatcher-…-windows-x64.zip** below is ready to run: no Rust or build tools needed.

1. Unzip it, e.g. to `C:\FPV_Snowcatcher`.
2. Plug the adapter in and double-click `fix-windows-driver.cmd` in the app's folder, once: it gives the adapter the **WinUSB** driver, showing what it will do and asking first. Don't choose the adapter the PC gets its internet from.
3. Plug the adapter into a **USB 3** port, power the drone, and double-click `fpv-snowcatcher.exe`. If SmartScreen warns about an unrecognised app: **More info**, then **Run anyway**.

Needs Windows 10 or 11 (64-bit) and a processor with AVX2 (any Ryzen, Intel Core from 2013 on, Intel N100). The zip includes `README.txt` and the user guide PDF.

### macOS download

**FPV_Snowcatcher-…-macos-universal.zip** below: one app for Apple silicon and Intel Macs, macOS 12 or later. No driver needed.

1. Unzip it and drag **FPV_Snowcatcher.app** into Applications.
2. Open it once. The app isn't notarized by Apple (it's free software without an Apple developer account), so macOS blocks it the first time: click **Done**, then go to **System Settings > Privacy & Security**, scroll down and click **Open Anyway**. Only needed once.
3. Plug the adapter into a USB 3 or USB-C port and power the drone. If macOS asks to allow the accessory to connect, click **Allow**.

### Linux downloads

**FPV_Snowcatcher-…-linux-x64.tar.gz** for 64-bit PCs (AVX2, as for Windows), and **FPV_Snowcatcher-…-linux-arm64.tar.gz** for the Raspberry Pi 5. They run on Ubuntu 22.04 or newer, Debian 12 or newer and Raspberry Pi OS (64-bit).

1. Unpack it: `tar xzf FPV_Snowcatcher-*-linux-*.tar.gz`, or right-click it and choose Extract.
2. Once, in a terminal in the `FPV_Snowcatcher` folder: `./setup-linux.sh`. It shows what it will change and asks first: it lets you use the adapters without root, keeps Linux's own RTL8812BU Wi-Fi drivers off them (other Wi-Fi cards are not affected) and adds a menu entry. `./setup-linux.sh --remove` undoes all of it.
3. Plug the adapter into a **USB 3** port and start **FPV_Snowcatcher** from the applications menu, or `./fpv-snowcatcher`.

### New in 0.4.1

- **Much lower delay on a Mac:** about 30 ms from a real light changing to it showing on screen, where 0.4.0 took about 60 ms. That includes the drone's camera, the radio link and the screen (MacBook Pro M4 Pro and a Mobula6: 27 ms in full screen, 30 ms in a window).
- The Mac app was copying the picture and then waiting for the display, so it was already old when shown. It now copies the newest lines at the last moment and doesn't wait for the display's refresh.
- **If you see tearing on a Mac,** start it with `live --vsync`: no tearing, but more delay.
- **Windows and Linux** work as before: they draw in a different way.
- The log shows how many frames a second are drawn.
- The user guide in every download has the new latency measurements, a powered USB 3 hub tip and the Linux test results.

### New in 0.4.0

- **Linux:** ready-made downloads for 64-bit PCs and for the Raspberry Pi 5, with `setup-linux.sh` and its undo. Every feature works, including recording and screenshots.
- **Tested on an older Intel Core i7 PC running Ubuntu 26.04 from a live USB stick:** everything worked, including recording and screenshots.
- **Tested on a Raspberry Pi 5 (8 GB, Raspberry Pi OS):** every feature works, and the picture is just about usable with one antenna, but the processor is only just fast enough, so it stutters now and then. Use one antenna (Settings > Antennas), the official 27 W power supply and a cooler. User guide section 5.6.
- **Other 64-bit ARM single-board computers** with faster processor cores than the Pi 5's should work fine with the arm64 download (not tested yet).
- The window opens on graphics drivers that offer less than usual (the Raspberry Pi 5's).
- Nothing else changes on Mac and Windows.

### New in 0.3.1

- **Replugging works while the app runs:** the app asks the adapter to switch to USB 3 each time it is plugged in. Before, it asked only once per run, so an adapter plugged in again stayed on USB 2 until you restarted the app.
- It tries once more if the adapter comes back on USB 2, and says so if the adapter doesn't come back at all.
- The user guide has a new section 14.3: what to do when the adapter stays on USB 2 or disappears, and how to read the log.

### New in 0.3.0

- **Any RTL8812BU adapter is recognised by its chip**, whatever USB ID its maker gave it.
- **Find adapters** (in the settings): lists the USB Wi-Fi adapters plugged in and whether each can be used, changes to another one, and can add one by its USB ID. On Windows an adapter still needs the WinUSB driver first.
- **TP-Link Archer T5U Plus** tested on Mac and Windows.
- **No more Zadig on Windows:** `fix-windows-driver.cmd` now sets up the WinUSB driver by itself, for any adapter, so that it stays on every port. Windows has its own Realtek driver for some adapters, which kept replacing Zadig's. It removes no other driver and no longer touches Windows Update.
- **Undo:** `undo-windows-driver.cmd` puts Windows back to how it was: the adapter gets its Wi-Fi driver back, and Windows Update downloads drivers again if the 0.2.0 script had turned that off.
- The window stays dark when the computer uses its light appearance (text was hard to read), and the settings scroll in a small window.

### In 0.2.0

- **Settings panel** (⚙ or O): brightness, contrast, saturation, black and white (C), smooth or sharp scaling, sparkle repair, adaptive comb, smooth lines and the gain, all changed while the picture runs and remembered.
- **Screenshots** (📷 or P) as PNG or JPG, at 4:3, into the recording folder.
- **Auto-record**: starts when a steady picture appears and stops 5 s after it goes.
- **Pre-record**: keeps the last 5, 10 or 30 s, so a recording starts from before you pressed R.
- **Two-antenna diversity**: both of the adapter's antennas combined, each weighted by its signal, for a cleaner picture at range (Antennas in the settings).
- **Spectrum analyser** (Spectrum or G): the 40 MHz around the channel live, or the whole band from a scan, with the channels marked.
- **Signal meter**: the video's signal to noise, green, amber or red, with its last 30 seconds.
- **Low-signal alarm** (in the settings): beeps and flashes LOW SIGNAL when the signal falls under a level you set, after it has been good.
- **Noise reduction** (on by default, in the settings): still parts of the picture calmed over several pictures, with no trails or delay. A port of PlayRX's denoise.
- **Clean OSD colour** (on by default, in the settings): the pink and green fringes beside OSD text removed. A port of PlayRX's clean edge colour.
- **Still weave** (off by default, in the settings): where nothing moves, the lines between each field's are the other field's real lines, for full detail on OSD text. A port of PlayRX's still weave.
- **M** shows or hides the signal meter.
- **Keeps the display awake** while there is a picture.

### In 0.1.1

- **Faster decoding, for slower PCs:** the decoder now runs on two threads (as PlayRX's two-core decoding), beside the demodulator on a third, and its filters are quicker. The speed test went from 3.0x to 5.6x real time on an M-series Mac and from 1.14x to 2.13x on an older 4-core Intel i7, which now shows a smooth picture with lower delay. The speed test now times the whole live workload.
- **No console window on Windows.** A start-up error shows in a message box; the log is `fpv-snowcatcher.log` next to the app.
- **`fix-windows-driver.cmd`** beside the exe: when Windows keeps putting its Wi-Fi driver back on the adapter, it stops Windows Update downloading drivers, removes the Realtek package for the adapter and puts it back on WinUSB, asking first (`-Check` only reports, `-Restore` undoes it). Clearer driver messages in the app, and the user guide walks through it.
- `record --path-b` also saves the adapter's second antenna (for future diversity work).

### In 0.1.0

- Live view: colour PAL and NTSC, drawn line by line, full screen on any display.
- DVR: H.264 MP4 at High, Medium or Low quality, to any folder or drive.
- Scan of all 48 channels, Auto tune, and channel changes in about 0.15 s.
- Recovery from USB pauses, stream faults and a lost signal.

All the downloads contain Realtek's RTL8822B firmware (v30.20.0) from linux-firmware, redistributed unmodified under Realtek's licence (included); it is not covered by the GPL.
