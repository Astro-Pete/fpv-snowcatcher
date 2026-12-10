#!/bin/sh
# Builds target/usbtrace.dylib (see usbtrace.c).
set -e
cd "$(dirname "$0")/../.."
mkdir -p target
LIBUSB="$(brew --prefix libusb)"
cc -O2 -dynamiclib -Wall -o target/usbtrace.dylib tools/usbtrace/usbtrace.c -L"$LIBUSB/lib" -lusb-1.0
echo "built target/usbtrace.dylib"
