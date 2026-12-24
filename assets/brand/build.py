#!/usr/bin/env python3
"""Writes the Manthan logo files in this folder: SVG sources, PNG sizes and favicon.ico.

Run from anywhere: `python3 assets/brand/build.py`. The PNGs are rendered with headless Chrome
(or Chromium); set `CHROME` to its binary if it is not in the usual place.
Colours follow the approved "Instrument" style: ink #17181A, light #F1F1EF, accent #FF5B1F,
accent on white text #C2410C. The mark is the tilted peacock feather (mor pankh).
"""
import os, pathlib, shutil, struct, subprocess, sys, tempfile

HERE = pathlib.Path(__file__).resolve().parent
INK, LIGHT, ACCENT, ACCENT_DEEP, PANEL = "#17181A", "#F1F1EF", "#FF5B1F", "#C2410C", "#1B1C1E"
T = "translate(5.3 -1.1) rotate(-22 32 34)"  # tilt, then optical centring in the 64 box


def full(fg, ac):
    return (
        f'<g transform="{T}" fill="none" stroke-linecap="round" stroke-linejoin="round">'
        f'<path d="M32 3 C48 13 50 32 32 41 C14 32 16 13 32 3 Z" stroke="{fg}" stroke-width="3.5"/>'
        f'<path d="M32 12 C40 18 41 29 32 34 C23 29 24 18 32 12 Z" stroke="{fg}" stroke-width="2.4"/>'
        f'<ellipse cx="32" cy="25" rx="4.5" ry="6" fill="{ac}"/>'
        f'<path d="M32 41 C32 49 30 55 27 61 M31.5 47 C28 46 25 43 23 40 M31.5 47 C35 46 38 44 41 41 '
        f'M30.5 53 C27.5 52 25 50 23.5 47" stroke="{fg}" stroke-width="2.8"/></g>'
    )


def small(fg, ac):
    return (
        f'<g transform="{T}"><path d="M32 4 C48 13 50 33 32 43 C14 33 16 13 32 4 Z" fill="{fg}"/>'
        f'<ellipse cx="32" cy="25" rx="6.5" ry="8.5" fill="{ac}"/>'
        f'<path d="M32 43 C32 50 30 56 27 61" stroke="{fg}" stroke-width="6" stroke-linecap="round" fill="none"/></g>'
    )


def svg(body, box=64):
    return f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {box} {box}" width="{box}" height="{box}">{body}</svg>\n'


def tile(bg, inner):
    # 64-unit icon tile, mark scaled to 70 % and centred.
    return f'<rect width="64" height="64" rx="14.4" fill="{bg}"/><g transform="translate(9.6 9.6) scale(0.7)">{inner}</g>'


FILES = {
    "mark.svg": svg(full(INK, ACCENT)),
    "mark-on-dark.svg": svg(full(LIGHT, ACCENT)),
    "mark-mono.svg": svg(full("currentColor", "currentColor")),
    "mark-small.svg": svg(small(INK, ACCENT)),
    "mark-small-on-dark.svg": svg(small(LIGHT, ACCENT)),
    "app-icon.svg": svg(tile(PANEL, full(LIGHT, ACCENT))),
    "app-icon-accent.svg": svg(tile(ACCENT_DEEP, full("#FFFFFF", "#FFFFFF"))),
    "favicon.svg": (
        '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64" width="64" height="64">'
        f'<style>.f{{fill:{INK}}}@media (prefers-color-scheme: dark){{.f{{fill:{LIGHT}}}}}</style>'
        f'<g transform="{T}"><path class="f" d="M32 4 C48 13 50 33 32 43 C14 33 16 13 32 4 Z"/>'
        f'<ellipse cx="32" cy="25" rx="6.5" ry="8.5" fill="{ACCENT}"/>'
        '<path class="f" d="M29 43 h6 C35 50 33 57 29.6 62.3 a3 3 0 0 1 -5.2 -3 C27 55 29 50 29 43 Z"/></g></svg>\n'
    ),
}

PNGS = [  # (source, output, size)
    ("app-icon.svg", "png/app-icon-1024.png", 1024),
    ("app-icon.svg", "png/app-icon-512.png", 512),
    ("app-icon.svg", "png/app-icon-192.png", 192),
    ("app-icon.svg", "png/apple-touch-icon-180.png", 180),
    ("mark.svg", "png/mark-512.png", 512),
    ("mark-on-dark.svg", "png/mark-on-dark-512.png", 512),
    ("mark-small.svg", "png/favicon-32.png", 32),
    ("mark-small.svg", "png/favicon-16.png", 16),
]


def ico(paths, out):
    """An ICO that embeds PNG images (supported by every current browser and Windows)."""
    blobs = [(s, p.read_bytes()) for s, p in paths]
    head = struct.pack("<HHH", 0, 1, len(blobs))
    offset = 6 + 16 * len(blobs)
    dirs, data = b"", b""
    for size, blob in blobs:
        dirs += struct.pack("<BBBBHHII", size % 256, size % 256, 0, 0, 1, 32, len(blob), offset + len(data))
        data += blob
    out.write_bytes(head + dirs + data)


def find_chrome():
    for c in [os.environ.get("CHROME"), "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
              shutil.which("google-chrome"), shutil.which("chromium"), shutil.which("chrome")]:
        if c and pathlib.Path(c).exists():
            return c
    return None


def render(chrome, src, out, size):
    body = (HERE / src).read_text().replace('width="64" height="64"', f'width="{size}" height="{size}"', 1)
    page = f"<!doctype html><style>html,body{{margin:0;background:transparent}}svg{{display:block}}</style>{body}"
    with tempfile.TemporaryDirectory() as tmp:
        html = pathlib.Path(tmp) / "page.html"
        html.write_text(page)
        subprocess.run([chrome, "--headless", "--disable-gpu", "--hide-scrollbars", f"--user-data-dir={tmp}/profile",
                        "--default-background-color=00000000", f"--window-size={size},{size}",
                        f"--screenshot={out}", html.as_uri()], check=True, capture_output=True)


def main():
    for name, text in FILES.items():
        (HERE / name).write_text(text)
    chrome = find_chrome()
    if not chrome:
        sys.exit("Chrome not found: SVGs written, PNGs and favicon.ico skipped")
    (HERE / "png").mkdir(exist_ok=True)
    for src, out, size in PNGS:
        render(chrome, src, HERE / out, size)
    ico([(16, HERE / "png/favicon-16.png"), (32, HERE / "png/favicon-32.png")], HERE / "favicon.ico")


if __name__ == "__main__":
    main()
