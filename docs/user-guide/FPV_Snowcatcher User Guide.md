<!--
File: FPV_Snowcatcher User Guide.md
Description: User guide for FPV_Snowcatcher (source of the PDF; tools/generate_user_guide_pdf.py builds it)
Created: 2026-12-11 15:20 (UTC)
Last modified: 2026-12-25 12:53 (UTC)
Change log:
  2026-12-25 12:53 - Version 0.4.1: the new latency measurements (section 1), --vsync (13), what line age means (7.1), 16.1
  2026-12-21 18:37 - Section 1: what makes up the measured latency, and that it is specific to that setup
  2026-12-19 15:22 - Section 1: what the app is mainly for, and the measured latency
  2026-12-18 23:09 - Section 14.2: a powered USB 3 hub for an adapter that drops out
  2026-12-18 15:29 - Linux test results: an older Intel PC on a live Ubuntu USB, the Raspberry Pi 5, other ARM boards (5.6, 16.1)
  2026-12-18 15:24 - Version 0.4: Linux PCs and the Raspberry Pi 5 (sections 2.2, 5.4 to 5.7, 13, 14.1, 14.2)
  2026-12-12 14:25 - Section 14.3: the adapter stays on USB 2 or disappears; section 6 brought up to date
  2026-12-12 14:02 - Version 0.3.1: the app switches the adapter to USB 3 after every replug
  2026-12-12 13:39 - Sections 4.3 and 6.2: unplug the adapter for 10 seconds if it stays on USB 2
  2026-12-12 12:24 - Section 4.3: undo-windows-driver.cmd puts Windows back to how it was
  2026-12-12 12:22 - Version 0.3
  2026-12-12 11:48 - Section 4.3 rewritten: fix-windows-driver.cmd sets up WinUSB by itself, Zadig not needed
  2026-12-12 10:51 - Find adapters and adding a USB ID (6.4); T5U Plus; probe's new output
  2026-12-11 22:50 - Still weave off by default (it froze the picture now and then on an older PC)
  2026-12-11 22:15 - Still weave (7.5 and 7.13)
  2026-12-11 21:50 - Clean OSD colour (7.5 and 7.12)
  2026-12-11 21:30 - Noise reduction (7.5 and 7.11); key M shows or hides the signal meter
  2026-12-11 21:00 - Spectrum analyser (7.8), signal meter (7.9) and low-signal alarm (7.10); key G; settings row
  2026-12-11 20:30 - Two-antenna diversity (7.7), the Antennas setting and the overlay's antenna figures
  2026-12-11 19:40 - Version 0.2: picture adjustments and black and white, screenshots, the settings panel (7.5),
                     auto-record and pre-record (10.4, 10.5), keep awake; keys and settings file updated
  2026-12-11 16:50 - Section 5.1: the ready-made Mac download (universal app) and the Open Anyway step; 5.x renumbered
  2026-12-11 16:25 - Screenshots of the scan grid (9.1) and the auto tune message (9.2)
  2026-12-11 16:10 - Section 4.1: the ready-made Windows download from GitHub Releases; later 4.x sections renumbered
  2026-12-11 15:20 - Version 0.1: first guide (hardware, adapter checks with the kepyur web app and PlayRX, the
                     WinUSB driver by Zadig or PlayRX's installer, building the Mac app and the Windows exe, USB 3
                     and replugging, live view, channels, scan and auto tune, DVR, recovery, troubleshooting, credits)
-->

# FPV_Snowcatcher — User Guide

Version: 0.4

---

## 1. What FPV_Snowcatcher Does

FPV_Snowcatcher shows the video from an **analog 5.8 GHz FPV drone** on a Mac, a Windows PC or a Linux computer, live and full screen, and records it to video files (a DVR).

It needs no FPV receiver module. A cheap **RTL8812BU USB Wi-Fi adapter** is used as a radio receiver instead: a small program loaded onto the adapter's own processor streams the raw radio signal to the computer, about 320 MB a second over USB 3, and the app turns that signal into the PAL or NTSC picture in software.

Typical uses:

- Flying indoors with the picture on a TV, from a mini PC or a Mac connected to it.
- Flying outside with a laptop.
- Letting friends watch while you fly with goggles, and recording the flight.

**The app is mainly for cinematic flying and spectating, not freestyle or racing**, where every millisecond counts.

**Latency: about 30 ms** from a real light changing to the first visible change on screen, measured on one setup with version 0.4.1. That is the whole chain: the drone's camera, the radio link, the app and the computer's screen.

| MacBook Pro (M4 Pro), Mobula6 sending NTSC | Average | Range | Light switches |
|---|---|---|---|
| Version 0.4.1, full screen | 27 ms | 20 to 35 ms | 13 |
| Version 0.4.1, window | 30 ms | 23 to 38 ms | 13 |
| Version 0.4.0, window | 59 ms | 53 to 67 ms | 9 |

- **Why 0.4.0 was slower:** the Mac app copied the picture and then waited for the display, so the picture was already old when it was shown. An earlier version of this guide put the delay down to the camera and a slow screen; that was wrong. Version 0.4.1 copies the newest lines at the last moment and no longer waits for the display's refresh. If you see tearing on a Mac, start the app with `live --vsync` (section 13), which adds some delay.
- **Windows and Linux** haven't been measured. They draw in a different way, so the Mac fix doesn't change them.
- **What still adds delay:** the drone's camera sends 60 pictures a second (NTSC), so a change can wait up to 17 ms just to be scanned (up to 20 ms with PAL). A slow screen or a TV that isn't in game mode adds more; a fast 144 to 240 Hz monitor should add less.
- **How it was measured:** an iPhone filmed a blinking light and the app's picture of it together at 240 frames a second (4.2 ms a frame). The light blinks almost in step with the camera's pictures, so each average could be off by about 8 ms.

FPV_Snowcatcher is open source (GPL-2.0-only). It is a Rust port of several open-source projects, chiefly **fpvDROID**, which does the same on an Android phone; see section 15 for all of them and their links.

> Safety: an FPV picture on a screen does not replace looking at the drone. Follow your local rules for flying by video (in the UK, FPV flying generally needs a competent observer next to you).

---

## 2. What You Need

### 2.1 The Adapter

Any adapter with the **Realtek RTL8812BU** chip. The app asks each adapter's chip what it is, so one that isn't in this table is found too (section 6.4). These are known to work:

| Adapter | USB ID | Notes |
|---|---|---|
| TP-Link Archer T3U Plus | 2357:0138 | Tested with this app (Mac, Windows and Linux) |
| TP-Link Archer T5U Plus | 2357:0116 | Tested with this app (Mac and Windows) |
| TP-Link Archer T4U v3 | 2357:0115 | Used by the upstream projects |
| TP-Link Archer T3U | 2357:012d | Used by the upstream projects |
| Other RTL8812BU adapters | 0bda:b812 | Realtek's own ID |

**RTL8812AU, RTL8812CU and RTL8812EU adapters do not work** (different chips, despite the similar names). Fit both of the adapter's aerials.

### 2.2 The Computer

| | Mac | Windows | Linux |
|---|---|---|---|
| System | macOS 12 or later, Apple silicon (tested) or Intel | Windows 10 or 11, 64-bit | 64-bit: Ubuntu 22.04 or newer (tested on 26.04), Debian 12 or newer, Raspberry Pi OS (64-bit) |
| Processor | Any Apple silicon Mac | AVX2 support: every AMD Ryzen, Intel Core from 2013 on, Intel N100. Some older or budget Celeron, Pentium and Atom chips cannot run it | A PC: AVX2, as for Windows. A Raspberry Pi 5 runs it, but only just fast enough (section 5.6) |
| USB | A USB 3 (or USB-C) port | A USB 3 port: blue, or marked SS. A rear port on desktops and mini PCs | A USB 3 port (blue) |
| Driver | None needed | The WinUSB driver, installed once (section 4.3) | None, but `setup-linux.sh` once (section 5.5) |

The app uses about three quarters of one processor core to decode the picture. Every version has a speed test (section 4.6).

### 2.3 The Drone

Any **analog** 5.8 GHz video transmitter (PAL or NTSC), on one of the standard channels (section 8). Digital systems (DJI, Walksnail, HDZero) are not supported.

---

## 3. Checking the Adapter First (Optional)

Two ready-made programs can confirm that your adapter, its port and your drone work before you build anything. Both come from the projects FPV_Snowcatcher is based on. Only one program can use the adapter at a time, so **close them before starting FPV_Snowcatcher**.

### 3.1 The kepyur Web App (Mac or Windows)

1. Plug the adapter into a USB 3 port and power the drone.
2. In **Chrome or Edge** (not Safari or Firefox), open [the kepyur web app](https://gilankpam.github.io/kepyur/).
3. Click to connect, pick the adapter from the list and choose your drone's channel.

A picture means the adapter, the port and the drone are all fine. On Windows the web app also needs the WinUSB driver (section 4.3).

### 3.2 PlayRX (Windows)

PlayRX is the Windows and Mac receiver app FPV_Snowcatcher takes its desktop design from.

1. Download **PlayRX-Setup-0.9.3.43.exe** from [the PlayRX releases page](https://github.com/scerstt/PlayRX/releases/tag/v0.9.3.43). Use 0.9.3.43, the latest stable release; newer ones are betas.
2. Run the installer. Windows SmartScreen may warn about an unsigned program: click **More info**, then **Run anyway**.
3. The installer can also install the **WinUSB driver** for the adapter. Accepting it is one of the two ways of installing the driver that FPV_Snowcatcher needs (section 4.3).
4. Start PlayRX. On the **Feeds** page add a feed on your drone's channel (for example R8, 5917 MHz), then watch the **Live** page.
5. Quit PlayRX before starting FPV_Snowcatcher.

PlayRX is also a useful comparison: if PlayRX shows a clean picture on a PC and FPV_Snowcatcher does not, the problem is in FPV_Snowcatcher; if both struggle, look at the PC's USB port or power settings (section 12).

---

## 4. Installing on Windows

There are two ways to install it: the **ready-made download** (section 4.1), which needs no build tools, or **building it from its source code** (sections 4.2 to 4.5). Both need the WinUSB driver (section 4.3).

### 4.1 The Ready-Made Download

1. Open [the latest release](https://github.com/Astro-Pete/fpv-snowcatcher/releases/latest) on GitHub and download **FPV_Snowcatcher-…-windows-x64.zip**.
2. Unzip it somewhere simple, such as `C:\FPV_Snowcatcher`. Keep the `firmware` folder next to the exe.
3. Install the WinUSB driver (section 4.3).
4. Double-click **fpv-snowcatcher.exe**. Windows SmartScreen may warn about an unrecognised app: click **More info**, then **Run anyway**.

The zip also holds a `README.txt`, this guide, and the adapter's Realtek firmware with Realtek's licence for it. Skip to section 4.6 to check the PC is fast enough (`fpv-snowcatcher.exe bench` in a command prompt in that folder).

Building it yourself instead takes a few one-off installs, then a double-click (sections 4.2 to 4.5).

### 4.2 One-Off Installs

1. **Rust**: download and run `rustup-init.exe` from [rustup.rs](https://rustup.rs) and accept the defaults.
2. **Microsoft C++ Build Tools**: download from [visualstudio.microsoft.com](https://visualstudio.microsoft.com/visual-cpp-build-tools/). In the installer tick **Desktop development with C++**.
3. Restart the PC (or sign out and in) so Windows finds both.

The build script downloads the rest itself, each checked against a known checksum: NASM (which makes the video recorder's encoder fast) and the adapter's Realtek firmware.

### 4.3 The WinUSB Driver (Once)

Windows normally gives the adapter its Wi-Fi driver. FPV_Snowcatcher needs Windows' general-purpose **WinUSB** driver instead. The app's folder has a script that sets it up, once for each kind of adapter. No other program is needed.

1. Plug the adapter in and close FPV_Snowcatcher.
2. Double-click **fix-windows-driver.cmd**. Windows asks for administrator rights: click **Yes**. A blue PowerShell window opens.
3. It lists the USB Wi-Fi adapters plugged in. If it can't tell which one is for the app, it asks you to type its number. **Don't choose the adapter the PC gets its internet from:** that one would stop working as Wi-Fi. The script warns you if you pick an adapter that is connected.
4. It says what it will do, and asks **Go ahead? (y/n)**. Type **y** and press Enter. Anything else changes nothing.
5. **Done: the adapter is on WinUSB and stays there** means it worked. Unplug the adapter, wait 10 seconds, plug it into a USB 3 port and start FPV_Snowcatcher. The wait matters: until it loses power, the adapter can keep the USB mode Windows' Wi-Fi driver left it in. Restarting the PC may not be enough, as many keep their USB ports powered.

That covers every USB port, on both USB 2 and USB 3. While it has WinUSB, the adapter doesn't work as Wi-Fi on that PC. To undo it, see below.

| Run it as | What it does |
|---|---|
| `fix-windows-driver.cmd` | Sets up WinUSB, as above (asks first) |
| `fix-windows-driver.cmd -Check` | Only lists the adapters and their drivers; changes nothing |
| `fix-windows-driver.cmd -Id 2357:0116` | Sets up this adapter, by its USB ID (Find adapters shows it, section 6.4), even if it isn't plugged in |
| `undo-windows-driver.cmd` | Puts Windows back to how it was (see below; asks first) |
| `fix-windows-driver.cmd -Restore` | Only turns Windows Update's driver downloads back on, however they were turned off. `undo-windows-driver.cmd` already does this if the script from version 0.2 turned them off |

#### Putting Windows Back to How It Was

Close the app, plug the adapter in and double-click **undo-windows-driver.cmd** in the app's folder. It lists what it will do, asks once, and then:

- **The adapter is a normal Wi-Fi adapter again.** Its WinUSB drivers are removed, including any from Zadig or PlayRX, and Windows goes back to its own driver. Other devices' Zadig drivers, such as an RTL-SDR dongle's, are left alone.
- **Windows Update downloads drivers again,** if the script from version 0.2 turned that off. A setting made some other way, such as by your company, is left alone.

The script from version 0.2 could also delete a Realtek driver that Windows Update or TP-Link's installer had added. Nothing can bring back a deleted copy, but Windows can download it again: if the adapter has no Wi-Fi driver afterwards, choose **Settings > Windows Update > Check for updates** (look under Optional updates too), or install the one from the adapter maker's website. The script in this version removes no Wi-Fi drivers.

If you plan to delete the app, run this first. To use the adapter with the app again, run `fix-windows-driver.cmd`.

Each run writes **fix-windows-driver.log** next to the script, which is useful to send with a question. The script is also in the source code, in `packaging\windows\`, and building from source copies it next to the exe.

#### Why Not Zadig or PlayRX's Installer?

They install WinUSB too, and if your adapter already works that way there's nothing to change. But the app moves the adapter from USB 2 to USB 3 each time it starts it, and Windows then chooses its driver again. Windows has a Realtek Wi-Fi driver built in that fits some adapters equally well. The newer of two equal drivers wins, and Zadig's is dated 2012, so the Wi-Fi driver comes back however often Zadig is run.

The script's driver has a higher priority, which Windows looks at before the date.

#### What the Script Changes

- It adds a small driver package that names only your adapter and points to Windows' own WinUSB driver.
- Windows only accepts signed packages, so it signs it with a one-off certificate made on your PC. Windows trusts that certificate only while the package is installed; then the certificate and its key are deleted.
- It removes no other driver, and doesn't change Windows Update.

### 4.4 Getting the Source

Either download it from [GitHub](https://github.com/Astro-Pete/fpv-snowcatcher) (**Code > Download ZIP**) and unzip it somewhere simple such as `C:\fpv-snowcatcher`, or with Git:

```
git clone https://github.com/Astro-Pete/fpv-snowcatcher
```

### 4.5 Building the Exe

Double-click **build-windows.cmd** in the project folder.

- A window opens and shows the build. The first build takes several minutes; later ones are quicker.
- It ends with **Built.** and opens the folder with the app, or with **BUILD FAILED** and the reason.
- The window stays open until you press a key, so you can read or copy the messages.

The app is `dist\FPV_Snowcatcher\fpv-snowcatcher.exe`, next to its firmware folder. Start it by double-clicking it (a shortcut on the desktop or taskbar is handy). Only the app's window opens: if the app cannot start, a message box says why, and the log (`fpv-snowcatcher.log`, next to the app) has the details.

### 4.6 Speed Test

Double-click **bench-windows.cmd** (no adapter needed). It decodes a test signal and says how many times faster than real time the PC decodes. It times the three stages the live app runs on three cores (the demodulator and the decoder's two halves); the busiest sets the pace. The live app needs about **1.3x or more**.

---

## 5. Installing on macOS or Linux

On a Mac there are two ways: the **ready-made download** (section 5.1), or **building it from its source code** (sections 5.2 and 5.3). No driver is needed on a Mac. Linux is in sections 5.4 to 5.7.

### 5.1 The Ready-Made Download (Mac)

1. Open [the latest release](https://github.com/Astro-Pete/fpv-snowcatcher/releases/latest) on GitHub and download **FPV_Snowcatcher-…-macos-universal.zip**. It is one app for Apple silicon and Intel Macs, for macOS 12 or later.
2. Unzip it and drag **FPV_Snowcatcher.app** into **Applications**.
3. Open it once. Because the app is not notarized by Apple (it is free software made without an Apple developer account), macOS says it cannot check it for malicious software. Click **Done**, then open **System Settings > Privacy & Security**, scroll down to the message about FPV_Snowcatcher and click **Open Anyway**, then confirm. This is needed only the first time.

The zip also holds a `README.txt` and this guide. The app contains the adapter's Realtek firmware with Realtek's licence for it.

### 5.2 One-Off Installs (Building It Yourself on a Mac)

1. **Xcode command line tools**: in Terminal run `xcode-select --install` and follow the prompts.
2. **Rust**: from [rustup.rs](https://rustup.rs), run the install command it shows in Terminal and accept the defaults.

### 5.3 Building the Mac App

In Terminal:

```
git clone https://github.com/Astro-Pete/fpv-snowcatcher
cd fpv-snowcatcher
scripts/build-macos-app.sh --install
```

This builds **FPV_Snowcatcher.app** and copies it into **Applications** (leave out `--install` to keep it in the project's `dist` folder only; add `--universal` for one app for Apple silicon and Intel Macs, as the download is). It downloads the adapter's Realtek firmware from linux-firmware the first time, checked against a known checksum, and puts it inside the app.

Start it from Applications or Launchpad like any app. An app you build yourself opens without the warning in section 5.1; a copy given to another Mac needs the **Open Anyway** step there.

When the adapter is first plugged in, macOS may ask whether to allow the accessory to connect: click **Allow**.

### 5.4 The Ready-Made Download (Linux)

1. Open [the latest release](https://github.com/Astro-Pete/fpv-snowcatcher/releases/latest) on GitHub and download **FPV_Snowcatcher-…-linux-x64.tar.gz** for a 64-bit PC, or **FPV_Snowcatcher-…-linux-arm64.tar.gz** for a Raspberry Pi 5.
2. Unpack it somewhere to keep it, for example your home folder: right-click it in the file manager and choose **Extract**, or in a terminal:

```
tar xzf FPV_Snowcatcher-*-linux-*.tar.gz
```

The folder holds the program `fpv-snowcatcher`, the adapter's Realtek firmware with Realtek's licence, `setup-linux.sh`, a `README.txt` and this guide.

### 5.5 Setting Linux Up (Once)

Linux lets only the system administrator use USB devices directly, and it has its own Wi-Fi drivers for these adapters, which take them as soon as they are plugged in. `setup-linux.sh` sorts out both, once.

1. Open a terminal in the `FPV_Snowcatcher` folder: right-click inside it in the file manager and choose **Open in Terminal**.
2. Run:

```
./setup-linux.sh
```

3. It lists what it will change and asks first. Type `y`. It then asks for your password, for the system parts.

It does three things:

- **Lets you use the adapters without administrator rights:** a rule for Linux's device manager, `/etc/udev/rules.d/70-fpv-snowcatcher.rules`. It covers the adapters in section 2.1, any RTL8812BU adapter plugged in when it runs, and any you add with `--id`.
- **Keeps Linux's own RTL8812BU Wi-Fi drivers off them** (`rtw88_8822bu`, and the older `88x2bu`): `/etc/modprobe.d/fpv-snowcatcher.conf`. Other Wi-Fi cards are not affected, but an RTL8812BU adapter cannot be used for Wi-Fi on this computer until you undo it.
- **Adds FPV_Snowcatcher to the applications menu.**

Then unplug the adapter, wait 10 seconds and plug it into a USB 3 port. Start FPV_Snowcatcher from the applications menu, or with `./fpv-snowcatcher` in the terminal.

Other options:

| Command | What it does |
|---|---|
| `./setup-linux.sh --check` | Shows what is set up, and whether each adapter plugged in can be used |
| `./setup-linux.sh --id 2357:0138` | Also allows an adapter with this USB ID (section 6.4 shows how to find it) |
| `./setup-linux.sh --remove` | **Undoes all of it:** removes the rule, lets the Wi-Fi drivers use the adapters again and removes the menu entry. Unplug the adapter and plug it back in, or restart, and it works as a Wi-Fi adapter again |

Everything it does also goes into `setup-linux.log` in the same folder. If you move the folder, run `./setup-linux.sh` again so the menu entry finds it.

### 5.6 The Raspberry Pi 5

The Pi 5 (tested: 8 GB, Raspberry Pi OS) runs every part of the app, including recording and screenshots, but its processor is **only just fast enough**: with one antenna the picture is just about usable, and stutters now and then. Treat it as experimental. To give it the best chance:

- Set **Antennas** to one antenna in the settings (section 7.5). Two antennas need about twice the work and are too much for the Pi.
- Turn off **noise reduction** and **adaptive comb** if the picture still breaks up.
- Use the official 27 W power supply. With a smaller one the Pi limits all its USB ports together to 600 mA, too little for the adapter.
- Use the blue USB 3 ports, and a cooler (the Active Cooler or a cooling case): a hot Pi slows itself down.
- Turn screen blanking off in **Raspberry Pi Configuration > Display**. The app keeps most Linux desktops awake while there is a picture, but not Raspberry Pi OS's.

`./fpv-snowcatcher bench` measures how fast the decoder runs (section 4.6). A Pi 5 reaches about 1.3 times real time with one antenna, where a laptop or mini PC typically reaches 2 or more. A Raspberry Pi 4 is too slow.

**Other 64-bit ARM single-board computers** with faster processor cores than the Pi 5's should work fine, with the same arm64 download (not tested yet). Each decoding stage runs on one core, so faster cores matter more than more of them: run the speed test, and look for 1.3x or more.

### 5.7 Building It on Linux

Install Rust from [rustup.rs](https://rustup.rs), and a compiler and the build tools (on Ubuntu, Debian and Raspberry Pi OS: `sudo apt install build-essential pkg-config nasm curl git`). Then:

```
git clone https://github.com/Astro-Pete/fpv-snowcatcher
cd fpv-snowcatcher
scripts/build-linux.sh
```

The program and its files go into `dist/FPV_Snowcatcher`, as in the download; run `./setup-linux.sh` there once (section 5.5).

---

## 6. Plugging In and USB 3

The adapter streams about 320 MB a second, which only **USB 3** can carry. Every time it is plugged in, the adapter starts in its slower USB 2 mode; FPV_Snowcatcher then switches it to USB 3, both when the app starts and when you plug the adapter in while the app is open. The adapter disappears for a moment and comes back on USB 3; the picture follows about 8 seconds after plugging in. On Windows this makes the disconnect and connect sounds once: that is normal.

### 6.1 If the App Says No Adapter Was Found

1. Check the adapter is plugged in, and on Windows that it has the WinUSB driver (section 4.3).
2. Close anything else that may be using it: PlayRX, a browser tab with the kepyur web app, or another copy of FPV_Snowcatcher. A program holding the adapter makes the app report it as **in use by another program**.
3. **Unplug the adapter, wait about five seconds, and plug it back in**, into a USB 3 port.
4. The app finds it by itself within a few seconds. If it doesn't, start the app again.
5. Still not found: open **Find adapters** (section 6.4) to see what is plugged in and whether it can be used.

### 6.2 If the App Says the Adapter Is on USB 2

The message reads: *the adapter is on USB 2 and did not switch to USB 3*. Or: *the adapter left USB 2 to switch to USB 3 and has not come back*. Either the port, hub or cable doesn't carry USB 3, or the adapter was switched once before and needs to lose power first.

1. Unplug the adapter and **wait 10 seconds**.
2. Plug it straight into a **USB 3 port** (blue, or marked SS; on a desktop or mini PC, a rear port), without hubs or extension leads. A powered USB 3 hub is fine if you need one. Push it fully in.
3. The app tries again by itself within about 15 seconds. In version 0.3.0 and earlier, close the app before you unplug the adapter, and start it again afterwards.
4. Still USB 2: try another USB 3 port, with no other adapter plugged in. Then see section 14.3.

### 6.3 Checking the Connection Yourself

The `probe` command lists the USB Wi-Fi adapters plugged in, the USB link each is on, and whether it can be used:

| System | Command |
|---|---|
| Mac (Terminal) | `/Applications/FPV_Snowcatcher.app/Contents/MacOS/fpv-snowcatcher probe` |
| Windows (in the app's folder) | `fpv-snowcatcher.exe probe` |

On Windows, a command's output goes into the command prompt it was typed in, and can appear after the prompt's next line: press Enter for a fresh prompt.

Straight after plugging in, `probe` shows **USB 2**: that is the adapter's starting mode, and the app switches it. If the app later still reports USB 2, use another port (section 6.2).

### 6.4 Find Adapters, and Adding One by Its USB ID

The app finds a suitable adapter by itself: first the ones in section 2.1, then any other USB Wi-Fi adapter whose chip is an RTL8812BU. To see what it found, or to choose between adapters, open **Settings (O) > Find adapters…**. It lists each USB Wi-Fi adapter plugged in, with its USB ID and one of these:

| It says | Meaning |
|---|---|
| works: in use by this app now | The adapter giving the picture |
| works: RTL8812BU chip | Can be used. **Use this one** changes to it, and the app looks for it first from then on |
| cannot be used: … chip | Another chip: it won't work with this app |
| cannot check: Windows is using its Wi-Fi driver | Windows only. The app can't ask the chip until the adapter has the WinUSB driver. If it is the adapter for this app, not the one the PC gets its internet from, close the app and double-click `fix-windows-driver.cmd` (section 4.3) |
| cannot check: another program is using it | Close that program and press **Search again** |

Checking an adapter only reads its chip's number: nothing in it is changed.

**Adding an adapter by its USB ID.** This is only needed if the search misses the adapter. Type or paste its ID in the box and press **Add**. It takes the ID as either system shows it, such as `2357:0116` or `VID_2357&PID_0116`. The app then looks for that adapter first, and still checks its chip before using it. **Remove** takes it off the list.

| System | Where the ID is |
|---|---|
| Mac | Hold Option and choose **Apple menu > System Information**, then **USB**: the Vendor ID and Product ID |
| Windows | **Device Manager >** the adapter **> Properties > Details > Hardware Ids** |

Adding an ID doesn't replace the WinUSB driver on Windows: every adapter needs that there. A Mac needs no driver.

---

## 7. The Live View

Start the app with the drone powered. It opens on the channel used last time (R8 the first time) and the picture appears within a few seconds.

### 7.1 The Window

![The live view: the status overlay at the top, the picture, and the control bar at the bottom.](assets/live-view.jpg)

The **status overlay** (top left) shows how the reception is going:

| Line | Meaning |
|---|---|
| R8 5917 MHz, chip 5910 MHz (carrier +6.78 MHz), gain 30 dB, antennas both (50% / 50%) | The channel; where the adapter is tuned (just beside the channel, as the chip needs); where the drone's signal was found; the receiver's gain; how much each antenna is contributing (section 7.7) |
| NTSC lock 96%, colour on, 60 fps, line age 0.2 ms | The video standard found; the share of picture lines locked (about 96% is a perfect signal); colour; pictures a second; how old the newest line is when it is handed to the graphics chip (not the whole delay: the camera and the screen add theirs, section 1) |
| signal -7.4 dBFS, drops 0 (queue 0), restarts 0 | Signal strength (about -45 is nothing at all, above -40 is a usable picture); data dropped inside the app; stream restarts |
| R record, P screenshot ... | The keys (section 7.3) |

The **signal meter** (top right) shows how far the drone's signal stands above the noise, with the last 30 seconds under it (section 7.9).

The **control bar** (bottom) has the Record button, the recording quality, the screenshot button (📷), the recording folder with its free space, Scan, Spectrum, Auto tune, the channel with its arrows, and **⚙ Settings** (section 7.5).

While there is a picture, and for a minute after it goes, the app keeps the display and the computer from going to sleep, so the screen never blanks mid-flight. It also stays awake while recording.

### 7.2 Hiding the Overlay and Full Screen

![H hides the overlay and the control bar, leaving only the picture.](assets/overlay-hidden.jpg)

Press **H** to hide the overlay and control bar; press it again to bring them back. Messages such as NO SIGNAL still appear when needed.

![F shows the picture full screen, here with the overlay hidden.](assets/full-screen.jpg)

Press **F** (or F11) for full screen, and **Esc** or F to leave it. On a TV:

- Use the TV's **Game mode**: other modes can add a tenth of a second or more of delay.
- Set the computer's display to **60 Hz**. A TV left at 30 Hz (common for 4K over HDMI) shows only half the pictures.

### 7.3 Keys

| Key | Action |
|---|---|
| R | Start or stop recording |
| P | Save a screenshot (section 7.6) |
| C | Black and white on or off |
| O | Open or close the settings (section 7.5) |
| G | Open or close the spectrum (section 7.8) |
| M | Show or hide the signal meter (section 7.9) |
| S | Scan all channels (section 9) |
| A | Auto tune to a strong signal (section 9) |
| F or F11 | Full screen on or off (Esc leaves it, or closes an open panel) |
| H | Hide or show the overlay and control bar |
| Up / Down | Next or previous channel in the band |
| Left / Right | Previous or next band |
| Q | Quit |

### 7.4 Messages Over the Picture

When the picture is not live it dims behind a large message, so a stalled picture is never mistaken for a still scene:

| Message | Meaning |
|---|---|
| STARTING | The adapter is being set up (about 3 seconds) |
| NO SIGNAL | Nothing on this channel: check the drone is powered and on this channel, or press S |
| RESTARTING | The app is restarting the adapter's stream after a fault; it normally returns within a second |
| NOT RECEIVING | The adapter could not be used: the reason is shown under it (sections 6 and 14) |

### 7.5 Settings

Click **⚙ Settings** in the control bar, or press **O**. Changes take effect at once and are remembered for next time.

| Setting | What it does |
|---|---|
| Brightness, Contrast, Saturation | Adjust the picture. They also apply to recordings and screenshots, so what you see is what you save. **Reset** puts them back |
| Black and white (C) | Drops the colour. On a weak signal the colour turns to coloured noise first, and the black-and-white picture stays calmer |
| Smooth scaling | On: the picture is smoothed as it is enlarged to the window. Off: sharp, blocky pixels |
| Sparkle repair | Patches over the white and black specks a weak signal gives. On by default |
| Adaptive comb | Cleaner OSD text and horizons, for a little more processor time. Off by default |
| Clean OSD colour | Removes the coloured fringes beside OSD text (section 7.12). On by default |
| Noise reduction | Calms the noise in still parts of the picture (section 7.11). On by default |
| Smooth lines | Fills in the lines between each field along edges, so slopes don't look stepped. On by default |
| Still weave | With smooth lines: full detail from top to bottom where nothing moves (section 7.13). Off by default |
| Gain | The receiver's gain, 0–48 dB (30 by default). Lower it if a quad very close by gives a torn or noisy picture; raise it for more range. The picture returns about a tenth of a second after a change |
| Antennas | Both (the default), or the 1st or 2nd alone (section 7.7) |
| Adapter | The adapter in use, and **Find adapters…** (section 6.4) |
| Signal alarm | Beep when the signal gets weak, and the level it sounds at (section 7.10) |
| Auto-record | Section 10.4 |
| Pre-record | Section 10.5 |
| Screenshots | PNG (exact) or JPG (smaller) |

### 7.6 Screenshots

Press **P** or click **📷** to save the picture as it is shown, with your picture adjustments, into the recording folder. Screenshots are named like recordings, for example `FPV_2026-12-11_14-11-05_R8.png`, and are saved at the 4:3 shape the camera sends: 640 × 480 for NTSC, 768 × 576 for PAL.

### 7.7 Two Antennas (Diversity)

The adapter has two receivers, one for each of its antennas, and both arrive in the same data. With **Antennas: Both** (the default) the app combines them, like diversity goggles, but finer: rather than switching to the better antenna, it adds the two together, each weighted by how much signal it has.

- **Same signal on both:** the noise in each is independent, so the combined picture is cleaner, roughly as if the signal were twice as strong. On a recording with noise added to imitate a distant drone, one antenna alone lost the picture while both together kept 92% of it locked.
- **One antenna fading:** behind a wall, or with the drone where one antenna is weak, that antenna's weight drops towards zero and the other carries the picture.
- **The overlay** shows each antenna's share, e.g. "antennas both (50% / 50%)". A share that stays near 0% means that antenna isn't picking anything up.

It needs no extra USB data and about 5–10% of one processor core. Choose **1st** or **2nd** in the settings to use one antenna alone, for example to compare them.

Adapters with two separate external antennas, such as the TP-Link Archer T4U, gain the most, especially with the antennas pointing different ways. With the two antennas close together, as inside a single antenna housing, it mainly helps with noise rather than fades.

### 7.8 Spectrum (G)

Click **Spectrum** in the control bar, or press **G**, to see the radio signals the adapter hears. It has two views:

- **Live:** the 40 MHz around the current channel, updated ten times a second. The drone's video shows as a broad hump, marked **video** underneath; the channels in view are marked with dashed lines, the tuned one in yellow. Use it to see another pilot on a neighbouring channel, or Wi-Fi spilling over.
- **Whole band:** every channel from 5630 to 5960 MHz, from the last scan, in dB above the noise. Peaks are named with the nearest channel. **Scan now** runs a new scan; the picture pauses for about a second and a half while it does. Video transmitters show as steady humps about 10–20 MHz wide; Wi-Fi shows as wide, ragged blocks, often 20, 40 or 80 MHz wide.

The panel also shows how far the video stands above the noise, as the meter does.

### 7.9 Signal Meter

The meter at the top right shows the video's **signal to noise**: how far the drone's signal stands above the background noise, in dB. Unlike the dBFS figure in the overlay, it doesn't change with the gain, so it tells you directly how close the picture is to breaking up:

| Signal to noise | Colour | The picture |
|---|---|---|
| 15 dB and more | Green | Clean |
| 9 to 15 dB | Amber | Getting noisy; it starts to sparkle under about 12 dB |
| Under 9 dB | Red | Close to breaking up; it is lost under about 5 dB |

The white mark on the bar is the alarm level (section 7.10). The graph under it shows the last 30 seconds, so you can see a fade coming as you fly away. Press **M** to hide or show the meter on its own; it also hides with the overlay (H). It comes back while the alarm is sounding.

### 7.10 Low-Signal Alarm

Turn on **Beep when the signal gets weak** in the settings, and set the level it sounds at (9 dB by default; **Test** plays the beep). When the signal falls under that level the app beeps once a second and flashes **LOW SIGNAL** with a red border: a warning to turn back before the picture breaks up.

- It only sounds after the signal has been good (3 dB above the level for 2 seconds), so it doesn't go off while the drone is still being switched on or carried out.
- It beeps at most 10 times, then stays quiet until the signal is good again.
- A signal that disappears completely counts as weak; a radio that has stopped (for example while scanning) doesn't.

It uses the system's alert sound, so the computer's volume must be up.

### 7.11 Noise Reduction

With **Noise reduction** on (the default), each new picture is compared with the one before. Where a part of the picture hasn't moved, such as the OSD text, the sky or a quad sitting on the ground, the two are blended, so the snow averages out over several pictures. Where something has moved, the new picture is shown as it is, so moving things don't leave trails. The app measures the picture's own noise as it goes and sets the limits from it. It adds no delay: only pictures already shown are used.

It works best on a picture that is a little snowy. On a recording with light noise added, it cut the flicker between pictures to about 40%. On a very snowy picture it does less, because most of the noise is too large to tell from movement; black and white (C) helps more there. It costs about 4% of one processor core. It ports PlayRX's denoise.

### 7.12 Clean OSD Colour

Analog video carries colour at much lower detail than brightness, so real colour can't change within a few pixels. The pink and green fringes either side of OSD text (white letters with a black outline) are the letters' sharp edges being mistaken for colour. With **Clean OSD colour** on (the default), wherever the brightness jumps from near black to near white within a few pixels, the colour there fades out, so the letters come out clean black and white. Colour elsewhere is untouched.

On a recording of the Mobula6's OSD, it halved the false colour around the text. It adds no delay and costs about 3–4% of one processor core. It ports PlayRX's clean edge colour.

### 7.13 Still Weave

An analog camera sends each picture as two fields: one with the odd lines, one with the even lines, a 60th (NTSC) or 50th (PAL) of a second apart. The app shows every field as soon as it arrives, for the lowest delay, and **Smooth lines** fills in the lines between from the lines above and below. Filling in can't add detail, so thin horizontal strokes, like the tops of OSD letters, come out a little soft.

With **Still weave** on (it is off by default, and needs smooth lines), the app checks each part of the picture for movement against the same field a picture earlier. Where nothing has moved, the lines between are the other field's real lines instead, so OSD text and a still scene get their full detail from top to bottom. Where something moves, the lines are filled in as before, so moving edges never break up into combs. A sharp edge that wobbles by a fraction of a pixel, as analog edges do, isn't counted as movement.

It adds no delay and costs about 1.5% of one processor core. It ports PlayRX's still weave. It is off by default because on an older Intel i7 PC the picture froze now and then with it on; if you see that, turn it off again.

---

## 8. Channels

Use the arrow keys or the channel arrows in the control bar. A change takes about a seventh of a second.

| Band | 1 | 2 | 3 | 4 | 5 | 6 | 7 | 8 |
|---|---|---|---|---|---|---|---|---|
| Raceband (R) | 5658 | 5695 | 5732 | 5769 | 5806 | 5843 | 5880 | 5917 |
| Fatshark (F) | 5740 | 5760 | 5780 | 5800 | 5820 | 5840 | 5860 | 5880 |
| Boscam A | 5865 | 5845 | 5825 | 5805 | 5785 | 5765 | 5745 | 5725 |
| Boscam B | 5733 | 5752 | 5771 | 5790 | 5809 | 5828 | 5847 | 5866 |
| Boscam E | 5705 | 5685 | 5665 | 5645 | 5885 | 5905 | 5925 | 5945 |
| Lowband (L) | 5362 | 5399 | 5436 | 5473 | 5510 | 5547 | 5584 | 5621 |

All frequencies are in MHz. The app remembers the last channel.

---

## 9. Scan and Auto Tune

### 9.1 Scan (S)

**Scan** checks all 48 channels in about a second and a half and shows them in a grid by band. Click a channel to tune to it.

![Scan with the drone switched off: nothing on R8, and six channels marked Wi-Fi? where Wi-Fi networks share the band.](assets/scan.jpg)

The current channel's name is shown in yellow. **Scan again** repeats the scan; the cross closes the grid.

| Colour | Meaning |
|---|---|
| Green | Strong video |
| Dull green | Weak video |
| Amber, marked Wi-Fi? | A bursty signal, most likely a Wi-Fi network on the same frequencies |
| Grey | Quiet |

Wi-Fi networks share the 5.8 GHz band. Wi-Fi sends in short bursts while a video transmitter never stops, so the scan measures each channel many times and marks the bursty ones.

### 9.2 Auto Tune (A)

**Auto tune** scans and goes straight to the **strongest continuous** signal, such as a drone close to the receiver. It ignores weak signals and Wi-Fi. If nothing is strong enough it says so and stays on the current channel: bring the drone closer, or use Scan.

![Auto tune with no drone transmitting: the message at the bottom, and the app staying on R8.](assets/auto-tune.jpg)

---

## 10. Recording (DVR)

![Recording: REC with the time, size and quality at the top right, and the folder it records to.](assets/recording.jpg)

Press **R** or click **Record** to start, and again to stop. While recording, **REC** with the time, the size so far and the quality shows at the top right.

### 10.1 Where Recordings Go

The **folder button** in the control bar shows the recording folder and its free space; click it to choose another, such as an external drive, a USB stick or an SD card. The default is **Movies/FPV DVR** on a Mac and **Videos\FPV DVR** on Windows.

Files are named by date, time and channel, for example `FPV_2026-12-11_14-11-05_R8.mp4`.

### 10.2 Quality and File Size

| Quality | Bitrate | Size per hour |
|---|---|---|
| High | 8 Mb/s | about 3.6 GB |
| Medium | 4 Mb/s | about 1.8 GB |
| Low | 2 Mb/s | about 0.9 GB |

Recordings are H.264 MP4 files at the drone's own picture rate (59.94 a second for NTSC), and play in QuickTime, VLC, Windows' Media Player and video editors.

### 10.3 Safe Recording

- Recording never slows the live picture: if the computer is ever too busy, the recording skips a picture rather than the live view.
- The file is written so that a crash or a pulled cable loses at most about a second.
- Files are split before 4 GB, so cards formatted FAT32 work.
- If the disk fills up or is unplugged, recording stops cleanly and the app says why.
- The folder and quality are remembered for next time.

### 10.4 Auto-Record

With **Auto-record** ticked in the settings, recording starts by itself once there has been a steady picture for a second, and stops five seconds after the picture goes, like goggles with a DVR. While it is on, the top right shows **REC AUTO**.

- Switching the drone on records the flight with nothing to press.
- If you stop an auto recording with R, the app doesn't start another until the picture has gone and come back, so you can stop it for good while the drone stays powered.
- You can still start and stop recordings with R as usual.

### 10.5 Pre-Record

**Pre-record** (Off, 5, 10 or 30 seconds) keeps the last few seconds of picture in memory, so a recording starts from before you pressed R: press it straight after a crash or a good moment and it is still caught. With auto-record, it also keeps the second or so before the picture locked.

The encoder then runs all the time, which costs some processor time even while not recording, so it is off by default. On a slower PC, leave it off if the picture stutters with it on. Pre-record and quality can only be changed while not recording.

---

## 11. When the Signal Drops

- **Short USB pauses**: the computer sometimes collects the adapter's data a few milliseconds late. The app fills the gap from the previous picture and carries on, without restarting.
- **Faults**: if the data stops making sense, the app restarts the stream (RESTARTING), normally within a second.
- **Signal gone**: if a locked picture fades to nothing, the app retunes the adapter after 1.5 seconds, sets it up afresh after 4 seconds, then tries again every 30 seconds for a few minutes, in case the adapter's receiver is at fault.
- If the picture still does not return, the drone has most likely stopped transmitting: check its battery and battery lead, or power it off and on.

---

## 12. Getting the Best Picture on Windows

The adapter has under half a millisecond of buffer, so Windows must collect its data without pausing. If the picture shows small blocks or streaks, try these, best first:

1. **Power mode**: Settings > System > Power > Power mode > **Best performance**. On mini PCs this stops the processor sleeping deeply between USB transfers.
2. **The port**: plug the adapter straight into a USB 3 port on the back of the PC, not a front port, hub or extension lead (or try a powered USB 3 hub).
3. **Display**: set the display to 60 Hz.
4. **Other programs**: close heavy programs such as browsers playing video, games and downloads.

The app is drawn with Direct3D 11 on Windows, which disturbs the USB stream least. Its window is drawn at up to 1280 x 1080 and scaled to the screen; to draw at the screen's full resolution, set the environment variable `FPV_FULLRES=1` before starting it.

---

## 13. Command-Line Tools

The program has a few extra commands for checking and testing. Run them in Terminal (Mac, as `/Applications/FPV_Snowcatcher.app/Contents/MacOS/fpv-snowcatcher` followed by the command), in a command prompt in the app's folder (Windows, `fpv-snowcatcher.exe` followed by the command) or in a terminal in the app's folder (Linux, `./fpv-snowcatcher` followed by the command).

| Command | What it does |
|---|---|
| `live [CHANNEL]` | The live view (what double-clicking starts). Options: `--fullscreen`, `--gain-db N` (default 30), `--no-vsync` (Windows and Linux: don't wait for the display; lowest delay, the picture may tear; always so on a Mac), `--vsync` (Mac: wait for the display; no tearing, more delay) |
| `probe` | Lists the USB Wi-Fi adapters plugged in, the USB link each is on and whether it can be used |
| `channels` | Lists the bands and channels |
| `scan` | Scans the band and lists the channels with a signal, with no window |
| `bench` | The decoder speed test (section 4.6) |
| `tune-test FROM TO` | Times channel changes |
| `record MHZ NAME` | Records the raw radio signal (for developers: about 160 MB a second) |
| `engine-test`, `d3d-test` | Developer tests of the USB stream with and without drawing |

The Windows folder also has double-click versions of some tests: `bench-windows.cmd`, `usb-test-windows.cmd`, `engine-test-windows.cmd` and `window-test-windows.cmd`. Next to the exe, `fix-windows-driver.cmd` gives the adapter the WinUSB driver and `undo-windows-driver.cmd` takes it away again (section 4.3).

---

## 14. Files, Settings and Troubleshooting

### 14.1 Where Things Are Kept

| | Mac | Windows | Linux |
|---|---|---|---|
| Settings (folder, quality, channel, picture, decoding, gain, auto-record, pre-record, added adapter IDs) | `~/Library/Application Support/FPV_Snowcatcher/settings.json` | `%APPDATA%\FPV_Snowcatcher\config\settings.json` | `~/.config/fpv_snowcatcher/settings.json` |
| Log file | `~/Library/Application Support/FPV_Snowcatcher/fpv-snowcatcher.log` | `fpv-snowcatcher.log` next to the exe | `fpv-snowcatcher.log` next to the program |
| Driver logs | | `fix-windows-driver.log` and `undo-windows-driver.log` next to the exe | `setup-linux.log` next to the program |
| Recordings | Movies/FPV DVR, or the folder you chose | Videos\FPV DVR, or the folder you chose | Videos/FPV DVR, or the folder you chose |

The log starts afresh each time the app runs, so copy it before starting the app again if you want to keep it. It records the USB link, the signal, every stream fault and what the app did about it.

### 14.2 Troubleshooting

| Problem | What to do |
|---|---|
| No adapter found | Section 6.1: close other programs using it, unplug for five seconds, replug into USB 3 |
| An adapter isn't recognised, or you have two | Settings > Find adapters (section 6.4) |
| Adapter on USB 2, or gone after the switch to USB 3 | Unplug it for 10 seconds, then plug it into a USB 3 port, no hub or extension lead (section 6.2). Still no: section 14.3 |
| It worked in this port before, and now it doesn't | Section 14.3 |
| The adapter keeps dropping out, or the picture glitches, mostly on an older PC | The port may not give the adapter enough power. Try another USB 3 port, then a **powered** USB 3 hub (one with its own power supply): it helped a little on one of our older test PCs, especially with the T5U Plus. An unpowered hub shares the one port's power, so it doesn't help. One antenna (section 7.5) also gives the PC less to do |
| The adapter comes up on USB 2 straight after `fix-windows-driver.cmd` | Unplug it for 10 seconds, then plug it in again (section 14.3). Zadig won't help: it installs the same Windows driver |
| "Windows is using its Wi-Fi driver for the adapter" | Close the app and double-click `fix-windows-driver.cmd` (section 4.3) |
| "The adapter switched to USB 3, and Windows gave it the Wi-Fi driver again" | The same: leave the adapter plugged in, close the app and double-click `fix-windows-driver.cmd` (section 4.3) |
| The script ends with "That did not work" | Unplug the adapter for five seconds, plug it in and run it again. Still no: send `fix-windows-driver.log` with your question |
| NO SIGNAL | Check the drone is powered and on the channel shown; press S to find it |
| Picture breaks into blocks or streaks (Windows) | Section 12 |
| Picture stalls after a while and does not come back | The drone's transmitter has stopped (section 11): check its battery and lead |
| Windows makes the disconnect and connect sounds once after plugging in | Normal: the adapter is moving to USB 3 |
| The PC makes connect sounds repeatedly | Unplug the adapter: that stops it at once, no restart needed. Then try another port |
| Auto tune finds nothing | Bring the drone closer, or use Scan (S) and click the channel |
| The app does not open on Windows | Read the message box, or the log next to the app; run the speed test (section 4.6) to check the processor |
| Recording stopped by itself | The disk filled up or was unplugged: the app says which. Choose another folder |
| Linux: "Linux does not let this app use the adapter yet" | Close the app, run `./setup-linux.sh` in its folder (section 5.5), then unplug the adapter and plug it back in |
| Linux: the window freezes every few seconds, or its menus draw broken | The app uses OpenGL on Linux, which avoids this. If you set `FPV_RENDERER=wgpu`, remove it. With an NVIDIA card, its own driver (Ubuntu's **Additional Drivers**) works better than the open one a live USB uses |
| Raspberry Pi 5: the picture stutters or breaks up | The processor is only just fast enough: section 5.6 |

### 14.3 The Adapter Stays on USB 2, or Disappears

The app needs USB 3, and the adapter always starts on USB 2. If it stays there, or disappears when the app asks it to switch, the cause is usually one of these:

- **An earlier switch.** The adapter remembers being asked to switch until it loses power. Windows' Wi-Fi driver may have asked already, so this can happen straight after `fix-windows-driver.cmd`. Restarting the PC may not clear it, because many PCs keep their USB ports powered.
- **The port, adapter plug, hub or cable.** USB 3 uses its own contacts. A port can look fine on USB 2 and still not connect at USB 3.
- **Version 0.3.0 or earlier.** Those versions asked once each time the app was started. An adapter unplugged and plugged in again stayed on USB 2 until the app was restarted. Update to 0.3.1 or later.

Try these in order:

1. **Unplug the adapter and wait 10 seconds.** It has to lose power completely.
2. **Plug it straight into a USB 3 port,** pushed fully in, and wait 15 seconds. From version 0.3.1 the app can stay open. It switches each adapter up to four times in two minutes, so leave about 30 seconds between tries.
3. **Try another USB 3 port,** with only one adapter plugged in.
4. **On a USB-C port, turn the plug over.** Some ports and USB-C adapters connect USB 3 only one way up. If you use a USB-C to USB-A adapter, check it is a USB 3 one: many carry only USB 2.
5. **Reset the PC's USB ports (Windows).** Unplug the adapters, hold **Shift** while you click **Shut down**, then disconnect the PC's power lead for 30 seconds. On a laptop, shut down the same way and wait 30 seconds. Start the PC and try again.
6. **Look in Device Manager,** under Universal Serial Bus controllers, for yellow warning signs.

Don't run Zadig for this. It installs the same Windows driver (WinUSB) and makes no difference to USB 2 or USB 3.

#### What the Log Says

From version 0.3.1, `fpv-snowcatcher.log` shows each step. A good switch looks like this:

| In the log | Meaning |
|---|---|
| plugged in 1 ms ago | The app saw the adapter arrive. It waits until 3 seconds have passed before it asks |
| asked to switch to USB 3: Requested | The adapter accepted the request |
| left the bus | It has dropped off USB 2 |
| on the bus, USB 3 | It has come back on USB 3 |
| back after 2036 ms, USB 3 | The app has opened it, and the picture follows |

If it goes wrong, look for one of these:

| In the log | What to do |
|---|---|
| AlreadyTried | It was asked before and stayed on USB 2. The app tries once more, marked **forced**. If that fails, unplug it for 10 seconds |
| still USB 2 | It couldn't connect at USB 3 and fell back. Try another port |
| left the bus and has not come back | It left USB 2 and USB 3 never connected. Unplug it for 10 seconds, then turn the USB-C plug over or try another port |
| back on USB 3 with Windows' Wi-Fi driver | Close the app and double-click `fix-windows-driver.cmd` (section 4.3) |

If none of this helps, copy the log before starting the app again and send it with your question. Say which port you used and whether another one works.

---

## 15. Open Source and Credits

FPV_Snowcatcher is free software under the **GNU General Public License, version 2 only** (GPL-2.0-only). Its source code is on [GitHub](https://github.com/Astro-Pete/fpv-snowcatcher).

It is a Rust port of these open-source projects, all GPL-2.0, whose authors made it possible:

| Project | What FPV_Snowcatcher takes from it |
|---|---|
| [fpvDROID](https://github.com/Auburn/fpvDROID) | The analog video decoder, the radio logic, the channel table and the capture format. fpvDROID turns an Android phone into the same kind of receiver |
| [kepyur](https://github.com/gilankpam/kepyur) | The project fpvDROID is built on, and the web app in section 3.1 |
| [wifi-sdr](https://github.com/snokvist/wifi-sdr) (and [gilankpam's fork](https://github.com/gilankpam/wifi-sdr)) | The discovery that the RTL8812BU can stream raw radio samples, the small streaming program that runs on the adapter, and the receiver |
| [devourer](https://github.com/OpenIPC/devourer) (OpenIPC) | Setting up the RTL8822B chip without a Wi-Fi driver |
| [PlayRX](https://github.com/scerstt/PlayRX) | The desktop (Mac and Windows) receiver design: low-latency drawing and USB handling |

It also uses:

- The adapter's **Realtek firmware**, `rtw8822b_fw.bin`, from [linux-firmware](https://git.kernel.org/pub/scm/linux/kernel/git/firmware/linux-firmware.git). It is Realtek's, under its own redistribution licence, not the GPL, so it is downloaded at build time rather than kept in the source code.
- **OpenH264** (Cisco) for recording, [egui](https://github.com/emilk/egui) for the window and controls, [nusb](https://github.com/kevinmehall/nusb) for USB, and other Rust libraries listed in the source code.

FPV_Snowcatcher is not affiliated with Realtek, TP-Link or any of the projects above.

---

## 16. Change History

### 16.1 Version 0.4

- **0.4.1, much lower delay on a Mac:** about 30 ms from light to screen where 0.4.0 took about 60 ms, in a window and in full screen (section 1). `live --vsync` waits for the display again, for anyone who sees tearing (section 13).
- **Linux:** downloads for 64-bit PCs and for 64-bit ARM. Tested on an older Intel Core i7 PC running Ubuntu 26.04 from a live USB stick (everything worked) and on a Raspberry Pi 5 (every feature works; the picture is just about usable with one antenna). ARM boards with faster cores should work fine. `setup-linux.sh` sets Linux up once, and `--remove` undoes it (sections 5.4 to 5.7).
- The window opens with graphics drivers that offer less than usual.

### 16.2 Version 0.3

- 0.3.1: the app switches the adapter to USB 3 each time it is plugged in, not only once per run, and tries once more if that fails. Section 14.3 covers an adapter that stays on USB 2.
- Any RTL8812BU adapter is found by its chip, whatever its USB ID.
- Find adapters, in the settings: what is plugged in, whether it can be used, choosing one, and adding one by its USB ID.
- TP-Link Archer T5U Plus tested.
- On Windows, `fix-windows-driver.cmd` now sets up the WinUSB driver by itself, so that it stays: Zadig is no longer needed. `undo-windows-driver.cmd` puts Windows back to how it was.
- The window stays dark when the computer uses its light appearance, and the settings scroll in a small window.

### 16.3 Version 0.2

- Picture adjustments (brightness, contrast, saturation) and black and white (C), applied to the window, recordings and screenshots alike.
- Screenshots as PNG or JPG (P).
- A settings panel (O): the picture, smooth or sharp scaling, the decoding switches and the gain, all changed while the picture runs and remembered.
- Auto-record and a pre-record buffer of up to 30 seconds.
- Two-antenna diversity: both of the adapter's antennas combined (Antennas in the settings).
- A spectrum analyser (G): the channels around this one live, or the whole band from a scan.
- A signal meter with the last 30 seconds (M shows or hides it), and a low-signal alarm.
- Noise reduction: still parts of the picture calmed over several pictures, with no trails or delay.
- Clean OSD colour: no more coloured fringes beside the OSD text.
- Still weave: full detail from top to bottom on OSD text and anything else holding still.
- The display and the computer stay awake while there is a picture.

### 16.4 Version 0.1

- First release: live view with line-by-line display, PAL and NTSC, colour.
- DVR recording to H.264 MP4 at three qualities, to any folder or drive.
- Scan, Auto tune and channel changes in about a seventh of a second.
- Mac app and Windows build (Direct3D 11 window, WinUSB reads), and ready-made downloads for Windows and macOS.
- Recovery from USB pauses, stream faults and a lost signal.
