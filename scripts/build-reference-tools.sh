#!/usr/bin/env bash
# Builds the upstream C++ reference tools (the "oracle" the Rust port is checked against) from the PlayRX
# v0.9.3.43 source release in upstream/playrx-build:
#   wsdr_probe  records raw IQ captures from the adapter (.cs16 + .json)
#   kp_replay   decodes a capture (lock numbers, or raw frames with --frames)
#   (kp_live, the live watch tool, does not build on macOS)
# Needs: Xcode Command Line Tools, and Homebrew's cmake, ninja, pkg-config, libusb (already installed).
# The adapter's on-chip programs come prebuilt (fw/prebuilt-fw, via fw/mips-stub.sh): no MIPS assembler needed.
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/.." && pwd)
SRC="$ROOT/upstream/playrx-build/playrx-source-0.9.3.43"
BUILD="$SRC/build/tools"
OUT="$ROOT/upstream/bin"

[ -d "$SRC" ] || { echo "missing $SRC (unpack playrx-source-0.9.3.43.tar.gz there)"; exit 1; }
chmod +x "$SRC"/fw/*.sh
STUB="$SRC/fw/mips-stub.sh"

# kp_replay: PlayRX's tree (kepyur native + wifi-sdr as a library)
cmake -S "$SRC" -B "$BUILD" -G Ninja -DCMAKE_BUILD_TYPE=Release -DCMAKE_OSX_ARCHITECTURES="$(uname -m)"
ninja -C "$BUILD" kp_replay   # (kp_live is Linux-only: gettid)

# wsdr_probe: wifi-sdr only builds its tools as the top-level project
WSDR="$SRC/third_party/kepyur/third_party/wifi-sdr"
cmake -S "$WSDR" -B "$SRC/build/wsdr" -G Ninja -DCMAKE_BUILD_TYPE=Release -DCMAKE_OSX_ARCHITECTURES="$(uname -m)" \
  -DMIPS_AS="$STUB" -DMIPS_LD="$STUB" -DMIPS_OBJCOPY="$STUB"
ninja -C "$SRC/build/wsdr" wsdr_probe

mkdir -p "$OUT"
for t in wsdr_probe kp_replay; do
  f=$(find "$BUILD" "$SRC/build/wsdr" -type f -perm -u+x -name "$t" | head -1)
  [ -n "$f" ] || { echo "built, but cannot find $t"; exit 1; }
  cp "$f" "$OUT/$t"
done
echo
echo "Done: $(ls "$OUT" | tr '\n' ' ')in $OUT"
