# Notice

Rust Analog FPV Decoder is a Rust port of the following GPL-2.0 projects. The combined work is licensed
**GPL-2.0-only** (see `LICENSE`), matching wifi-sdr and devourer.

| Project | Authors / home | Ported from commit | What came from it |
|---|---|---|---|
| devourer | https://github.com/OpenIPC/devourer (buldo, josephnef, OpenIPC contributors) | `80f0284` | RTL8822B userspace bring-up (`crates/rtl8822b`) |
| wifi-sdr | https://github.com/snokvist/wifi-sdr, fork https://github.com/gilankpam/wifi-sdr | `6b70d22` (gilankpam) | LA-ring raw-IQ capture, on-chip streamer, receiver (`crates/wsdr`, `firmware/`) |
| fpvDROID | https://github.com/Auburn/fpvDROID | `565a8b6` | Analog video decoder and radio logic (`crates/fpv-dsp`, `crates/fpv-radio`), channel table, capture format |
| kepyur | https://github.com/gilankpam/kepyur | `bd401c4` | The base fpvDROID is built on (decoder, HDZero) |
| Play RX | https://github.com/scerstt/PlayRX | `5499ebb` | Desktop (macOS/Windows) receiver design: low-latency drawing, USB handling |

The RTL8822B firmware is Realtek's, is not covered by the GPL, and is not part of this repository
(see `firmware/README.md`).

Not affiliated with Realtek, TP-Link or any of the projects above.
