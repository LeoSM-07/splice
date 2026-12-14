"""The release video's shots: a Splice scene and what the pointer and keyboard do in it.

Steps (times in seconds):
    wait(s)                      hold still
    move(target, dur, arc)       glide the pointer to a target on an eased path (smootherstep),
                                 bowed sideways by `arc` x the distance
    click(hold)                  press and release where the pointer is
    key(name, **mods)            a key press ("Escape", "Enter", cmd=True …)
    type(text, every)            type into the focused field, a character every `every` s
    scroll(dy, dur)              a trackpad scroll of dy points under the pointer, eased
    mark(name)                   name this frame for compose.py

A target is T("element/key", within="ancestor/key", ax=0.5, ay=0.5, dx=0, dy=0): the point
(ax, ay) across the element's box, moved by (dx, dy) points; or an (x, y) tuple in points.
"""
from dataclasses import dataclass, field


@dataclass(frozen=True)
class T:
    key: str
    within: str = None
    ax: float = 0.5
    ay: float = 0.5
    dx: float = 0.0
    dy: float = 0.0


@dataclass
class Shot:
    name: str
    scene: str
    steps: list
    pointer: tuple = (900.0, 620.0)
    env: dict = field(default_factory=dict)
    # 1240 x 756 pt: the Movies grid's second row and Home's Next Up end just above the panel's
    # bottom edge, so a held frame never cuts a row through its titles.
    size: tuple = (1240, 756)


def wait(s): return ("wait", s)
def move(target, dur=0.6, arc=0.06): return ("move", target, dur, arc)
def click(hold=0.09): return ("click", hold)
def key(name, **mods): return ("key", name, mods)
def type_(text, every=0.075): return ("type", text, every)
def scroll(dy, dur=0.9): return ("scroll", dy, dur)
def mark(name): return ("mark", name)


TAB_MOVIES = T("segment1", within="titlebar/tabs")
TAB_SHOWS = T("segment2", within="titlebar/tabs")

SHOTS = [
    # Home → Movies, then Genre: Comedy, then Horror; the grid reflows on its springs.
    Shot("movies", "home", pointer=(760.0, 330.0), steps=[
        wait(0.5),
        move(TAB_MOVIES, 0.75), mark("tab"), click(),
        wait(0.7),
        move(T("filter/chip/genre"), 0.8), click(),
        wait(0.45),
        move(T("filter/opt/genre/g:Comedy", ax=0.3), 0.55), mark("comedy"), click(),
        wait(1.15),
        move(T("filter/opt/genre/g:Horror", ax=0.3), 0.45), mark("horror"), click(),
        wait(1.1),
        move((700.0, 120.0), 0.6, arc=0.03), mark("close"), click(),
        wait(1.4),
    ]),
    # Home: Modern Family from Next Up flies into its page; scroll to the seasons, pick one.
    Shot("detail", "home", pointer=(640.0, 260.0), steps=[
        wait(0.45),
        move(T("plaque-pic/modern-family-2009-s3e9"), 0.8), mark("open"), click(),
        wait(1.6),
        move((760.0, 560.0), 0.5, arc=0.02),
        scroll(330.0, 1.1),
        wait(0.35),
        move(T("segment4", within="seasons/list"), 0.7), mark("season"), click(),
        wait(1.6),
    ]),
]
