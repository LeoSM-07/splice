#!/usr/bin/env python3
"""A tiny fake Jellyfin server for the web MVP: just enough endpoints and sample data to sign
in, browse Home, Movies/Shows, open a detail page and search, with no real media.

    python3 scripts/dev-jellyfin.py --port 18097

Then in the app enter http://127.0.0.1:18097 and sign in with any username and password. Images
are a tiny placeholder; posters fall back to the app's BlurHash/grey placeholders. Not a Jellyfin
implementation: it answers only the routes the browser client uses.
"""
import argparse
import base64
import json
import re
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

def home(enable_resumable=True):
    """The three Home rows, shaped like a real server's.

    NextUp follows Jellyfin's `enableResumable` (default true): a show whose episode is in
    progress has that episode as its next-up episode, so it lands in both rows unless the
    client asks for `enableResumable=false` as jellyfin-web does.
    """
    resume = [dict(ALL_EPISODES["s1"][0]), dict(ALL_EPISODES["s2"][1])]
    for e, pos, pct in ((resume[0], 1_200_000_000, 40.0), (resume[1], 2_400_000_000, 80.0)):
        e["UserData"] = {"Played": False, "IsFavorite": False, "PlaybackPositionTicks": pos, "PlayedPercentage": pct}
    next_up = [dict(ALL_EPISODES["s3"][0])]
    if enable_resumable:
        next_up.insert(0, resume[0])
    latest = [{"Items": MOVIES[:6] + SERIES[:2]}]
    return resume, next_up, latest

class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, fmt, *args):
        pass

    def cors(self):
        self.send_header("Access-Control-Allow-Origin", "*")
        self.send_header("Access-Control-Allow-Headers", "authorization, content-type")
        self.send_header("Access-Control-Allow-Methods", "GET, POST, DELETE, OPTIONS")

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

    def do_OPTIONS(self):
        self.send_empty()

    def do_DELETE(self):
        self.body()
        self.send_json({})

    def do_POST(self):
        path = urlparse(self.path).path
        self.body()
        if path.endswith("/AuthenticateByName"):
            return self.send_json({"AccessToken": "dev-token", "ServerId": "dev-server",
                                   "User": {"Id": "u1", "Name": "leo", "PrimaryImageTag": None}})
        if re.match(r"^/Items/[^/]+/PlaybackInfo$", path):
            return self.send_json({"MediaSources": [], "PlaySessionId": "dev"})
        return self.send_json({})

    def do_GET(self):
        parsed = urlparse(self.path)
        path, query = parsed.path, parse_qs(parsed.query)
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
            return self.send_json(MOVIES[:6] + SERIES[:2])
        if path == "/UserViews":
            return self.send_json({"Items": [
                {"Id": "lib-movies", "Name": "Movies", "CollectionType": "movies"},
                {"Id": "lib-shows", "Name": "Shows", "CollectionType": "tvshows"},
            ]})
        if path == "/Items":
            if query.get("ParentId", [None])[0] == "lib-movies":
                return self.send_json({"Items": MOVIES, "TotalRecordCount": len(MOVIES)})
            if query.get("ParentId", [None])[0] == "lib-shows":
                return self.send_json({"Items": SERIES, "TotalRecordCount": len(SERIES)})
            term = (query.get("searchTerm") or [""])[0].lower()
            hits = [x for x in MOVIES + SERIES if term in x["Name"].lower()]
            if not term:
                hits = MOVIES + SERIES
            return self.send_json({"Items": hits[:24], "TotalRecordCount": len(hits)})
        m = re.match(r"^/Items/([^/]+)/Similar$", path)
        if m:
            return self.send_json({"Items": MOVIES[:6], "TotalRecordCount": 6})
        m = re.match(r"^/Shows/([^/]+)/Seasons$", path)
        if m:
            seasons = [{"Id": sid, "Name": name} for sid, name in SEASONS.get(m.group(1), [])]
            return self.send_json({"Items": seasons})
        m = re.match(r"^/Shows/([^/]+)/Episodes$", path)
        if m:
            season = (query.get("seasonId") or [None])[0]
            eps = [e for e in ALL_EPISODES.get(m.group(1), []) if e.get("SeasonId") == season]
            return self.send_json({"Items": eps, "TotalRecordCount": len(eps)})
        m = re.match(r"^/Items/([^/]+)$", path)
        if m:
            wanted = m.group(1)
            for pool in (MOVIES, SERIES):
                for x in pool:
                    if x["Id"] == wanted:
                        out = dict(x)
                        out.setdefault("People", [
                            {"Id": "p1", "Name": "Amy Adams", "Type": "Actor", "Role": "Louise Banks"},
                            {"Id": "p2", "Name": "Denis Villeneuve", "Type": "Director"},
                        ])
                        return self.send_json(out)
            for series_id, eps in ALL_EPISODES.items():
                for e in eps:
                    if e["Id"] == wanted:
                        return self.send_json(e)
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
    args = parser.parse_args()
    print(f"Splice dev Jellyfin on http://127.0.0.1:{args.port} (any username/password)")
    ThreadingHTTPServer(("127.0.0.1", args.port), Handler).serve_forever()
