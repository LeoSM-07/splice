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
import multiprocessing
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
import progress  # noqa: E402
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
        # Accurate input seeking: decoding starts at the keyframe before and drops what precedes
        # frame `start` (its timestamp is start/FPS; a quarter frame earlier is unambiguous).
        seek = ["-ss", f"{max(0.0, (start - 0.25) / FPS):.6f}"] if start else []
        self.proc = subprocess.Popen(
            ["ffmpeg", "-loglevel", "error", *seek, "-i", path, "-fps_mode", "passthrough",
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


# ── Pointer ──────────────────────────────────────────────────────────────────────────────

_CURSOR_ART = {}
_CURSOR_SIZED = {}


def cursor_art(kind):
    """macOS's own cursor artwork (export-cursors.swift): premultiplied RGBA at its export
    scale, with its size and hotspot in points."""
    if kind not in _CURSOR_ART:
        d = os.path.join(edits.LIBRARY, "cursors")
        with open(os.path.join(d, "cursors.json")) as f:
            meta = json.load(f)[kind]
        img = cv2.imread(os.path.join(d, f"cursor-{kind}.png"), cv2.IMREAD_UNCHANGED).astype(np.float32) / 255.0
        rgba = cv2.cvtColor(img, cv2.COLOR_BGRA2RGBA)
        rgba[..., :3] *= rgba[..., 3:4]
        _CURSOR_ART[kind] = (rgba, meta)
    return _CURSOR_ART[kind]


def cursor_sprite(kind, unit):
    """The cursor area-averaged to `unit` output px a point (cached in 1% steps): a pointer is
    the same size beside the window as on a Mac, whatever the camera does."""
    q = round(unit * 100) / 100
    key = (kind, q)
    if key not in _CURSOR_SIZED:
        rgba, meta = cursor_art(kind)
        f = q / meta["scale"]
        w, h = max(1, round(rgba.shape[1] * f)), max(1, round(rgba.shape[0] * f))
        _CURSOR_SIZED[key] = (cv2.resize(rgba, (w, h), interpolation=cv2.INTER_AREA), (w / rgba.shape[1]) * meta["scale"], meta)
    return _CURSOR_SIZED[key]


def draw_cursor(out, M, p, kind, opacity, ox=0, oy=0):
    """The cursor with its hotspot at app point p (points). `out` may be a part of the frame
    whose top-left sits at (ox, oy)."""
    if opacity <= 0.001:
        return
    unit = M[0, 0] * 2
    sprite, px_per_pt, meta = cursor_sprite(kind, unit)
    x = M[0, 0] * p[0] * 2 + M[0, 2] - meta["hotX"] * px_per_pt - ox
    y = M[1, 1] * p[1] * 2 + M[1, 2] - meta["hotY"] * px_per_pt - oy
    h, w = sprite.shape[:2]
    s = unit / px_per_pt
    OH, OW = out.shape[:2]
    X0, Y0 = max(0, int(math.floor(x)) - 2), max(0, int(math.floor(y)) - 2)
    X1, Y1 = min(OW, int(math.ceil(x + w * s)) + 3), min(OH, int(math.ceil(y + h * s)) + 3)
    if X1 <= X0 or Y1 <= Y0:
        return
    m = np.array([[s, 0, x - X0 + 0.5 * s - 0.5], [0, s, y - Y0 + 0.5 * s - 0.5]], np.float32)
    warped = cv2.warpAffine(sprite, m, (X1 - X0, Y1 - Y0), flags=cv2.INTER_LINEAR, borderValue=0)
    a = warped[..., 3:4] * opacity
    region = out[Y0:Y1, X0:X1]
    region[:] = region * (1 - a) + warped[..., :3] * opacity


def pointer_at(meta, fk):
    """The pointer at fractional frame fk: position interpolated between captured frames."""
    ptr = meta["pointer"]
    k0 = int(math.floor(fk))
    k0 = max(0, min(k0, len(ptr) - 1))
    k1 = min(k0 + 1, len(ptr) - 1)
    u = min(max(fk - k0, 0.0), 1.0)
    a, b = ptr[k0], ptr[k1]
    return (a[0] + (b[0] - a[0]) * u, a[1] + (b[1] - a[1]) * u), a[3] if len(a) > 3 else "arrow"


# ── Frames ───────────────────────────────────────────────────────────────────────────────────

SHUTTER = 0.5        # 180°: each frame sees half the time to the next
BLUR_PX = 1.0        # motion under this (output px across the shutter) is drawn sharp


class Renderer:
    def __init__(self, out_dir, edit):
        self.out_dir = out_dir
        self.edit = edit
        self.shots = {c.shot: load_shot(out_dir, c.shot) for c in edit.clips if c.shot}
        self.readers = {}

    def app_frame(self, ci, clip, k):
        meta = self.shots[clip.shot]
        reader = self.readers.get(ci)
        if reader is None or reader.k > k + 1:
            if reader:
                reader.close()
            reader = self.readers[ci] = Reader(meta["video"], (meta["size"][0] * 2, meta["size"][1] * 2), start=k)
        frame = reader.read(k)
        return look.put_lights(frame)

    def frame_of(self, ci, clip, t):
        """Clip `ci` composited alone at clip time t (seconds), onto a fresh background.

        The app frame is the captured one for this instant, always sharp. The camera and the
        pointer are sampled across a 180° shutter, and only when they move more than a pixel
        in it are they drawn several times and averaged: a little motion blur on fast moves,
        none at rest."""
        if clip.draw is not None:
            out = look.background().copy()
            clip.draw(out, t)
            return out
        meta = self.shots[clip.shot]
        k = min(meta["frames"] - 1, clip.src_in + int(round(t * FPS)))
        frame = self.app_frame(ci, clip, k)
        fh, fw = frame.shape[:2]
        dt = SHUTTER / FPS
        Ma, Mb = camera(clip, t - dt / 2, fw, fh), camera(clip, t + dt / 2, fw, fh)
        corners = lambda M: np.array([M[0, 2], M[1, 2], M[0, 2] + M[0, 0] * fw, M[1, 2] + M[1, 1] * fh])  # noqa: E731
        cam_px = float(np.abs(corners(Ma) - corners(Mb)).max())
        n_cam = 1 if cam_px < BLUR_PX else min(4, 1 + int(math.ceil(cam_px / BLUR_PX)))
        times = [t] if n_cam == 1 else [t + dt * (i / (n_cam - 1) - 0.5) for i in range(n_cam)]
        acc = None
        for ts in times:
            out = look.background().copy()
            M = camera(clip, ts, fw, fh)
            look.composite_window(out, frame, M)
            self.draw_pointer(out, M, meta, clip, k + (ts - t) * FPS, t)
            acc = out if acc is None else acc + out
        out = acc / len(times)
        self.draw_captions(out, clip, t)
        return out

    def draw_pointer(self, out, M, meta, clip, fk, t):
        op = clip.cursor_opacity(t)
        (pa, kind), (pb, _) = pointer_at(meta, fk - SHUTTER / 2), pointer_at(meta, fk + SHUTTER / 2)
        px = math.hypot(pa[0] - pb[0], pa[1] - pb[1]) * M[0, 0] * 2
        n = 1 if px < BLUR_PX else min(6, 1 + int(math.ceil(px / BLUR_PX)))
        if n == 1:
            draw_cursor(out, M, pointer_at(meta, fk)[0], kind, op)
            return
        # The pointer's blur: the same cursor along its path across the shutter, averaged, in
        # the patch of the frame it sweeps.
        unit = M[0, 0] * 2
        xs = [M[0, 0] * q[0] * 2 + M[0, 2] for q in (pa, pb)]
        ys = [M[1, 1] * q[1] * 2 + M[1, 2] for q in (pa, pb)]
        X0, Y0 = max(0, int(min(xs) - 40 * unit)), max(0, int(min(ys) - 40 * unit))
        X1, Y1 = min(W, int(max(xs) + 40 * unit)), min(H, int(max(ys) + 40 * unit))
        if X1 <= X0 or Y1 <= Y0:
            return
        base = out[Y0:Y1, X0:X1].copy()
        acc = np.zeros_like(base)
        for i in range(n):
            layer = base.copy()
            draw_cursor(layer, M, pointer_at(meta, fk + SHUTTER * (i / (n - 1) - 0.5))[0], kind, op, X0, Y0)
            acc += layer
        out[Y0:Y1, X0:X1] = acc / n

    def draw_captions(self, out, clip, t):
        for c in clip.captions:
            u_in = smootherstep((t - c[0]) / 0.3)
            u_out = smootherstep((c[1] - t) / 0.3)
            u = min(u_in, u_out)
            if u > 0.001:
                sprite, _ = look.caption_card(c[2], c[3])
                look.blit(out, sprite, W / 2, edits.CAPTION_Y, opacity=u, dy=(1 - u) * 12)

    def render(self, n):
        """Output frame n."""
        out = None
        for ci, (start, clip) in enumerate(self.edit.timeline()):
            t = (n - start) / FPS
            if -1e-9 <= t < clip.duration + 1e-9:
                img = self.frame_of(ci, clip, t)
                a = clip.opacity(t)
                out = img if out is None else out * (1 - a) + img * a
        return look.background().copy() if out is None else out


def render_chunk(args):
    out_dir, edit_name, a, b, path, crf, done, done_lock = args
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
        with done_lock:
            done.value += 1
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
    ap.add_argument("--library", default=None, help="fetch-library.py's directory (default: OUT_DIR/../library)")
    args = ap.parse_args()
    out_dir = os.path.abspath(args.out_dir)
    os.environ["RELEASE_VIDEO_OUT"] = out_dir  # edit.py reads the shots' marks from here
    library = os.path.abspath(args.library or os.path.join(os.path.dirname(out_dir), "library"))
    os.environ["RELEASE_VIDEO_LIBRARY"] = edits.LIBRARY = library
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
    t0 = time.time()
    print(f"{args.edit}: {b - a} frames ({(b - a) / FPS:.2f} s) in "
          f"{len(range(a, b, step))} chunks on {args.jobs} workers", flush=True)
    bar = progress.Bar(f"composing {args.edit}", b - a)
    with multiprocessing.Manager() as manager:
        done, done_lock = manager.Value("i", 0), manager.Lock()
        jobs = [(out_dir, args.edit, s, min(b, s + step), os.path.join(parts_dir, f"{args.edit}-{s:06d}.mp4"),
                 args.crf, done, done_lock) for s in range(a, b, step)]
        with ProcessPoolExecutor(args.jobs) as pool:
            futs = [pool.submit(render_chunk, job) for job in jobs]
            while True:
                bar.update(done.value, f"{len(jobs)} chunks, {args.jobs} workers")
                if all(f.done() for f in futs):
                    break
                time.sleep(0.1)
            parts = [f.result() for f in futs]
    bar.close("encoding")
    lst = os.path.join(parts_dir, f"{args.edit}.txt")
    with open(lst, "w") as f:
        f.writelines(f"file '{p}'\n" for p in parts)
    subprocess.run(["ffmpeg", "-loglevel", "error", "-y", "-f", "concat", "-safe", "0", "-i", lst,
                    "-c", "copy", "-movflags", "+faststart", "-video_track_timescale", str(FPS * 100), out], check=True)
    print(f"wrote {out} in {time.time() - t0:.0f} s", flush=True)


if __name__ == "__main__":
    main()
