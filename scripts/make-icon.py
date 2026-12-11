#!/usr/bin/env python3
"""Draws the FPV_Snowcatcher icon: a white snowflake over a disc of analog "snow" (TV static) on a dark blue tile,
with (in most variants) the outline of a micro drone (a "whoop": four ducted props) to say what it is for.

Writes assets/icon-1024.png, assets/icon-256.png, assets/icon-256.rgba (raw pixels for the window icon) and
assets/icon-2048.png (for print: the user guide's cover) and assets/icon.ico (the Windows .exe icon) (needs numpy; the PNG writer is built in).
Usage: scripts/make-icon.py [VARIANT]          write the app's icon (default: the chosen variant)
       scripts/make-icon.py --previews DIR     write every variant to DIR, plus a contact sheet
Variants: classic, over, body, badge, ghost, cross (flat, from above); angle-orange, angle-white, flying, hover
(three-quarter views)
"""
import os
import pathlib
import struct
import subprocess
import sys
import zlib

import numpy as np

N = int(os.environ.get("ICON_N", "1024"))  # 2048 for the large copy (the user guide's cover)
SS = 2 if N <= 1024 else 1  # supersampling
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
rr = np.hypot(x - c, y - c)

ORANGE = np.array([255, 146, 36])
WHITE = np.array([250, 252, 255])
INK = np.array([6, 12, 28])


def base():
    """The tile and its disc of analog snow: (rgb, alpha)."""
    m, r = N * 0.1, N * 0.18
    qx = np.clip(np.abs(x - c) - (c - m - r), 0, None)
    qy = np.clip(np.abs(y - c) - (c - m - r), 0, None)
    alpha = np.clip(r - np.hypot(qx, qy) + 0.5, 0, 1)
    g = (y - m) / (N - 2 * m)
    top, bottom = np.array([28, 52, 96]), np.array([8, 16, 36])
    rgb = top * (1 - g[..., None]) + bottom * g[..., None]
    disc = np.clip(N * 0.33 - rr + 0.5, 0, 1)
    rng = np.random.default_rng(58)
    noise = rng.random((N // 4, N // 4)).repeat(4 * SS, 0).repeat(4 * SS, 1)[:M, :M]
    lines = 0.85 + 0.15 * np.sin(y * 0.9 * 1024 / N)  # faint scan lines
    static = (60 + 150 * noise) * lines * (1 - 0.35 * rr / (N * 0.33))
    mix = disc[..., None] * 0.9
    rgb = rgb * (1 - mix) + static[..., None] * np.array([0.92, 0.96, 1.0]) * mix
    return rgb.astype(np.float32), alpha


def paint(rgb, d, colour, opacity=1.0):
    """Fills where the distance field `d` is below 0 (antialiased)."""
    a = np.clip(0.5 - d, 0, 1)[..., None] * opacity
    return rgb * (1 - a) + colour * a


def glow(rgb, d, colour, width, strength):
    g = np.exp(-np.clip(d, 0, None) / width)[..., None] * strength
    return rgb * (1 - g) + colour * g


def snowflake(cx=c, cy=c, scale=1.0, at=None):
    """The snowflake's distance field: six arms with two pairs of branches. `at`: other (x, y) pixel coordinates to
    draw it in (a flake laid flat on the ground in perspective)."""
    x, y = at if at is not None else (globals()["x"], globals()["y"])
    arm = N * 0.30 * scale
    d = np.hypot(x - cx, y - cy) - N * 0.045 * scale  # the centre
    for k in range(6):
        a = k * np.pi / 3 - np.pi / 2
        ux, uy = np.cos(a), np.sin(a)
        d = np.minimum(d, seg_dist(x, y, cx, cy, cx + ux * arm, cy + uy * arm) - N * 0.014 * scale)
        for f, L in ((0.45, 0.13), (0.72, 0.09)):
            bx, by = cx + ux * arm * f, cy + uy * arm * f
            for s in (-1, 1):
                b = a + s * np.pi / 3
                e = (bx, by, bx + np.cos(b) * N * L * scale, by + np.sin(b) * N * L * scale)
                d = np.minimum(d, seg_dist(x, y, *e) - N * 0.011 * scale)
    return d


def draw_flake(rgb, d, opacity=1.0):
    rgb = glow(rgb, d, np.array([120, 190, 255]), N * 0.02, 0.55 * opacity)
    return paint(rgb, d, WHITE, opacity)


def rbox(px, py, hw, hh, r):
    """A rounded rectangle's distance field (centred on the origin)."""
    qx, qy = np.abs(px) - hw + r, np.abs(py) - hh + r
    return np.hypot(np.clip(qx, 0, None), np.clip(qy, 0, None)) + np.minimum(np.maximum(qx, qy), 0) - r


def whoop(cx, cy, size, turn=0.0, body=True, w=0.022):
    """The outline of a whoop seen from above (camera at the top): four prop ducts joined to a pod, with three-blade
    props, motor hubs and a camera. `size` is the distance from its centre to a duct's centre, in icon widths.
    Returns the distance field of its lines."""
    ca, sa = np.cos(turn), np.sin(turn)
    lx = ((x - cx) * ca + (y - cy) * sa) / N  # the drone's own frame, in icon widths
    ly = (-(x - cx) * sa + (y - cy) * ca) / N
    D, R, sw = size, size * 0.68, w
    d = np.full(lx.shape, 1e9, np.float32)
    props = (0.35, -0.35, -0.35, 0.35)  # blade angles: each prop a little turned from its neighbour (three blades)
    for k, (sx, sy) in enumerate(((-1, -1), (1, -1), (1, 1), (-1, 1))):
        mx, my = sx * D, sy * D
        dm = np.hypot(lx - mx, ly - my)
        d = np.minimum(d, np.abs(dm - R) - sw / 2)  # the duct
        d = np.minimum(d, dm - sw * 0.9)  # the motor hub
        a = props[k] + (np.pi / 4 if sx * sy > 0 else -np.pi / 4)
        bl = R * 0.8
        for j in range(3):  # the blades
            b = a + j * 2 * np.pi / 3
            d = np.minimum(d, seg_dist(lx, ly, mx, my, mx + np.cos(b) * bl, my + np.sin(b) * bl) - sw * 0.38)
        if body:  # the arm from the pod to the motor
            d = np.minimum(d, seg_dist(lx, ly, sx * D * 0.28, sy * D * 0.36, mx - sx * R * 0.7, my - sy * R * 0.7) - sw / 2)
    if body:
        pod = rbox(lx, ly, D * 0.36, D * 0.6, D * 0.22)
        d = np.minimum(d, np.abs(pod) - sw / 2)  # the pod (battery and board)
        cam = rbox(lx, ly + D * 0.62, D * 0.2, D * 0.13, D * 0.06)
        d = np.minimum(d, cam - sw * 0.1)  # the camera at the front, filled
    return d


def draw_whoop(rgb, d, colour, halo=0.022):
    """Lines with a dark edge, so they read over the white snowflake."""
    rgb = paint(rgb, (d - halo) * N, INK, 0.75)
    return paint(rgb, d * N, colour)


# ---- the whoop in three dimensions, seen from a little above (orthographic) ----

class View:
    """yaw: the drone turned (radians, 0 = camera facing the viewer); elev: how far above it we look from; tilt: the
    drone pitched nose-down (flying forward); k: icon widths per model unit; (ox, oy): where its centre goes."""

    def __init__(self, yaw, elev, tilt=0.0, k=1.0, ox=c, oy=c):
        self.cy, self.sy = np.cos(yaw), np.sin(yaw)
        self.ce, self.se = np.cos(elev), np.sin(elev)
        self.ct, self.st = np.cos(tilt), np.sin(tilt)
        self.k, self.ox, self.oy = k * N, ox, oy

    def rot(self, P):
        X, Y, Z = P[..., 0], P[..., 1], P[..., 2]
        Y, Z = Y * self.ct - Z * self.st, Y * self.st + Z * self.ct  # nose down: the front (+Z) dips
        X1 = X * self.cy + Z * self.sy
        Z1 = -X * self.sy + Z * self.cy
        return X1, Y, Z1

    def screen(self, P):
        X1, Y, Z1 = self.rot(np.asarray(P, np.float64))
        return np.stack([self.ox + self.k * X1, self.oy + self.k * (-Y * self.ce + Z1 * self.se)], -1)

    def depth(self, P):
        """Larger is nearer the viewer."""
        X1, Y, Z1 = self.rot(np.asarray(P, np.float64))
        return Z1 * self.ce + Y * self.se


def window(P, pad):
    """The supersampled pixel slices around points P (icon pixels)."""
    x0, y0 = np.floor((P.min(0) - pad) * SS).astype(int)
    x1, y1 = np.ceil((P.max(0) + pad) * SS).astype(int)
    x0, y0 = max(x0, 0), max(y0, 0)
    x1, y1 = min(x1, M), min(y1, M)
    return slice(y0, y1), slice(x0, x1)


def poly_sd(P, win):
    """Signed distance (icon pixels, < 0 inside) to the convex polygon P within window `win`."""
    px, py = x[win], y[win]
    area = np.sum(P[:, 0] * np.roll(P[:, 1], -1) - np.roll(P[:, 0], -1) * P[:, 1])
    Q = np.roll(P, -1, 0)
    e = Q - P
    n = np.stack([e[:, 1], -e[:, 0]], -1) * (1 if area > 0 else -1)
    n /= np.linalg.norm(n, axis=1, keepdims=True) + 1e-12
    d = np.full(px.shape, -1e9)
    for (ax, ay), (nx, ny) in zip(P, n):
        d = np.maximum(d, (px - ax) * nx + (py - ay) * ny)
    return d


def line_sd(pts, win):
    px, py = x[win], y[win]
    d = np.full(px.shape, 1e9)
    for (ax, ay), (bx, by) in zip(pts[:-1], pts[1:]):
        if ax == bx and ay == by:
            continue
        d = np.minimum(d, seg_dist(px, py, ax, ay, bx, by))
    return d


def hull(P):
    P = sorted(map(tuple, P))
    def half(pts):
        h = []
        for q in pts:
            while len(h) >= 2 and (h[-1][0] - h[-2][0]) * (q[1] - h[-2][1]) - (h[-1][1] - h[-2][1]) * (q[0] - h[-2][0]) <= 0:
                h.pop()
            h.append(q)
        return h
    lo, up = half(P), half(P[::-1])
    return np.array(lo[:-1] + up[:-1])


def ring3(cx, yy, cz, r, n=96):
    t = np.linspace(0, 2 * np.pi, n, endpoint=False)
    return np.stack([cx + r * np.cos(t), np.full(n, yy), cz + r * np.sin(t)], -1)


def box3(c0, half, yaw=0.0):
    """A box's 8 corners and its 6 faces (corner indices, outward normal), turned `yaw` about the vertical."""
    hx, hy, hz = half
    cs, sn = np.cos(yaw), np.sin(yaw)
    corners = []
    for sx in (-1, 1):
        for sy in (-1, 1):
            for sz in (-1, 1):
                lx, lz = sx * hx, sz * hz
                corners.append((c0[0] + lx * cs + lz * sn, c0[1] + sy * hy, c0[2] - lx * sn + lz * cs))
    rotn = lambda nx, ny, nz: (nx * cs + nz * sn, ny, -nx * sn + nz * cs)
    faces = [((0, 1, 3, 2), rotn(-1, 0, 0)), ((4, 6, 7, 5), rotn(1, 0, 0)), ((0, 4, 5, 1), rotn(0, -1, 0)),
             ((2, 3, 7, 6), rotn(0, 1, 0)), ((0, 2, 6, 4), rotn(0, 0, -1)), ((1, 5, 7, 3), rotn(0, 0, 1))]
    return np.array(corners), faces


class Pen:
    def __init__(self, line, accent, w):
        self.line, self.accent, self.w = line, accent, w * N


def blend(rgb, win, a, colour):
    a = a[..., None]
    rgb[win] = rgb[win] * (1 - a) + colour * a


def solid(rgb, P, fill, pen, opacity=0.92, stroke=True):
    win = window(P, pen.w * 2 + 3)
    d = poly_sd(P, win)
    blend(rgb, win, np.clip(0.5 - d, 0, 1) * opacity, fill)
    if stroke:
        blend(rgb, win, np.clip(0.5 - (np.abs(d) - pen.w / 2), 0, 1), pen.line)


def draw_box(rgb, v, corners, faces, pen, shades):
    S = v.screen(corners)
    vis = [(f, nrm) for f, nrm in faces if v.depth(np.array(nrm)) - v.depth(np.zeros(3)) > 1e-6]
    for f, nrm in vis:
        up = nrm[1] > 0.5
        solid(rgb, S[list(f)], shades[0] if up else shades[1], pen)


def whoop3(rgb, v, pen, D=0.16, flake_decal=False):
    """Draws a whoop: ducts (radius R, height H) at the corners of a 2D square, a pod with the camera at the front
    (+Z) and an antenna at the back; back parts first."""
    R, H = D * 0.64, D * 0.42
    top_fill, side_fill = np.array([24, 38, 66]), np.array([10, 18, 36])
    parts = []

    def duct(mx, mz, k):
        def draw():
            top, bot = ring3(mx, H, mz, R), ring3(mx, 0, mz, R)
            St, Sb = v.screen(top), v.screen(bot)
            solid(rgb, hull(np.vstack([St, Sb])), side_fill, pen)  # the duct's wall
            inner = v.screen(ring3(mx, H, mz, R * 0.86))
            solid(rgb, inner, np.array([4, 8, 18]), pen, opacity=0.95, stroke=False)  # looking down into it
            win = window(St, pen.w * 2 + 3)
            clip = np.clip(0.5 - poly_sd(inner, win), 0, 1)
            a = 0.6 + k * 0.7
            for j in range(3):  # the prop's three blades, inside the duct
                b = a + j * 2 * np.pi / 3
                tip = (mx + np.cos(b) * R * 0.8, H * 0.62, mz + np.sin(b) * R * 0.8)
                L = v.screen([(mx, H * 0.62, mz), tip])
                dl = line_sd(L, win) - pen.w * 0.45
                blend(rgb, win, np.clip(0.5 - dl, 0, 1) * clip, pen.line)
            hub = v.screen(ring3(mx, H * 0.66, mz, R * 0.16, 32))
            solid(rgb, hub, pen.line, pen, opacity=1.0, stroke=False)
            dt = poly_sd(St, win)
            blend(rgb, win, np.clip(0.5 - (np.abs(dt) - pen.w / 2), 0, 1), pen.line)  # the top rim
        parts.append((v.depth(np.array([mx, H / 2, mz])), draw))

    for k, (sx, sz) in enumerate(((-1, -1), (1, -1), (1, 1), (-1, 1))):
        duct(sx * D, sz * D, k)
        # an arm from the pod to the duct
        ang = np.arctan2(sx, sz)
        L = np.hypot(D, D) - R * 0.9
        cx, cz = sx * D * 0.5, sz * D * 0.5
        corners, faces = box3((cx * (L / np.hypot(D, D)) / 0.5 * 0.5, H * 0.18, cz * (L / np.hypot(D, D)) / 0.5 * 0.5),
                              (D * 0.09, H * 0.12, L / 2), yaw=ang)
        parts.append((v.depth(np.array([cx * 0.8, H * 0.18, cz * 0.8])),
                      lambda corners=corners, faces=faces: draw_box(rgb, v, corners, faces, pen, (top_fill, side_fill))))

    def pod():
        corners, faces = box3((0, H * 0.75, -D * 0.05), (D * 0.3, H * 0.75, D * 0.45))  # the canopy, above the rims
        draw_box(rgb, v, corners, faces, pen, (top_fill, side_fill))
        # the camera on the front, tilted up a little, its lens on the front face
        cc, cf = box3((0, H * 1.25, D * 0.47), (D * 0.2, H * 0.36, D * 0.12))
        draw_box(rgb, v, cc, cf, pen, (top_fill, side_fill))
        t = np.linspace(0, 2 * np.pi, 48, endpoint=False)
        lens = np.stack([D * 0.1 * np.cos(t), H * 1.25 + D * 0.1 * np.sin(t), np.full(48, D * 0.59 + 1e-3)], -1)
        if v.depth(np.array([0, 0, 1.0])) > v.depth(np.zeros(3)):
            solid(rgb, v.screen(lens), pen.accent, pen, opacity=1.0, stroke=False)
        # the antenna, up and back from the rear
        A = v.screen([(0, H * 1.5, -D * 0.4), (0, H * 2.7, -D * 0.85)])
        win = window(A, pen.w * 2 + 3)
        blend(rgb, win, np.clip(0.5 - (line_sd(A, win) - pen.w * 0.4), 0, 1), pen.line)
    parts.append((v.depth(np.array([0, H * 0.75, 0])), pod))

    for _, draw in sorted(parts, key=lambda p: p[0]):
        draw()
    return rgb


def ground_flake(v, Yg, scale):
    """Pixel coordinates that draw a snowflake lying flat on the ground (height Yg) under the drone."""
    X1 = (x - v.ox) / v.k
    Z1 = ((y - v.oy) / v.k + Yg * v.ce) / v.se
    X = X1 * v.cy - Z1 * v.sy
    Z = X1 * v.sy + Z1 * v.cy
    return c + X * N / scale, c + Z * N / scale


def variant(name):
    rgb, alpha = base()
    if name == "classic":  # the icon as it was
        rgb = draw_flake(rgb, snowflake())
    elif name == "over":  # an orange whoop laid over the whole snowflake
        rgb = draw_flake(rgb, snowflake())
        rgb = draw_whoop(rgb, whoop(c, c, 0.165), ORANGE, halo=0.016)
    elif name == "body":  # the snowflake is the drone's body, with four ducts round it
        rgb = draw_flake(rgb, snowflake(scale=0.55))
        rgb = draw_whoop(rgb, whoop(c, c, 0.18, body=False, w=0.026), WHITE, halo=0.014)
        for sx, sy in ((-1, -1), (1, -1), (1, 1), (-1, 1)):  # short arms from the flake to each motor
            e = seg_dist(x, y, c + sx * N * 0.06, c + sy * N * 0.06, c + sx * N * 0.1, c + sy * N * 0.1) - N * 0.013
            rgb = paint(rgb, e, WHITE)
        cam = rbox((x - c) / N, (y - c) / N + 0.2, 0.04, 0.026, 0.012)
        rgb = paint(rgb, cam * N, ORANGE)
    elif name == "badge":  # the snowflake as before, a whoop on an orange badge in the corner
        rgb = draw_flake(rgb, snowflake())
        bx = by = N * 0.665
        disc = np.hypot(x - bx, y - by)
        rgb = paint(rgb, disc - N * 0.175, INK, 0.85)
        rgb = paint(rgb, disc - N * 0.155, ORANGE)
        rgb = paint(rgb, whoop(bx, by, 0.068, w=0.016) * N, WHITE)
    elif name == "ghost":  # a large white whoop, the snowflake faint behind it
        rgb = draw_flake(rgb, snowflake(), 0.4)
        dw = whoop(c, c, 0.17, w=0.026)
        rgb = glow(rgb, dw * N, np.array([120, 190, 255]), N * 0.02, 0.6)
        rgb = draw_whoop(rgb, dw, WHITE, halo=0.012)
    elif name == "cross":  # an orange whoop turned 45 degrees (an X), over the snowflake
        rgb = draw_flake(rgb, snowflake())
        rgb = draw_whoop(rgb, whoop(c, c, 0.145, turn=np.pi / 4), ORANGE, halo=0.016)
    elif name == "angle-orange":  # three-quarter view from a little above, orange lines, over the snowflake
        rgb = draw_flake(rgb, snowflake(), 0.85)
        rgb = whoop3(rgb, View(0.55, 0.72, k=0.98, oy=c + N * 0.03), Pen(ORANGE, WHITE, 0.012))
    elif name == "angle-white":  # the same view in white, an orange lens
        rgb = draw_flake(rgb, snowflake(), 0.6)
        rgb = whoop3(rgb, View(0.55, 0.72, k=0.98, oy=c + N * 0.03), Pen(WHITE, ORANGE, 0.012))
    elif name == "flying":  # nearly side on, nose down as if flying forward
        rgb = draw_flake(rgb, snowflake(), 0.6)
        rgb = whoop3(rgb, View(0.75, 0.45, tilt=0.2, k=1.0, oy=c + N * 0.04), Pen(WHITE, ORANGE, 0.012))
    elif name == "hover":  # hovering over a snowflake laid flat on the ground below
        v = View(0.55, 0.72, k=0.88, oy=c - N * 0.05)
        rgb = draw_flake(rgb, snowflake(scale=0.9, at=ground_flake(v, -0.2, 0.9)), 0.9)
        rgb = whoop3(rgb, v, Pen(ORANGE, WHITE, 0.012))
    else:
        sys.exit(f"unknown variant {name}")
    img = np.dstack([rgb, alpha * 255]).reshape(N, SS, N, SS, 4).mean((1, 3))
    return np.clip(img, 0, 255).astype(np.uint8)


def shrink(img, n):
    """Area-averaged resize to n x n (any n), alpha-weighted so the transparent corners do not darken the edge."""
    src = img.shape[0]
    w = np.zeros((n, src))
    for i in range(n):  # the overlap of output pixel i with each source pixel
        a, b = i * src / n, (i + 1) * src / n
        j = np.arange(int(a), int(np.ceil(b)))
        w[i, j] = np.minimum(j + 1, b) - np.maximum(j, a)
    w /= w.sum(1, keepdims=True)
    f = img.astype(np.float64)
    al = f[..., 3:] / 255
    pre = np.concatenate([f[..., :3] * al, al * 255], -1)
    out = np.einsum("ij,jkc,lk->ilc", w, pre, w)
    a = out[..., 3:] / 255
    rgb = np.where(a > 1e-6, out[..., :3] / np.maximum(a, 1e-6), 0)
    return np.clip(np.concatenate([rgb, out[..., 3:]], -1) + 0.5, 0, 255).astype(np.uint8)


VARIANTS = ["classic", "over", "body", "badge", "ghost", "cross", "angle-orange", "angle-white", "flying", "hover"]
CHOSEN = "angle-orange"

if len(sys.argv) > 2 and sys.argv[1] == "--previews":
    out = pathlib.Path(sys.argv[2])
    out.mkdir(parents=True, exist_ok=True)
    tiles = []
    only = sys.argv[3:] or VARIANTS
    for v in only:
        img = variant(v)
        png(out / f"icon-{v}.png", shrink(img, 512))
        tiles.append(img)
        print(v)
    # a contact sheet: each variant at 256 px, with 64 and 32 px (Dock and taskbar sizes) under it, on light and
    # dark backgrounds
    W, gap = 256, 24
    sheet = np.zeros((2 * (W + 64 + 3 * gap), len(tiles) * (W + gap) + gap, 4), np.uint8)
    for row, bg in enumerate(((236, 236, 240), (30, 30, 34))):
        y0 = row * (W + 64 + 3 * gap)
        sheet[y0:y0 + W + 64 + 3 * gap, :, :3] = bg
        sheet[..., 3] = 255
        for i, img in enumerate(tiles):
            x0 = gap + i * (W + gap)
            for size, (oy, ox) in ((W, (gap, 0)), (64, (2 * gap + W, 0)), (32, (2 * gap + W + 16, 96))):
                t = shrink(img, size).astype(np.float32)
                a = t[..., 3:] / 255
                reg = sheet[y0 + oy:y0 + oy + size, x0 + ox:x0 + ox + size, :3].astype(np.float32)
                sheet[y0 + oy:y0 + oy + size, x0 + ox:x0 + ox + size, :3] = (t[..., :3] * a + reg * (1 - a)).astype(np.uint8)
    png(out / "icon-variants.png", sheet)
    print(out / "icon-variants.png")
    sys.exit(0)

name = sys.argv[1] if len(sys.argv) > 1 else CHOSEN
img = variant(name)
out = root / "assets"
out.mkdir(exist_ok=True)
if N != 1024:  # the large copy only
    png(out / f"icon-{N}.png", img)
    print(f"assets/icon-{N}.png")
    sys.exit(0)
subprocess.run([sys.executable, __file__, name], env={**os.environ, "ICON_N": "2048"}, check=True)
png(out / "icon-1024.png", img)
small = shrink(img, 256)
png(out / "icon-256.png", small)
(out / "icon-256.rgba").write_bytes(small.tobytes())  # the window icon, embedded raw
# the Windows .exe icon (apps/fpv-snowcatcher/build.rs): PNG images at the sizes Explorer and the taskbar use
entries = []
for n in (256, 64, 48, 32, 24, 16):
    tmp = out / ".ico-part.png"
    png(tmp, shrink(img, n))
    entries.append((n, tmp.read_bytes()))
    tmp.unlink()
ico = struct.pack("<HHH", 0, 1, len(entries))
off = 6 + 16 * len(entries)
for n, data in entries:
    ico += struct.pack("<BBBBHHII", n % 256, n % 256, 0, 0, 1, 32, len(data), off)
    off += len(data)
(out / "icon.ico").write_bytes(ico + b"".join(d for _, d in entries))
print("assets/icon-1024.png, assets/icon-256.png, assets/icon-256.rgba, assets/icon.ico")
