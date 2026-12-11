#!/usr/bin/env python3
"""Writes the example projects' procedural textures as PNG files.

The textures the okami-visual examples made in code (common/mod.rs), as
files for content to import. Run from anywhere:

    python3 crates/okami-examples/scripts/textures.py

Only the standard library: PNG written by hand (zlib, RGBA8).
"""

import math
import struct
import zlib
from pathlib import Path

PROJECTS = Path(__file__).resolve().parent.parent / "projects"


def write_png(path, width, height, rgba):
    def chunk(kind, data):
        body = kind + data
        return struct.pack(">I", len(data)) + body + struct.pack(">I", zlib.crc32(body) & 0xFFFFFFFF)

    rows = b"".join(b"\x00" + bytes(rgba[y * width * 4:(y + 1) * width * 4]) for y in range(height))
    png = b"\x89PNG\r\n\x1a\n"
    png += chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 6, 0, 0, 0))
    png += chunk(b"IDAT", zlib.compress(rows, 9))
    png += chunk(b"IEND", b"")
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(png)
    print(f"wrote {path.relative_to(PROJECTS.parent)}")


def pixels(w, h, f):
    """f(x, y) per pixel centre: x 0..1 left to right, y 0..1 bottom to top."""
    out = []
    for i in range(w * h):
        x, y = (i % w) + 0.5, (i // w) + 0.5
        out += f(x / w, 1.0 - y / h)
    return out


def checkerboard(size, cells):
    cell = size // cells
    out = []
    for i in range(size * size):
        x, y = i % size, i // size
        v = 255 if (x // cell + y // cell) % 2 == 0 else 60
        out += [v, v, v, 255]
    return out


def soft_dot(size):
    def f(x, y):
        r = min(math.hypot(x - 0.5, y - 0.5) * 2.0, 1.0)
        return [255, 255, 255, int((1.0 - r) ** 2 * 255.0)]

    return pixels(size, size, f)


def tree(w, h):
    def f(x, y):
        dx = abs(x - 0.5)
        trunk = dx < 0.07 and y < 0.25

        def tri(base, top, half):
            return base < y < top and dx < half * (top - y) / (top - base)

        if tri(0.15, 0.7, 0.46) or tri(0.45, 0.97, 0.36):
            return [30, int(110.0 + 60.0 * y), 55, 255]
        if trunk:
            return [90, 60, 35, 255]
        return [0, 0, 0, 0]

    return pixels(w, h, f)


def ring(size):
    def f(x, y):
        r = math.hypot(x - 0.5, y - 0.5) * 2.0
        band = min(max(1.0 - abs(r - 0.85) / 0.06, 0.0), 1.0)
        inner = min(max(1.0 - abs(r - 0.6) / 0.02, 0.0), 1.0) * 0.5
        return [255, 255, 255, int(min(band + inner, 1.0) * 255.0)]

    return pixels(size, size, f)


if __name__ == "__main__":
    write_png(PROJECTS / "static_mesh/content/textures/checker.png", 64, 64, checkerboard(64, 8))
    sprites = PROJECTS / "sprites/content/textures"
    write_png(sprites / "tree.png", 64, 128, tree(64, 128))
    write_png(sprites / "soft_dot.png", 64, 64, soft_dot(64))
    write_png(sprites / "ring.png", 256, 256, ring(256))
