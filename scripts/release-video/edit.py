"""The release video's edit: which captured shots play, for how long, how they dissolve into
each other, where the camera pushes in, and what the captions say.

Times are seconds. A clip's camera is a list of keyframes (t, zoom, (x, y)): at zoom z the
window grows about the app point (x, y) (points), which stays where it sits at rest. Clips
overlap by the incoming clip's `fade` and cross-dissolve over it.
"""
import json
import os
from dataclasses import dataclass, field

FPS = 120
# The window card at rest: 1885 px wide (Splice's 1240 pt window at 0.76 of its 2x frame),
# 58 px from the top, the caption card centred in the band below it.
BASE_W = 1885
WINDOW_TOP = 58
CAPTION_Y = 1323


def smootherstep(x):
    x = min(max(x, 0.0), 1.0)
    return x * x * x * (x * (x * 6 - 15) + 10)


@dataclass
class Clip:
    shot: str = None
    duration: float = 0.0
    src_in: int = 0
    fade: float = 0.6
    camera: list = field(default_factory=list)
    caption: tuple = None
    caption_in: float = 0.5
    caption_out: float = 0.35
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


def proof(m):
    """Checkpoint 2's motion proof: the Genre filter, then a poster flying into its page."""
    mv = lambda name, d=0.0: m.t("movies", name) + d  # noqa: E731
    dt = lambda name, d=0.0: m.t("detail", name) + d  # noqa: E731
    grid = (330.0, 300.0)
    return Edit([
        Clip("movies", m.length("movies"), fade=0.0,
             caption=("Filters that keep up", "Genre, decade, rating, quality, studio"),
             camera=[(0.0, 1.0, grid), (mv("tab", 0.5), 1.0, grid), (mv("comedy", -0.2), 1.1, grid),
                     (mv("close", 0.2), 1.1, grid), (mv("close", 1.3), 1.0, grid)]),
        Clip("detail", m.length("detail"), fade=0.6,
             caption=("Every show, front and centre", "Artwork, seasons and episodes"),
             camera=[(0.0, 1.0, (200.0, 420.0)), (dt("open"), 1.0, (200.0, 420.0)),
                     (dt("open", 1.4), 1.06, (200.0, 420.0)), (dt("season", -1.2), 1.06, (300.0, 520.0)),
                     (dt("season", 1.4), 1.0, (300.0, 520.0))]),
    ])


BUILDERS = {"proof": proof}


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
