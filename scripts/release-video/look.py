"""The video's own drawing: background, the window card around Splice's frames, caption cards,
traffic lights and the pointer. Everything in Splice's theme (theme.py); numpy + OpenCV + Pillow.

Units: the output is 2560x1440 px. Splice is captured at 2x, so one app point is 2 px in its
frames; the window card is drawn around a frame at whatever scale the shot puts it.
"""
import functools
import math

import cv2
import numpy as np
from PIL import Image, ImageDraw, ImageFont

import theme

W, H = 2560, 1440


def rgb(c):
    return np.array(c, dtype=np.float32) / 255.0


@functools.lru_cache(maxsize=None)
def background():
    """The app's #080808 window colour with a faint lift of its #161616 panel colour behind the
    window, dithered so the 8-bit gradient doesn't band."""
    yy, xx = np.mgrid[0:H, 0:W].astype(np.float32)
    d = np.sqrt(((xx - W / 2) / (W * 0.62)) ** 2 + ((yy - H * 0.42) / (H * 0.70)) ** 2)
    t = np.clip(1.0 - d, 0.0, 1.0) ** 1.6 * 0.55
    bg, card = rgb(theme.BG), rgb(theme.CARD)
    img = bg[None, None, :] * (1 - t[..., None]) + card[None, None, :] * t[..., None]
    rng = np.random.default_rng(7)
    img = img * 255.0 + rng.uniform(-0.5, 0.5, size=img.shape).astype(np.float32)
    return np.clip(img, 0, 255).astype(np.float32) / 255.0


def rounded_mask(w, h, r, ss=4):
    """An anti-aliased rounded-rectangle coverage mask (float32 0..1), supersampled."""
    m = Image.new("L", (w * ss, h * ss), 0)
    ImageDraw.Draw(m).rounded_rectangle((0, 0, w * ss - 1, h * ss - 1), radius=r * ss, fill=255)
    m = m.resize((w, h), Image.Resampling.LANCZOS)
    return np.asarray(m, dtype=np.float32) / 255.0


def shadow(mask, pad, drops):
    """Soft drop shadows under `mask` (padded by `pad` px on every side), as (alpha) float32."""
    h, w = mask.shape
    canvas = np.zeros((h + 2 * pad, w + 2 * pad), np.float32)
    out = np.zeros_like(canvas)
    for d in drops:
        c = canvas.copy()
        y = int(round(d["y"]))
        c[pad + y:pad + y + h, pad:pad + w] = mask
        sigma = max(d["blur"] / 2.0, 0.5)
        c = cv2.GaussianBlur(c, (0, 0), sigma)
        out = 1 - (1 - out) * (1 - c * d["alpha"])
    return out


@functools.lru_cache(maxsize=None)
def window_layers(fw, fh, radius_px, ring_px):
    """For an app frame fw x fh px: its corner mask, the ring (alpha), and the shadow (alpha,
    padded by PAD px). Drawn once at the frame's own resolution; shots warp them with it."""
    pad = 160
    mask = rounded_mask(fw, fh, radius_px)
    # The hairline ring: popover.rs's half-point white ring, here around the window.
    inner = cv2.erode((mask > 0.5).astype(np.uint8), np.ones((3, 3), np.uint8), iterations=max(1, int(ring_px)))
    ring = np.clip(mask - cv2.GaussianBlur(inner.astype(np.float32), (0, 0), 0.6), 0, 1)
    # The floating elevation's two drops, scaled up for a window (points -> px at 2x, x3),
    # plus a wide ambient one so the window lifts off the near-black background.
    drops = [dict(y=e["y"] * 6, blur=e["blur"] * 6, alpha=e["alpha"]) for e in theme.ELEVATION]
    drops.append(dict(y=40, blur=140, alpha=0.55))
    sh = shadow(mask, pad, drops)
    return mask, ring, sh, pad


LIGHTS = [((23.0, 26.0), (0xFF, 0x5F, 0x57), (0xE2, 0x46, 0x3F)),
          ((46.0, 26.0), (0xFE, 0xBC, 0x2E), (0xE1, 0xA1, 0x16)),
          ((69.0, 26.0), (0x28, 0xC8, 0x40), (0x1A, 0xAB, 0x29))]


@functools.lru_cache(maxsize=None)
def traffic_lights(scale=2.0):
    """macOS's close/minimise/zoom buttons where Rune's titlebar puts them (centres at
    23/46/69 pt, 26 pt down, 14 pt across: `--chrome` reports [16, 19, 14, 14] for the first),
    as an RGBA sprite covering the top-left 90x50 pt of the frame."""
    ss = 4
    w, h = int(90 * scale), int(50 * scale)
    im = Image.new("RGBA", (w * ss, h * ss), (0, 0, 0, 0))
    d = ImageDraw.Draw(im)
    r = 7.0 * scale * ss
    for (cx, cy), fill, edge in LIGHTS:
        x, y = cx * scale * ss, cy * scale * ss
        d.ellipse((x - r, y - r, x + r, y + r), fill=edge + (255,))
        ri = r - 0.5 * scale * ss
        d.ellipse((x - ri, y - ri, x + ri, y + ri), fill=fill + (255,))
    im = im.resize((w, h), Image.Resampling.LANCZOS)
    a = np.asarray(im, dtype=np.float32) / 255.0
    return a


def put_lights(frame):
    """Draws the traffic lights onto an app frame (float32 RGB, 2x) in place."""
    s = traffic_lights()
    h, w = s.shape[:2]
    a = s[..., 3:4]
    frame[:h, :w] = frame[:h, :w] * (1 - a) + s[..., :3] * a
    return frame


def affine(scale, cx, cy, fw, fh):
    """The matrix that puts an fw x fh frame's centre at (cx, cy) in the output, scaled."""
    return np.array([[scale, 0, cx - fw * scale / 2], [0, scale, cy - fh * scale / 2]], np.float32)


def composite_window(out, frame, m, opacity=1.0, radius_pt=theme.WINDOW_R):
    """Draws `frame` (float32 RGB, app pixels) as a window card onto `out` with matrix `m`."""
    fh, fw = frame.shape[:2]
    mask, ring, sh, pad = window_layers(fw, fh, int(radius_pt * 2), 1)
    flags = cv2.INTER_LINEAR
    # Shadow first (its matrix offset by the padding).
    ms = m.copy()
    ms[:, 2] -= (m[:, 0] * pad + m[:, 1] * pad)
    a = cv2.warpAffine(sh, ms, (W, H), flags=flags, borderValue=0)[..., None] * opacity
    out *= (1 - a)
    cov = cv2.warpAffine(mask, m, (W, H), flags=flags, borderValue=0)[..., None] * opacity
    img = cv2.warpAffine(frame, m, (W, H), flags=cv2.INTER_CUBIC if m[0, 0] > 0.999 else flags, borderMode=cv2.BORDER_REPLICATE)
    out[:] = out * (1 - cov) + img * cov
    rg = cv2.warpAffine(ring, m, (W, H), flags=flags, borderValue=0)[..., None] * opacity * theme.RING["alpha"]
    out[:] = out * (1 - rg) + rg
    return out


# ── Text and cards ───────────────────────────────────────────────────────────────────────────

@functools.lru_cache(maxsize=None)
def _font(weight, size):
    return ImageFont.truetype(theme.font(weight), size)


def text_width(s, weight, size, tracking=0.0):
    f = _font(weight, size)
    return f.getlength(s) + tracking * size * max(len(s) - 1, 0)


def draw_text(d, xy, s, weight, size, fill, tracking=0.0):
    """Draws `s` with optional tracking (em), like Rune's TextStyle::tracking."""
    f = _font(weight, size)
    if not tracking:
        d.text(xy, s, font=f, fill=fill)
        return
    x, y = xy
    for ch in s:
        d.text((x, y), ch, font=f, fill=fill)
        x += f.getlength(ch) + tracking * size


@functools.lru_cache(maxsize=None)
def caption_card(title, sub):
    """A caption on the menu surface: #242424, 6 pt corners scaled to video size, the ring and
    the floating elevation. Returns an RGBA float32 sprite (with its shadow) and its anchor pad."""
    tsize, ssize = 36, 30
    gap = 22
    pad_x, h = 40, 92
    tw = text_width(title, 600, tsize, -0.01)
    sw = text_width(sub, 400, ssize, -0.005) if sub else 0
    w = int(math.ceil(pad_x * 2 + tw + (gap + sw if sub else 0)))
    r = int(theme.SURFACE_R * 2 * 2.5)  # 6 pt at 2x, x2.5 for a card this size: 30 px
    ss = 3
    card = Image.new("RGBA", (w * ss, h * ss), (0, 0, 0, 0))
    d = ImageDraw.Draw(card)
    d.rounded_rectangle((0, 0, w * ss - 1, h * ss - 1), radius=r * ss, fill=theme.SURFACE + (255,))
    card = card.resize((w, h), Image.Resampling.LANCZOS)
    d = ImageDraw.Draw(card)
    base = h / 2
    f1, f2 = _font(600, tsize), _font(400, ssize)
    a1, d1 = f1.getmetrics()
    draw_text(d, (pad_x, base - (a1 + d1) / 2 + 1), title, 600, tsize, theme.SURFACE_TEXT + (255,), -0.01)
    if sub:
        a2, d2 = f2.getmetrics()
        draw_text(d, (pad_x + tw + gap, base - (a2 + d2) / 2 + 1), sub, 400, ssize, theme.TEXT_SECONDARY + (255,), -0.005)
    arr = np.asarray(card, dtype=np.float32) / 255.0
    mask = arr[..., 3].copy()
    pad = 60
    drops = [dict(y=e["y"] * 2, blur=e["blur"] * 2, alpha=e["alpha"]) for e in theme.ELEVATION]
    sh = shadow(mask, pad, drops)
    inner = cv2.erode((mask > 0.5).astype(np.uint8), np.ones((3, 3), np.uint8), iterations=1)
    ring = np.clip(mask - cv2.GaussianBlur(inner.astype(np.float32), (0, 0), 0.6), 0, 1) * theme.RING["alpha"]
    # Compose: shadow, card, ring, into one premultiplied RGBA sprite.
    H2, W2 = h + 2 * pad, w + 2 * pad
    rgb_ = np.zeros((H2, W2, 3), np.float32)
    alpha = sh.copy()
    ca = arr[..., 3:4]
    region = (slice(pad, pad + h), slice(pad, pad + w))
    rgb_[region] = rgb_[region] * (1 - ca) + arr[..., :3] * ca
    alpha[region] = alpha[region] * (1 - mask) + mask
    rg = ring[..., None]
    rgb_[region] = rgb_[region] * (1 - rg) + rg
    alpha[region] = np.maximum(alpha[region], ring)
    return np.dstack([rgb_, alpha]), (W2, H2)


def blit(out, sprite, cx, cy, opacity=1.0, dy=0.0):
    """Premultiplied RGBA sprite centred at (cx, cy + dy) with subpixel placement."""
    h, w = sprite.shape[:2]
    m = np.array([[1, 0, cx - w / 2], [0, 1, cy - h / 2 + dy]], np.float32)
    x0, y0 = int(math.floor(cx - w / 2)) - 1, int(math.floor(cy - h / 2 + dy)) - 1
    x1, y1 = x0 + w + 3, y0 + h + 3
    x0c, y0c, x1c, y1c = max(x0, 0), max(y0, 0), min(x1, W), min(y1, H)
    if x1c <= x0c or y1c <= y0c:
        return out
    m[0, 2] -= x0c
    m[1, 2] -= y0c
    warped = cv2.warpAffine(sprite, m, (x1c - x0c, y1c - y0c), flags=cv2.INTER_LINEAR, borderValue=0)
    a = warped[..., 3:4] * opacity
    region = out[y0c:y1c, x0c:x1c]
    region[:] = region * (1 - a) + warped[..., :3] * opacity
    return out
