# Firmware

Two kinds of firmware are involved.

1. **Realtek RTL8822B Wi-Fi firmware** (`rtw8822b_fw.bin`). Realtek's binary, loaded into the chip at start-up.
   It is not GPL, so it is not committed. The build scripts download **v30.20.0** from linux-firmware, pinned to
   commit `a50c068b` (sha256 `a72da690…`): the streamer below is matched to this exact build, and linux-firmware has
   since published a newer one. Realtek's licence (`LICENSES/LICENCE.rtlwifi-firmware.txt` in linux-firmware) allows
   redistributing it unmodified with its notice, so the ready-made Windows download includes it and the licence.

2. **On-chip streamer programs** (wifi-sdr `src/fw/stream8822b.S` and friends). Small MIPS16e2 programs, GPL-2.0-only.
   They keep the logic-analyser ring running and ship each bank over USB. `streamer/` holds the source
   (`stream8822b.S`, from the wifi-sdr copy PlayRX 0.9.3.43 builds) and the prebuilt `stream8822b.bin` (PlayRX's
   `fw/prebuilt-fw`, sha256 6dbdd27e…), which the `wsdr` crate embeds, so building the app needs no MIPS assembler.
   The streamer reuses the first 0x230 bytes of the Realtek firmware's IMEM (checked by hash at load).
