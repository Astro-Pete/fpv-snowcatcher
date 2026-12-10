# Firmware

Two kinds of firmware are involved.

1. **Realtek RTL8822B Wi-Fi firmware** (`rtw8822b_fw.bin`). Realtek's binary, loaded into the chip at start-up.
   It is not GPL, so it is not committed. Plan: load it at runtime from a user-supplied or downloaded copy of the
   linux-firmware file `rtw88/rtw8822b_fw.bin`, which comes with Realtek's redistribution licence. Decide before release.

2. **On-chip streamer programs** (wifi-sdr `src/fw/stream8822b.S` and friends). Small MIPS16e2 programs, GPL-2.0-only.
   They keep the logic-analyser ring running and ship each bank over USB. `streamer/` holds the source
   (`stream8822b.S`, from the wifi-sdr copy PlayRX 0.9.3.43 builds) and the prebuilt `stream8822b.bin` (PlayRX's
   `fw/prebuilt-fw`, sha256 6dbdd27e…), which the `wsdr` crate embeds, so building the app needs no MIPS assembler.
   The streamer reuses the first 0x230 bytes of the Realtek firmware's IMEM (checked by hash at load).
