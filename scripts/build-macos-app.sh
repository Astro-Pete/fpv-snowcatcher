#!/usr/bin/env bash
# Builds dist/FPV_Snowcatcher.app: the app you double-click (no Terminal needed).
#
#   scripts/build-macos-app.sh              build it
#   scripts/build-macos-app.sh --install    also copy it to /Applications
#   scripts/build-macos-app.sh --universal  one app for Apple silicon and Intel Macs (as the release download)
#
# Needs: Rust (rustup), Xcode command line tools (xcode-select --install). The Realtek firmware is taken from
# firmware/rtw8822b_fw.bin, or downloaded from linux-firmware and checked against its known hash.
set -euo pipefail

cd "$(dirname "$0")/.."
ROOT=$(pwd)
APP_NAME="FPV_Snowcatcher"
APP="$ROOT/dist/$APP_NAME.app"
BIN=fpv-snowcatcher
FW="$ROOT/firmware/rtw8822b_fw.bin"
# Firmware v30.20.0, pinned to the linux-firmware commit that added it: the on-chip streamer is matched to this
# exact build, so a future linux-firmware update cannot change what the app loads.
FW_URL="https://git.kernel.org/pub/scm/linux/kernel/git/firmware/linux-firmware.git/plain/rtw88/rtw8822b_fw.bin?id=a50c068b4977be0845596e8294b47199ed2c5e2b"
FW_SHA256="a72da690597bfa99d8eb6fc2ab090d18d8ad92ac2befd35db1c9e3662d8d8418"
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)

INSTALL=0; UNIVERSAL=0
for a in "$@"; do
  case "$a" in
    --install) INSTALL=1 ;;
    --universal) UNIVERSAL=1 ;;
    *) echo "unknown option $a" >&2; exit 2 ;;
  esac
done

if [ $UNIVERSAL = 1 ]; then
  echo "== building $APP_NAME $VERSION (release, Apple silicon + Intel)"
  rustup target add aarch64-apple-darwin x86_64-apple-darwin >/dev/null
  cargo build --release -p "$BIN" --target aarch64-apple-darwin
  cargo build --release -p "$BIN" --target x86_64-apple-darwin
  mkdir -p target/universal
  lipo -create -output "target/universal/$BIN" \
    "target/aarch64-apple-darwin/release/$BIN" "target/x86_64-apple-darwin/release/$BIN"
  EXE="target/universal/$BIN"
else
  echo "== building $APP_NAME $VERSION (release)"
  cargo build --release -p "$BIN"
  EXE="target/release/$BIN"
fi

echo "== firmware"
if [ ! -f "$FW" ]; then
  echo "downloading rtw8822b_fw.bin from linux-firmware"
  mkdir -p "$ROOT/firmware"
  curl -sSfL -o "$FW.part" "$FW_URL"
  mv "$FW.part" "$FW"
fi
got=$(shasum -a 256 "$FW" | cut -d' ' -f1)
if [ "$got" != "$FW_SHA256" ]; then
  echo "firmware/rtw8822b_fw.bin has the wrong checksum ($got); delete it and run again" >&2
  exit 1
fi

echo "== bundle"
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources/firmware"
cp "$EXE" "$APP/Contents/MacOS/$BIN"
strip -x "$APP/Contents/MacOS/$BIN"  # debugging data: not needed in the app
cp "$FW" firmware/LICENCE.rtlwifi-firmware.txt "$APP/Contents/Resources/firmware/"
cp LICENSE NOTICE.md "$APP/Contents/Resources/"

# icon: every size macOS asks for, from the 1024 px master
ICONSET=$(mktemp -d)/AppIcon.iconset
mkdir -p "$ICONSET"
for s in 16 32 128 256 512; do
  sips -z $s $s assets/icon-1024.png --out "$ICONSET/icon_${s}x${s}.png" >/dev/null
  sips -z $((s * 2)) $((s * 2)) assets/icon-1024.png --out "$ICONSET/icon_${s}x${s}@2x.png" >/dev/null
done
iconutil -c icns "$ICONSET" -o "$APP/Contents/Resources/AppIcon.icns"
rm -rf "$(dirname "$ICONSET")"

cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>$APP_NAME</string>
  <key>CFBundleDisplayName</key><string>$APP_NAME</string>
  <key>CFBundleIdentifier</key><string>org.fpv-snowcatcher.app</string>
  <key>CFBundleExecutable</key><string>$BIN</string>
  <key>CFBundleIconFile</key><string>AppIcon</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$VERSION</string>
  <key>CFBundleVersion</key><string>$VERSION</string>
  <key>LSMinimumSystemVersion</key><string>12.0</string>
  <key>LSApplicationCategoryType</key><string>public.app-category.video</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSHumanReadableCopyright</key><string>GPL-2.0-only. See NOTICE.md for the projects it is based on.</string>
</dict>
</plist>
PLIST

# an ad-hoc signature (no Apple developer account): the app runs on any Mac; a downloaded copy needs
# System Settings > Privacy & Security > Open Anyway once, as it is not notarized
codesign --force --deep --sign - "$APP" >/dev/null 2>&1
codesign --verify "$APP"

echo "== done: $APP"
if [ $INSTALL = 1 ]; then
  rm -rf "/Applications/$APP_NAME.app"
  cp -R "$APP" /Applications/
  echo "installed: /Applications/$APP_NAME.app"
else
  echo "open it with:  open \"$APP\"     (or run this script with --install to put it in Applications)"
fi
