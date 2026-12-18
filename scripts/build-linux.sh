#!/usr/bin/env bash
# Builds FPV_Snowcatcher for Linux into dist/FPV_Snowcatcher/: the program, its firmware, the setup script, an
# icon, the README and the licences. On a 64-bit PC it builds for x86-64-v3 (AVX2); on 64-bit ARM (Raspberry Pi 4
# and 5) for plain ARMv8 with NEON.
#
#   scripts/build-linux.sh
#
# Needs: Rust (rustup), a C compiler (build-essential), pkg-config, and on a PC nasm (faster video encoder);
# curl for the firmware. The Realtek firmware is taken from firmware/rtw8822b_fw.bin, or downloaded from
# linux-firmware and checked against its known hash.
set -euo pipefail

cd "$(dirname "$0")/.."
ROOT=$(pwd)
DIST="$ROOT/dist/FPV_Snowcatcher"
FW="$ROOT/firmware/rtw8822b_fw.bin"
# Firmware v30.20.0, pinned to the linux-firmware commit that added it: the on-chip streamer is matched to this
# exact build, so a future linux-firmware update cannot change what the app loads.
FW_URL="https://git.kernel.org/pub/scm/linux/kernel/git/firmware/linux-firmware.git/plain/rtw88/rtw8822b_fw.bin?id=a50c068b4977be0845596e8294b47199ed2c5e2b"
FW_SHA256="a72da690597bfa99d8eb6fc2ab090d18d8ad92ac2befd35db1c9e3662d8d8418"

command -v cargo >/dev/null || { echo "cargo not found: install Rust from https://rustup.rs" >&2; exit 1; }

echo "== firmware"
if [ ! -f "$FW" ]; then
  echo "downloading rtw8822b_fw.bin from linux-firmware"
  mkdir -p "$(dirname "$FW")"
  curl -sSfL -o "$FW.part" "$FW_URL"
  mv "$FW.part" "$FW"
fi
got=$(sha256sum "$FW" | cut -d' ' -f1)
if [ "$got" != "$FW_SHA256" ]; then
  rm -f "$FW"
  echo "firmware/rtw8822b_fw.bin has the wrong checksum ($got): run again (the bad download was deleted)" >&2
  exit 1
fi

echo "== build"
cargo build --release -p fpv-snowcatcher

echo "== packaging"
rm -rf "$DIST"
mkdir -p "$DIST/firmware"
install -m 755 target/release/fpv-snowcatcher "$DIST/"
# without the debugging symbols the release build keeps for profiling: about a quarter of the size
strip "$DIST/fpv-snowcatcher"
install -m 644 "$FW" firmware/LICENCE.rtlwifi-firmware.txt "$DIST/firmware/"
install -m 755 packaging/linux/setup-linux.sh "$DIST/"
install -m 644 packaging/linux/README.txt LICENSE NOTICE.md "$DIST/"
install -m 644 assets/icon-256.png "$DIST/icon.png"
pdf=$(ls docs/user-guide/FPV_Snowcatcher\ V*.pdf | tail -1)
install -m 644 "$pdf" "$DIST/FPV_Snowcatcher User Guide.pdf"
echo "== done: $DIST/fpv-snowcatcher"
