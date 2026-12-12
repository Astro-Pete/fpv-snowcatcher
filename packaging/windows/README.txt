FPV_Snowcatcher for Windows 10 / 11 (64-bit)
=============================================

Analog 5.8 GHz FPV drone video on a Windows PC, from an RTL8812BU USB Wi-Fi adapter
(TP-Link Archer T3U Plus, T3U, T4U v3 ...). Live, full screen, with a built-in DVR.

User guide (PDF, in this folder): FPV_Snowcatcher User Guide.pdf
Source code and help: https://github.com/Astro-Pete/fpv-snowcatcher

Getting started
---------------
1. Unzip this folder somewhere simple, e.g. C:\FPV_Snowcatcher. Keep the firmware folder next to the exe.

2. Give the adapter the WinUSB driver (once): plug the adapter in and double-click
   fix-windows-driver.cmd in this folder. Windows asks for administrator rights: click Yes.
   It shows the adapter and what it will do, and asks first. No other program is needed.
   Don't choose the adapter this PC gets its internet from: with WinUSB it no longer works as
   Wi-Fi. To put Windows back to how it was: double-click undo-windows-driver.cmd.
   If the app ever says Windows is using its Wi-Fi driver, close it and run this again.

3. Plug the adapter into a USB 3 port (blue or marked SS; on a desktop or mini PC, a rear port;
   no hub or extension lead), power the drone, and double-click fpv-snowcatcher.exe.
   Windows SmartScreen may warn about an unrecognised app: click More info, then Run anyway.
   Only the app's window opens. If the app cannot start, a message box says why; the log is
   fpv-snowcatcher.log in this folder.

If the adapter is not found, or the app says it is on USB 2: close anything else using it
(PlayRX, a kepyur browser tab), unplug it for 10 seconds and plug it into a USB 3 port. The app
finds it by itself. Still no: user guide section 14.3. "fpv-snowcatcher.exe probe" in a command prompt here lists the adapters found
(its output can appear after the next prompt line: press Enter for a fresh prompt).
Any adapter with an RTL8812BU chip works: Settings (O) > Find adapters shows what is plugged in
and whether it can be used, and can add one by its USB ID (user guide section 6.4).

The processor must support AVX2 (every AMD Ryzen, Intel Core from 2013 on, Intel N100).
"fpv-snowcatcher.exe bench" tests the decoding speed: the live app needs about 1.3x or more.

Keys: R record, S scan, A auto tune, F full screen, H hide controls, Up/Down channel,
Left/Right band, Q quit. Recordings go to Videos\FPV DVR unless you choose another folder.

For the best picture: Settings > System > Power > Power mode > Best performance, and the display
at 60 Hz.

Log file (send it with any problem report): fpv-snowcatcher.log next to the exe.

Licences
--------
FPV_Snowcatcher is free software under the GNU GPL version 2 only (LICENSE); its source code is at
the address above. It is a Rust port of fpvDROID, kepyur, wifi-sdr, devourer and PlayRX (NOTICE.md).
firmware\rtw8822b_fw.bin is Realtek's firmware from linux-firmware, redistributed unmodified under
Realtek's licence (firmware\LICENCE.rtlwifi-firmware.txt); it is not covered by the GPL.
