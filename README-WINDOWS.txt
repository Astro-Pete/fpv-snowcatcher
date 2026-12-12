FPV_Snowcatcher on Windows 10 / 11
==================================

1. Unzip this folder somewhere simple, e.g. C:\fpv-snowcatcher

2. Install (once):
   - Rust: https://rustup.rs  (run rustup-init.exe, accept the defaults)
   - Microsoft C++ Build Tools: https://visualstudio.microsoft.com/visual-cpp-build-tools/
     In the installer tick "Desktop development with C++".
   Restart the PC (or at least sign out and in) so Windows finds them.

3. Give the adapter the WinUSB driver (once):
   - Plug the adapter into a USB 3 port (blue port, or marked SS).
   - Run Zadig: https://zadig.akeo.ie
   - Options > List All Devices, pick the 802.11ac adapter (for the T3U Plus, USB ID 2357 0138),
     choose WinUSB as the target driver, click Replace Driver.
   - Then once more for USB 3, after building: start the app; it switches the adapter to
     USB 3, which Windows treats as a new device and gives the Wi-Fi driver again (the app
     says so). Leave it plugged in, run Zadig again (WinUSB), and start the app again.
     Windows remembers this for that port; another port needs it once more.
   - If Windows keeps putting the Wi-Fi driver back: double-click fix-windows-driver.cmd in
     dist\FPV_Snowcatcher (user guide section 4.3).
   - Note: while it has WinUSB the adapter no longer works as Wi-Fi on this PC.
     To undo: Device Manager > the device > Uninstall device (tick delete driver), replug.

4. Build: double-click  build-windows.cmd  in this folder.
   A black window opens and shows the build. The first build takes several minutes.
   It ends with "Built." and opens the folder with the app, or "BUILD FAILED".
   The window stays open until you press a key, so you can read (or copy) the messages.
   (Double-clicking scripts\build-windows.ps1 does nothing useful: Windows only opens it in Notepad.)

5. Run: double-click  dist\FPV_Snowcatcher\fpv-snowcatcher.exe
   Only the app's window opens. If the app cannot start (no adapter, wrong driver,
   USB 2 ...) a message box says why; the log is fpv-snowcatcher.log next to the app.

Speed test (no adapter needed): double-click  bench-windows.cmd
It decodes a test signal and says how many times faster than real time this PC is
(it reports the speed on three cores, as the live app runs: demodulator and the decoder's two
halves; a Mac does about 5.6x, and the live app needs about 1.3x or more).

Keys: R record, S scan, A auto tune, F full screen, H hide controls,
Up/Down channel, Left/Right band, Q quit.
Recordings go to Videos\FPV DVR unless you choose another folder.

If something goes wrong, send the log file. It is written next to the app:
  dist\FPV_Snowcatcher\fpv-snowcatcher.log
(it starts afresh each time the app runs, so copy it before starting the app again).

If the adapter keeps making the Windows "device connected" sound, or the PC gets
sluggish: unplug the adapter. That stops it at once; no reboot is needed.

If the picture breaks up or the log shows many "stray" or "dropped" lines:
the adapter sends 320 MB/s and has under half a millisecond of buffer, so Windows
must collect its data without pausing. Things that help, best first:
  - Power plan: Settings > System > Power > Power mode > "Best performance"
    (on a mini PC this stops the CPU sleeping deeply between USB transfers).
  - Plug the adapter straight into a USB 3 port on the back of the PC, not a
    front port, hub or extension lead; or try a powered USB 3 hub.
  - Close other heavy programs (browsers with video, games, downloads).

Window test: double-click window-test-windows.cmd (quad on R8, FPV_Snowcatcher closed). It opens the live
picture three times for 30 s each (the app, drawn with Direct3D 11; the app with its old wgpu window; a plain
Direct3D 11 picture-only window; each closes by itself), prints the data blocks each lost, and saves
window-test-*.log next to the app: send all three.

Graphics: on Windows the app's window is drawn with Direct3D 11, which disturbs the USB stream least. To use the
older wgpu window instead (for a comparison, or if a PC shows a problem with Direct3D 11), set FPV_RENDERER=wgpu
before starting it (FPV_RENDERER=glow: OpenGL).
The window is drawn at up to 1280 x 1080 pixels and scaled up to the screen (drawing a 4K window in full cost
the USB stream data on the test PC); FPV_FULLRES=1 draws it at the screen's full resolution.

Signal recovery: if the picture vanishes (the adapter's receiver can go deaf after a minute or so of streaming),
the app retunes the adapter after 1.5 s, then brings it up again after 4 s, then every 30 s for a few minutes.
The log says each step and the chip's thermal meter ("chip thermal", higher is hotter).

Engine test: double-click engine-test-windows.cmd (quad on R8, FPV_Snowcatcher closed). It runs the live
engine with no window for 20 s, then the USB link alone for 20 s, and saves engine-test.log and
usb-test-direct.log next to the app: send both.

USB test: double-click usb-test-windows.cmd (quad on R8, FPV_Snowcatcher closed).
It streams twice for 20 s (direct WinUSB reads, then the old way) with no window, and
saves usb-test-direct.log and usb-test-nusb.log next to the app: send both.
