#!/usr/bin/env python3
"""The release video's fake Jellyfin: `scripts/dev-jellyfin.py` with a real-looking library.

    python3 scripts/release-video/demo-jellyfin.py LIBRARY_DIR [--port 18197]

LIBRARY_DIR is what `fetch-library.py` wrote (library.json and images/). Everything else —
filters, sorting, PlaybackInfo, trickplay, chapters, media segments, progress reports — is
dev-jellyfin.py's own code, loaded as a module with its catalog swapped for this one. Images
are cropped and scaled to the client's `fillWidth`/`fillHeight` as Jellyfin does (Pillow,
cached under LIBRARY_DIR/resized/); BlurHashes are each image's average colour.

The test clip the player plays is LIBRARY_DIR/media/clip.mp4 (`make-clip.py` makes it from
the stills of the show that is played); dev-jellyfin derives its HLS copy, trickplay sheets and
chapter images from it.
"""
import argparse
import hashlib
import importlib.util
import io
import json
import os
import re
import sys
import threading
from urllib.parse import parse_qs, urlparse

HERE = os.path.dirname(os.path.abspath(__file__))
_spec = importlib.util.spec_from_file_location("dev_jellyfin", os.path.join(HERE, "..", "dev-jellyfin.py"))
dev = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(dev)

try:
    from PIL import Image
except ImportError:  # Served at full size without Pillow.
    Image = None

LIB = None
IMAGES = {}      # (item id, kind) -> artwork URL from library.json
TAGS = {}        # artwork URL -> image tag
HASHES = {}      # artwork URL -> 1x1 BlurHash
LATEST = []      # Recently Added
RESUME = []      # Continue Watching: ids, most recent first
NEXT_UP = []     # Next Up: episode ids
SERVER_NAME = "Living Room"
USER = {"Id": "u1", "Name": "leo", "PrimaryImageTag": None}
_LOCK = threading.Lock()

# ── Home, as the video shows it ────────────────────────────────────────────────────────────
# Continue Watching: (item id, fraction watched). Episode ids are "<show slug>-s<N>e<M>".
CONTINUE = [
    ("severance-2022-s2e3", 0.42), ("dune-part-two-2024", 0.63), ("the-bear-2022-s4e2", 0.28),
    ("oppenheimer-2023", 0.35), ("shogun-2024-s1e6", 0.55), ("the-last-of-us-2023-s2e2", 0.18),
]
NEXT = [
    "slow-horses-2022-s1e3", "modern-family-2009-s3e9", "the-white-lotus-2021-s1e2", "succession-2018-s1e4", "fleabag-2016-s1e2",
    "andor-2022-s1e5", "nathan-for-you-2013-s1e2", "ted-lasso-2020-s1e3", "abbott-elementary-2021-s1e4",
]
RECENT = [
    "sinners-2025", "one-battle-after-another-2025", "the-pitt-2025", "weapons-2025", "f1-2025",
    "the-studio-2025", "adolescence-2025", "nosferatu-2024", "the-brutalist-2024", "conclave-2024",
    "anora-2024", "the-substance-2024", "challengers-2024", "poor-things-2023",
]
FAVOURITES = {"arrival-2016", "amelie-2001", "past-lives-2023", "severance-2022", "the-bear-2022", "modern-family-2009"}
WATCHED = {"dune-2021", "blade-runner-2049-2017", "parasite-2019", "the-grand-budapest-hotel-2014", "interstellar-2014",
           "the-dark-knight-2008", "get-out-2017", "knives-out-2019", "whiplash-2014", "la-la-land-2016"}
# The show the player opens (its first season's episodes get an intro and credits).
PLAYED_SHOW = "severance-2022"


def tag_for(url):
    return hashlib.sha1(url.encode()).hexdigest()[:16]


def artwork_path(url):
    if url.startswith("file:"):
        return url[5:]
    p = urlparse(url)
    return os.path.join(LIB, "images", p.netloc, p.path.lstrip("/"))


def blurhash(url):
    """A 1x1 BlurHash of the image's average colour (Jellyfin's are richer; this is a placeholder)."""
    if url in HASHES:
        return HASHES[url]
    r, g, b = 40, 40, 40
    if Image is not None:
        try:
            with Image.open(artwork_path(url)) as im:
                im.draft("RGB", (64, 64))
                r, g, b = im.convert("RGB").resize((1, 1), Image.Resampling.BOX).getpixel((0, 0))
        except Exception:  # noqa: BLE001
            pass
    h = "00" + dev._b83((r << 16) | (g << 8) | b, 4)
    HASHES[url] = h
    return h


def ticks(minutes):
    return int(minutes * 60 * 10_000_000)


def images_for(item_id, primary=None, backdrop=None, logo=None):
    """ImageTags / BackdropImageTags / ImageBlurHashes for an item, registering its artwork."""
    tags, hashes, backs = {}, {}, []
    if primary:
        IMAGES[(item_id, "Primary")] = primary
        t = TAGS.setdefault(primary, tag_for(primary))
        tags["Primary"] = t
        hashes.setdefault("Primary", {})[t] = blurhash(primary)
    if logo:
        IMAGES[(item_id, "Logo")] = logo
        tags["Logo"] = TAGS.setdefault(logo, tag_for(logo))
    if backdrop:
        IMAGES[(item_id, "Backdrop")] = backdrop
        t = TAGS.setdefault(backdrop, tag_for(backdrop))
        backs.append(t)
        hashes.setdefault("Backdrop", {})[t] = blurhash(backdrop)
    return tags, backs, hashes


def people(item_id, cast):
    out = []
    for i, p in enumerate(cast):
        pid = f"{item_id}-p{i}"
        entry = {"Id": pid, "Name": p["name"], "Role": p.get("role") or "", "Type": p.get("type") or "Actor"}
        if p.get("image"):
            IMAGES[(pid, "Primary")] = p["image"]
            entry["PrimaryImageTag"] = TAGS.setdefault(p["image"], tag_for(p["image"]))
        out.append(entry)
    return out


def studio(name):
    return dev.studio(name) if name else None


def load(lib_dir):
    global LIB
    LIB = lib_dir
    with open(os.path.join(lib_dir, "library.json")) as f:
        data = json.load(f)
    movies, series, seasons, episodes = [], [], {}, {}
    for n, m in enumerate(data["movies"]):
        tags, backs, hashes = images_for(m["id"], m.get("poster"), m.get("backdrop"), m.get("logo"))
        year = m["year"]
        recent = year >= 2023
        x = {
            "Id": m["id"], "Type": "Movie", "Name": m["title"], "OriginalTitle": m["title"], "ProductionYear": year,
            "ImageTags": tags, "BackdropImageTags": backs, "ImageBlurHashes": hashes,
            "Overview": m.get("overview") or "", "RunTimeTicks": ticks(m.get("runtime") or 100),
            "CommunityRating": m.get("score"), "OfficialRating": m.get("rating"), "Genres": m.get("genres") or [],
            "Studios": [s for s in [studio(m.get("studio"))] if s],
            "MediaStreams": dev.video_streams(2160 if recent else 1080, recent),
            "PremiereDate": (m.get("premiere") or f"{year}-06-01")[:10] + "T00:00:00Z",
            "DateCreated": (m.get("premiere") or f"{year}-06-01")[:10] + "T00:00:00Z",
            "People": people(m["id"], m.get("people") or []), "CanDelete": False,
        }
        if not x["OfficialRating"]:
            x.pop("OfficialRating")
        movies.append(x)
    for s in data["shows"]:
        sid = s["id"]
        tags, backs, hashes = images_for(sid, s.get("poster"), s.get("backdrop"), s.get("logo"))
        x = {
            "Id": sid, "Type": "Series", "Name": s["title"], "OriginalTitle": s["title"], "ProductionYear": s["year"],
            "ImageTags": tags, "BackdropImageTags": backs, "ImageBlurHashes": hashes,
            "Overview": s.get("overview") or "", "CommunityRating": s.get("score"), "OfficialRating": s.get("rating"),
            "Genres": s.get("genres") or [], "Studios": [st for st in [studio(s.get("studio"))] if st],
            "Status": s.get("status") or "Ended", "ChildCount": len(s.get("seasons") or []),
            "PremiereDate": (s.get("premiere") or f"{s['year']}-01-01")[:10] + "T00:00:00Z",
            "DateCreated": (s.get("ended") or s.get("premiere") or f"{s['year']}-01-01")[:10] + "T00:00:00Z",
            "People": people(sid, s.get("people") or []), "CanDelete": False,
        }
        if s.get("status") != "Continuing" and s.get("ended"):
            x["EndDate"] = s["ended"][:10] + "T00:00:00.0000000Z"
        if not x["OfficialRating"]:
            x.pop("OfficialRating")
        series.append(x)
        seasons[sid] = [(f"{sid}-s{n}", f"Season {n}") for n in s.get("seasons") or []]
        eps = []
        for e in s.get("episodes") or []:
            etags, _, ehashes = images_for(e["id"], e.get("still"))
            ep = {
                "Id": e["id"], "Type": "Episode", "Name": e["title"], "ProductionYear": s["year"],
                "SeriesId": sid, "SeriesName": s["title"], "SeasonId": f"{sid}-s{e['season']}",
                "SeasonName": f"Season {e['season']}", "ParentIndexNumber": e["season"], "IndexNumber": e["number"],
                "Overview": e.get("overview") or "", "RunTimeTicks": ticks(e.get("runtime") or 30),
                "ImageTags": etags, "BackdropImageTags": [], "ImageBlurHashes": ehashes, "CanDelete": True,
                "OriginalTitle": e["title"],
            }
            if tags.get("Primary"):
                ep["SeriesPrimaryImageTag"] = tags["Primary"]
                ep["ImageBlurHashes"].setdefault("Primary", {})[tags["Primary"]] = hashes["Primary"][tags["Primary"]]
            if backs:
                ep["ParentBackdropItemId"] = sid
                ep["ParentBackdropImageTags"] = backs
            if tags.get("Logo"):
                ep["ParentLogoItemId"] = sid
                ep["ParentLogoImageTag"] = tags["Logo"]
            eps.append(ep)
        episodes[sid] = eps

    # The demo user's picture: LIBRARY_DIR/avatar.png if you put one there (your own; it is not
    # part of the repository), else the public-domain portrait fetch-library.py saved.
    pic = next((os.path.join(lib_dir, n) for n in ("avatar.png", "avatar.jpg") if os.path.exists(os.path.join(lib_dir, n))), None)
    if pic:
        url = "file:" + pic
        IMAGES[("u1", "Primary")] = url
        USER["PrimaryImageTag"] = TAGS.setdefault(url, tag_for(url))
    dev.MOVIES[:] = movies
    dev.SERIES[:] = series
    dev.SEASONS.clear()
    dev.SEASONS.update(seasons)
    dev.ALL_EPISODES.clear()
    dev.ALL_EPISODES.update(episodes)
    dev.EPISODE_IDS.clear()
    dev.EPISODE_IDS.update(e["Id"] for eps in episodes.values() for e in eps)
    for name in ("MULTI_ITEMS", "MKV_ITEMS", "BROKEN_ITEMS"):
        getattr(dev, name).clear()
    dev.LEGACY_INTRO.clear()
    dev.PLUGIN_SEGMENTS.clear()
    # Every episode has an intro (20–45 s) and credits (270–300 s) on the five-minute clip.
    dev.SEGMENTS.clear()
    for eps in episodes.values():
        for e in eps:
            dev.SEGMENTS[e["Id"]] = [("Intro", 20.0, 45.0), ("Outro", 270.0, 300.0)]
    dev.CHAPTERS[:] = [("Cold Open", 0), ("Opening Titles", 20), ("The Testing Floor", 60), ("Outie", 120),
                       ("The Break Room", 180), ("Overtime", 240)]
    dev.FAVORITES.clear()
    dev.FAVORITES.update(FAVOURITES)
    all_ids = {x["Id"] for x in movies + series} | dev.EPISODE_IDS
    with dev.LOCK:
        dev.USERDATA.clear()
        dev.ORDER.clear()
        for i in WATCHED & all_ids:
            dev.USERDATA[i] = (0, True)
        for item_id, frac in CONTINUE:
            x = dev.find(item_id)
            if not x:
                print(f"demo-jellyfin: no item {item_id} for Continue Watching", file=sys.stderr)
                continue
            dev.USERDATA[item_id] = (int(x.get("RunTimeTicks", 0) * frac), False)
            dev.ORDER.append(item_id)
    LATEST[:] = [i for i in RECENT if i in all_ids]
    NEXT_UP[:] = [i for i in NEXT if i in dev.EPISODE_IDS]
    missing = [i for i in RECENT + NEXT if i not in all_ids]
    if missing:
        print(f"demo-jellyfin: unknown ids {missing}", file=sys.stderr)


def home(enable_resumable=True):
    with dev.LOCK:
        ids = [i for i in dev.ORDER if dev.USERDATA.get(i, (0, False))[0] > 0 and not dev.USERDATA[i][1]]
    resume = [dev.ud(dev.find(i)) for i in ids if dev.find(i)]
    next_up = [dev.ud(dev.find(i)) for i in NEXT_UP]
    latest = [{"Items": dev.uds([dev.find(i) for i in LATEST])}]
    return resume, next_up, latest


dev.home = home


_playback_info = dev.playback_info


def playback_info(item_id, body):
    """dev-jellyfin's answer without its test subtitle tracks: the demo plays clean."""
    out = _playback_info(item_id, body)
    for src in out.get("MediaSources", []):
        src["MediaStreams"] = [st for st in src.get("MediaStreams", []) if st.get("Type") != "Subtitle"]
        src.pop("DefaultSubtitleStreamIndex", None)
    return out


dev.playback_info = playback_info


def similar(item_id):
    x = dev.find(item_id)
    if not x:
        return []
    pool = dev.MOVIES if x["Type"] == "Movie" else dev.SERIES
    genres = set(x.get("Genres") or [])
    scored = sorted((p for p in pool if p["Id"] != item_id),
                    key=lambda p: (-len(genres & set(p.get("Genres") or [])), -(p.get("CommunityRating") or 0), p["Name"]))
    return scored[:12]


def render(url, query, kind):
    """The artwork at `url` cut to the client's fill box, as JPEG (PNG for logos)."""
    path = artwork_path(url)
    def q_int(name):
        for k, v in query.items():
            if k.lower() == name.lower() and v and v[0].isdigit() and int(v[0]) > 0:
                return int(v[0])
        return None
    w, h = q_int("fillWidth") or q_int("maxWidth"), q_int("fillHeight") or q_int("maxHeight")
    logo = kind == "Logo"
    if Image is None or (w is None and h is None):
        with open(path, "rb") as f:
            return f.read(), ("image/png" if path.endswith(".png") else "image/jpeg")
    key = hashlib.sha1(f"{url}|{w}|{h}".encode()).hexdigest()
    cached = os.path.join(LIB, "resized", key + (".png" if logo else ".jpg"))
    if os.path.exists(cached):
        with open(cached, "rb") as f:
            return f.read(), ("image/png" if logo else "image/jpeg")
    with Image.open(path) as im:
        im = im.convert("RGBA" if logo else "RGB")
        iw, ih = im.size
        if w and h:
            # Cover the box, centred (Jellyfin crops to fillWidth x fillHeight the same way).
            scale = max(w / iw, h / ih)
            sw, sh = max(w, round(iw * scale)), max(h, round(ih * scale))
            im = im.resize((sw, sh), Image.Resampling.LANCZOS)
            left, top = (sw - w) // 2, (sh - h) // 2
            im = im.crop((left, top, left + w, top + h))
        else:
            scale = (w / iw) if w else (h / ih)
            scale = min(scale, 1.0)
            im = im.resize((max(1, round(iw * scale)), max(1, round(ih * scale))), Image.Resampling.LANCZOS)
        buf = io.BytesIO()
        if logo:
            im.save(buf, "PNG", optimize=False)
        else:
            im.save(buf, "JPEG", quality=92, subsampling=0)
    data = buf.getvalue()
    os.makedirs(os.path.dirname(cached), exist_ok=True)
    with open(cached + ".part", "wb") as f:
        f.write(data)
    os.replace(cached + ".part", cached)
    return data, ("image/png" if logo else "image/jpeg")


class Handler(dev.Handler):
    def do_POST(self):
        if urlparse(self.path).path.endswith("/AuthenticateByName"):
            self.body()
            return self.send_json({"AccessToken": "dev-token", "ServerId": "dev-server", "User": USER})
        return super().do_POST()

    def do_GET(self):
        parsed = urlparse(self.path)
        path, query = parsed.path, parse_qs(parsed.query)
        if path == "/System/Info/Public":
            return self.send_json({"ServerName": SERVER_NAME, "Version": "10.11.0", "Id": "dev-server"})
        if path == "/Users/Me":
            return self.send_json(USER)
        if path == "/Items/Latest":
            return self.send_json(dev.uds([dev.find(i) for i in LATEST]))
        m = re.match(r"^/Items/([^/]+)/Similar$", path)
        if m:
            sim = similar(m.group(1))
            return self.send_json({"Items": dev.uds(sim), "TotalRecordCount": len(sim)})
        m = re.match(r"^/(?:Items|Users)/([^/]+)/Images/([^/]+)$", path)
        if m and (m.group(1), m.group(2)) in IMAGES:
            try:
                data, ctype = render(IMAGES[(m.group(1), m.group(2))], query, m.group(2))
            except OSError as e:
                print(f"image {path}: {e}", file=sys.stderr, flush=True)
                return self.send_json({}, 404)
            self.send_response(200)
            self.cors()
            self.send_header("Content-Type", ctype)
            self.send_header("Content-Length", str(len(data)))
            self.send_header("Cache-Control", "public, max-age=3600")
            self.end_headers()
            try:
                self.wfile.write(data)
            except (BrokenPipeError, ConnectionResetError):
                pass
            return
        if m:
            return self.send_json({}, 404)
        return super().do_GET()


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("library", help="the directory fetch-library.py wrote")
    parser.add_argument("--port", type=int, default=18197)
    parser.add_argument("--bind", default="127.0.0.1")
    args = parser.parse_args()
    load(os.path.abspath(args.library))
    media = os.path.join(LIB, "media")
    os.makedirs(media, exist_ok=True)
    if not os.path.exists(os.path.join(media, "clip.mp4")):
        print("demo-jellyfin: no media/clip.mp4 (run make-clip.py); using dev-jellyfin's test pattern", flush=True)
    dev.MEDIA = media
    dev.make_media(media)
    print(f"Splice demo Jellyfin on http://{args.bind}:{args.port}: {len(dev.MOVIES)} movies, "
          f"{len(dev.SERIES)} shows, {len(IMAGES)} images", flush=True)
    dev.ThreadingHTTPServer.request_queue_size = 128
    dev.ThreadingHTTPServer.daemon_threads = True
    dev.ThreadingHTTPServer((args.bind, args.port), Handler).serve_forever()


if __name__ == "__main__":
    main()
