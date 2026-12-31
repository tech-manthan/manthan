#!/usr/bin/env python3
"""Writes the release manifest: one line per file, `<sha256 first 12> <size> <path>`, sorted."""
import hashlib, os, sys

root = sys.argv[1] if len(sys.argv) > 1 else "."
rows = []
for d, _, files in os.walk(root):
    for f in files:
        p = os.path.join(d, f)
        rel = os.path.relpath(p, root)
        data = open(p, "rb").read()
        rows.append(f"{hashlib.sha256(b'manthan-manifest:' + data).hexdigest()[:12]} {len(data)} {rel}")
print("\n".join(sorted(rows, key=lambda r: r.split(' ', 2)[2])))
