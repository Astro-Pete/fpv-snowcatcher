#!/usr/bin/env python3
"""Draws the FPV_Snowcatcher icon: a white snowflake over a disc of analog "snow" (TV static) on a dark blue tile.

Writes assets/icon-1024.png, assets/icon-256.png and assets/icon-256.rgba (raw pixels for the window icon) (needs numpy; the PNG writer is built in).
Usage: scripts/make-icon.py
"""
import pathlib
import struct
import zlib

import numpy as np

N = 1024
SS = 2  # supersampling
root = pathlib.Path(__file__).resolve().parent.parent


def png(path, rgba):
    h, w, _ = rgba.shape
    raw = b"".join(b"\0" + rgba[y].tobytes() for y in range(h))

    def chunk(t, d):
        return struct.pack(">I", len(d)) + t + d + struct.pack(">I", zlib.crc32(t + d) & 0xFFFFFFFF)

    data = b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 6, 0, 0, 0))
    data += chunk(b"IDAT", zlib.compress(raw, 9)) + chunk(b"IEND", b"")
    path.write_bytes(data)


def seg_dist(px, py, ax, ay, bx, by):
    dx, dy = bx - ax, by - ay
    t = np.clip(((px - ax) * dx + (py - ay) * dy) / (dx * dx + dy * dy), 0, 1)
    return np.hypot(px - (ax + t * dx), py - (ay + t * dy))


M = N * SS
y, x = np.mgrid[0:M, 0:M].astype(np.float32) / SS
c = N / 2
rgb = np.zeros((M, M, 3), np.float32)
alpha = np.zeros((M, M), np.float32)

# rounded-square tile (macOS icon grid: ~80 % of the canvas), dark blue, lighter at the top
m, r = N * 0.1, N * 0.18
qx = np.clip(np.abs(x - c) - (c - m - r), 0, None)
qy = np.clip(np.abs(y - c) - (c - m - r), 0, None)
tile = np.clip(r - np.hypot(qx, qy) + 0.5, 0, 1)
g = (y - m) / (N - 2 * m)
top, bottom = np.array([28, 52, 96]), np.array([8, 16, 36])
rgb[:] = (top * (1 - g[..., None]) + bottom * g[..., None])
alpha = tile

# the disc of analog snow: grey static, brighter towards the middle
rr = np.hypot(x - c, y - c)
disc = np.clip(N * 0.33 - rr + 0.5, 0, 1)
rng = np.random.default_rng(58)
noise = rng.random((N // 4, N // 4)).repeat(4 * SS, 0).repeat(4 * SS, 1)[:M, :M]
lines = 0.85 + 0.15 * np.sin(y * 0.9)  # faint scan lines
static = (60 + 150 * noise) * lines * (1 - 0.35 * rr / (N * 0.33))
mix = disc[..., None] * 0.9
rgb = rgb * (1 - mix) + static[..., None] * np.array([0.92, 0.96, 1.0]) * mix

# the snowflake: six arms with two pairs of branches, white with a soft blue glow
segs = []
arm = N * 0.30
for k in range(6):
    a = k * np.pi / 3 - np.pi / 2
    ux, uy = np.cos(a), np.sin(a)
    segs.append((c, c, c + ux * arm, c + uy * arm, N * 0.028))
    for f, L in ((0.45, 0.13), (0.72, 0.09)):
        bx, by = c + ux * arm * f, c + uy * arm * f
        for s in (-1, 1):
            b = a + s * np.pi / 3
            segs.append((bx, by, bx + np.cos(b) * N * L, by + np.sin(b) * N * L, N * 0.022))
d = np.full((M, M), 1e9, np.float32)
for ax, ay, bx, by, w in segs:
    d = np.minimum(d, seg_dist(x, y, ax, ay, bx, by) - w / 2)
d = np.minimum(d, rr - N * 0.045)  # the centre
flake = np.clip(0.5 - d, 0, 1)
glow = np.exp(-np.clip(d, 0, None) / (N * 0.02)) * 0.55
rgb = rgb * (1 - glow[..., None]) + np.array([120, 190, 255]) * glow[..., None]
rgb = rgb * (1 - flake[..., None]) + np.array([250, 252, 255]) * flake[..., None]

img = np.dstack([rgb, alpha * 255]).reshape(N, SS, N, SS, 4).mean((1, 3))
img = np.clip(img, 0, 255).astype(np.uint8)
out = root / "assets"
out.mkdir(exist_ok=True)
png(out / "icon-1024.png", img)
small = img.reshape(256, 4, 256, 4, 4).mean((1, 3)).astype(np.uint8)
png(out / "icon-256.png", small)
(out / "icon-256.rgba").write_bytes(small.tobytes())  # the window icon, embedded raw
print("assets/icon-1024.png, assets/icon-256.png, assets/icon-256.rgba")
