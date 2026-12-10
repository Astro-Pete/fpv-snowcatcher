#!/usr/bin/env python3
"""Extracts the RTL8822B firmware from devourer's hal/hal8822b_fw.c into firmware/rtw8822b_fw.bin.

The firmware is Realtek's (not GPL): it is never committed; each developer extracts it from the upstream checkout.
Usage: scripts/extract-firmware.py [path/to/hal8822b_fw.c]
"""
import hashlib, pathlib, re, sys

root = pathlib.Path(__file__).resolve().parent.parent
default = next(root.glob("upstream/playrx-build/*/third_party/kepyur/third_party/wifi-sdr/external/devourer/hal/hal8822b_fw.c"), None)
src = pathlib.Path(sys.argv[1]) if len(sys.argv) > 1 else default
if not src or not src.exists():
    sys.exit("hal8822b_fw.c not found; pass its path")
text = src.read_text()
body = text[text.index("array_mp_8822b_fw_nic[] = {"):]
body = body[body.index("{") + 1 : body.index("};")]
data = bytes(int(x, 16) for x in re.findall(r"0x([0-9A-Fa-f]{2})", body))
out = root / "firmware" / "rtw8822b_fw.bin"
out.write_bytes(data)
print(f"{out.relative_to(root)}: {len(data)} bytes, sha256 {hashlib.sha256(data).hexdigest()[:16]}")
