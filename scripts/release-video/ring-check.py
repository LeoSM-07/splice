#!/usr/bin/env python3
"""Checks that the window card's hairline ring doesn't shimmer while the camera zooms.

    python3 scripts/release-video/ring-check.py [--frames 120]

Draws a flat app frame as the window card through a slow push-in (zoom 1.00 -> 1.10 over the
frames, as a shot's camera does) and measures, every frame, the ring's light: what the ring adds (the frame drawn with it minus
the frame drawn without it) summed across the top edge (a column at the window's middle) and across
the left edge (a row at its middle). The ring is half a point wide, so that sum should follow
the zoom smoothly; resampling a pre-drawn 1 px ring makes it jump from frame to frame as the
line falls between pixels. Prints the largest frame-to-frame wobble left after the smooth
trend (second differences), relative to the ring's light, and fails over 2%.
"""
import argparse
import os
import sys

import numpy as np

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import look  # noqa: E402


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--frames", type=int, default=120)
    args = ap.parse_args()
    fw, fh = 2480, 1512
    frame = np.full((fh, fw, 3), 22 / 255.0, np.float32)
    bg = look.background()
    top, left = [], []

    def draw(m, ring):
        # The same frame with the ring and top highlight on, or off.
        saved = (look.theme.RING["alpha"], look.theme.TOP_HIGHLIGHT["alpha"])
        if not ring:
            look.theme.RING["alpha"] = look.theme.TOP_HIGHLIGHT["alpha"] = 0.0
        look.window_layers.cache_clear()
        out = bg.copy()
        look.composite_window(out, frame, m)
        look.theme.RING["alpha"], look.theme.TOP_HIGHLIGHT["alpha"] = saved
        look.window_layers.cache_clear()
        return out

    for i in range(args.frames):
        z = 1.0 + 0.10 * i / (args.frames - 1)
        s = 0.76 * z
        x0 = 1280 - fw * s / 2 + 3.3 * i / args.frames      # a little pan too
        y0 = 58 + 2.1 * i / args.frames
        m = np.array([[s, 0, x0], [0, s, y0]], np.float32)
        ring = draw(m, True) - draw(m, False)
        cx, cy = int(x0 + fw * s / 2), int(y0 + fh * s / 2)
        top.append(float(ring[int(y0) - 6:int(y0) + 6, cx, 1].sum()))
        left.append(float(ring[cy, int(x0) - 6:int(x0) + 6, 1].sum()))
    ok = True
    for name, v in (("top", np.array(top)), ("left", np.array(left))):
        wobble = np.abs(np.diff(v, 2)).max() / max(v.mean(), 1e-9)
        print(f"{name} edge: ring light {v.min():.4f}..{v.max():.4f}, worst frame-to-frame wobble {wobble * 100:.2f}%")
        ok &= wobble < 0.02
    print("OK" if ok else "FAILED")
    sys.exit(0 if ok else 1)


if __name__ == "__main__":
    main()
