"""The release video's shots: a Splice scene and what the pointer and keyboard do in it.

Steps (times in seconds):
    wait(s)                      hold still
    move(target, dur, arc)       glide the pointer to a target on an eased path (smootherstep),
                                 bowed sideways by `arc` x the distance
    click(hold, leaves=False)    press and release where the pointer is; `leaves` when the click
                                 replaces what was under the pointer (the cursor turns back into
                                 the arrow)
    key(name, **mods)            a key press ("Escape", "Enter", ",", cmd=True …)
    type(text, every)            type into the focused field, a character every `every` s
    scroll(dy, dur)              a trackpad scroll of dy points under the pointer, eased
    mark(name)                   name this frame for edit.py

A target is T("element/key", within="ancestor/key", ax=0.5, ay=0.5, dx=0, dy=0, cursor="hand"):
the point (ax, ay) across the element's box, moved by (dx, dy) points, and the cursor macOS
shows over it; or an (x, y) tuple in points (the arrow).

The app runs at its own speed throughout: only the waits between actions are short.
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
    cursor: str = "hand"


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
def move(target, dur=0.42, arc=0.05): return ("move", target, dur, arc)
def click(hold=0.07, leaves=False): return ("click", hold, leaves)
def key(name, **mods): return ("key", name, mods)
def type_(text, every=0.06): return ("type", text, every)
def scroll(dy, dur=0.7): return ("scroll", dy, dur)
def mark(name): return ("mark", name)


TAB_MOVIES = T("segment1", within="titlebar/tabs")

SHOTS = [
    # Home, the pointer drifting over Continue Watching; then Movies, Genre: Comedy, Horror.
    Shot("browse", "home", pointer=(1010.0, 520.0), steps=[
        wait(0.15),
        move(T("plaque-pic/dune-part-two-2024", ay=0.42), 0.55),
        move(T("plaque-pic/the-bear-2022-s4e2", ay=0.45), 0.45, arc=0.02),
        wait(0.25),
        move(TAB_MOVIES, 0.45), mark("tab"), click(),
        wait(0.45),
        move(T("filter/chip/genre"), 0.42), mark("genre"), click(),
        wait(0.25),
        move(T("filter/opt/genre/g:Comedy", ax=0.3), 0.35), mark("comedy"), click(),
        wait(0.6),
        move(T("filter/opt/genre/g:Horror", ax=0.3), 0.3), mark("horror"), click(),
        wait(0.55),
        move((720.0, 118.0), 0.38, arc=0.03), mark("close"), click(),
        wait(0.6),
    ]),
    # Home: Modern Family from Next Up flies into its page; scroll to the seasons, pick one.
    Shot("detail", "home", pointer=(640.0, 300.0), steps=[
        wait(0.1),
        move(T("plaque-pic/modern-family-2009-s3e9"), 0.5), mark("open"), click(leaves=True),
        wait(0.95),
        move((780.0, 560.0), 0.35, arc=0.02),
        scroll(360.0, 0.75),
        wait(0.1),
        move(T("segment4", within="seasons/list"), 0.45), mark("season"), click(),
        wait(0.9),
    ]),
    # The titlebar search: "nathan for", its best match, Return opens the show.
    Shot("search", "video-home", pointer=(860.0, 300.0), steps=[
        wait(0.1),
        move(T("titlebar/search", cursor="ibeam"), 0.45), mark("field"), click(),
        wait(0.15),
        mark("typing"), type_("nathan for", 0.065),
        wait(0.75),
        mark("enter"), key("Enter"),
        wait(1.1),
    ]),
    # ⌘, opens Settings; Labs; two labs switched on.
    Shot("labs", "video-home", pointer=(900.0, 420.0), steps=[
        wait(0.1),
        mark("settings"), key(",", cmd=True),
        wait(0.35),
        move(T("settings/nav/labs"), 0.45), mark("labs"), click(),
        wait(0.35),
        move(T("labs/toggle/skip-segments"), 0.45), mark("skip"), click(),
        wait(0.3),
        move(T("labs/toggle/trickplay"), 0.4), mark("trickplay"), click(),
        wait(0.7),
    ]),
    # Severance, in its intro: Skip Intro, then scrub previews along the bar.
    Shot("player", "video-player", pointer=(1000.0, 420.0),
         env={"SPLICE_TEST_ITEM": "severance-2022-s2e3", "SPLICE_TEST_START": "21.0",
              "SPLICE_TEST_TITLE": "Severance", "SPLICE_TEST_SUBTITLE": "S2:E3 · Who Is Alive?",
              "SPLICE_LABS": "skip-segments,trickplay", "SPLICE_TEST_SILENT": "1"},
         steps=[
             wait(0.85),
             move(T("player/skip"), 0.5), mark("skip"), click(),
             wait(0.5),
             # Onto the bar from straight above, so the hover starts where the scrub does.
             move(T("player/seek", ax=0.2, dy=-46.0, cursor="arrow"), 0.45, arc=0.03),
             move(T("player/seek", ax=0.2), 0.2, arc=0.0), mark("scrub"),
             move(T("player/seek", ax=0.62), 1.3, arc=0.0),
             wait(0.45),
         ]),
]
