"""The release video's edit: which captured shots play, for how long, how they dissolve into
each other, where the camera goes, and what the captions say.

Times are seconds. A clip's camera is a list of keyframes (t, zoom, (x, y)): at zoom z the
window grows about the app point (x, y) (points), which stays where it sits at rest; between
keyframes both ease (smootherstep). Every clip keeps the camera moving a little, so the frame is
rarely still. Clips overlap by the incoming clip's `fade` and cross-dissolve over it.
"""
import json
import math
import os
from dataclasses import dataclass, field

import look
import theme

FPS = 120
# The window card at rest: 1885 px wide (Splice's 1240 pt window at 0.76 of its 2x frame),
# 58 px from the top, the caption card centred in the band below it.
BASE_W = 1885
WINDOW_TOP = 58
CAPTION_Y = 1323
FADE = 0.35

REPO = os.path.abspath(os.path.join(os.path.dirname(__file__), "..", ".."))
ICON = os.path.join(REPO, "macos", "AppIcon-1024.png")
# Where fetch-library.py and export-cursors.swift wrote (compose.py sets it).
LIBRARY = os.environ.get("RELEASE_VIDEO_LIBRARY", "")


def smootherstep(x):
    x = min(max(x, 0.0), 1.0)
    return x * x * x * (x * (x * 6 - 15) + 10)


def ease_out(x):
    x = min(max(x, 0.0), 1.0)
    return 1 - (1 - x) ** 3


@dataclass
class Clip:
    shot: str = None
    duration: float = 0.0
    src_in: int = 0
    fade: float = FADE
    camera: list = field(default_factory=list)
    captions: list = field(default_factory=list)   # (start, end, title, subtitle)
    draw: object = None          # draw(out, t) for cards that aren't app footage

    def opacity(self, t):
        return smootherstep(t / self.fade) if self.fade > 0 else 1.0

    def cursor_opacity(self, t):
        return 1.0


@dataclass
class Edit:
    clips: list

    def timeline(self):
        """(start frame, clip) for every clip, each starting `fade` before the last one ends."""
        out, t = [], 0
        for i, c in enumerate(self.clips):
            start = t if i == 0 else t - round(c.fade * FPS)
            out.append((start, c))
            t = start + round(c.duration * FPS)
        return out

    def total_frames(self):
        start, c = self.timeline()[-1]
        return start + round(c.duration * FPS)


class Marks:
    """A captured shot's frame count and named frames (director.py's marks)."""

    def __init__(self, out_dir):
        self.out_dir = out_dir
        self.cache = {}

    def meta(self, shot):
        if shot not in self.cache:
            with open(os.path.join(self.out_dir, "capture", f"{shot}.json")) as f:
                self.cache[shot] = json.load(f)
        return self.cache[shot]

    def t(self, shot, mark, src_in=0):
        return (self.meta(shot)["marks"][mark] - src_in) / FPS

    def length(self, shot, src_in=0):
        return (self.meta(shot)["frames"] - src_in) / FPS


# ── Cards ────────────────────────────────────────────────────────────────────────────────────

W, H = look.W, look.H


def rise(t, at, dur=0.55):
    """(opacity, upward offset px) of something easing in at `at`."""
    u = ease_out((t - at) / dur)
    return u, (1 - u) * 26


def intro(out, t):
    """The app icon and the name, easing in on the app's background."""
    u, dy = rise(t, 0.05, 0.7)
    icon = look.icon_sprite(ICON, 300)
    look.blit(out, icon, W / 2, H / 2 - 70, opacity=u, dy=dy * 0.6, scale=0.94 + 0.06 * u + 0.012 * t)
    u2, dy2 = rise(t, 0.25)
    name = look.text_sprite("Splice", 600, 84, theme.TEXT, -0.02)
    look.blit(out, name, W / 2, H / 2 + 150, opacity=u2, dy=dy2)


def end_card(out, t):
    """The icon, the name, what it is and where to get it, on a menu-surface card."""
    u, dy = rise(t, 0.1, 0.7)
    look.blit(out, look.icon_sprite(ICON, 260), W / 2, 380, opacity=u, dy=dy * 0.6, scale=0.95 + 0.05 * u + 0.008 * t)
    u, dy = rise(t, 0.3)
    look.blit(out, look.text_sprite("Splice", 600, 96, theme.TEXT, -0.02), W / 2, 640, opacity=u, dy=dy)
    u, dy = rise(t, 0.45)
    look.blit(out, look.text_sprite("A Jellyfin client for Mac", 400, 44, theme.TEXT_SECONDARY, -0.01), W / 2, 728, opacity=u, dy=dy)
    u, dy = rise(t, 0.7)
    site = look.text_sprite("splice.leomindlin.xyz", 500, 36, theme.SURFACE_TEXT, -0.005)
    repo = look.text_sprite("github.com/LeoSM-07/splice", 500, 36, theme.SURFACE_TEXT, -0.005)
    dot = look.text_sprite("·", 500, 36, theme.TEXT_SECONDARY)
    gap = 34
    inner = site.shape[1] + repo.shape[1] + dot.shape[1] + gap * 2
    card = look.surface_card(int(inner + 96), 104, theme.PANEL_R)
    cy = 880
    look.blit(out, card, W / 2, cy, opacity=u, dy=dy)
    x = W / 2 - inner / 2
    for spr in (site, dot, repo):
        look.blit(out, spr, x + spr.shape[1] / 2, cy, opacity=u, dy=dy)
        x += spr.shape[1] + gap


# ── The edit ─────────────────────────────────────────────────────────────────────────────────

def full(m):
    """The release video, about 35 s."""
    b = lambda name, d=0.0: m.t("browse", name) + d  # noqa: E731
    d = lambda name, d_=0.0: m.t("detail", name) + d_  # noqa: E731
    sr = lambda name, d_=0.0: m.t("search", name) + d_  # noqa: E731
    lb = lambda name, d_=0.0: m.t("labs", name) + d_  # noqa: E731
    pl = lambda name, d_=0.0: m.t("player", name) + d_  # noqa: E731
    centre = (620.0, 378.0)
    L = m.length
    return Edit([
        Clip(draw=intro, duration=1.55, fade=0.0),
        Clip("browse", L("browse"),
             captions=[(0.25, b("tab", 0.05), "Your library, at a glance", "Continue Watching, Next Up and what’s new"),
                       (b("tab", 0.2), L("browse") - 0.15, "Filters that keep up", "Genre, decade, rating, quality, studio")],
             camera=[(0.0, 0.965, centre), (b("tab", -0.1), 1.02, (480.0, 260.0)),
                     (b("genre"), 1.03, (330.0, 260.0)), (b("comedy", 0.1), 1.1, (330.0, 300.0)),
                     (b("close"), 1.1, (330.0, 300.0)), (L("browse"), 1.04, (400.0, 330.0))]),
        Clip("detail", L("detail"),
             captions=[(0.2, L("detail") - 0.15, "Every show, front and centre", "Artwork, cast, seasons and episodes")],
             camera=[(0.0, 1.0, (200.0, 450.0)), (d("open"), 1.0, (200.0, 450.0)), (d("open", 1.0), 1.07, (200.0, 420.0)),
                     (d("season", -0.3), 1.06, (300.0, 520.0)), (L("detail"), 1.1, (300.0, 520.0))]),
        Clip("search", L("search"),
             captions=[(0.2, L("search") - 0.15, "Find anything, fast", "Search your whole library as you type")],
             camera=[(0.0, 1.0, (1100.0, 30.0)), (sr("field"), 1.08, (1100.0, 30.0)), (sr("enter"), 1.14, (1050.0, 60.0)),
                     (sr("enter", 0.7), 1.03, (620.0, 360.0)), (L("search"), 1.05, (620.0, 360.0))]),
        Clip("labs", L("labs"),
             captions=[(0.2, L("labs") - 0.15, "Try what’s next in Labs", "Skip intros, scrub previews and more")],
             camera=[(0.0, 1.0, centre), (lb("labs"), 1.04, (700.0, 300.0)), (lb("skip"), 1.12, (1000.0, 330.0)),
                     (L("labs"), 1.14, (1000.0, 380.0))]),
        Clip("player", L("player"),
             captions=[(0.2, L("player") - 0.15, "Skip the intro. Scrub with previews.", "Media segments, trickplay and chapters")],
             camera=[(0.0, 1.0, centre), (pl("skip"), 1.04, (1100.0, 560.0)), (pl("scrub"), 1.06, (500.0, 700.0)),
                     (L("player"), 1.1, (620.0, 700.0))]),
        Clip(draw=end_card, duration=3.6, fade=0.45),
    ])


BUILDERS = {"full": full}


class _Edits(dict):
    """EDITS[name]: the named edit, built against the shots in $RELEASE_VIDEO_OUT."""

    def __missing__(self, name):
        out_dir = os.environ.get("RELEASE_VIDEO_OUT")
        if not out_dir:
            raise KeyError("set RELEASE_VIDEO_OUT to the director's output directory")
        e = BUILDERS[name](Marks(out_dir))
        self[name] = e
        return e


EDITS = _Edits()
