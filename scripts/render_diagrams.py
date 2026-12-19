#!/usr/bin/env python3
"""Render every ```mermaid block in the given Markdown files to PNG and embed it.

For block N of docs/x/FOO.md the image is docs/x/img/FOO-N.png. A block that is
not yet wrapped gets the image link above it and is folded into a
<details><summary>Mermaid source</summary> block. Running again re-renders
the images and leaves the Markdown as it is (idempotent).

Needs Node (npx) and Google Chrome; mermaid-cli is fetched by npx.
Usage: python3 scripts/render_diagrams.py docs/phases/*.md ARCHITECTURE-PLAN.md
Set MANTHAN_CHROME to override the Chrome path.
"""
from __future__ import annotations

import json
import os
import re
import subprocess
import sys
import tempfile
from pathlib import Path

CHROME_CANDIDATES = [
    os.environ.get("MANTHAN_CHROME", ""),
    "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
    "/usr/bin/google-chrome",
    "/usr/bin/chromium",
    r"C:\Program Files\Google\Chrome\Application\chrome.exe",
]
BLOCK = re.compile(r"```mermaid\n(.*?)\n```", re.S)
# Pinned (R3-5): npx runs this code. Check the release notes before raising it.
MERMAID_CLI = "@mermaid-js/mermaid-cli@12.2.0"
WRAP_MARK = "<summary>Mermaid source</summary>"


def chrome() -> str:
    for c in CHROME_CANDIDATES:
        if c and Path(c).exists():
            return c
    sys.exit("Chrome not found; set MANTHAN_CHROME")


def render(src: str, out: Path, cfg: Path) -> None:
    out.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.NamedTemporaryFile("w", suffix=".mmd", delete=False) as f:
        f.write(src)
        mmd = f.name
    try:
        r = subprocess.run(
            ["npx", "-y", "-p", MERMAID_CLI, "mmdc", "-q",
             "-p", str(cfg), "-b", "white", "-s", "2", "-i", mmd, "-o", str(out)],
            capture_output=True, text=True,
            # The system Chrome is used, so do not let puppeteer download its own browser.
            env={**os.environ, "PUPPETEER_SKIP_DOWNLOAD": "1"},
        )
        if r.returncode != 0:
            raise RuntimeError(r.stderr.strip()[-800:])
    finally:
        os.unlink(mmd)


def process(md: Path, cfg: Path) -> bool:
    text = md.read_text()
    blocks = list(BLOCK.finditer(text))
    ok = True
    inserts = []
    for n, m in enumerate(blocks, 1):
        img = md.parent / "img" / f"{md.stem}-{n}.png"
        try:
            render(m.group(1), img, cfg)
            print(f"OK   {md}#{n} -> {img}")
        except RuntimeError as e:
            ok = False
            print(f"FAIL {md}#{n}: {e}")
            continue
        if not text[: m.start()].rstrip().endswith(WRAP_MARK):
            rel = img.relative_to(md.parent).as_posix()
            inserts.append((m.start(), m.end(), f"![{md.stem} diagram {n}]({rel})"))
    for start, end, link in reversed(inserts):
        text = (text[:start] + f"{link}\n\n<details>{WRAP_MARK}\n\n"
                + text[start:end] + "\n\n</details>" + text[end:])
    if inserts:
        md.write_text(text)
    return ok


def main() -> int:
    if len(sys.argv) < 2:
        print(__doc__)
        return 2
    with tempfile.NamedTemporaryFile("w", suffix=".json", delete=False) as f:
        # Chrome's sandbox works on macOS and Windows. Linux containers often lack user namespaces.
        args = ["--no-sandbox"] if sys.platform == "linux" else []
        json.dump({"executablePath": chrome(), "args": args}, f)
        cfg = Path(f.name)
    try:
        results = [process(Path(p), cfg) for p in sys.argv[1:]]
    finally:
        cfg.unlink()
    return 0 if all(results) else 1


if __name__ == "__main__":
    sys.exit(main())
