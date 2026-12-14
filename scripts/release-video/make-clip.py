#!/usr/bin/env python3
"""Makes the clip the demo server plays: five minutes of Severance artwork, 1920x1080 at 120 fps.

    python3 scripts/release-video/make-clip.py LIBRARY_DIR

A slow push-in on one picture every ten seconds with short dissolves between them: Severance's
4K backgrounds (TVmaze, TheTVDB) where the video shows the player full screen (in the intro
and just after it), the episode stills elsewhere, where they only appear as scrub thumbnails.
120 fps because the capture steps the player one frame per output frame (`capture.rs`), so
the picture moves as smoothly as the rest of the video. Writes LIBRARY_DIR/media/clip.mp4 with
a silent AAC track; delete media/ to have demo-jellyfin.py rebuild the HLS copy, trickplay
sheets and chapter images from a new clip. Needs numpy, OpenCV and ffmpeg.
"""
import json
import os
import subprocess
import sys
import urllib.parse
import urllib.request

import cv2
import numpy as np

W, H, FPS, SECONDS = 1920, 1080, 120, 300
SLOT = 10.0          # seconds a picture is up
DISSOLVE = 0.8
SHOW = "severance-2022"
TVMAZE = "https://api.tvmaze.com/singlesearch/shows?q=severance&embed=images"
CLEAN = "992687.jpg"


def fetch(url, dst):
    if not os.path.exists(dst):
        os.makedirs(os.path.dirname(dst), exist_ok=True)
        req = urllib.request.Request(url, headers={"User-Agent": "splice-release-video/1.0"})
        with urllib.request.urlopen(req, timeout=60) as r, open(dst + ".part", "wb") as f:
            f.write(r.read())
        os.replace(dst + ".part", dst)
    return dst


def local(lib, url):
    p = urllib.parse.urlparse(url)
    return os.path.join(lib, "images", p.netloc, p.path.lstrip("/"))


def cover(img, w, h):
    """`img` scaled to cover w x h, centred."""
    ih, iw = img.shape[:2]
    s = max(w / iw, h / ih)
    img = cv2.resize(img, (round(iw * s), round(ih * s)), interpolation=cv2.INTER_AREA if s < 1 else cv2.INTER_CUBIC)
    y, x = (img.shape[0] - h) // 2, (img.shape[1] - w) // 2
    return img[y:y + h, x:x + w]


def main():
    lib = os.path.abspath(sys.argv[1])
    with open(os.path.join(lib, "library.json")) as f:
        show = next(s for s in json.load(f)["shows"] if s["id"] == SHOW)
    meta = os.path.join(lib, "meta", "tvmaze-severance.json")
    if not os.path.exists(meta):
        fetch(TVMAZE, meta)
    with open(meta) as f:
        tv = json.load(f)
    backs = {i["resolutions"]["original"]["url"].rsplit("/", 1)[-1]: i["resolutions"]["original"]["url"]
             for i in tv["_embedded"]["images"] if i["type"] == "background"}
    # The two pictures without key-art lettering: TVmaze's green office and TheTVDB's file room.
    office = fetch(backs[CLEAN], local(lib, backs[CLEAN])) if CLEAN in backs else None
    room = local(lib, show["backdrop"]) if show.get("backdrop") else None
    big = {1: room, 2: office, 4: room, 5: office}
    stills = [local(lib, e["still"]) for e in show["episodes"] if e.get("still")]
    slots = int(SECONDS / SLOT)
    # The player is seen full screen from 0:21 (in the intro) and after Skip Intro (0:45):
    # those slots get the big, clean pictures; the rest cycle the stills, which only show as
    # scrub thumbnails.
    order, si = [], 0
    for k in range(slots):
        if big.get(k):
            order.append(big[k])
        else:
            order.append(stills[si % len(stills)])
            si += 1
    # A margin of 10% around the frame for the push-in.
    pics = [cover(cv2.imread(p), int(W * 1.1), int(H * 1.1)).astype(np.float32) for p in order]
    out = os.path.join(lib, "media", "clip.mp4")
    os.makedirs(os.path.dirname(out), exist_ok=True)
    enc = subprocess.Popen(
        ["ffmpeg", "-loglevel", "error", "-y", "-f", "rawvideo", "-pix_fmt", "bgr24", "-s", f"{W}x{H}",
         "-framerate", str(FPS), "-i", "-", "-f", "lavfi", "-i", f"anullsrc=r=48000:cl=stereo",
         "-t", str(SECONDS), "-map", "0:v", "-map", "1:a", "-c:v", "libx264", "-preset", "veryfast",
         "-crf", "18", "-g", str(FPS), "-pix_fmt", "yuv420p", "-c:a", "aac", "-b:a", "64k",
         "-movflags", "+faststart", out + ".part.mp4"], stdin=subprocess.PIPE)

    def frame_of(k, t):
        u = (t - k * SLOT) / SLOT                     # 0..1 across the slot (and a little past)
        z = 1.0 + 0.06 * u
        pic = pics[k % len(pics)]
        ph, pw = pic.shape[:2]
        drift = (k % 2 * 2 - 1) * 0.03 * u            # alternate a gentle pan left/right
        m = np.array([[z * W / pw * 1.1, 0, 0], [0, z * H / ph * 1.1, 0]], np.float32)
        m[0, 2] = W / 2 - (pw / 2 + drift * pw) * m[0, 0]
        m[1, 2] = H / 2 - (ph / 2) * m[1, 1]
        return cv2.warpAffine(pic, m, (W, H), flags=cv2.INTER_LINEAR)

    for n in range(SECONDS * FPS):
        t = n / FPS
        k = int(t // SLOT)
        img = frame_of(k, t)
        into = t - (k + 1) * SLOT + DISSOLVE
        if into > 0 and k + 1 < slots:
            a = into / DISSOLVE
            a = a * a * (3 - 2 * a)
            img = img * (1 - a) + frame_of(k + 1, t) * a
        enc.stdin.write(np.clip(img + 0.5, 0, 255).astype(np.uint8).tobytes())
        if n % (FPS * 30) == 0:
            print(f"  {t:.0f} s", flush=True)
    enc.stdin.close()
    if enc.wait() != 0:
        sys.exit("ffmpeg failed")
    os.replace(out + ".part.mp4", out)
    print(f"wrote {out}")


if __name__ == "__main__":
    main()
