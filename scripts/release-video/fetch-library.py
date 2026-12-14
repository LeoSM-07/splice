#!/usr/bin/env python3
"""Builds the release video's demo library: real titles with real artwork.

    python3 scripts/release-video/fetch-library.py OUT_DIR

Writes OUT_DIR/library.json and downloads the artwork it names into OUT_DIR/images/. Nothing
here needs an API key:

- Movies come from Radarr's public metadata proxy (api.radarr.video), which mirrors TMDB: the
  poster, backdrop and cast headshots are image.tmdb.org URLs.
- Shows come from Sonarr's public proxy (skyhook.sonarr.tv), which mirrors TheTVDB: poster,
  fanart, clear logo, seasons, episodes with their stills, and the cast.

Both are cached in OUT_DIR/meta/ so a re-run only fetches what is missing. The artwork stays
out of the repository (it is the studios'); `demo-jellyfin.py` serves it to Splice.
"""
import json
import os
import re
import sys
import time
import urllib.parse
import urllib.request
from concurrent.futures import ThreadPoolExecutor

UA = "splice-release-video/1.0"

# (title, year). Recent releases, popular classics and a deep bench of comedy and horror so the
# Genre filter has something to show.
MOVIES = [
    ("Dune: Part Two", 2024), ("Oppenheimer", 2023), ("Dune", 2021), ("Arrival", 2016),
    ("Blade Runner 2049", 2017), ("Amélie", 2001), ("Past Lives", 2023), ("Poor Things", 2023),
    ("Anatomy of a Fall", 2023), ("The Holdovers", 2023), ("Barbie", 2023), ("Conclave", 2024),
    ("Anora", 2024), ("The Substance", 2024), ("Challengers", 2024), ("Nosferatu", 2024),
    ("The Brutalist", 2024), ("Sinners", 2025), ("Weapons", 2025), ("One Battle After Another", 2025),
    ("F1", 2025), ("Parasite", 2019), ("Everything Everywhere All at Once", 2022),
    ("The Grand Budapest Hotel", 2014), ("La La Land", 2016), ("Interstellar", 2014),
    ("Inception", 2010), ("The Dark Knight", 2008), ("Spirited Away", 2001), ("Whiplash", 2014),
    ("Mad Max: Fury Road", 2015), ("Get Out", 2017), ("Hereditary", 2018), ("Midsommar", 2019),
    ("The Shining", 1980), ("Alien", 1979), ("Knives Out", 2019), ("The Banshees of Inisherin", 2022),
    ("Lady Bird", 2017), ("Moonlight", 2016), ("Her", 2013), ("Drive", 2011), ("Superbad", 2007),
    ("Shaun of the Dead", 2004), ("Hot Fuzz", 2007), ("Paddington 2", 2017), ("The Menu", 2022),
    ("Talk to Me", 2023), ("Nope", 2022), ("The Nice Guys", 2016), ("Booksmart", 2019),
    ("Pulp Fiction", 1994), ("The Godfather", 1972), ("Back to the Future", 1985), ("Jaws", 1975),
    ("In the Mood for Love", 2000), ("Portrait of a Lady on Fire", 2019), ("Top Gun: Maverick", 2022),
    ("Spider-Man: Across the Spider-Verse", 2023), ("Barbarian", 2022), ("A Quiet Place", 2018),
    ("Groundhog Day", 1993), ("The Big Lebowski", 1998), ("Ghostbusters", 1984), ("Scream", 1996),
    ("The Social Network", 2010), ("Little Miss Sunshine", 2006), ("Juno", 2007),
    ("The Witch", 2015), ("It Follows", 2014), ("Us", 2019), ("Zodiac", 2007),
]

# (title, first-aired year, how many seasons of episodes and stills to fetch; 0 = metadata only)
SHOWS = [
    ("Severance", 2022, 2), ("The Bear", 2022, 4), ("Modern Family", 2009, 11), ("The Last of Us", 2023, 2),
    ("Succession", 2018, 1), ("The White Lotus", 2021, 1), ("Andor", 2022, 1), ("Slow Horses", 2022, 1),
    ("Shōgun", 2024, 1), ("Fleabag", 2016, 1), ("Ted Lasso", 2020, 1), ("Abbott Elementary", 2021, 1),
    ("Breaking Bad", 2008, 1), ("Better Call Saul", 2015, 1), ("The Office", 2005, 1), ("Arcane", 2021, 1),
    ("Stranger Things", 2016, 1), ("House of the Dragon", 2022, 1), ("Dark", 2017, 1),
    ("True Detective", 2014, 1), ("Nathan for You", 2013, 1), ("The Studio", 2025, 1), ("The Pitt", 2025, 1),
    ("Hacks", 2021, 1), ("Only Murders in the Building", 2021, 1), ("Twin Peaks", 1990, 1),
    ("Mad Men", 2007, 1), ("The Sopranos", 1999, 1), ("Chernobyl", 2019, 1), ("Station Eleven", 2021, 1),
    ("Silo", 2023, 1), ("Pachinko", 2022, 1), ("Mr. Robot", 2015, 1), ("Atlanta", 2016, 1),
    ("Fargo", 2014, 1), ("Normal People", 2020, 1), ("The Rehearsal", 2022, 1), ("Adolescence", 2025, 1),
]


# The demo user's avatar: Vermeer's "Girl with a Pearl Earring" (public domain, Wikimedia
# Commons), cropped square around the face.
AVATAR = ("https://upload.wikimedia.org/wikipedia/commons/thumb/0/0f/1665_Girl_with_a_Pearl_Earring.jpg/"
          "1280px-1665_Girl_with_a_Pearl_Earring.jpg")


def avatar(out):
    dst = os.path.join(out, "avatar.jpg")
    if os.path.exists(dst) or not download(out, AVATAR):
        return
    try:
        from PIL import Image
    except ImportError:
        print("  Pillow missing: the avatar is the uncropped painting", flush=True)
        import shutil
        shutil.copy(file_for(out, AVATAR), dst)
        return
    with Image.open(file_for(out, AVATAR)) as im:
        w, h = im.size
        side, cx, cy = int(w * 0.62), int(w * 0.47), int(h * 0.45)
        im = im.convert("RGB").crop((cx - side // 2, cy - side // 2, cx + side // 2, cy + side // 2))
        im.resize((512, 512), Image.Resampling.LANCZOS).save(dst, quality=92)


def slug(title, year):
    s = title.lower().replace("é", "e").replace("ō", "o")
    return re.sub(r"[^a-z0-9]+", "-", s).strip("-") + f"-{year}"


def get_json(url, cache):
    if os.path.exists(cache):
        with open(cache) as f:
            return json.load(f)
    for attempt in range(4):
        try:
            req = urllib.request.Request(url, headers={"User-Agent": UA})
            with urllib.request.urlopen(req, timeout=30) as r:
                data = json.load(r)
            break
        except Exception as e:  # noqa: BLE001 - retried, then raised
            if attempt == 3:
                raise
            print(f"  retry {url}: {e}", flush=True)
            time.sleep(1.5 * (attempt + 1))
    os.makedirs(os.path.dirname(cache), exist_ok=True)
    with open(cache, "w") as f:
        json.dump(data, f)
    return data


def tmdb(url, size):
    """A TMDB image URL at one of its stock sizes (w185, w780, w1280, original)."""
    return re.sub(r"/t/p/[^/]+/", f"/t/p/{size}/", url) if url else None


def movie(out, title, year):
    meta = os.path.join(out, "meta")
    q = urllib.parse.urlencode({"q": title, "year": year})
    hits = get_json(f"https://api.radarr.video/v1/search?{q}", os.path.join(meta, f"radarr-search-{slug(title, year)}.json"))
    def norm(t):
        return re.sub(r"[^a-z0-9]+", "", (t or "").lower())
    hit = (next((h for h in hits if h.get("Year") == year and norm(h.get("Title")) == norm(title)), None)
           or next((h for h in hits if h.get("Year") == year), None) or (hits[0] if hits else None))
    if not hit:
        print(f"  no movie for {title} ({year})", flush=True)
        return None
    d = get_json(f"https://api.radarr.video/v1/movie/{hit['TmdbId']}", os.path.join(meta, f"radarr-{hit['TmdbId']}.json"))
    imgs = {i["CoverType"]: i["Url"] for i in d.get("Images", [])}
    cert = next((c["Certification"] for c in d.get("Certifications", []) if c.get("Country") == "US" and c.get("Certification")), None)
    ratings = d.get("MovieRatings") or {}
    score = (ratings.get("Imdb") or {}).get("Value") or (ratings.get("Tmdb") or {}).get("Value")
    cast = []
    for c in (d.get("Credits") or {}).get("Cast", [])[:10]:
        head = next((i["Url"] for i in c.get("Images", []) if i.get("CoverType") == "Headshot"), None)
        cast.append({"name": c["Name"], "role": c.get("Character") or "", "type": "Actor", "image": tmdb(head, "w185")})
    for c in (d.get("Credits") or {}).get("Crew", []):
        if c.get("Job") == "Director":
            head = next((i["Url"] for i in c.get("Images", []) if i.get("CoverType") == "Headshot"), None)
            cast.append({"name": c["Name"], "role": "Director", "type": "Director", "image": tmdb(head, "w185")})
    return {
        "id": slug(d["Title"], year), "kind": "Movie", "title": d["Title"], "year": year,
        "overview": d.get("Overview") or "", "runtime": d.get("Runtime") or 0, "genres": d.get("Genres") or [],
        "rating": cert, "score": round(float(score), 1) if score else None,
        "studio": d.get("Studio"), "premiere": d.get("Premier") or d.get("InCinema"),
        "poster": tmdb(imgs.get("Poster"), "w780"), "backdrop": tmdb(imgs.get("Fanart"), "original"),
        "logo": None, "people": cast,
    }


def show(out, title, year, seasons_wanted):
    meta = os.path.join(out, "meta")
    q = urllib.parse.urlencode({"term": title})
    hits = get_json(f"https://skyhook.sonarr.tv/v1/tvdb/search/en/?{q}", os.path.join(meta, f"skyhook-search-{slug(title, year)}.json"))
    hit = next((h for h in hits if (h.get("firstAired") or "").startswith(str(year)) and h["title"].lower().startswith(title.lower()[:4])), None)
    hit = hit or next((h for h in hits if (h.get("firstAired") or "").startswith(str(year))), None) or (hits[0] if hits else None)
    if not hit:
        print(f"  no show for {title} ({year})", flush=True)
        return None
    d = get_json(f"https://skyhook.sonarr.tv/v1/tvdb/shows/en/{hit['tvdbId']}", os.path.join(meta, f"skyhook-{hit['tvdbId']}.json"))
    imgs = {}
    for i in d.get("images", []):
        imgs.setdefault(i["coverType"], i["url"])
    sid = slug(title, year)
    seasons = sorted({e["seasonNumber"] for e in d.get("episodes", []) if e.get("seasonNumber")})
    episodes = []
    for e in d.get("episodes", []):
        n = e.get("seasonNumber") or 0
        if n < 1 or e.get("episodeNumber") is None:
            continue
        episodes.append({
            "id": f"{sid}-s{n}e{e['episodeNumber']}", "season": n, "number": e["episodeNumber"],
            "title": e.get("title") or f"Episode {e['episodeNumber']}", "overview": e.get("overview") or "",
            "runtime": e.get("runtime") or d.get("runtime") or 30, "aired": e.get("airDate"),
            "still": e.get("image") if n <= seasons_wanted else None,
        })
    episodes.sort(key=lambda e: (e["season"], e["number"]))
    rating = (d.get("rating") or {}).get("value")
    return {
        # Skyhook disambiguates some names, "The Studio (2025)": the library shows the plain title.
        "id": sid, "kind": "Series", "title": re.sub(r"\s*\([^)]*\)$", "", d["title"]), "year": year,
        "overview": d.get("overview") or "", "genres": d.get("genres") or [],
        "rating": d.get("contentRating"), "score": round(float(rating), 1) if rating else None,
        "studio": d.get("network") or d.get("originalNetwork"),
        "status": "Continuing" if (d.get("status") or "").lower() == "continuing" else "Ended",
        "premiere": d.get("firstAired"), "ended": d.get("lastAired"), "runtime": d.get("runtime") or 30,
        "poster": imgs.get("Poster"), "backdrop": imgs.get("Fanart"), "logo": imgs.get("Clearlogo"),
        "seasons": seasons, "episodes": episodes,
        "people": [{"name": a["name"], "role": a.get("character") or "", "type": "Actor", "image": a.get("image")}
                   for a in d.get("actors", [])[:10]],
    }


def file_for(out, url):
    """Where an artwork URL is kept: images/<host>/<path>, so different sources never clash."""
    p = urllib.parse.urlparse(url)
    return os.path.join(out, "images", p.netloc, p.path.lstrip("/"))


def download(out, url):
    path = file_for(out, url)
    if os.path.exists(path):
        return True
    os.makedirs(os.path.dirname(path), exist_ok=True)
    for attempt in range(4):
        try:
            req = urllib.request.Request(url, headers={"User-Agent": UA})
            with urllib.request.urlopen(req, timeout=60) as r:
                data = r.read()
            with open(path + ".part", "wb") as f:
                f.write(data)
            os.replace(path + ".part", path)
            return True
        except Exception as e:  # noqa: BLE001
            if attempt == 3:
                print(f"  failed {url}: {e}", flush=True)
                return False
            time.sleep(1.5 * (attempt + 1))


def main():
    if len(sys.argv) != 2:
        sys.exit(__doc__)
    out = sys.argv[1]
    os.makedirs(out, exist_ok=True)
    with ThreadPoolExecutor(6) as pool:
        movies = [m for m in pool.map(lambda t: movie(out, *t), MOVIES) if m]
        shows = [s for s in pool.map(lambda t: show(out, *t), SHOWS) if s]
    urls = set()
    for x in movies + shows:
        for k in ("poster", "backdrop", "logo"):
            if x.get(k):
                urls.add(x[k])
        for p in x["people"]:
            if p.get("image"):
                urls.add(p["image"])
        for e in x.get("episodes", []):
            if e.get("still"):
                urls.add(e["still"])
    print(f"{len(movies)} movies, {len(shows)} shows, {len(urls)} images", flush=True)
    with ThreadPoolExecutor(12) as pool:
        ok = list(pool.map(lambda u: download(out, u), sorted(urls)))
    missing = {u for u, good in zip(sorted(urls), ok) if not good}
    # Leave out anything whose download failed, so the server never names a missing file.
    for x in movies + shows:
        for k in ("poster", "backdrop", "logo"):
            if x.get(k) in missing:
                x[k] = None
        for p in x["people"]:
            if p.get("image") in missing:
                p["image"] = None
        for e in x.get("episodes", []):
            if e.get("still") in missing:
                e["still"] = None
    avatar(out)
    with open(os.path.join(out, "library.json"), "w") as f:
        json.dump({"movies": movies, "shows": shows}, f, indent=1, ensure_ascii=False)
    print(f"wrote {os.path.join(out, 'library.json')} ({len(missing)} images missing)")


if __name__ == "__main__":
    main()
