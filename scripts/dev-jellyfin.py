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

# ── A varied, deterministic library for the filter bar ──────────────────────────────────────
# The 12 handcrafted movies and 6 shows above stay as they are for Home / detail scenes; the
# rest of the movies (1487 total) and shows (148 total) are generated deterministically with
# varied genres, decades, scores, content ratings, runtimes, studios and 4K/HD/HDR streams, so
# genre/year/rating/length/quality/studio filters all have something to chew on.

GENRE_POOL = [
    "Drama", "Comedy", "Horror", "Action", "Science Fiction", "Thriller", "Romance",
    "Animation", "Documentary", "Mystery", "Adventure", "Fantasy", "Crime", "Family",
    "Western", "History", "Music", "War",
]
STUDIO_POOL = [
    "A24", "Neon", "Universal Pictures", "Warner Bros.", "Paramount Pictures", "Sony Pictures",
    "Walt Disney Pictures", "20th Century Studios", "MUBI", "Criterion", "Lionsgate", "Focus Features",
]
NETWORK_POOL = ["HBO", "Netflix", "AMC", "FX", "BBC", "Apple TV+", "Showtime", "Hulu", "Prime Video", "Disney+"]
ADJECTIVES = [
    "Silent", "Last", "Hidden", "Burning", "Quiet", "Distant", "Golden", "Broken", "Midnight",
    "Wandering", "Frozen", "Gentle", "Electric", "Hollow", "Scarlet", "Wandering", "Secret",
    "Endless", "Fading", "Northern", "Paper", "Crimson", "Sleeping", "Restless", "Silver",
    "Wild", "Forgotten", "Lonely", "Bright", "Velvet", "Iron", "Summer", "Winter", "Velvet",
    "Crooked", "Perfect", "Strange", "Dusty", "Neon", "Pale",
]
NOUNS = [
    "Harbor", "Garden", "City", "River", "Hotel", "Country", "Frontier", "Island", "Road",
    "Mirror", "Promise", "Signal", "Season", "House", "Station", "Journey", "Wedding", "Letter",
    "Mountain", "Forest", "Ocean", "Orchard", "Village", "Theater", "Kingdom", "Border",
    "Summer", "Winter", "Echo", "Shadow", "Horizon", "Archive", "Garden", "Express", "Empire",
    "Melody", "Theory", "Coast", "Valley", "Machine",
]
DECADE_WEIGHTS = (
    [2020] * 30 + [2010] * 25 + [2000] * 18 + [1990] * 12
    + [1980] * 8 + [1970] * 4 + [1960] * 2 + [1950] * 1
)
CONTENT_RATINGS = ["PG-13", "R", "PG", "G", "R", "PG-13", "R", "PG-13", "PG", "G", None]
TV_RATINGS = ["TV-MA", "TV-14", "TV-PG", "TV-MA", "TV-14", "TV-G"]

FAVORITES = set()


def video_streams(height, hdr):
    return [
        {"Index": 0, "Type": "Video", "Codec": "hevc" if (height >= 2160 or hdr) else "h264",
         "Width": int(round(height * 16 / 9)), "Height": height,
         "VideoRange": "HDR" if hdr else "SDR", "VideoRangeType": "HDR10" if hdr else "SDR",
         "IsDefault": True},
        {"Index": 1, "Type": "Audio", "Codec": "aac", "Channels": 2, "Language": "eng", "IsDefault": True},
    ]


def studio(name):
    return {"Name": name, "Id": "studio-" + re.sub(r"[^a-z0-9]+", "-", name.lower()).strip("-")}


def item_height(x):
    height, hdr = 0, False
    for st in x.get("MediaStreams") or []:
        if st.get("Type") == "Video":
            height = max(height, int(st.get("Height") or 0))
            vt = str(st.get("VideoRangeType") or "").lower()
            vr = str(st.get("VideoRange") or "").lower()
            if vr == "hdr" or "hdr" in vt or "dovi" in vt or vt == "hlg":
                hdr = True
    return height, hdr


# Fill in the handcrafted movies' optional filter fields without changing their identity.
ORIGINAL_MOVIE_EXTRAS = {
    "m1": ("Paramount Pictures", 1080, False, "PG-13", 7.9, "R"),
    "m2": ("Warner Bros.", 2160, True, "R", 8.0, "R"),
    "m3": ("Warner Bros.", 2160, True, "PG-13", 8.0, "PG-13"),
    "m4": ("A24", 1080, False, "PG-13", 7.8, "PG-13"),
    "m5": ("A24", 1080, False, "R", 7.4, "R"),
    "m6": ("Criterion", 1080, False, "R", 7.6, "R"),
    "m7": ("Focus Features", 1080, False, "R", 7.4, "R"),
    "m8": ("A24", 1080, False, "PG-13", 7.1, "PG-13"),
    "m9": ("MUBI", 1080, False, "PG", 7.9, "PG"),
    "m10": ("MUBI", 1080, False, "R", 7.3, "R"),
    "m11": ("A24", 1080, False, "R", 7.8, "R"),
    "m12": ("A24", 1080, False, "PG-13", 7.4, "PG-13"),
}
for _i, _m in enumerate(MOVIES):
    studio_name, height, hdr, content_rating, score, _ = ORIGINAL_MOVIE_EXTRAS[_m["Id"]]
    _m.setdefault("OfficialRating", content_rating)
    _m.setdefault("CommunityRating", score)
    _m["Studios"] = [studio(studio_name)]
    _m["MediaStreams"] = video_streams(height, hdr)
    _m["DateCreated"] = f"2024-{(1 + _i % 12):02d}-{(1 + _i % 27):02d}T00:00:00Z"
    _m["PremiereDate"] = f"{_m.get('ProductionYear') or 2000:04d}-{(1 + _i % 12):02d}-{(1 + _i % 27):02d}T00:00:00Z"

# 1475 generated movies → 1487 total, so the "X of 1487 titles" header has the real scale.
_gen_movies = []
for _i in range(1475):
    _a = _i % len(ADJECTIVES)
    _n = (_i // len(ADJECTIVES)) % len(NOUNS)
    _title = f"The {ADJECTIVES[_a]} {NOUNS[_n]}"
    _decade = DECADE_WEIGHTS[_i % len(DECADE_WEIGHTS)]
    _year = _decade + ((_i * 7 + _i // 3) % 10) if _decade != 2020 else 2020 + (_i % 6)
    _genres = [GENRE_POOL[_i % len(GENRE_POOL)], GENRE_POOL[(_i * 5 + 3) % len(GENRE_POOL)]]
    if _i % 3 == 0:
        _third = GENRE_POOL[(_i * 11 + 7) % len(GENRE_POOL)]
        if _third not in _genres:
            _genres.append(_third)
    _rating = CONTENT_RATINGS[_i % len(CONTENT_RATINGS)]
    _score = round(5.0 + ((_i * 29) % 50) / 10.0, 1)
    _len_bucket = _i % 10
    if _len_bucket < 3:
        _minutes = 76 + (_i % 14)          # 76–89 min
    elif _len_bucket < 7:
        _minutes = 92 + (_i % 27)          # 92–118 min
    else:
        _minutes = 124 + (_i % 55)         # 124–178 min
    _ticks = _minutes * 60 * 10_000_000
    if _i % 13 == 0:
        _height, _hdr = 480, False
    elif _i % 5 == 0:
        _height, _hdr = 2160, True
    elif _i % 7 == 0:
        _height, _hdr = 1080, True
    else:
        _height, _hdr = 1080, False
    _studios = [studio(STUDIO_POOL[_i % len(STUDIO_POOL)])]
    if _i % 4 == 0:
        _second = STUDIO_POOL[(_i * 3 + 5) % len(STUDIO_POOL)]
        if _second != _studios[0]["Name"]:
            _studios.append(studio(_second))
    _extra = dict(
        RunTimeTicks=_ticks, CommunityRating=_score,
        Genres=_genres, Studios=_studios, MediaStreams=video_streams(_height, _hdr),
        DateCreated=f"{2020 + (_i % 6):04d}-{(1 + _i % 12):02d}-{(1 + _i % 27):02d}T00:00:00Z",
        PremiereDate=f"{_year:04d}-{(1 + _i % 12):02d}-{(1 + _i % 27):02d}T00:00:00Z",
        Overview=f"{_title} — a sample title generated for the filter bar fixture.",
    )
    if _rating is not None:
        _extra["OfficialRating"] = _rating
    _gen_movies.append(item(f"m{len(MOVIES) + _i + 1}", "Movie", _title, _year, **_extra))
    if _i % 9 == 0:
        USERDATA[_gen_movies[-1]["Id"]] = (0, True)
    elif _i % 17 == 0:
        USERDATA[_gen_movies[-1]["Id"]] = (max(1, _ticks // 3), False)
    if _i % 11 == 0:
        FAVORITES.add(_gen_movies[-1]["Id"])
MOVIES.extend(_gen_movies)
USERDATA["m3"] = (0, True)
USERDATA["m5"] = (0, True)
USERDATA["m8"] = (0, True)
for _fav in ("m1", "m4", "m9"):
    FAVORITES.add(_fav)

# Fill in the handcrafted shows' ratings, networks and scores.
ORIGINAL_SERIES_EXTRAS = {
    "s1": ("Apple TV+", "TV-MA", 8.7), "s2": ("FX", "TV-MA", 8.5), "s3": ("Disney+", "TV-14", 8.2),
    "s4": ("Netflix", "TV-MA", 8.7), "s5": ("HBO", "TV-MA", 7.8), "s6": ("Showtime", "TV-MA", 8.8),
}
for _s in SERIES:
    _network, _rating, _score = ORIGINAL_SERIES_EXTRAS[_s["Id"]]
    _s.setdefault("OfficialRating", _rating)
    _s.setdefault("CommunityRating", _score)
    _s["Studios"] = [studio(_network)]
    _s["DateCreated"] = "2023-06-15T00:00:00Z"
    _s["PremiereDate"] = f"{_s.get('ProductionYear') or 2000:04d}-01-10T00:00:00Z"
FAVORITES.add("s1")
USERDATA["s3"] = (0, True)

# 142 generated shows → 148 total.
_gen_series = []
for _i in range(142):
    _a = _i % len(ADJECTIVES)
    _n = (_i // len(ADJECTIVES)) % len(NOUNS)
    _title = f"{ADJECTIVES[_a]} {NOUNS[_n]}"
    _decade = DECADE_WEIGHTS[_i % len(DECADE_WEIGHTS)]
    _year = _decade + ((_i * 3 + _i // 2) % 10) if _decade != 2020 else 2020 + (_i % 6)
    _status = "Continuing" if _i % 4 != 0 else "Ended"
    _genres = [GENRE_POOL[_i % len(GENRE_POOL)], GENRE_POOL[(_i * 5 + 2) % len(GENRE_POOL)]]
    _extra = dict(
        Status=_status, EndDate=f"{_year + 1}-05-01T00:00:00.0000000Z",
        CommunityRating=round(6.0 + ((_i * 23) % 36) / 10.0, 1),
        OfficialRating=TV_RATINGS[_i % len(TV_RATINGS)], Genres=_genres,
        Studios=[studio(NETWORK_POOL[_i % len(NETWORK_POOL)])], ChildCount=1 + _i % 4,
        DateCreated=f"{2020 + (_i % 6):04d}-{(1 + _i % 12):02d}-{(1 + _i % 27):02d}T00:00:00Z",
        PremiereDate=f"{_year:04d}-{(1 + _i % 12):02d}-{(1 + _i % 27):02d}T00:00:00Z",
        Overview=f"{_title} — a sample show generated for the filter bar fixture.",
    )
    _gen_series.append(item(f"s{len(SERIES) + _i + 1}", "Series", _title, _year, **_extra))
    if _i % 7 == 0:
        FAVORITES.add(_gen_series[-1]["Id"])
    if _i % 5 == 0:
        USERDATA[_gen_series[-1]["Id"]] = (0, True)
SERIES.extend(_gen_series)

# Query helpers that mirror Jellyfin's `/Items` filters and sorts for the fixture.
def qarg(query, name, default=None):
    for k, v in query.items():
        if k.lower() == name.lower():
            return v[0] if v else default
    return default


def qbool(query, name):
    raw = qarg(query, name)
    if raw is None or raw == "":
        return None
    return str(raw).lower() == "true"


def split_pipe(raw):
    if not raw:
        return []
    if "|" in raw:
        return [p.strip() for p in raw.split("|") if p.strip()]
    return [p.strip() for p in raw.split(",") if p.strip()]


def split_comma(raw):
    if not raw:
        return []
    return [p.strip() for p in raw.split(",") if p.strip()]


def query_items(pool, query):
    genres = [g.lower() for g in split_pipe(qarg(query, "genres"))]
    years = set(int(y) for y in split_comma(qarg(query, "years")) if y.lstrip("-").isdigit())
    ratings = [r.lower() for r in split_pipe(qarg(query, "officialratings"))]
    min_cr_raw = qarg(query, "mincommunityrating")
    min_cr = float(min_cr_raw) if min_cr_raw not in (None, "") else None
    filters = [f.lower() for f in split_comma(qarg(query, "filters"))]
    is_played = qbool(query, "isplayed")
    is_favorite = qbool(query, "isfavorite")
    is_4k = qbool(query, "is4k")
    is_hd = qbool(query, "ishd")
    studios = [s.lower() for s in split_pipe(qarg(query, "studios"))]
    statuses = [s.lower() for s in split_comma(qarg(query, "seriesstatus"))]

    matched = []
    for x in pool:
        with LOCK:
            pos, played = USERDATA.get(x["Id"], (0, False))
        fav = x["Id"] in FAVORITES
        xgenres = [g.lower() for g in x.get("Genres", [])]
        if genres and not any(g in xgenres for g in genres):
            continue
        if years and x.get("ProductionYear") not in years:
            continue
        if ratings and (x.get("OfficialRating") or "").lower() not in ratings:
            continue
        if min_cr is not None and (x.get("CommunityRating") or 0) < min_cr:
            continue
        if is_played is not None and played != is_played:
            continue
        if is_favorite is not None and fav != is_favorite:
            continue
        ok = True
        for tok in filters:
            if tok in ("isunplayed", "unplayed") and played:
                ok = False
            elif tok == "isplayed" and not played:
                ok = False
            elif tok == "isresumable" and not (pos > 0 and not played):
                ok = False
            elif tok == "isfavorite" and not fav:
                ok = False
        if not ok:
            continue
        height, _hdr = item_height(x)
        if is_4k is not None and (height >= 2160) != is_4k:
            continue
        if is_hd is not None and (height >= 720) != is_hd:
            continue
        if studios:
            xstudios = [(st.get("Name") or "").lower() for st in x.get("Studios", [])]
            if not any(s in xstudios for s in studios):
                continue
        if statuses and (x.get("Status") or "").lower() not in statuses:
            continue
        matched.append(x)

    sort_by = (qarg(query, "sortby") or "SortName").split(",")[0].strip().lower()
    order = (qarg(query, "sortorder") or "Ascending").split(",")[0].strip().lower()
    def sort_key(x):
        if sort_by in ("sortname", "name"):
            v = x["Name"].lower()
        elif sort_by == "datecreated":
            v = x.get("DateCreated") or ""
        elif sort_by in ("premieredate", "startdate"):
            v = x.get("PremiereDate") or ""
        elif sort_by == "communityrating":
            v = float(x.get("CommunityRating") or 0)
        elif sort_by == "runtime":
            v = int(x.get("RunTimeTicks") or 0)
        elif sort_by == "productionyear":
            v = int(x.get("ProductionYear") or 0)
        else:
            v = x["Name"].lower()
        return (v, x["Id"])
    if sort_by == "random":
        import random
        matched.sort(key=lambda x: x["Id"])
        random.Random(len(matched)).shuffle(matched)
    else:
        matched.sort(key=sort_key, reverse=(order == "descending"))

    total = len(matched)
    start_raw = qarg(query, "startindex")
    start = int(start_raw) if start_raw not in (None, "") else 0
    limit_raw = qarg(query, "limit")
    limit = int(limit_raw) if limit_raw not in (None, "") else 0
    page_items = matched[start:start + limit] if limit > 0 else matched[start:]
    return page_items, total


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
    x["UserData"] = {"Played": played, "IsFavorite": x["Id"] in FAVORITES, "PlaybackPositionTicks": pos}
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
        if path in ("/Items/Filters", "/Items/Filters2"):
            parent = qarg(query, "parentid")
            types = (qarg(query, "includeitemtypes") or "").lower()
            if parent == "lib-movies" or (not parent and "movie" in types):
                pool = MOVIES
            elif parent == "lib-shows" or (not parent and "series" in types):
                pool = SERIES
            else:
                pool = MOVIES + SERIES
            genres = sorted({g for x in pool for g in x.get("Genres", [])}, key=str.lower)
            ratings = sorted({x["OfficialRating"] for x in pool if x.get("OfficialRating")}, key=str.lower)
            years = sorted({x["ProductionYear"] for x in pool if x.get("ProductionYear")})
            if path == "/Items/Filters2":
                return self.send_json({"Genres": [{"Name": g, "Id": f"genre-{i}"} for i, g in enumerate(genres)], "Tags": []})
            return self.send_json({"Genres": genres, "OfficialRatings": ratings, "Years": years, "Tags": []})
        if path == "/Items":
            parent = qarg(query, "parentid")
            if parent == "lib-movies":
                page_items, total = query_items(MOVIES, query)
                return self.send_json({"Items": uds(page_items), "TotalRecordCount": total})
            if parent == "lib-shows":
                page_items, total = query_items(SERIES, query)
                return self.send_json({"Items": uds(page_items), "TotalRecordCount": total})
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
                        return self.send_json(out)
            for series_id, eps in ALL_EPISODES.items():
                for e in eps:
                    if e["Id"] == wanted:
                        return self.send_json(ud(e))
            return self.send_json({}, 404)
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
