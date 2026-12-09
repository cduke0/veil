"""Draws every Veil icon from one geometry: the eye that dissolves into pixels.

Writes, next to this file and around the repo:
  source/veil.svg, veil-mono.svg, tray-*.svg   vector sources
  icons/32x32.png, 128x128.png, 128x128@2x.png, icon.png, icon.ico
  icons/tray/{idle,protecting,paused,panic}.png   (32 px; Windows scales for 16-24)
  app/public/veil.svg, docs/media/logo.svg
  browser/icons/icon-*.png                      the browser extension's icons

Run from anywhere: python app/src-tauri/icons/source/build_icons.py
Needs Python 3.10+, numpy and Pillow. The output is checked in, so this only
runs when the mark changes. app/src/components/VeilMark.tsx draws the same
shapes for the app UI; keep the two in step.
"""

import io
import struct
from pathlib import Path

import numpy as np
from PIL import Image

HERE = Path(__file__).resolve().parent
ICONS = HERE.parent
REPO = ICONS.parents[2]

# ---- geometry, in a 1024-unit square; one grid cell is 64 units (1 px at 16 px) ----
CELL = 64
TOP_C, BOT_C = (512, 665.6), (512, 358.4)   # the circles whose arcs draw the lids
R_OUT, R_IN = 473.6, 345.6                  # outer edge and inner edge of the lid band
PUPIL = (512, 512, 128)

# The upper-right corner dissolves: grid cells with column - row >= 5 are cut out
# of the smooth eye, and these loose pixels drift off it.
LOOSE = [(8, 3), (9, 3), (9, 4), (10, 4), (11, 2), (11, 5), (12, 3),
         (13, 7), (13, 8), (14, 4), (14, 5), (14, 8), (15, 6)]
SHADED = [(9, 3), (10, 4), (11, 5), (13, 7), (14, 4), (14, 8)]   # slightly darker pixels
OFF = "#8A8B99"   # the extension's toolbar icon while Veil isn't reachable (app --fg-3)

# Glyphs that take the pupil's place.
PAUSE_BARS = [(384, 384, 64, 256, 20), (576, 384, 64, 256, 20)]       # x, y, w, h, radius
ALERT_BAR = (464, 360, 96, 184, 48)
ALERT_DOT = (512, 624, 44)

GRAD = [(0.0, "#A598FF"), (0.55, "#7467F5"), (1.0, "#4B3FD6")]
GRAD_FROM, GRAD_TO = (160, 96), (864, 928)
SHADE = ("#1D1470", 0.14)

TRAY = {
    "protecting": ("brand", "pupil"),
    "idle": ("#9AA0AE", "pupil"),
    "paused": ("#E8A317", "pause"),
    "panic": ("#E5484D", "alert"),
}


# ---- svg ----

def n(v):
    s = f"{v:.1f}"
    return s[:-2] if s.endswith(".0") else s


def svg_lens(r):
    # Both lids pass through the eye's corners, where the two circles meet.
    half = (r * r - ((TOP_C[1] - BOT_C[1]) / 2) ** 2) ** 0.5
    x1, x2 = 512 - half, 512 + half
    return f"M{n(x1)} 512A{n(r)} {n(r)} 0 0 1 {n(x2)} 512A{n(r)} {n(r)} 0 0 1 {n(x1)} 512Z"


def svg_rect(x, y, w, h):
    return f"M{n(x)} {n(y)}h{n(w)}v{n(h)}h{n(-w)}Z"


def svg_rrect(x, y, w, h, r):
    return (f"M{n(x + r)} {n(y)}h{n(w - 2 * r)}a{n(r)} {n(r)} 0 0 1 {n(r)} {n(r)}v{n(h - 2 * r)}"
            f"a{n(r)} {n(r)} 0 0 1 {n(-r)} {n(r)}h{n(-(w - 2 * r))}a{n(r)} {n(r)} 0 0 1 {n(-r)} {n(-r)}"
            f"v{n(-(h - 2 * r))}a{n(r)} {n(r)} 0 0 1 {n(r)} {n(-r)}Z")


def svg_circle(cx, cy, r):
    return f"M{n(cx - r)} {n(cy)}a{n(r)} {n(r)} 0 1 0 {n(2 * r)} 0a{n(r)} {n(r)} 0 1 0 {n(-2 * r)} 0Z"


def svg_cells(cells):
    return "".join(svg_rect(x * CELL, y * CELL, CELL, CELL) for x, y in cells)


# The dissolving corner as one staircase.
ZONE = "M320 0H1024V704" + "".join(f"H{(c + 5) * CELL}V{c * CELL}" for c in range(10, 0, -1)) + "H320Z"
BAND = svg_lens(R_OUT) + svg_lens(R_IN)


def svg_glyph(glyph):
    if glyph == "pupil":
        return svg_circle(*PUPIL)
    if glyph == "pause":
        return "".join(svg_rrect(*b) for b in PAUSE_BARS)
    return svg_rrect(*ALERT_BAR) + svg_circle(*ALERT_DOT)


def svg_doc(paint, glyph="pupil"):
    defs = f'<mask id="d"><rect width="1024" height="1024" fill="#fff"/><path d="{ZONE}" fill="#000"/></mask>'
    fill, extra = paint, ""
    if paint == "brand":
        stops = "".join(f'<stop offset="{o:g}" stop-color="{c}"/>' for o, c in GRAD)
        defs = (f'<linearGradient id="g" x1="{GRAD_FROM[0]}" y1="{GRAD_FROM[1]}" x2="{GRAD_TO[0]}" '
                f'y2="{GRAD_TO[1]}" gradientUnits="userSpaceOnUse">{stops}</linearGradient>') + defs
        fill = "url(#g)"
        extra = f'<path d="{svg_cells(SHADED)}" fill="{SHADE[0]}" fill-opacity="{SHADE[1]}"/>'
    return (f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1024 1024"><defs>{defs}</defs>'
            f'<g mask="url(#d)"><path d="{BAND}" fill="{fill}" fill-rule="evenodd"/>'
            f'<path d="{svg_glyph(glyph)}" fill="{fill}"/></g>'
            f'<path d="{svg_cells(LOOSE)}" fill="{fill}"/>{extra}</svg>\n')


# ---- raster: supersampled, straight from the geometry ----

def inside_disc(x, y, c, r):
    return (x - c[0]) ** 2 + (y - c[1]) ** 2 <= r * r


def inside_rrect(x, y, rx, ry, w, h, r):
    cx = np.clip(x, rx + r, rx + w - r)
    cy = np.clip(y, ry + r, ry + h - r)
    return (x >= rx) & (x <= rx + w) & (y >= ry) & (y <= ry + h) & ((x - cx) ** 2 + (y - cy) ** 2 <= r * r)


def in_cells(x, y, cells):
    cx, cy = np.floor(x / CELL).astype(int), np.floor(y / CELL).astype(int)
    hit = np.zeros(x.shape, bool)
    for a, b in cells:
        hit |= (cx == a) & (cy == b)
    return hit


def glyph_mask(x, y, glyph):
    if glyph == "pupil":
        return inside_disc(x, y, PUPIL[:2], PUPIL[2])
    if glyph == "pause":
        out = np.zeros(x.shape, bool)
        for b in PAUSE_BARS:
            out |= inside_rrect(x, y, *b)
        return out
    return inside_rrect(x, y, *ALERT_BAR) | inside_disc(x, y, ALERT_DOT[:2], ALERT_DOT[2])


def hex_rgb(h):
    return np.array([int(h[i:i + 2], 16) / 255 for i in (1, 3, 5)], np.float64)


def gradient(x, y):
    (ax, ay), (bx, by) = GRAD_FROM, GRAD_TO
    t = np.clip(((x - ax) * (bx - ax) + (y - ay) * (by - ay)) / ((bx - ax) ** 2 + (by - ay) ** 2), 0, 1)
    out = np.zeros(x.shape + (3,))
    for (o0, c0), (o1, c1) in zip(GRAD, GRAD[1:]):
        seg = (t >= o0) & (t <= o1)
        k = ((t - o0) / (o1 - o0))[..., None]
        out = np.where(seg[..., None], hex_rgb(c0) * (1 - k) + hex_rgb(c1) * k, out)
    return out


def render(size, paint="brand", glyph="pupil"):
    ss = 16 if size <= 48 else 8 if size <= 128 else 4
    k = size * ss
    u = (np.arange(k) + 0.5) * (1024 / k)
    x, y = np.meshgrid(u, u)
    cx, cy = np.floor(x / CELL), np.floor(y / CELL)
    dissolved = (cx - cy >= 5) & (cx < 16) & (cy < 16)
    band = (inside_disc(x, y, TOP_C, R_OUT) & inside_disc(x, y, BOT_C, R_OUT)
            & ~(inside_disc(x, y, TOP_C, R_IN) & inside_disc(x, y, BOT_C, R_IN)))
    shape = ((band | glyph_mask(x, y, glyph)) & ~dissolved) | in_cells(x, y, LOOSE)
    if paint == "brand":
        rgb = gradient(x, y)
        dark = in_cells(x, y, SHADED)[..., None]
        rgb = np.where(dark, rgb * (1 - SHADE[1]) + hex_rgb(SHADE[0]) * SHADE[1], rgb)
    else:
        rgb = np.broadcast_to(hex_rgb(paint), x.shape + (3,))
    a = shape.astype(np.float64)
    premul = rgb * a[..., None]
    a = a.reshape(size, ss, size, ss).mean(axis=(1, 3))
    premul = premul.reshape(size, ss, size, ss, 3).mean(axis=(1, 3))
    col = np.where(a[..., None] > 0, premul / np.maximum(a, 1e-9)[..., None], 0)
    px = np.dstack([col, a]) * 255
    return Image.fromarray(np.round(px).astype(np.uint8), "RGBA")


def png_bytes(img):
    buf = io.BytesIO()
    img.save(buf, "PNG", optimize=True)
    return buf.getvalue()


def ico(sizes):
    pngs = [(s, png_bytes(render(s))) for s in sizes]
    out = struct.pack("<HHH", 0, 1, len(pngs))
    offset = 6 + 16 * len(pngs)
    for s, data in pngs:
        dim = 0 if s >= 256 else s
        out += struct.pack("<BBBBHHII", dim, dim, 0, 0, 1, 32, len(data), offset)
        offset += len(data)
    return out + b"".join(d for _, d in pngs)


def write(path, data):
    path.parent.mkdir(parents=True, exist_ok=True)
    if isinstance(data, str):
        path.write_text(data, encoding="utf-8", newline="\n")
    else:
        path.write_bytes(data)
    print(path.relative_to(REPO))


def browser_icons():
    """The extension's toolbar (16, 32), extensions page (48) and store (128)
    icons, and grey toolbar ones for while Veil isn't reachable. Chrome wants
    the 128 px one as 96 px of art in 16 px of clear space."""
    out = REPO / "browser" / "icons"
    for size in (16, 32, 48):
        write(out / f"icon-{size}.png", png_bytes(render(size)))
    for size in (16, 32):
        write(out / f"icon-{size}-off.png", png_bytes(render(size, OFF)))
    store = Image.new("RGBA", (128, 128), (0, 0, 0, 0))
    store.alpha_composite(render(96), (16, 16))
    write(out / "icon-128.png", png_bytes(store))


def main():
    brand = svg_doc("brand")
    write(HERE / "veil.svg", brand)
    write(HERE / "veil-mono.svg", svg_doc("currentColor"))
    write(REPO / "app" / "public" / "veil.svg", brand)
    write(REPO / "docs" / "media" / "logo.svg", brand)
    for name, (paint, glyph) in TRAY.items():
        write(HERE / f"tray-{name}.svg", svg_doc(paint, glyph))
        write(ICONS / "tray" / f"{name}.png", png_bytes(render(32, paint, glyph)))
    for name, size in [("32x32", 32), ("128x128", 128), ("128x128@2x", 256), ("icon", 512)]:
        write(ICONS / f"{name}.png", png_bytes(render(size)))
    write(ICONS / "icon.ico", ico([16, 20, 24, 32, 40, 48, 64, 256]))
    browser_icons()


if __name__ == "__main__":
    main()
