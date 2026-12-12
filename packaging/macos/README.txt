FPV_Snowcatcher for macOS
=========================

Analog 5.8 GHz FPV drone video on a Mac, from an RTL8812BU USB Wi-Fi adapter
(TP-Link Archer T3U Plus, T3U, T4U v3 ...). Live, full screen, with a built-in DVR.
One app for Apple silicon and Intel Macs, macOS 12 or later. No driver needed.

User guide (PDF, in this folder): FPV_Snowcatcher User Guide.pdf
Source code and help: https://github.com/Astro-Pete/fpv-snowcatcher

Getting started
---------------
1. Drag FPV_Snowcatcher.app into Applications.

2. Open it once. macOS says it cannot check the app for malicious software, because the app is
   not notarized by Apple (it is free, open-source software without an Apple developer account).
   Click Done (not Move to Bin), then open System Settings > Privacy & Security, scroll down to
   "FPV_Snowcatcher was blocked" and click Open Anyway, then confirm.
   This is needed only the first time.
   (Or, in Terminal:  xattr -dr com.apple.quarantine /Applications/FPV_Snowcatcher.app )

3. Plug the adapter into a USB 3 (or USB-C) port and power the drone. If macOS asks whether to
   allow the accessory to connect, click Allow. The picture appears within a few seconds.

If the adapter is not found, or the app says it is on USB 2: close anything else using it
(a kepyur browser tab, PlayRX), unplug it for five seconds, plug it into a USB 3 port and start
the app again. Any adapter with an RTL8812BU chip works: Settings (O) > Find adapters shows what
is plugged in and whether it can be used, and can add one by its USB ID (user guide section 6.4).

Keys: R record, S scan, A auto tune, F full screen, H hide controls, Up/Down channel,
Left/Right band, Q quit. Recordings go to Movies/FPV DVR unless you choose another folder.

Log file (send it with any problem report):
~/Library/Application Support/FPV_Snowcatcher/fpv-snowcatcher.log

Licences
--------
FPV_Snowcatcher is free software under the GNU GPL version 2 only; its source code is at the
address above. It is a Rust port of fpvDROID, kepyur, wifi-sdr, devourer and PlayRX.
The app contains Realtek's RTL8822B firmware from linux-firmware, redistributed unmodified under
Realtek's licence (FPV_Snowcatcher.app/Contents/Resources/firmware/LICENCE.rtlwifi-firmware.txt);
it is not covered by the GPL.
