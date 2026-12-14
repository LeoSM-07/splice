#!/usr/bin/env python3
"""Checks a rendered video: 120 fps constant frame rate, every frame present, no frozen runs.

    python3 scripts/release-video/verify.py VIDEO.mp4 [--holds A:B,...]

- ffprobe: r_frame_rate and avg_frame_rate are both 120/1, the decoded frame count equals
  duration x 120, and every packet's timestamp is exactly one frame after the last (a
  duplicated or dropped frame would show as a 0 or 2-frame step);
- frozen runs: consecutive decoded frames are hashed and runs of identical frames are listed.
  The edit's camera keeps moving through every shot, so a run longer than --max-run frames
  (default 6) outside the --holds ranges is reported as a failure.
"""
import argparse
import hashlib
import json
import os
import subprocess
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import progress  # noqa: E402


def probe(path):
    out = subprocess.run(["ffprobe", "-v", "error", "-select_streams", "v:0", "-count_frames",
                          "-show_entries", "stream=codec_name,profile,pix_fmt,width,height,r_frame_rate,"
                          "avg_frame_rate,nb_read_frames,nb_frames,duration,time_base,field_order",
                          "-show_entries", "format=duration,bit_rate,size", "-of", "json", path],
                         capture_output=True, text=True, check=True).stdout
    return json.loads(out)


def packet_steps(path):
    out = subprocess.run(["ffprobe", "-v", "error", "-select_streams", "v:0", "-show_entries",
                          "packet=pts", "-of", "csv=p=0", path], capture_output=True, text=True, check=True).stdout
    pts = sorted(int(x) for x in out.split() if x.strip().lstrip("-").isdigit())
    return [b - a for a, b in zip(pts, pts[1:])]


def frame_hashes(path, bar=None):
    p = subprocess.Popen(["ffmpeg", "-loglevel", "error", "-i", path, "-f", "framemd5", "-"],
                         stdout=subprocess.PIPE, text=True)
    hashes = []
    for line in p.stdout:
        if line.startswith("#"):
            continue
        hashes.append(line.rsplit(",", 1)[-1].strip())
        if bar is not None and len(hashes) % 12 == 0:
            bar.update(len(hashes))
    p.wait()
    if bar is not None:
        bar.update(len(hashes))
    return hashes


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("video")
    ap.add_argument("--max-run", type=int, default=6)
    ap.add_argument("--holds", default="", help="frame ranges A:B where stillness is intended")
    args = ap.parse_args()
    ok = True
    info = probe(args.video)
    st = info["streams"][0]
    fmt = info["format"]
    print(json.dumps({**st, "format": fmt}, indent=1))
    n = int(st["nb_read_frames"])
    dur = float(fmt["duration"])
    if st["r_frame_rate"] != "120/1" or st["avg_frame_rate"] != "120/1":
        print(f"FAIL frame rate r={st['r_frame_rate']} avg={st['avg_frame_rate']}")
        ok = False
    if abs(n - dur * 120) > 0.5:
        print(f"FAIL {n} frames but duration {dur} s x 120 = {dur * 120:.1f}")
        ok = False
    steps = packet_steps(args.video)
    tb = st["time_base"].split("/")
    one = int(tb[1]) // (120 * int(tb[0]))
    bad = [s for s in steps if s != one]
    print(f"packets: {len(steps) + 1}, timestamp step {one} ticks; irregular steps: {len(bad)}")
    if bad:
        ok = False
    bar = progress.Bar("verifying frames", n)
    hashes = frame_hashes(args.video, bar)
    bar.close("hashed")
    holds = [tuple(map(int, r.split(":"))) for r in args.holds.split(",") if r]
    runs, i = [], 0
    while i < len(hashes):
        j = i
        while j + 1 < len(hashes) and hashes[j + 1] == hashes[i]:
            j += 1
        if j > i:
            runs.append((i, j - i + 1))
        i = j + 1
    long = [(a, l) for a, l in runs if l > args.max_run and not any(h0 <= a and a + l <= h1 for h0, h1 in holds)]
    print(f"decoded frames: {len(hashes)}; runs of identical frames: {len(runs)} "
          f"(longest {max((l for _, l in runs), default=1)}); over {args.max_run} outside holds: {long[:20]}")
    if long:
        ok = False
    print("OK" if ok else "FAILED")
    sys.exit(0 if ok else 1)


if __name__ == "__main__":
    main()
