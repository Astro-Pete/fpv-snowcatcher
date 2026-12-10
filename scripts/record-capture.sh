#!/usr/bin/env bash
# Records a raw IQ capture of an analog FPV channel with the C++ wsdr_probe (40 MS/s, 40 MHz wide, path A),
# then checks it with kp_replay (C++) and replay info (Rust).
#
#   scripts/record-capture.sh NAME MHZ [SECONDS] [beside|centre]
#     NAME     capture name, e.g. r8_bench   -> captures/r8_bench.cs16 + .json (+ r8_bench.frames.rgb0)
#     MHZ      the transmitter, e.g. 5917 for R8
#     SECONDS  default 5 (each second is ~160 MB)
#     centre   the chip tuned to the grid point nearest the transmitter. DOES NOT DECODE: the chip's DC filter eats FM video near its centre (tested 2026-12-10)
#     beside   (default) the chip tuned ~6 MHz below, so its DC spike sits clear of the video (fpvDROID kOffsetAim40)
#
# The adapter must be on USB 3 (cargo run -p fpv-snowcatcher -- probe). If it shows USB 2, open the web app once
# (https://gilankpam.github.io/kepyur/) or replug it into a USB 3 port.
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/.." && pwd)
BIN="$ROOT/upstream/bin"
NAME=${1:?name}; MHZ=${2:?MHz}; SECS=${3:-5}; MODE=${4:-beside}
mkdir -p "$ROOT/captures"
PREFIX="$ROOT/captures/$NAME"

# --channel is the PRIMARY 20 MHz channel: at --bw 40 the chip's centre is channel + 2 (centre MHz = 5000 + 5 * ch).
grid=$(( (MHZ - 5000 + 2) / 5 ))           # nearest 5 MHz grid channel to the transmitter
[ "$MODE" = beside ] && grid=$(( (MHZ - 5000 - 6 + 2) / 5 ))   # ~6 MHz below (fpvDROID kOffsetAim40)
primary=$(( grid - 2 ))
centre=$(( 5000 + 5 * grid ))
echo "transmitter $MHZ MHz, chip centre $centre MHz (offset $(( MHZ - centre )) MHz), $SECS s -> $PREFIX.cs16"

# The adapter's own USB id (wsdr_probe matches vid:pid literally): from our Rust probe, e.g. "2357:0138  ..."
ids=$(cd "$ROOT" && cargo run -q -p fpv-snowcatcher -- probe | awk '/^[0-9a-f]{4}:[0-9a-f]{4} /{print $1; exit}')
[ -n "$ids" ] || { echo "no RTL8812BU adapter found (cargo run -p fpv-snowcatcher -- probe)"; exit 1; }
echo "adapter $ids"

# Fixed gain with OFDM carrier sense off, as the apps do (wifi-sdr RxSettings: agc=false, gain_db=30).
# IGI = 0x50 - dB / 0.95 (Receiver::igi_for): a higher IGI is LESS gain. GAIN_DB=... to change it.
GAIN_DB=${GAIN_DB:-30}
igi=$(( 0x50 - (GAIN_DB * 100 + 47) / 95 ))
(( igi < 0x1c )) && igi=$((0x1c)); (( igi > 0x50 )) && igi=$((0x50))
printf 'gain %s dB (IGI 0x%02x)\n' "$GAIN_DB" "$igi"

"$BIN/wsdr_probe" stream --vid "0x${ids%%:*}" --pid "0x${ids##*:}" --channel "$primary" --bw 40 --dfir 40 --rate 1 \
  --nocca --igi "$igi" --seconds "$SECS" --out "$PREFIX"

echo; echo "== kp_replay (C++ decoder) lock numbers"
"$BIN/kp_replay" "$PREFIX.cs16" | tail -15
echo; echo "== kp_replay frames (golden reference for the Rust decoder)"
"$BIN/kp_replay" "$PREFIX.cs16" --frames > "$PREFIX.frames.rgb0" 2>/dev/null || true
ls -la "$PREFIX".*
echo; echo "== replay info (Rust)"
(cd "$ROOT" && cargo run -q -p replay -- info "$PREFIX.cs16")
