#!/usr/bin/env python3
"""Render packaging/windows/AppIcon.ico (and the dev edition icon) from the master 1024px PNGs.

Pure standard library (zlib/struct): decodes the RGBA PNG, downsamples with premultiplied-alpha
area averaging, and writes an ICO with 32-bit BMP entries (16..128 px) and a PNG entry (256 px).
Run from the repository root: python3 scripts/render-icon-windows.py
"""
from __future__ import annotations

import struct
import sys
import zlib
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
OUT_DIR = ROOT / "packaging" / "windows"
SIZES = [16, 32, 48, 64, 128, 256]


def read_png_rgba(path: Path) -> tuple[int, int, list[tuple[int, int, int, int]]]:
    data = path.read_bytes()
    assert data[:8] == b"\x89PNG\r\n\x1a\n", f"{path}: not a PNG"
    pos = 8
    width = height = bit_depth = color_type = interlace = None
    idat = bytearray()
    while pos < len(data):
        (length,) = struct.unpack(">I", data[pos : pos + 4])
        kind = data[pos + 4 : pos + 8]
        chunk = data[pos + 8 : pos + 8 + length]
        pos += 12 + length
        if kind == b"IHDR":
            width, height, bit_depth, color_type, _, _, interlace = struct.unpack(">IIBBBBB", chunk)
        elif kind == b"IDAT":
            idat += chunk
        elif kind == b"IEND":
            break
    assert bit_depth == 8 and color_type == 6 and interlace == 0, (
        f"{path}: expected non-interlaced 8-bit RGBA PNG (got depth={bit_depth} type={color_type} interlace={interlace})"
    )
    raw = zlib.decompress(bytes(idat))
    bpp = 4
    stride = width * bpp
    prev = bytearray(stride)
    pixels: list[tuple[int, int, int, int]] = []
    at = 0
    for _ in range(height):
        filt = raw[at]
        at += 1
        row = bytearray(raw[at : at + stride])
        at += stride
        if filt == 1:  # Sub
            for i in range(bpp, stride):
                row[i] = (row[i] + row[i - bpp]) & 0xFF
        elif filt == 2:  # Up
            for i in range(stride):
                row[i] = (row[i] + prev[i]) & 0xFF
        elif filt == 3:  # Average
            for i in range(stride):
                left = row[i - bpp] if i >= bpp else 0
                row[i] = (row[i] + ((left + prev[i]) >> 1)) & 0xFF
        elif filt == 4:  # Paeth
            for i in range(stride):
                a = row[i - bpp] if i >= bpp else 0
                b = prev[i]
                c = prev[i - bpp] if i >= bpp else 0
                p = a + b - c
                pa, pb, pc = abs(p - a), abs(p - b), abs(p - c)
                pr = a if (pa <= pb and pa <= pc) else (b if pb <= pc else c)
                row[i] = (row[i] + pr) & 0xFF
        elif filt != 0:
            raise ValueError(f"unsupported PNG filter {filt}")
        for x in range(width):
            o = x * 4
            pixels.append((row[o], row[o + 1], row[o + 2], row[o + 3]))
        prev = row
    return width, height, pixels


def resize_area(src: list[tuple[int, int, int, int]], sw: int, sh: int, dw: int, dh: int) -> list[tuple[int, int, int, int]]:
    # Premultiplied-alpha box/area average so transparent edges do not darken.
    out = []
    for dy in range(dh):
        y0 = dy * sh / dh
        y1 = (dy + 1) * sh / dh
        iy0, iy1 = int(y0), min(sh, int(y1 + 0.999999))
        for dx in range(dw):
            x0 = dx * sw / dw
            x1 = (dx + 1) * sw / dw
            ix0, ix1 = int(x0), min(sw, int(x1 + 0.999999))
            r = g = b = a = 0.0
            area = 0.0
            for sy in range(iy0, iy1):
                wy = min(y1, sy + 1) - max(y0, sy)
                if wy <= 0:
                    continue
                row = sy * sw
                for sx in range(ix0, ix1):
                    wx = min(x1, sx + 1) - max(x0, sx)
                    if wx <= 0:
                        continue
                    w = wx * wy
                    pr, pg, pb, pa = src[row + sx]
                    r += pr * pa * w
                    g += pg * pa * w
                    b += pb * pa * w
                    a += pa * w
                    area += w
            if area == 0 or a == 0:
                out.append((0, 0, 0, 0))
            else:
                out.append((
                    int(round(r / a)),
                    int(round(g / a)),
                    int(round(b / a)),
                    int(round(a / area)),
                ))
    return out


def png_encode(pixels: list[tuple[int, int, int, int]], w: int, h: int) -> bytes:
    raw = bytearray()
    for y in range(h):
        raw.append(0)
        for x in range(w):
            raw += bytes(pixels[y * w + x])

    def chunk(kind: bytes, payload: bytes) -> bytes:
        return struct.pack(">I", len(payload)) + kind + payload + struct.pack(">I", zlib.crc32(kind + payload) & 0xFFFFFFFF)

    return (
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 6, 0, 0, 0))
        + chunk(b"IDAT", zlib.compress(bytes(raw), 9))
        + chunk(b"IEND", b"")
    )


def bmp_entry(pixels: list[tuple[int, int, int, int]], size: int) -> bytes:
    header = struct.pack(
        "<IiiHHIIiiII",
        40,          # biSize
        size,        # biWidth
        size * 2,    # biHeight (XOR + AND mask)
        1,           # biPlanes
        32,          # biBitCount
        0,           # biCompression (BI_RGB)
        size * size * 4,
        0, 0, 0, 0,
    )
    xor = bytearray()
    for y in range(size - 1, -1, -1):  # bottom-up
        for x in range(size):
            r, g, b, a = pixels[y * size + x]
            xor += bytes((b, g, r, a))
    mask_row = ((size + 31) // 32) * 4
    and_mask = bytearray(mask_row * size)
    return header + bytes(xor) + bytes(and_mask)


def write_ico(src_png: Path, out_ico: Path) -> None:
    sw, sh, src = read_png_rgba(src_png)
    images: list[tuple[int, bytes]] = []
    for size in SIZES:
        pix = resize_area(src, sw, sh, size, size)
        blob = png_encode(pix, size, size) if size == 256 else bmp_entry(pix, size)
        images.append((size, blob))
    header = struct.pack("<HHH", 0, 1, len(images))
    entries = bytearray()
    offset = 6 + 16 * len(images)
    for size, blob in images:
        entries += struct.pack(
            "<BBBBHHII",
            0 if size >= 256 else size,
            0 if size >= 256 else size,
            0,
            0,
            1,
            32,
            len(blob),
            offset,
        )
        offset += len(blob)
    out_ico.parent.mkdir(parents=True, exist_ok=True)
    out_ico.write_bytes(header + bytes(entries) + b"".join(b for _, b in images))
    print(f"wrote {out_ico.relative_to(ROOT)} ({out_ico.stat().st_size} bytes)")


def main() -> None:
    write_ico(ROOT / "macos" / "AppIcon-1024.png", OUT_DIR / "AppIcon.ico")
    write_ico(ROOT / "macos" / "AppIcon-dev-1024.png", OUT_DIR / "AppIcon-dev.ico")


if __name__ == "__main__":
    sys.exit(main())
