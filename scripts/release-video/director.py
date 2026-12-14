#!/usr/bin/env python3
"""Captures the release video's shots from the real app, frame-exact at 120 fps.

    python3 scripts/release-video/director.py OUT_DIR [SHOT ...]

Each shot (shots.py) is a headless Splice scene plus a list of steps: pointer moves to
elements, clicks, keys, typing, scrolling and waits. For every shot this:

1. resolves each move's target element to a point, step by step: Splice runs headlessly with
   the steps before it (already resolved) and writes its element tree at the moment the move
   ends (`--tree`), so popovers, pages and scroll positions are where that moment has them;
2. writes a Rune `--script` with one pointer move per frame along an eased path, presses and
   keys at exact frame times;
3. records the shot with Rune's headless recorder: `--video --fps 120 --settle`, which steps
   the virtual clock 1/120 s a frame and waits for the app's work before each frame, so springs,
   flights and reflows are captured exactly as the app animates them;
4. saves the pointer's per-frame path (OUT_DIR/capture/SHOT.json) for compose.py to draw the
   cursor along.

Needs a debug build (`cargo build`) and the demo server (`demo-jellyfin.py`) running.
"""
import hashlib
import json
import math
import os
import shutil
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
REPO = os.path.abspath(os.path.join(HERE, "..", ".."))
sys.path.insert(0, HERE)
import progress  # noqa: E402
import shots  # noqa: E402

FPS = 120
FRAME_MARK = "splice-capture: frame "
SERVER = os.environ.get("SPLICE_TEST_SERVER", "http://127.0.0.1:18197")
BIN = os.environ.get("SPLICE_BIN", os.path.join(REPO, "target", "debug", "splice"))


def frame_t(k):
    """Script time of frame k's input: a quarter frame early, so it lands before that frame."""
    return max(0.0, (k - 0.25) / FPS)


def smootherstep(x):
    x = min(max(x, 0.0), 1.0)
    return x * x * x * (x * (x * 6 - 15) + 10)


class _Done:
    def __init__(self, returncode, stderr):
        self.returncode, self.stderr = returncode, stderr


def run(shot, script, out_dir, extra, label, bar=None):
    """Runs Splice headlessly on `shot`'s scene with `script` and Rune flags `extra`.

    With a `bar`, the app's per-frame lines (`splice-capture: frame K`) advance it while the
    take records."""
    home = os.path.join(out_dir, "home", f"{shot.name}-{label}")
    shutil.rmtree(home, ignore_errors=True)
    os.makedirs(home)
    path = os.path.join(out_dir, "scripts", f"{shot.name}-{label}.json")
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "w") as f:
        json.dump(script, f)
    env = dict(os.environ, SPLICE_HOME=home, SPLICE_TEST_SERVER=SERVER, SPLICE_CAPTURE="1",
               RUNE_PERF_WARN="0", **shot.env)
    cmd = [BIN, "--scene", shot.scene, "--size", f"{shot.size[0]}x{shot.size[1]}", "--settle",
           "--script", path, *extra]
    if bar is None:
        r = subprocess.run(cmd, env=env, capture_output=True, text=True)
        if r.returncode != 0:
            sys.exit(f"{shot.name}: splice failed ({r.returncode}):\n{r.stderr[-3000:]}")
        return _Done(r.returncode, r.stderr + r.stdout)
    # Streamed: count the app's capture-frame lines for the progress bar, keep the rest.
    proc = subprocess.Popen(cmd, env=env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                            text=True, bufsize=1)
    kept = []
    for line in proc.stdout:
        if line.startswith(FRAME_MARK):
            try:
                bar.update(int(line[len(FRAME_MARK):].strip()) + 1)
            except ValueError:
                pass
        else:
            kept.append(line.rstrip("\n"))
    rc = proc.wait()
    stderr = "\n".join(kept)
    if rc != 0:
        bar.close()
        sys.exit(f"{shot.name}: splice failed ({rc}):\n{stderr[-3000:]}")
    return _Done(rc, stderr)


def elements(tree_path):
    with open(tree_path) as f:
        return json.load(f)["elements"]


def find(els, target):
    """The element for a Target: its key (exact), optionally under an ancestor whose key
    contains `within` (the path names every keyed ancestor)."""
    hits = [e for e in els if e.get("key") == target.key
            and (target.within is None or target.within.replace("/", "%2F") in e.get("path", ""))]
    hits = [e for e in hits if e["rect"][2] > 0 and e["rect"][3] > 0]
    if not hits:
        keys = sorted({e.get("key") for e in els if e.get("key") and target.key.split("/")[0] in e.get("key")})
        sys.exit(f"no element {target.key!r} (within {target.within!r}); similar: {keys[:30]}")
    if len(hits) > 1 and target.within is None:
        print(f"  note: {len(hits)} elements keyed {target.key!r}; using the first", flush=True)
    return hits[0]


def resolve_point(shot, events, t, target, out_dir, cache):
    """Where `target` is at time t, given the events before it, and the element's box (points)."""
    if isinstance(target, tuple):
        return target, None
    key = hashlib.sha1(json.dumps([shot.scene, shot.size, shot.env, events, round(t, 4)]).encode()).hexdigest()[:16]
    tree = os.path.join(out_dir, "trees", f"{shot.name}-{key}.json")
    if key not in cache:
        if not os.path.exists(tree):
            os.makedirs(os.path.dirname(tree), exist_ok=True)
            run(shot, events, out_dir, ["--at", f"{t:.5f}", "--tree", tree], "resolve")
        cache[key] = elements(tree)
    e = find(cache[key], target)
    x, y, w, h = e["rect"]
    return (x + w * target.ax + target.dx, y + h * target.ay + target.dy), (x, y, w, h)


def direct(shot, out_dir):
    """Turns a shot's steps into a frame-exact script and the pointer's per-frame path."""
    events, cache = [], {}
    pointer = []                     # per frame: [x, y, pressed, cursor]
    marks = {}
    k = 0                            # current frame
    pos = shot.pointer
    pressed_until = -1
    # The cursor macOS would show: the target's own (the hand over something clickable, the
    # I-beam over a text field) while the pointer is inside the box it was sent to, else the
    # arrow. `box` is that box; a click that replaces the page under it ends it.
    box, box_cursor = None, "arrow"
    events.append({"t": 0.0, "type": "move", "x": pos[0], "y": pos[1]})

    def cursor_at(p):
        if box and box[0] <= p[0] <= box[0] + box[2] and box[1] <= p[1] <= box[1] + box[3]:
            return box_cursor
        return "arrow"

    def push(p):
        pointer.append([round(p[0], 3), round(p[1], 3), k < pressed_until, cursor_at(p)])

    def hold_to(k_end):
        nonlocal k
        while k < k_end:
            push(pos)
            k += 1

    for step in shot.steps:
        kind = step[0]
        if kind == "wait":
            hold_to(k + round(step[1] * FPS))
        elif kind == "mark":
            marks[step[1]] = k
        elif kind == "move":
            _, target, dur, arc = step
            n = max(1, round(dur * FPS))
            dest, rect = resolve_point(shot, list(events), (k + n) / FPS, target, out_dir, cache)
            if rect is not None:
                box, box_cursor = rect, target.cursor
            else:
                box = None
            p0 = pos
            dx, dy = dest[0] - p0[0], dest[1] - p0[1]
            dist = math.hypot(dx, dy)
            nx, ny = (-dy / dist, dx / dist) if dist > 0 else (0, 0)
            for i in range(1, n + 1):
                s = smootherstep(i / n)
                bend = arc * dist * math.sin(math.pi * s)
                p = (p0[0] + dx * s + nx * bend, p0[1] + dy * s + ny * bend)
                events.append({"t": frame_t(k + 1), "type": "move", "x": round(p[0], 3), "y": round(p[1], 3)})
                push(pos)
                pos = p
                k += 1
            pos = dest
        elif kind == "click":
            _, hold, leaves = step
            hold = round(hold * FPS)
            events.append({"t": frame_t(k), "type": "down", "x": pos[0], "y": pos[1]})
            events.append({"t": frame_t(k + hold), "type": "up", "x": pos[0], "y": pos[1]})
            pressed_until = k + hold
            hold_to(k + hold)
            if leaves:
                box = None
        elif kind == "key":
            _, name, mods = step
            events.append({"t": frame_t(k), "type": "key", "name": name, **mods})
            hold_to(k + 1)
        elif kind == "type":
            _, text, every = step
            events.append({"t": frame_t(k), "type": "type", "text": text, "every": every})
            hold_to(k + round(len(text) * every * FPS) + 1)
        elif kind == "scroll":
            _, dy, dur = step
            n = max(1, round(dur * FPS))
            done = 0.0
            for i in range(1, n + 1):
                want = dy * smootherstep(i / n)
                # Rune's wheel deltas follow the content: negative moves the page up (scrolls down).
                events.append({"t": frame_t(k + 1), "type": "wheel", "x": pos[0], "y": pos[1],
                               "dx": 0, "dy": -round(want - done, 4), "precise": True})
                done = want
                push(pos)
                k += 1
        else:
            sys.exit(f"{shot.name}: unknown step {step!r}")
    push(pos)
    return events, pointer, marks, k + 1


def capture(shot, out_dir):
    print(f"{shot.name}: resolving targets", flush=True)
    events, pointer, marks, frames = direct(shot, out_dir)
    cap = os.path.join(out_dir, "capture")
    os.makedirs(cap, exist_ok=True)
    video = os.path.join(cap, f"{shot.name}.mp4")
    bar = progress.Bar(f"capturing {shot.name}", frames)
    r = run(shot, events, out_dir, ["--fps", str(FPS), "--frames", str(frames), "--video", video, "--crf", "6"],
            "capture", bar=bar)
    wall = [l for l in r.stderr.splitlines() if "wall" in l or "timed out" in l]
    bar.close((wall[0].removeprefix("rune: ") if wall else ""))
    for l in wall[1:]:
        print("  " + l, flush=True)
    with open(os.path.join(cap, f"{shot.name}.json"), "w") as f:
        json.dump({"frames": frames, "fps": FPS, "size": shot.size, "scale": 2, "pointer": pointer, "marks": marks}, f)


def main():
    if len(sys.argv) < 2:
        sys.exit(__doc__)
    out_dir = os.path.abspath(sys.argv[1])
    names = sys.argv[2:] or [s.name for s in shots.SHOTS]
    for s in shots.SHOTS:
        if s.name in names:
            capture(s, out_dir)


if __name__ == "__main__":
    main()
