"""Splice's dark theme, for the video's own frames (backgrounds, cards, captions, end card).

Every value is the app's: `src/view.rs` (`theme`, which drops the chroma of Rune's
`tok::theme(true)` and sets the #080808 window and #161616 panel), `src/popover.rs` (the
#242424 menu surface, its ink and its floating elevation) and Rune's `tok::accent(0, true)`.
The OKLCH tokens are converted here exactly as Rune does (OKLab -> linear sRGB -> sRGB).
"""
import math
import os


def _lin_to_srgb(c):
    c = min(max(c, 0.0), 1.0)
    return 12.92 * c if c <= 0.0031308 else 1.055 * c ** (1 / 2.4) - 0.055


def oklch(l, c=0.0, h=0.0):
    """An OKLCH colour as 8-bit sRGB."""
    a, b = c * math.cos(math.radians(h)), c * math.sin(math.radians(h))
    l_ = l + 0.3963377774 * a + 0.2158037573 * b
    m_ = l - 0.1055613458 * a - 0.0638541728 * b
    s_ = l - 0.0894841775 * a - 1.2914855480 * b
    l3, m3, s3 = l_ ** 3, m_ ** 3, s_ ** 3
    r = 4.0767416621 * l3 - 3.3077115913 * m3 + 0.2309699292 * s3
    g = -1.2684380046 * l3 + 2.6097574011 * m3 - 0.3413193965 * s3
    bl = -0.0041960863 * l3 - 0.7034186147 * m3 + 1.7076147010 * s3
    return tuple(round(_lin_to_srgb(v) * 255) for v in (r, g, bl))


def hexrgb(v):
    return ((v >> 16) & 255, (v >> 8) & 255, v & 255)


# view.rs `theme(true)`: the window/titlebar root and the inset panel (cards share it).
BG = hexrgb(0x080808)
CARD = hexrgb(0x161616)
# Rune tok::theme(true) inks, chroma dropped by view.rs `neutral`.
TEXT = oklch(0.955)
TEXT_SECONDARY = oklch(0.72)
INDICATOR = oklch(0.43)
# White overlays (linear-light alphas in Rune's tokens).
CARD_BORDER_A = 0.05
SEPARATOR_A = 0.055
# popover.rs: the menu surface and its ink.
SURFACE = hexrgb(0x242424)
SURFACE_TEXT = hexrgb(0xFAFAFA)
# popover.rs `menu_elevation(dark)`: two soft drops, a half-point white ring, a top highlight.
ELEVATION = [
    dict(y=8.0, blur=16.0, color=(0, 0, 0), alpha=0.30),
    dict(y=4.0, blur=8.0, color=(0, 0, 0), alpha=0.30),
]
RING = dict(spread=0.5, color=(255, 255, 255), alpha=0.16)
TOP_HIGHLIGHT = dict(y=-0.5, color=(255, 255, 255), alpha=0.06)
# tok::accent(0, true): blue, the progress bars and watched marks.
ACCENT = oklch(0.66, 0.17, 256.0)

# Radii (points): view.rs PANEL_R, popover.rs SURFACE_R / ROW_R; a macOS window's corners.
PANEL_R = 12.0
SURFACE_R = 6.0
ROW_R = 4.0
WINDOW_R = 10.0

# Type: Rune's bundled Inter (Splice's static faces are 400/500/600; its 700-weight titles
# render with SemiBold). Sizes from view.rs: H1 26/700, H2 18/650, BODY 14, SMALL 12.5.
_RUNE = None


def rune_assets():
    global _RUNE
    if _RUNE is None:
        root = os.path.expanduser("~/.cargo/git/checkouts")
        for d in sorted(os.listdir(root)):
            if d.startswith("rune-"):
                p = os.path.join(root, d, "d81a070", "crates", "rune", "assets")
                if os.path.isdir(p):
                    _RUNE = p
                    break
    if _RUNE is None:
        raise SystemExit("Rune's checkout (d81a070) not found under ~/.cargo/git/checkouts")
    return _RUNE


def font(weight=400):
    name = {400: "Inter-Regular.ttf", 500: "Inter-Medium.ttf", 600: "Inter-SemiBold.ttf"}[weight]
    return os.path.join(rune_assets(), name)


if __name__ == "__main__":
    for k in ("BG", "CARD", "TEXT", "TEXT_SECONDARY", "INDICATOR", "SURFACE", "SURFACE_TEXT", "ACCENT"):
        r, g, b = globals()[k]
        print(f"{k:15} #{r:02x}{g:02x}{b:02x}")
