#!/usr/bin/env python3
"""A tiny fake Jellyfin server for the web MVP and the iOS app: just enough endpoints and sample
data to sign in, browse Home, Movies/Shows, open a detail page, search, and play a test clip.

    python3 scripts/dev-jellyfin.py --port 18097 [--media DIR] [--bind 0.0.0.0]

Then in the app enter http://127.0.0.1:18097 and sign in with any username and password. Images
are a tiny placeholder; posters fall back to the app's BlurHash/grey placeholders. Not a Jellyfin
implementation: it answers only the routes the clients use.

Playback: with ffmpeg on PATH, the first start generates a five-minute test clip (a seconds
counter and a beeping tone, H.264/AAC in MP4) and an HLS copy of it with a WebVTT subtitle
rendition, under --media (default ~/Library/Caches/splice-dev-jellyfin). Every movie and episode
plays that clip (except The Zone of Interest, whose stream 404s). `PlaybackInfo` reads the client's DeviceProfile: the MP4 items direct play
(`/Videos/{id}/stream[.mp4]?static=true`, with HTTP ranges); the "MKV" ones (Blade Runner 2049
and every Andor episode) direct play only when the profile lists mkv (the desktop's mpv), and
otherwise get a `TranscodingUrl` to the HLS copy, as a real server's remux would. Playing /
Progress / Stopped reports are logged and move the items' resume points, so Continue Watching
and the progress bars follow along.
"""
import argparse
import base64
import json
import os
import re
import shutil
import subprocess
import sys
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import urlparse, parse_qs

# A 1×1 transparent PNG, sized by the client's layout anyway.
PNG = base64.b64decode(
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg=="
)

def item(id, kind, name, year=None, **extra):
    d = {
        "Id": id, "Type": kind, "Name": name, "ProductionYear": year,
        "ImageTags": {"Primary": f"{id}-tag"} if kind != "Episode" else {},
        "BackdropImageTags": [f"{id}-back"] if kind in ("Movie", "Series") else [],
        "UserData": {"Played": False, "IsFavorite": False, "PlaybackPositionTicks": 0},
        "CanDelete": False, "OriginalTitle": name,
    }
    d.update(extra)
    return d

MOVIES = [
    item("m1", "Movie", "Arrival", 2016, Overview="A linguist works with the military to communicate with alien lifeforms.", RunTimeTicks=69600000000, CommunityRating=7.9, OfficialRating="PG-13", Genres=["Drama", "Science Fiction"]),
    item("m2", "Movie", "Blade Runner 2049", 2017, Overview="A young blade runner discovers a secret that could plunge society into chaos.", RunTimeTicks=98400000000, CommunityRating=8.0, Genres=["Science Fiction", "Drama"]),
    item("m3", "Movie", "Dune", 2021, Overview="Paul Atreides travels to the most dangerous planet in the universe.", RunTimeTicks=93000000000, CommunityRating=8.0, Genres=["Science Fiction", "Adventure"]),
    item("m4", "Movie", "Past Lives", 2023, Overview="Two childhood friends reunite in New York decades later.", RunTimeTicks=63000000000, CommunityRating=7.8, Genres=["Romance", "Drama"]),
    item("m5", "Movie", "Aftersun", 2022, Overview="A father and daughter share a holiday in the 1990s.", RunTimeTicks=61200000000, Genres=["Drama"]),
    item("m6", "Movie", "Drive My Car", 2021, Overview="A theater director stages a play in Hiroshima.", RunTimeTicks=107400000000, Genres=["Drama"]),
    item("m7", "Movie", "Paterson", 2016, Overview="A bus driver writes poetry in Paterson, New Jersey.", RunTimeTicks=70800000000, Genres=["Drama", "Comedy"]),
    item("m8", "Movie", "First Cow", 2019, Overview="A cook and a Chinese immigrant start a business in the Oregon Territory.", RunTimeTicks=73200000000, Genres=["Western", "Drama"]),
    item("m9", "Movie", "Perfect Days", 2023, Overview="A Tokyo toilet cleaner takes pleasure in the everyday.", RunTimeTicks=74400000000, Genres=["Drama"]),
    item("m10", "Movie", "Decision to Leave", 2022, Overview="A detective investigates a death and falls for the widow.", RunTimeTicks=82800000000, Genres=["Mystery", "Romance"]),
    item("m11", "Movie", "Everything Everywhere All at Once", 2022, Overview="A laundromat owner is swept into a multiverse adventure.", RunTimeTicks=83400000000, Genres=["Action", "Comedy"]),
    item("m12", "Movie", "The Zone of Interest", 2023, Overview="A commandant's family builds a life beside Auschwitz.", RunTimeTicks=63000000000, Genres=["Drama", "History"]),
]

SERIES = [
    item("s1", "Series", "Severance", 2022, Status="Continuing", EndDate="2025-03-21T00:00:00.0000000Z",
         Overview="Office workers have their memories surgically divided between work and personal life.",
         Genres=["Drama", "Mystery"], ChildCount=2),
    item("s2", "Series", "The Bear", 2022, Status="Continuing",
         Overview="A chef returns home to run his family's sandwich shop.", Genres=["Drama", "Comedy"], ChildCount=3),
    item("s3", "Series", "Andor", 2022, Status="Ended", EndDate="2025-05-13T00:00:00.0000000Z",
         Overview="A thief becomes a rebel in the early days of the Rebellion.", Genres=["Drama", "Science Fiction"], ChildCount=2),
    item("s4", "Series", "Dark", 2017, Status="Ended", EndDate="2020-06-27T00:00:00.0000000Z",
         Overview="Four families search for a missing child in a German town.", Genres=["Mystery", "Science Fiction"], ChildCount=3),
    item("s5", "Series", "Station Eleven", 2021, Status="Ended", EndDate="2022-01-13T00:00:00.0000000Z",
         Overview="A flu pandemic ends the world as we know it.", Genres=["Drama", "Science Fiction"], ChildCount=1),
    item("s6", "Series", "Twin Peaks", 1990, Status="Ended", EndDate="2017-09-03T00:00:00.0000000Z",
         Overview="An FBI agent investigates a murder in a small town.", Genres=["Mystery", "Drama"], ChildCount=2),
]

SEASONS = {
    "s1": [("se1", "Season 1"), ("se2", "Season 2")],
    "s2": [("se3", "Season 1"), ("se4", "Season 2"), ("se5", "Season 3")],
    "s3": [("se6", "Season 1"), ("se7", "Season 2")],
    "s4": [("se8", "Season 1"), ("se9", "Season 2"), ("se10", "Season 3")],
    "s5": [("se11", "Season 1")],
    "s6": [("se12", "Season 1"), ("se13", "Season 2")],
}

EPISODE_TITLES = {
    "s1": ["Good News About Hell", "Half Loop", "In Perpetuity"],
    "s2": ["System", "Hands", "Brigade"],
    "s3": ["Kassa", "That Would Be Me", "Reckoning"],
    "s4": ["Secrets", "Lies", "Past and Present"],
    "s5": ["Wheel of Fire"],
    "s6": ["Pilot", "Traces to Nowhere"],
}

def episodes(series):
    out = []
    for season_index, (season_id, season_name) in enumerate(SEASONS[series], start=1):
        for number, title in enumerate(EPISODE_TITLES[series], start=1):
            ep = item(f"{series}-{season_index}-{number}", "Episode", title, 2022,
                      SeriesId=series, SeasonId=season_id, SeasonName=season_name,
                      ParentIndexNumber=season_index, IndexNumber=number,
                      Overview=f"{title} — a sample episode used by the web MVP fixture.",
                      RunTimeTicks=3000000000, CanDelete=True)
            ep["SeriesPrimaryImageTag"] = f"{series}-tag"
            out.append(ep)
    return out

ALL_EPISODES = {s["Id"]: episodes(s["Id"]) for s in SERIES}

def series_item(series_id):
    return next((s for s in SERIES if s["Id"] == series_id), None)

# ── Playback state: the resume points that reports move ────────────────────────────────────

CLIP_SECONDS = 300
CLIP_TICKS = CLIP_SECONDS * 10_000_000
# Trickplay: two resolutions so the client picks by display scale (~240 px x scale), sheets of
# 5x3 thumbnails every 10 s (15 per sheet, 30 thumbnails = 2 full sheets).
TRICKPLAY_WIDTHS = [(320, 180), (480, 270)]
TRICKPLAY_INTERVAL = 10
TRICKPLAY_TILE = (5, 3)
# Chapter markers every minute, with a thumbnail taken from the clip at its start.
CHAPTERS = [("Opening", 0), ("The Search", 60), ("The Arrival", 120), ("The Truth", 180), ("Finale", 240)]
# A file the server can't read: its stream 404s, so a client's error path can be tried.
BROKEN_ITEMS = {"m12"}
# Fake containers: these need a remux for AVPlayer (HLS); everything else is an MP4.
MKV_ITEMS = {"m2"} | {e["Id"] for e in ALL_EPISODES["s3"]}
LOCK = threading.Lock()
# item id -> (position ticks, played). Seeded with the two in-progress episodes the fixture
# always had, plus a movie, so Continue Watching has something to resume.
USERDATA = {
    ALL_EPISODES["s1"][0]["Id"]: (1_200_000_000, False),
    ALL_EPISODES["s2"][1]["Id"]: (2_400_000_000, False),
    "m1": (600_000_000, False),
}
# Most recently played first, as Continue Watching orders it.
ORDER = [ALL_EPISODES["s1"][0]["Id"], ALL_EPISODES["s2"][1]["Id"], "m1"]

def find(item_id):
    for x in MOVIES + SERIES:
        if x["Id"] == item_id:
            return x
    for eps in ALL_EPISODES.values():
        for e in eps:
            if e["Id"] == item_id:
                return e
    return None

def ud(x):
    """A copy of `x` with its UserData as the reports left it."""
    x = dict(x)
    with LOCK:
        pos, played = USERDATA.get(x["Id"], (0, False))
    total = x.get("RunTimeTicks") or CLIP_TICKS
    x["UserData"] = {"Played": played, "IsFavorite": False, "PlaybackPositionTicks": pos}
    if pos and total:
        x["UserData"]["PlayedPercentage"] = round(100.0 * pos / total, 1)
    return x

def uds(xs):
    return [ud(x) for x in xs]

def home(enable_resumable=True):
    """The three Home rows, shaped like a real server's.

    NextUp follows Jellyfin's `enableResumable` (default true): a show whose episode is in
    progress has that episode as its next-up episode, so it lands in both rows unless the
    client asks for `enableResumable=false` as jellyfin-web does.
    """
    with LOCK:
        ids = [i for i in ORDER if USERDATA.get(i, (0, False))[0] > 0 and not USERDATA[i][1]]
    resume = [ud(find(i)) for i in ids if find(i)]
    next_up = [ud(ALL_EPISODES["s3"][0])]
    if enable_resumable:
        first = ALL_EPISODES["s1"][0]["Id"]
        next_up.insert(0, ud(find(first)))
    latest = [{"Items": uds(MOVIES[:6] + SERIES[:2])}]
    return resume, next_up, latest

def reported(path, body):
    """Playing / Progress / Stopped: log it and move the item's resume point."""
    item_id = body.get("ItemId")
    ticks = int(body.get("PositionTicks") or 0)
    print(f"report {path.rsplit('/', 1)[-1] if path != '/Sessions/Playing' else 'Playing'} item={item_id} "
          f"pos={ticks / 1e7:.1f}s event={body.get('EventName', '')} paused={body.get('IsPaused')} "
          f"method={body.get('PlayMethod', '')} session={body.get('PlaySessionId')}", flush=True)
    x = find(item_id) if item_id else None
    if not x:
        return
    # Every item plays the same clip, so "watched" is judged against the clip's length.
    total = CLIP_TICKS
    with LOCK:
        if path.endswith("Stopped"):
            # Jellyfin's defaults: past 90% is watched, under 5% isn't a resume point.
            if ticks >= 0.9 * total:
                USERDATA[item_id] = (0, True)
            elif ticks < 0.05 * total:
                USERDATA[item_id] = (0, USERDATA.get(item_id, (0, False))[1])
            else:
                USERDATA[item_id] = (ticks, False)
        else:
            USERDATA[item_id] = (ticks, False)
        if item_id in ORDER:
            ORDER.remove(item_id)
        ORDER.insert(0, item_id)

# ── Test media ─────────────────────────────────────────────────────────────────────────────

MEDIA = None  # --media, set at startup

def make_media(media):
    """The test clip, its HLS copy and a WebVTT rendition, made once with ffmpeg."""
    hls = os.path.join(media, "hls")
    os.makedirs(hls, exist_ok=True)
    clip = os.path.join(media, "clip.mp4")
    if not os.path.exists(clip):
        if not shutil.which("ffmpeg"):
            print("dev-jellyfin: ffmpeg not found; playback routes will 404", file=sys.stderr)
            return
        print("dev-jellyfin: generating the test clip…", flush=True)
        part = os.path.join(media, "clip.part.mp4")
        subprocess.run([
            "ffmpeg", "-loglevel", "error", "-y",
            "-f", "lavfi", "-i", f"testsrc=size=1280x720:rate=30:duration={CLIP_SECONDS}",
            "-f", "lavfi", "-i", f"sine=frequency=440:beep_factor=4:sample_rate=48000:duration={CLIP_SECONDS}",
            "-c:v", "libx264", "-profile:v", "main", "-pix_fmt", "yuv420p", "-preset", "veryfast",
            "-crf", "28", "-g", "60", "-keyint_min", "60", "-sc_threshold", "0",
            "-c:a", "aac", "-b:a", "96k", "-ac", "2", "-movflags", "+faststart", part], check=True)
        os.replace(part, clip)
    make_trickplay(media, clip)
    make_chapter_images(media, clip)
    if not os.path.exists(os.path.join(hls, "main.m3u8")):
        subprocess.run([
            "ffmpeg", "-loglevel", "error", "-y", "-i", clip, "-c", "copy", "-f", "hls",
            "-hls_time", "6", "-hls_playlist_type", "vod",
            "-hls_segment_filename", os.path.join(hls, "seg%03d.ts"), os.path.join(hls, "main.m3u8")], check=True)
    if not os.path.exists(os.path.join(hls, "master.m3u8")):
        # The cues line up with the segments' MPEG-TS clock.
        pts = subprocess.run(["ffprobe", "-v", "error", "-show_entries", "format=start_time", "-of", "csv=p=0",
                              os.path.join(hls, "seg000.ts")], capture_output=True, text=True).stdout.strip()
        start = int(round(float(pts or "0") * 90000))
        cues = []
        for t in range(0, CLIP_SECONDS, 10):
            a, b = t + 1, t + 6
            cues.append(f"{a // 60:02d}:{a % 60:02d}.000 --> {b // 60:02d}:{b % 60:02d}.000\n"
                        f"Splice test subtitle at {t // 60}:{t % 60:02d}\n")
        with open(os.path.join(hls, "subs.vtt"), "w") as f:
            f.write(f"WEBVTT\nX-TIMESTAMP-MAP=MPEGTS:{start},LOCAL:00:00:00.000\n\n" + "\n".join(cues))
        with open(os.path.join(hls, "subs.m3u8"), "w") as f:
            f.write(f"#EXTM3U\n#EXT-X-VERSION:3\n#EXT-X-TARGETDURATION:{CLIP_SECONDS}\n#EXT-X-MEDIA-SEQUENCE:0\n"
                    f"#EXT-X-PLAYLIST-TYPE:VOD\n#EXTINF:{CLIP_SECONDS}.0,\nsubs.vtt\n#EXT-X-ENDLIST\n")
        with open(os.path.join(hls, "master.m3u8"), "w") as f:
            f.write('#EXTM3U\n'
                    '#EXT-X-MEDIA:TYPE=SUBTITLES,GROUP-ID="subs",NAME="English",LANGUAGE="en",'
                    'DEFAULT=YES,AUTOSELECT=YES,URI="subs.m3u8"\n'
                    '#EXT-X-STREAM-INF:BANDWIDTH=2000000,RESOLUTION=1280x720,SUBTITLES="subs"\n'
                    'main.m3u8\n')

def make_trickplay(media, clip):
    """Generate the trickplay tile sheets from the sample clip (cached under --media)."""
    root = os.path.join(media, "trickplay")
    if all(os.path.exists(os.path.join(root, str(w), "0.jpg")) for w, _ in TRICKPLAY_WIDTHS):
        return
    if not shutil.which("ffmpeg"):
        return
    print("dev-jellyfin: generating trickplay sheets…", flush=True)
    cols, rows = TRICKPLAY_TILE
    for width, height in TRICKPLAY_WIDTHS:
        folder = os.path.join(root, str(width))
        os.makedirs(folder, exist_ok=True)
        subprocess.run([
            "ffmpeg", "-loglevel", "error", "-y", "-i", clip,
            "-vf", f"fps=1/{TRICKPLAY_INTERVAL},scale={width}:{height},tile={cols}x{rows}",
            "-q:v", "4", "-start_number", "0", os.path.join(folder, "%d.jpg"),
        ], check=True)

def make_chapter_images(media, clip):
    """A 320x180 still from the clip at each chapter's start."""
    folder = os.path.join(media, "chapters")
    need = [os.path.join(folder, f"{i}.jpg") for i in range(len(CHAPTERS))]
    if all(os.path.exists(f) for f in need):
        return
    if not shutil.which("ffmpeg"):
        return
    print("dev-jellyfin: generating chapter thumbnails…", flush=True)
    os.makedirs(folder, exist_ok=True)
    subprocess.run([
        "ffmpeg", "-loglevel", "error", "-y", "-i", clip,
        "-vf", "fps=1/60,scale=320:180", "-frames:v", str(len(CHAPTERS)),
        "-q:v", "4", "-start_number", "0", os.path.join(folder, "%d.jpg"),
    ], check=True)

def chapters_meta(item_id):
    return [
        {"StartPositionTicks": start * 10_000_000, "Name": name,
         "ImageTag": f"{item_id}-ch{i}", "IndexNumber": i}
        for i, (name, start) in enumerate(CHAPTERS)
    ]

def trickplay_meta(item_id):
    cols, rows = TRICKPLAY_TILE
    count = CLIP_SECONDS // TRICKPLAY_INTERVAL
    return {
        item_id: {
            str(width): {
                "Width": width, "Height": height,
                "TileWidth": cols, "TileHeight": rows,
                "ThumbnailCount": count, "Interval": TRICKPLAY_INTERVAL * 1000,
                "Bandwidth": 0,
            }
            for width, height in TRICKPLAY_WIDTHS
        }
    }

def add_fields(out, item_id, query):
    """Jellyfin returns Chapters/Trickplay only when the request asks for them."""
    raw = next((v[0] for k, v in query.items() if k.lower() == "fields"), "")
    fields = {f.strip().lower() for f in raw.split(",") if f.strip()}
    if "chapters" in fields:
        out["Chapters"] = chapters_meta(item_id)
    if "trickplay" in fields:
        out["Trickplay"] = trickplay_meta(item_id)
    return out

def direct_plays(profile, container):
    """Whether the client's DeviceProfile direct plays an H.264/AAC file in `container`."""
    for p in (profile or {}).get("DirectPlayProfiles") or []:
        if p.get("Type", "Video") != "Video":
            continue
        containers = (p.get("Container") or "").split(",")
        video = (p.get("VideoCodec") or "h264").split(",")
        audio = (p.get("AudioCodec") or "aac").split(",")
        if container in containers and "h264" in video and "aac" in audio:
            return True
    return False

SESSIONS = [0]

def playback_info(item_id, body):
    x = find(item_id)
    if not x or x["Type"] not in ("Movie", "Episode"):
        return {"MediaSources": [], "PlaySessionId": "dev"}
    with LOCK:
        SESSIONS[0] += 1
        session = f"dev-{SESSIONS[0]}"
    mkv = item_id in MKV_ITEMS
    container = "mkv" if mkv else "mov,mp4,m4a,3gp,3g2,mj2"
    direct = direct_plays(body.get("DeviceProfile"), "mkv" if mkv else "mp4")
    clip = os.path.join(MEDIA or "", "clip.mp4")
    source = {
        "Id": item_id, "Name": x["Name"], "Container": container, "Protocol": "File",
        "RunTimeTicks": CLIP_TICKS, "Size": os.path.getsize(clip) if os.path.exists(clip) else 0,
        "SupportsDirectPlay": direct, "SupportsDirectStream": direct, "SupportsTranscoding": True,
        "MediaStreams": [
            {"Index": 0, "Type": "Video", "Codec": "h264", "Width": 1280, "Height": 720, "IsDefault": True},
            {"Index": 1, "Type": "Audio", "Codec": "aac", "Channels": 2, "Language": "eng", "IsDefault": True},
            {"Index": 2, "Type": "Subtitle", "Codec": "subrip", "Language": "eng", "Title": "English",
             "IsTextSubtitleStream": True, "IsExternal": True},
        ],
    }
    if not direct:
        # Like a real server for a user who wants subtitles: the text track rides in the HLS
        # playlist as WebVTT.
        source["DefaultSubtitleStreamIndex"] = 2
        source["MediaStreams"][2]["DeliveryMethod"] = "Hls"
        source["TranscodingUrl"] = (f"/videos/{item_id}/master.m3u8?MediaSourceId={item_id}"
                                    f"&PlaySessionId={session}&VideoCodec=h264&AudioCodec=aac&api_key=dev-token")
        source["TranscodingSubProtocol"] = "hls"
    start = (body.get("StartTimeTicks") or 0) / 1e7
    print(f"PlaybackInfo {item_id} container={container.split(',')[0]} -> "
          f"{'DirectPlay' if direct else 'Transcode (HLS)'} start={start:.1f}s session={session}", flush=True)
    return {"MediaSources": [source], "PlaySessionId": session}

class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, fmt, *args):
        pass

    def cors(self):
        self.send_header("Access-Control-Allow-Origin", "*")
        self.send_header("Access-Control-Allow-Headers", "authorization, content-type, range")
        self.send_header("Access-Control-Allow-Methods", "GET, HEAD, POST, DELETE, OPTIONS")

    def body(self):
        n = int(self.headers.get("Content-Length") or 0)
        return self.rfile.read(n) if n else b""

    def send_json(self, value, status=200):
        data = json.dumps(value).encode()
        self.send_response(status)
        self.cors()
        self.send_header("Content-Type", "application/json; charset=utf-8")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def send_empty(self, status=204):
        self.send_response(status)
        self.cors()
        self.send_header("Content-Length", "0")
        self.end_headers()

    def send_file(self, path, ctype, head=False):
        """A file, honouring a single HTTP range (AVPlayer starts with `bytes=0-1`)."""
        if not os.path.isfile(path):
            return self.send_json({}, 404)
        size = os.path.getsize(path)
        start, end = 0, size - 1
        m = re.match(r"bytes=(\d*)-(\d*)", self.headers.get("Range") or "")
        if m and (m.group(1) or m.group(2)):
            if m.group(1):
                start = int(m.group(1))
                if m.group(2):
                    end = min(int(m.group(2)), size - 1)
            else:
                start = max(0, size - int(m.group(2)))
            self.send_response(206)
            self.send_header("Content-Range", f"bytes {start}-{end}/{size}")
        else:
            self.send_response(200)
        self.cors()
        self.send_header("Content-Type", ctype)
        self.send_header("Accept-Ranges", "bytes")
        self.send_header("Content-Length", str(end - start + 1))
        self.end_headers()
        if head:
            return
        with open(path, "rb") as f:
            f.seek(start)
            left = end - start + 1
            try:
                while left > 0:
                    chunk = f.read(min(left, 256 * 1024))
                    if not chunk:
                        break
                    self.wfile.write(chunk)
                    left -= len(chunk)
            except (BrokenPipeError, ConnectionResetError):
                pass

    def media(self, path, head=False):
        """The clip (`/Videos/{id}/stream[.ext]`) and its HLS copy (`/videos/{id}/master.m3u8`,
        the playlists, segments and subtitles beside it). False when `path` isn't one."""
        if not MEDIA:
            return False
        m = re.match(r"^/videos/([^/]+)/stream(\.\w+)?$", path, re.I)
        if m:
            print(f"stream {path} range={self.headers.get('Range')}", flush=True)
            if m.group(1) in BROKEN_ITEMS:
                self.send_json({}, 404)
                return True
            self.send_file(os.path.join(MEDIA, "clip.mp4"), "video/mp4", head)
            return True
        m = re.match(r"^/videos/([^/]+)/([\w.]+)$", path, re.I)
        ctypes = {"m3u8": "application/vnd.apple.mpegurl", "ts": "video/mp2t", "vtt": "text/vtt"}
        if m and m.group(2).rsplit(".", 1)[-1] in ctypes:
            name = m.group(2)
            if name.endswith(".m3u8"):
                print(f"hls {m.group(1)} {name}", flush=True)
            self.send_file(os.path.join(MEDIA, "hls", name), ctypes[name.rsplit(".", 1)[-1]], head)
            return True
        return False

    def do_OPTIONS(self):
        self.send_empty()

    def do_HEAD(self):
        if not self.media(urlparse(self.path).path, head=True):
            self.send_empty(404)

    def do_DELETE(self):
        self.body()
        parsed = urlparse(self.path)
        if parsed.path.lower() == "/videos/activeencodings":
            print(f"stop encoding {parsed.query}", flush=True)
        self.send_json({})

    def do_POST(self):
        path = urlparse(self.path).path
        raw = self.body()
        try:
            body = json.loads(raw) if raw else {}
        except ValueError:
            body = {}
        if path.endswith("/AuthenticateByName"):
            return self.send_json({"AccessToken": "dev-token", "ServerId": "dev-server",
                                   "User": {"Id": "u1", "Name": "leo", "PrimaryImageTag": None}})
        m = re.match(r"^/Items/([^/]+)/PlaybackInfo$", path)
        if m:
            return self.send_json(playback_info(m.group(1), body))
        if path in ("/Sessions/Playing", "/Sessions/Playing/Progress", "/Sessions/Playing/Stopped"):
            reported(path, body)
            return self.send_empty()
        return self.send_json({})

    def do_GET(self):
        parsed = urlparse(self.path)
        path, query = parsed.path, parse_qs(parsed.query)
        if re.match(r"^/videos/", path, re.I) and self.media(path):
            return
        if path == "/System/Info/Public":
            return self.send_json({"ServerName": "Splice Dev Server", "Version": "10.11.0", "Id": "dev-server"})
        if path == "/Users/Me":
            return self.send_json({"Id": "u1", "Name": "leo", "PrimaryImageTag": None})
        if path == "/UserItems/Resume":
            resume, _, _ = home()
            return self.send_json({"Items": resume, "TotalRecordCount": len(resume)})
        if path == "/Shows/NextUp":
            # Jellyfin binds query names case-insensitively; so does this.
            flag = next((v[0] for k, v in query.items() if k.lower() == "enableresumable"), "true")
            _, next_up, _ = home(flag.lower() != "false")
            return self.send_json({"Items": next_up, "TotalRecordCount": len(next_up)})
        if path == "/Items/Latest":
            return self.send_json(uds(MOVIES[:6] + SERIES[:2]))
        if path == "/UserViews":
            return self.send_json({"Items": [
                {"Id": "lib-movies", "Name": "Movies", "CollectionType": "movies"},
                {"Id": "lib-shows", "Name": "Shows", "CollectionType": "tvshows"},
            ]})
        if path == "/Items":
            if query.get("ParentId", [None])[0] == "lib-movies":
                return self.send_json({"Items": uds(MOVIES), "TotalRecordCount": len(MOVIES)})
            if query.get("ParentId", [None])[0] == "lib-shows":
                return self.send_json({"Items": SERIES, "TotalRecordCount": len(SERIES)})
            term = (query.get("searchTerm") or [""])[0].lower()
            hits = [x for x in MOVIES + SERIES if term in x["Name"].lower()]
            if not term:
                hits = MOVIES + SERIES
            return self.send_json({"Items": uds(hits[:24]), "TotalRecordCount": len(hits)})
        m = re.match(r"^/Items/([^/]+)/Similar$", path)
        if m:
            return self.send_json({"Items": uds(MOVIES[:6]), "TotalRecordCount": 6})
        m = re.match(r"^/Shows/([^/]+)/Seasons$", path)
        if m:
            seasons = [{"Id": sid, "Name": name} for sid, name in SEASONS.get(m.group(1), [])]
            return self.send_json({"Items": seasons})
        m = re.match(r"^/Shows/([^/]+)/Episodes$", path)
        if m:
            # Without a season: the whole series, as the player's queue asks for it.
            season = (query.get("seasonId") or [None])[0]
            eps = [ud(e) for e in ALL_EPISODES.get(m.group(1), []) if season is None or e.get("SeasonId") == season]
            return self.send_json({"Items": eps, "TotalRecordCount": len(eps)})
        m = re.match(r"^/Items/([^/]+)$", path)
        if m:
            wanted = m.group(1)
            for pool in (MOVIES, SERIES):
                for x in pool:
                    if x["Id"] == wanted:
                        out = ud(x)
                        out.setdefault("People", [
                            {"Id": "p1", "Name": "Amy Adams", "Type": "Actor", "Role": "Louise Banks"},
                            {"Id": "p2", "Name": "Denis Villeneuve", "Type": "Director"},
                        ])
                        return self.send_json(add_fields(out, wanted, query))
            for series_id, eps in ALL_EPISODES.items():
                for e in eps:
                    if e["Id"] == wanted:
                        return self.send_json(add_fields(ud(e), wanted, query))
            return self.send_json({}, 404)
        m = re.match(r"^/Videos/([^/]+)/Trickplay/(\d+)/(\d+)\.jpg$", path, re.I)
        if m:
            file = os.path.join(MEDIA or "", "trickplay", m.group(2), f"{m.group(3)}.jpg")
            return self.send_file(file, "image/jpeg")
        m = re.match(r"^/Items/([^/]+)/Images/Chapter/(\d+)$", path, re.I)
        if m:
            file = os.path.join(MEDIA or "", "chapters", f"{m.group(2)}.jpg")
            return self.send_file(file, "image/jpeg")
        if re.match(r"^/Items/[^/]+/Images/", path) or re.match(r"^/Users/[^/]+/Images/", path):
            self.send_response(200)
            self.cors()
            self.send_header("Content-Type", "image/png")
            self.send_header("Content-Length", str(len(PNG)))
            self.end_headers()
            self.wfile.write(PNG)
            return
        return self.send_json({}, 404)

if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--port", type=int, default=18097)
    parser.add_argument("--bind", default="127.0.0.1", help="0.0.0.0 to reach it from a phone on the LAN")
    parser.add_argument("--media", default=os.path.expanduser("~/Library/Caches/splice-dev-jellyfin"),
                        help="where the generated test clip lives")
    args = parser.parse_args()
    MEDIA = args.media
    make_media(MEDIA)
    print(f"Splice dev Jellyfin on http://{args.bind}:{args.port} (any username/password); media in {MEDIA}",
          flush=True)
    # The apps open many connections at once (images, then a player's ranges); the default
    # listen backlog of 5 resets some of them.
    ThreadingHTTPServer.request_queue_size = 128
    ThreadingHTTPServer.daemon_threads = True
    ThreadingHTTPServer((args.bind, args.port), Handler).serve_forever()
