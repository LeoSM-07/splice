#!/usr/bin/env python3
"""Composes the captured shots into the release video: 2560x1440, 120 fps, constant frame rate.

    python3 scripts/release-video/compose.py OUT_DIR [--edit NAME] [--jobs N] [--frames A:B] [--out FILE]

Reads OUT_DIR/capture/SHOT.{mp4,json} (director.py) and draws, for every output frame, the
app's window card (look.py) on Splice's background, moved by a gentle camera, the pointer along
its captured path, caption cards and the cross-dissolves between shots. The edit (which shots,
for how long, where the camera goes, what the captions say) is in edit.py.

Frames are rendered by N worker processes in contiguous chunks, each encoded straight to H.264
(closed GOPs, identical settings), then joined without re-encoding.
"""
import argparse
import json
import math
import os
import subprocess
import sys
import time
from concurrent.futures import ProcessPoolExecutor

import cv2
import numpy as np

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import edit as edits  # noqa: E402
import look  # noqa: E402
import theme  # noqa: E402

FPS = 120
W, H = look.W, look.H


def smootherstep(x):
    x = min(max(x, 0.0), 1.0)
    return x * x * x * (x * (x * 6 - 15) + 10)


# ── Shots ────────────────────────────────────────────────────────────────────────────────────

class Reader:
    """Sequential frames of a captured shot (RGB float32), decoded by ffmpeg from frame `start`."""

    def __init__(self, path, size, start=0):
        self.w, self.h = size
        self.k = start
        self.last = None
        vf = f"select='gte(n\\,{start})'" if start else "null"
        self.proc = subprocess.Popen(
            ["ffmpeg", "-loglevel", "error", "-i", path, "-vf", vf, "-fps_mode", "passthrough",
             "-f", "rawvideo", "-pix_fmt", "rgb24", "-"], stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)

    def read(self, k):
        while self.k <= k:
            buf = self.proc.stdout.read(self.w * self.h * 3)
            if len(buf) < self.w * self.h * 3:
                break  # Past the end: the last frame holds.
            self.last = buf
            self.k += 1
        f = np.frombuffer(self.last, np.uint8).reshape(self.h, self.w, 3).astype(np.float32) / 255.0
        return f

    def close(self):
        self.proc.kill()


def load_shot(out_dir, name):
    with open(os.path.join(out_dir, "capture", f"{name}.json")) as f:
        meta = json.load(f)
    meta["video"] = os.path.join(out_dir, "capture", f"{name}.mp4")
    return meta


# ── Camera ───────────────────────────────────────────────────────────────────────────────────

def base_matrix(fw, fh):
    """Where a shot's frame sits at rest: the window card centred, above the caption."""
    s = edits.BASE_W / fw
    cy = edits.WINDOW_TOP + fh * s / 2
    return look.affine(s, W / 2, cy, fw, fh), s


def camera(clip, t, fw, fh):
    """The frame's matrix at clip time t: zoom z about an app point f (points), both eased
    between the clip's keyframes, so f stays where it sits at rest while the window grows."""
    B, s0 = base_matrix(fw, fh)
    keys = clip.camera or [(0.0, 1.0, (fw / 4, fh / 4))]
    if t <= keys[0][0]:
        z, f = keys[0][1], keys[0][2]
    elif t >= keys[-1][0]:
        z, f = keys[-1][1], keys[-1][2]
    else:
        for (t0, z0, f0), (t1, z1, f1) in zip(keys, keys[1:]):
            if t0 <= t <= t1:
                u = smootherstep((t - t0) / (t1 - t0)) if t1 > t0 else 1.0
                z = z0 + (z1 - z0) * u
                f = (f0[0] + (f1[0] - f0[0]) * u, f0[1] + (f1[1] - f0[1]) * u)
                break
    s = s0 * z
    fx, fy = f[0] * 2, f[1] * 2  # points -> frame pixels
    M = B.copy()
    M[0, 0] = M[1, 1] = s
    M[0, 2] = B[0, 2] + (s0 - s) * fx
    M[1, 2] = B[1, 2] + (s0 - s) * fy
    return M


# ── Pointer ──────────────────────────────────────────────────────────────────────────────────

_CURSORS = {}


def cursor_sprite(scale):
    """macOS's arrow: black with a white rim and a soft shadow, drawn 4x supersampled from its
    outline at `scale` px a point (cached in 2% steps). Returns (premultiplied RGBA, scale, tip
    offset in px)."""
    scale = round(scale * 50) / 50
    if scale in _CURSORS:
        return _CURSORS[scale]
    from PIL import Image, ImageDraw, ImageFilter
    ss, tip = 4, 3.0 * scale
    arrow = [(0, 0), (0, 16.2), (3.9, 12.5), (6.4, 18.3), (8.9, 17.2), (6.5, 11.6), (11.6, 11.6)]
    size = int(26 * scale)
    big = size * ss

    def poly(grow, dy=0.0):
        cx, cy = 4.5, 11.0
        out = []
        for x, y in arrow:
            dx, dyy = x - cx, y - cy
            d = math.hypot(dx, dyy) or 1
            out.append(((x + dx / d * grow) * scale * ss + tip * ss, (y + dyy / d * grow + dy) * scale * ss + tip * ss))
        return out

    shadow = Image.new("L", (big, big), 0)
    ImageDraw.Draw(shadow).polygon(poly(1.3, dy=1.0), fill=120)
    shadow = shadow.filter(ImageFilter.GaussianBlur(1.5 * scale * ss))
    img = Image.new("RGBA", (big, big), (0, 0, 0, 0))
    img.putalpha(shadow)
    d = ImageDraw.Draw(img)
    d.polygon(poly(1.25), fill=(255, 255, 255, 255))
    d.polygon(poly(0.0), fill=(0, 0, 0, 255))
    img = img.resize((size, size), Image.Resampling.LANCZOS)
    a = np.asarray(img, dtype=np.float32) / 255.0
    _CURSORS[scale] = (np.dstack([a[..., :3] * a[..., 3:4], a[..., 3]]), scale, tip)
    return _CURSORS[scale]


def draw_cursor(out, M, p, pressed, opacity):
    if opacity <= 0.001:
        return
    # The pointer is the size macOS draws it beside this window at this zoom; a press nudges it.
    want = M[0, 0] * 2 * (0.93 if pressed else 1.0)
    sprite, scale, tip = cursor_sprite(want)
    s = want / scale
    x = M[0, 0] * p[0] * 2 + M[0, 2]
    y = M[1, 1] * p[1] * 2 + M[1, 2]
    h, w = sprite.shape[:2]
    x0, y0 = int(math.floor(x - tip * s)) - 2, int(math.floor(y - tip * s)) - 2
    x1, y1 = x0 + int(w * s) + 6, y0 + int(h * s) + 6
    x0c, y0c, x1c, y1c = max(x0, 0), max(y0, 0), min(x1, W), min(y1, H)
    if x1c <= x0c or y1c <= y0c:
        return
    m = np.array([[s, 0, x - tip * s - x0c], [0, s, y - tip * s - y0c]], np.float32)
    warped = cv2.warpAffine(sprite, m, (x1c - x0c, y1c - y0c), flags=cv2.INTER_LINEAR, borderValue=0)
    a = warped[..., 3:4] * opacity
    region = out[y0c:y1c, x0c:x1c]
    region[:] = region * (1 - a) + warped[..., :3] * opacity


# ── Frames ───────────────────────────────────────────────────────────────────────────────────

class Renderer:
    def __init__(self, out_dir, edit):
        self.out_dir = out_dir
        self.edit = edit
        self.shots = {c.shot: load_shot(out_dir, c.shot) for c in edit.clips if c.shot}
        self.readers = {}

    def frame_of(self, ci, clip, t_clip):
        """Clip `ci` composited alone at clip time t_clip (seconds), onto a fresh background."""
        out = look.background().copy()
        if clip.draw is not None:
            clip.draw(out, t_clip)
            return out
        meta = self.shots[clip.shot]
        k = min(meta["frames"] - 1, clip.src_in + int(round(t_clip * FPS)))
        reader = self.readers.get(ci)
        if reader is None or reader.k > k + 1:
            if reader:
                reader.close()
            fw, fh = meta["size"][0] * 2, meta["size"][1] * 2
            reader = self.readers[ci] = Reader(meta["video"], (fw, fh), start=k)
        frame = reader.read(k)
        look.put_lights(frame)
        fh, fw = frame.shape[:2]
        M = camera(clip, t_clip, fw, fh)
        look.composite_window(out, frame, M)
        px, py, pressed = meta["pointer"][min(k, len(meta["pointer"]) - 1)]
        draw_cursor(out, M, (px, py), pressed, clip.cursor_opacity(t_clip))
        if clip.caption:
            title, sub = clip.caption
            u_in = smootherstep((t_clip - clip.caption_in) / 0.45)
            u_out = smootherstep((clip.duration - clip.caption_out - t_clip) / 0.45)
            u = min(u_in, u_out)
            if u > 0.001:
                sprite, _ = look.caption_card(title, sub)
                look.blit(out, sprite, W / 2, edits.CAPTION_Y, opacity=u, dy=(1 - u) * 14)
        return out

    def render(self, n):
        """Output frame n."""
        layers = []
        for ci, (start, clip) in enumerate(self.edit.timeline()):
            t = (n - start) / FPS
            if -1e-9 <= t < clip.duration + 1e-9:
                layers.append((ci, clip, t))
        if not layers:
            return look.background().copy()
        out = None
        for ci, clip, t in layers:
            img = self.frame_of(ci, clip, t)
            a = clip.opacity(t)
            out = img if out is None else out * (1 - a) + img * a
        return out


def render_chunk(args):
    out_dir, edit_name, a, b, path, crf = args
    os.environ["RELEASE_VIDEO_OUT"] = out_dir
    edit = edits.EDITS[edit_name]
    r = Renderer(out_dir, edit)
    enc = subprocess.Popen(
        ["ffmpeg", "-loglevel", "error", "-y", "-f", "rawvideo", "-pix_fmt", "rgb24", "-s", f"{W}x{H}",
         "-framerate", str(FPS), "-i", "-", "-c:v", "libx264", "-preset", "slow", "-crf", str(crf),
         "-tune", "film", "-x264-params", "aq-mode=3:keyint=240:min-keyint=1:scenecut=0:open-gop=0",
         "-pix_fmt", "yuv420p", "-colorspace", "bt709", "-color_primaries", "bt709", "-color_trc", "bt709",
         "-color_range", "tv", "-r", str(FPS), "-fps_mode", "cfr", path], stdin=subprocess.PIPE)
    # A fixed half-step dither keeps the dark gradients from banding in 8 bits. It is the same
    # every frame, so a frame that doesn't change encodes (and verifies) as unchanged.
    dither = np.random.default_rng(1234).uniform(-0.5, 0.5, size=(H, W, 1)).astype(np.float32)
    for n in range(a, b):
        img = r.render(n)
        img = img * 255.0 + dither
        enc.stdin.write(np.clip(img + 0.5, 0, 255).astype(np.uint8).tobytes())
    enc.stdin.close()
    enc.wait()
    for rd in r.readers.values():
        rd.close()
    return path


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("out_dir")
    ap.add_argument("--edit", default="full")
    ap.add_argument("--jobs", type=int, default=max(1, (os.cpu_count() or 4) - 2))
    ap.add_argument("--frames", default=None, help="A:B, a part of the timeline")
    ap.add_argument("--out", default=None)
    ap.add_argument("--crf", type=int, default=14)
    ap.add_argument("--still", type=int, default=None, help="write one frame as PNG and stop")
    args = ap.parse_args()
    out_dir = os.path.abspath(args.out_dir)
    os.environ["RELEASE_VIDEO_OUT"] = out_dir  # edit.py reads the shots' marks from here
    edit = edits.EDITS[args.edit]
    total = edit.total_frames()
    if args.still is not None:
        img = Renderer(out_dir, edit).render(args.still)
        path = args.out or os.path.join(out_dir, f"still-{args.edit}-{args.still}.png")
        cv2.imwrite(path, cv2.cvtColor(np.clip(img * 255 + 0.5, 0, 255).astype(np.uint8), cv2.COLOR_RGB2BGR))
        print(path)
        return
    a, b = (0, total) if not args.frames else map(int, args.frames.split(":"))
    out = args.out or os.path.join(out_dir, f"{args.edit}.mp4")
    parts_dir = os.path.join(out_dir, "parts")
    os.makedirs(parts_dir, exist_ok=True)
    # Chunks of whole seconds (multiples of the 240-frame GOP).
    step = max(240, ((b - a) // (args.jobs * 2) // 240 + 1) * 240)
    jobs = [(out_dir, args.edit, s, min(b, s + step), os.path.join(parts_dir, f"{args.edit}-{s:06d}.mp4"), args.crf)
            for s in range(a, b, step)]
    t0 = time.time()
    print(f"{args.edit}: {b - a} frames ({(b - a) / FPS:.2f} s) in {len(jobs)} chunks on {args.jobs} workers", flush=True)
    with ProcessPoolExecutor(args.jobs) as pool:
        parts = list(pool.map(render_chunk, jobs))
    lst = os.path.join(parts_dir, f"{args.edit}.txt")
    with open(lst, "w") as f:
        f.writelines(f"file '{p}'\n" for p in parts)
    subprocess.run(["ffmpeg", "-loglevel", "error", "-y", "-f", "concat", "-safe", "0", "-i", lst,
                    "-c", "copy", "-movflags", "+faststart", "-video_track_timescale", str(FPS * 100), out], check=True)
    print(f"wrote {out} in {time.time() - t0:.0f} s", flush=True)


if __name__ == "__main__":
    main()
