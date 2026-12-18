FPV_Snowcatcher for Linux
=========================

Analog 5.8 GHz FPV drone video on a Linux PC or a Raspberry Pi 5, from an RTL8812BU USB Wi-Fi
adapter (TP-Link Archer T3U Plus, T5U Plus, T4U v3 ...). Live, full screen, with a built-in DVR.

Two downloads: "linux-x64" for 64-bit PCs (an AVX2 processor: any Ryzen, Intel Core from 2013 on,
Intel N100), and "linux-arm64" for a Raspberry Pi 5 or other 64-bit ARM computer.
Made for Ubuntu 22.04 or newer (and Linux Mint, Pop!_OS ...), Debian 12 or newer and Raspberry
Pi OS (64-bit). Other recent distributions should work. A Raspberry Pi 4 is probably too slow.

User guide (PDF, in this folder): FPV_Snowcatcher User Guide.pdf
Source code and help: https://github.com/Astro-Pete/fpv-snowcatcher

Getting started
---------------
1. Unpack the download somewhere to keep it, for example your home folder:
      tar xzf FPV_Snowcatcher-*-linux-*.tar.gz
   (or right-click the file in the file manager and choose Extract).

2. Once: open a terminal in the FPV_Snowcatcher folder (right-click inside it > Open in Terminal)
   and run:
      ./setup-linux.sh
   It shows what it will change and asks first, then asks for your password. It:
   - lets you use the adapters without root (a udev rule),
   - keeps Linux's own RTL8812BU Wi-Fi drivers (rtw88_8822bu, 88x2bu) off them. Other Wi-Fi
     cards are not affected, but an RTL8812BU adapter cannot be used for Wi-Fi on this computer
     until you undo it,
   - adds FPV_Snowcatcher to the applications menu.
   To undo all of it:   ./setup-linux.sh --remove
   To see what is set up, and whether each plugged-in adapter can be used:   ./setup-linux.sh --check

3. Unplug the adapter, wait 10 seconds and plug it into a USB 3 port (usually blue). Start
   FPV_Snowcatcher from the applications menu (or ./fpv-snowcatcher in the folder) and power
   the drone. The picture appears within a few seconds.

If the app says it may not use the adapter: run ./setup-linux.sh (step 2), then unplug the
adapter and plug it back in. If it says the adapter is on USB 2: close the app, unplug the adapter
for 10 seconds and plug it into another USB 3 port, with no hub or extension lead.

Raspberry Pi 5 (experimental)
------------------------------
Tested on a Pi 5 (8 GB, Raspberry Pi OS): every part of the app works, and the picture is just
about usable with one antenna, but the Pi 5 is only just fast enough: expect it to stutter now
and then. Other 64-bit ARM boards with faster processor cores should work fine (not tested yet).
- In the settings, set Antennas to one antenna: two need about twice the work. If it still
  breaks up, also turn off noise reduction and adaptive comb.
- Use the official 27 W (5.1 V, 5 A) power supply. With a smaller one the Pi limits all its USB
  ports together to 600 mA, which is too little for the adapter.
- Use the blue USB 3 ports, and a cooler (the Active Cooler or a cooling case): decoding the
  video keeps the processor busy, and a hot Pi slows itself down.
- Turn screen blanking off: Raspberry Pi Configuration > Display > Screen Blanking. The app keeps
  most desktops awake while there is a picture, but not Raspberry Pi OS's.

Keys: R record, S scan, A auto tune, F full screen, H hide controls, Up/Down channel,
Left/Right band, Q quit. Recordings go to Videos/FPV DVR unless you choose another folder.

Log file (send it with any problem report): fpv-snowcatcher.log in this folder.
setup-linux.sh writes what it did to setup-linux.log, also in this folder.

Licences
--------
FPV_Snowcatcher is free software under the GNU GPL version 2 only (LICENSE); its source code is at
the address above. It is a Rust port of fpvDROID, kepyur, wifi-sdr, devourer and PlayRX
(NOTICE.md). The firmware folder holds Realtek's RTL8822B firmware from linux-firmware,
redistributed unmodified under Realtek's licence (firmware/LICENCE.rtlwifi-firmware.txt); it is
not covered by the GPL.
