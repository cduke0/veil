"""Draws the README's "How it works" graphic.

Writes docs/media/how-it-works-dark.svg and how-it-works-light.svg; the README
picks one with <picture> and prefers-color-scheme. The mark is the same geometry
as app/src-tauri/icons/source/build_icons.py.

Run from anywhere: python docs/media/source/how_it_works.py
"""
from pathlib import Path

OUT = Path(__file__).resolve().parents[1]

PALETTES = {
    "dark": dict(
        card="#161b22", line="#30363d", text="#e6edf3", sub="#8b949e", faint="#3d444d",
        accent="#8f84ff", accent_soft="rgba(116,103,245,0.22)", accent_text="#c9c2ff",
        engine="#1b1838", engine_line="#5b50d6", glow="rgba(116,103,245,0.35)",
        secret="#f0883e", secret_soft="rgba(240,136,62,0.18)", secret_text="#ffb77c",
        pill="#21262d", num="#2a2550",
    ),
    "light": dict(
        card="#ffffff", line="#d1d9e0", text="#1f2328", sub="#59636e", faint="#d8dee4",
        accent="#5d50ea", accent_soft="rgba(93,80,234,0.13)", accent_text="#4b3fd6",
        engine="#f6f5ff", engine_line="#8f84ff", glow="rgba(116,103,245,0.18)",
        secret="#bc4c00", secret_soft="rgba(188,76,0,0.12)", secret_text="#953800",
        pill="#f6f8fa", num="#e9e6ff",
    ),
}

SANS = "-apple-system,BlinkMacSystemFont,'Segoe UI','Noto Sans',Helvetica,Arial,sans-serif"
MONO = "ui-monospace,SFMono-Regular,'SF Mono',Menlo,Consolas,'Liberation Mono',monospace"

BAND = ("M64 512A473.6 473.6 0 0 1 960 512A473.6 473.6 0 0 1 64 512Z"
        "M202.4 512A345.6 345.6 0 0 1 821.6 512A345.6 345.6 0 0 1 202.4 512Z")
KEEP = "M0 0H320V64H384V128H448V192H512V256H576V320H640V384H704V448H768V512H832V576H896V640H960V704H1024V1024H0Z"
LOOSE = [(8, 3), (9, 3), (9, 4), (10, 4), (11, 2), (11, 5), (12, 3), (13, 7), (13, 8), (14, 4), (14, 5), (14, 8), (15, 6)]


def mark(x, y, size):
    s = size / 1024
    cells = "".join(
        f'<rect class="px" style="animation-delay:{(i * 0.37) % 2.2:.2f}s" x="{cx * 64}" y="{cy * 64}" width="64" height="64"/>'
        for i, (cx, cy) in enumerate(LOOSE)
    )
    return (f'<g transform="translate({x} {y}) scale({s:.5f})" fill="url(#lg)">'
            f'<g clip-path="url(#keep)"><path d="{BAND}" fill-rule="evenodd"/>'
            f'<circle cx="512" cy="512" r="128"/></g>{cells}</g>')


def window(x, y, p, covered):
    w, h = 172, 122
    bars = [(100, 92), (140, 68), (158, 104)]
    out = [f'<rect x="{x}" y="{y}" width="{w}" height="{h}" rx="10" fill="{p["card"]}" stroke="{p["line"]}"/>',
           f'<path d="M{x} {y + 24}h{w}" stroke="{p["line"]}"/>']
    out += [f'<circle cx="{x + 14 + i * 11}" cy="{y + 12}" r="3.5" fill="{p["faint"]}"/>' for i in range(3)]
    out += [f'<rect x="{x + 16}" y="{y + by - 60}" width="{bw}" height="8" rx="4" fill="{p["faint"]}"/>' for by, bw in bars]
    sy = y + 52
    if covered:
        out.append(f'<rect x="{x + 16}" y="{sy}" width="124" height="16" rx="5" fill="{p["accent_soft"]}" stroke="{p["accent"]}" stroke-opacity=".55"/>'
                   f'<text x="{x + 78}" y="{sy + 11.5}" text-anchor="middle" font-family="{SANS}" font-size="11" font-weight="600" fill="{p["accent_text"]}">Hidden by Veil</text>')
    else:
        out.append(f'<rect class="ring" x="{x + 13}" y="{sy - 3}" width="130" height="22" rx="7" fill="none" stroke="{p["secret"]}" stroke-width="1.5"/>'
                   f'<rect x="{x + 16}" y="{sy}" width="124" height="16" rx="5" fill="{p["secret_soft"]}"/>'
                   f'<text x="{x + 22}" y="{sy + 11.5}" font-family="{MONO}" font-size="10.5" fill="{p["secret_text"]}">sk_demo_4f9a2c7e…</text>')
    return "".join(out)


def caption(cx, y, title, sub, p):
    return (f'<text x="{cx}" y="{y}" text-anchor="middle" font-family="{SANS}" font-size="15" font-weight="600" fill="{p["text"]}">{title}</text>'
            f'<text x="{cx}" y="{y + 19}" text-anchor="middle" font-family="{SANS}" font-size="13" fill="{p["sub"]}">{sub}</text>')


def arrow(x1, x2, y, p):
    return (f'<path class="flow" d="M{x1} {y}H{x2 - 7}" stroke="{p["accent"]}" stroke-width="2" stroke-linecap="round" fill="none"/>'
            f'<path d="M{x2 - 8} {y - 5}L{x2} {y}L{x2 - 8} {y + 5}" stroke="{p["accent"]}" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" fill="none"/>')


def note(x, y, w, title, sub, p, icon):
    return (f'<rect x="{x}" y="{y}" width="{w}" height="54" rx="12" fill="{p["card"]}" stroke="{p["line"]}"/>'
            f'<g transform="translate({x + 16} {y + 15})" color="{p["accent"]}" stroke="{p["accent"]}" stroke-width="1.6" fill="none" stroke-linecap="round" stroke-linejoin="round">{icon}</g>'
            f'<text x="{x + 52}" y="{y + 23}" font-family="{SANS}" font-size="14" font-weight="600" fill="{p["text"]}">{title}</text>'
            f'<text x="{x + 52}" y="{y + 40}" font-family="{SANS}" font-size="13" fill="{p["sub"]}">{sub}</text>')


APP_ICON = '<rect x="0" y="1" width="22" height="18" rx="3"/><path d="M0 6h22"/><path d="M5 11h8M5 15h5"/>'
GO_LIVE_ICON = '<rect x="0" y="2" width="22" height="15" rx="3"/><path d="M7 21h8"/><circle cx="11" cy="9.5" r="3" fill="currentColor" stroke="none"/>'


def build(name, p):
    W, H = 960, 356
    parts = []
    # 1. your screen
    parts.append(window(18, 58, p, covered=False))
    parts.append(caption(104, 206, "Your screen", "as it really is", p))
    parts.append(arrow(198, 238, 119, p))
    # 2. engine
    ex, ey, ew, eh = 244, 36, 224, 176
    parts.append(f'<rect x="{ex - 6}" y="{ey - 6}" width="{ew + 12}" height="{eh + 12}" rx="20" fill="{p["glow"]}" filter="url(#blur)"/>')
    parts.append(f'<rect x="{ex}" y="{ey}" width="{ew}" height="{eh}" rx="14" fill="{p["engine"]}" stroke="{p["engine_line"]}" stroke-width="1.5"/>')
    parts.append(mark(ex + 16, ey + 12, 34))
    parts.append(f'<text x="{ex + 60}" y="{ey + 28}" font-family="{SANS}" font-size="16" font-weight="700" fill="{p["text"]}">Veil engine</text>'
                 f'<text x="{ex + 60}" y="{ey + 45}" font-family="{SANS}" font-size="13" fill="{p["sub"]}">on your PC, offline</text>')
    for i, step in enumerate(["Captures the screen", "Finds private things", "Covers them in time"]):
        sy = ey + 82 + i * 30
        parts.append(f'<circle cx="{ex + 26}" cy="{sy}" r="10" fill="{p["num"]}"/>'
                     f'<text x="{ex + 26}" y="{sy + 4}" text-anchor="middle" font-family="{SANS}" font-size="11" font-weight="700" fill="{p["accent_text"]}">{i + 1}</text>'
                     f'<text x="{ex + 46}" y="{sy + 4.5}" font-family="{SANS}" font-size="14" fill="{p["text"]}">{step}</text>')
    parts.append(arrow(474, 514, 119, p))
    # 3. protected window
    parts.append(window(520, 58, p, covered=True))
    parts.append(caption(606, 206, "Protected window", "what you share", p))
    parts.append(arrow(700, 736, 119, p))
    # 4. any app
    for i, app in enumerate(["Discord", "Zoom", "Teams", "OBS"]):
        py = 62 + i * 29
        parts.append(f'<rect x="742" y="{py}" width="96" height="24" rx="12" fill="{p["pill"]}" stroke="{p["line"]}"/>'
                     f'<text x="790" y="{py + 16}" text-anchor="middle" font-family="{SANS}" font-size="13" fill="{p["text"]}">{app}</text>')
    parts.append(caption(790, 206, "Any app", "share it as usual", p))
    parts.append(arrow(844, 876, 119, p))
    # 5. viewers
    for i, (vx, vy) in enumerate([(898, 106), (926, 106), (912, 124)]):
        parts.append(f'<g fill="{p["card"]}" stroke="{p["sub"]}" stroke-width="1.5"><circle cx="{vx}" cy="{vy - 9}" r="7"/>'
                     f'<path d="M{vx - 12} {vy + 13}c0-8 5.5-12 12-12s12 4 12 12z"/></g>')
    parts.append(caption(912, 206, "Viewers", "see it covered", p))
    # notes
    parts.append(f'<path class="flow" d="M356 214V276" stroke="{p["faint"]}" stroke-width="1.5" stroke-dasharray="3 5" fill="none"/>')
    parts.append(note(220, 278, 272, "The Veil app", "start, stop, rules and a live preview", p, APP_ICON))
    parts.append(f'<path class="flow" d="M790 236V276" stroke="{p["faint"]}" stroke-width="1.5" stroke-dasharray="3 5" fill="none"/>')
    parts.append(note(600, 278, 352, "With Discord", "Go Live picks the protected window by itself", p, GO_LIVE_ICON))

    style = ("<style>"
             ".flow{stroke-dasharray:5 6;animation:flow 1.1s linear infinite}"
             ".ring{animation:ring 2.4s ease-in-out infinite}"
             ".px{animation:px 2.6s ease-in-out infinite}"
             "@keyframes flow{to{stroke-dashoffset:-11}}"
             "@keyframes ring{0%,100%{opacity:.25}50%{opacity:1}}"
             "@keyframes px{0%,100%{opacity:1}50%{opacity:.3}}"
             "@media (prefers-reduced-motion:reduce){.flow,.ring,.px{animation:none}}"
             "</style>")
    defs = ('<defs><linearGradient id="lg" x1="160" y1="96" x2="864" y2="928" gradientUnits="userSpaceOnUse">'
            '<stop offset="0" stop-color="#A598FF"/><stop offset=".55" stop-color="#7467F5"/><stop offset="1" stop-color="#4B3FD6"/></linearGradient>'
            f'<clipPath id="keep"><path d="{KEEP}"/></clipPath>'
            '<filter id="blur" x="-20%" y="-20%" width="140%" height="140%"><feGaussianBlur stdDeviation="10"/></filter></defs>')
    svg = (f'<svg xmlns="http://www.w3.org/2000/svg" width="{W}" height="{H}" viewBox="0 0 {W} {H}" role="img" '
           f'aria-label="Your screen goes through the Veil engine on your PC, which captures it, finds private things and covers them, '
           f'producing a protected window you share in Discord, Zoom, Teams or OBS, so viewers see private things covered.">'
           f'<title>How Veil works</title>{style}{defs}{"".join(parts)}</svg>\n')
    (OUT / f"how-it-works-{name}.svg").write_text(svg, encoding="utf-8", newline="\n")


if __name__ == "__main__":
    for name, p in PALETTES.items():
        build(name, p)
        print(OUT / f"how-it-works-{name}.svg")
