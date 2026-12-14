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


def rrect_coverage(w, h, r, pad=0, expand=0.0, dy=0.0, ss=4):
    """Coverage (float32 0..1) of the rounded rectangle (0, 0, w, h) with corner radius `r`,
    grown by `expand` px on every side (radius r + expand, as a spread shadow grows) and moved
    down `dy`, on a canvas padded by `pad`. Every shape a card draws (fill, ring, highlight) comes
    from this one path: a signed distance sampled ss x ss per pixel and box-filtered."""
    cw, ch = w + 2 * pad, h + 2 * pad
    hx, hy, rr = w / 2 + expand, h / 2 + expand, r + expand
    cx, cy = pad + w / 2, pad + h / 2 + dy
    off = (np.arange(ss, dtype=np.float32) + 0.5) / ss
    xs = (np.arange(cw, dtype=np.float32)[:, None] + off[None, :]).reshape(-1)
    qx = np.abs(xs - cx) - hx + rr
    out = np.empty((ch, cw), np.float32)
    step = 64
    for y0 in range(0, ch, step):
        y1 = min(ch, y0 + step)
        ys = (np.arange(y0, y1, dtype=np.float32)[:, None] + off[None, :]).reshape(-1)
        qy = np.abs(ys - cy) - hy + rr
        ox, oy = np.maximum(qx[None, :], 0), np.maximum(qy[:, None], 0)
        d = np.sqrt(ox * ox + oy * oy) + np.minimum(np.maximum(qx[None, :], qy[:, None]), 0) - rr
        cov = np.clip(0.5 - d * ss, 0, 1)
        out[y0:y1] = cov.reshape(y1 - y0, ss, cw, ss).mean(axis=(1, 3))
    return out


def blurred(cov, sigma):
    return cv2.GaussianBlur(cov, (0, 0), sigma) if sigma > 0 else cov


def elevation(w, h, r, pad, unit, drops, ring=True, highlight=True):
    """The popover surface's elevation around a w x h card (px), `unit` px per point:
    (shadow alpha, ring alpha, highlight alpha, fill coverage), each padded by `pad`.

    popover.rs `menu_elevation(dark)`: two soft black drops, a half-point white ring (a spread
    shadow, so it follows the card's own path grown by half a point) and a half-point white top
    highlight (the shape lifted half a point, showing only above the top edge and thinning out
    around the corners)."""
    fill = rrect_coverage(w, h, r, pad)
    sh = np.zeros_like(fill)
    for d in drops:
        c = blurred(rrect_coverage(w, h, r, pad, dy=d["y"] * unit), d["blur"] / 2 * unit)
        sh = 1 - (1 - sh) * (1 - c * d["alpha"])
    ring_a = np.zeros_like(fill)
    if ring:
        grown = rrect_coverage(w, h, r, pad, expand=theme.RING["spread"] * unit)
        ring_a = np.clip(grown - fill, 0, 1) * theme.RING["alpha"]
    hi = np.zeros_like(fill)
    if highlight:
        lifted = rrect_coverage(w, h, r, pad, dy=theme.TOP_HIGHLIGHT["y"] * unit)
        hi = np.clip(lifted - np.maximum(fill, grown if ring else fill), 0, 1) * theme.TOP_HIGHLIGHT["alpha"]
    return sh, ring_a, hi, fill


@functools.lru_cache(maxsize=None)
def window_layers(fw, fh, radius_px):
    """For an app frame fw x fh px (2 px a point): its corner coverage, ring + highlight (white
    alpha) and shadow (black alpha), padded by PAD px. Drawn once at the frame's resolution;
    shots warp them with the frame."""
    pad = 200
    # The floating elevation's drops, scaled up x3 for a window, plus a wide ambient one so the
    # window lifts off the near-black background.
    drops = [dict(y=e["y"] * 3, blur=e["blur"] * 3, alpha=e["alpha"]) for e in theme.ELEVATION]
    drops.append(dict(y=12, blur=60, alpha=0.5))
    sh, ring, hi, fill = elevation(fw, fh, radius_px, pad, 2.0, drops)
    return fill, ring + hi, sh, pad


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


def _sdf_cov(xs, ys, x0, y0, x1, y1, r, ss=4):
    """Supersampled coverage of the rounded rect (x0, y0)-(x1, y1), radius r, over the pixels
    whose left/top edges are xs/ys (output pixel units)."""
    off = (np.arange(ss, dtype=np.float32) + 0.5) / ss
    sx = (xs[:, None] + off[None, :]).reshape(-1)
    sy = (ys[:, None] + off[None, :]).reshape(-1)
    cx, cy, hx, hy = (x0 + x1) / 2, (y0 + y1) / 2, (x1 - x0) / 2, (y1 - y0) / 2
    qx = np.abs(sx - cx) - hx + r
    qy = np.abs(sy - cy) - hy + r
    ox, oy = np.maximum(qx[None, :], 0), np.maximum(qy[:, None], 0)
    d = np.sqrt(ox * ox + oy * oy) + np.minimum(np.maximum(qx[None, :], qy[:, None]), 0) - r
    cov = np.clip(0.5 - d * ss, 0, 1)
    return cov.reshape(len(ys), ss, len(xs), ss).mean(axis=(1, 3))


def rrect_out(x0, y0, x1, y1, r, roi):
    """Coverage (float32) of an axis-aligned rounded rect over the output pixels in roi =
    (X0, Y0, X1, Y1), drawn where it lands every frame rather than resampled: the straight
    edges are exact box-filter coverage (separable), the corners 4x supersampled from the same
    signed distance. A hairline drawn as the difference of two of these keeps the same weight
    at any fractional scale or position."""
    X0, Y0, X1, Y1 = roi
    xs = np.arange(X0, X1, dtype=np.float32)
    ys = np.arange(Y0, Y1, dtype=np.float32)
    cx = np.clip(np.minimum(xs + 1 - x0, x1 - xs), 0, 1)
    cy = np.clip(np.minimum(ys + 1 - y0, y1 - ys), 0, 1)
    cov = cy[:, None] * cx[None, :]
    k = int(math.ceil(r)) + 2
    for (ax, ay) in ((x0, y0), (x1 - k, y0), (x0, y1 - k), (x1 - k, y1 - k)):
        px0, py0 = int(math.floor(ax)) - 1, int(math.floor(ay)) - 1
        px1, py1 = px0 + k + 3, py0 + k + 3
        qx0, qy0, qx1, qy1 = max(px0, X0), max(py0, Y0), min(px1, X1), min(py1, Y1)
        if qx1 <= qx0 or qy1 <= qy0:
            continue
        cov[qy0 - Y0:qy1 - Y0, qx0 - X0:qx1 - X0] = _sdf_cov(
            np.arange(qx0, qx1, dtype=np.float32), np.arange(qy0, qy1, dtype=np.float32), x0, y0, x1, y1, r)
    return cov


def composite_window(out, frame, m, opacity=1.0, radius_pt=theme.WINDOW_R):
    """Draws `frame` (float32 RGB, app pixels at 2x) as a window card onto `out`, where `m` is
    the axis-aligned frame-to-output matrix (scale m[0,0], offset m[:,2], corner-aligned).

    The soft shadow is pre-rendered and warped (it has no edge to shimmer). The window's
    corners, its half-point ring and its top highlight are computed where they land, at output
    resolution, every frame. The picture is area-averaged to the nearest whole size, then
    placed at its fractional size and position with Lanczos, so text keeps one sharpness
    while the camera moves."""
    fh, fw = frame.shape[:2]
    s = float(m[0, 0])
    x0, y0 = float(m[0, 2]), float(m[1, 2])
    w, h = fw * s, fh * s
    x1, y1 = x0 + w, y0 + h
    unit = 2.0 * s                      # output px per app point
    r = radius_pt * unit
    # Shadow (pre-rendered at the frame's resolution, warped with it).
    fill0, _, sh, pad = window_layers(fw, fh, int(radius_pt * 2))
    mp = np.array([[s, 0, x0 - pad * s], [0, s, y0 - pad * s]], np.float32)
    a = cv2.warpAffine(sh, mp, (W, H), flags=cv2.INTER_LINEAR, borderValue=0)[..., None] * opacity
    out *= (1 - a)
    # Where the window and its ring land.
    ring_px = theme.RING["spread"] * unit
    lift = -theme.TOP_HIGHLIGHT["y"] * unit
    X0, Y0 = max(0, int(math.floor(x0 - ring_px - lift)) - 2), max(0, int(math.floor(y0 - ring_px - lift)) - 2)
    X1, Y1 = min(W, int(math.ceil(x1 + ring_px)) + 2), min(H, int(math.ceil(y1 + ring_px)) + 2)
    if X1 <= X0 or Y1 <= Y0:
        return out
    roi = (X0, Y0, X1, Y1)
    cov = rrect_out(x0, y0, x1, y1, r, roi)
    grown = rrect_out(x0 - ring_px, y0 - ring_px, x1 + ring_px, y1 + ring_px, r + ring_px, roi)
    lifted = rrect_out(x0, y0 - lift, x1, y1 - lift, r, roi)
    # The ring and the highlight cover their own slivers of a pixel, beside the window's: their
    # light is added for exactly that area (over what was there before the window), so a pixel
    # the edge crosses gets the same total however the edge falls in it.
    white = np.clip(grown - cov, 0, 1) * theme.RING["alpha"] + np.clip(lifted - grown, 0, 1) * theme.TOP_HIGHLIGHT["alpha"]
    region = out[Y0:Y1, X0:X1]
    under = region.copy()
    # The picture: area-averaged to a whole size, then Lanczos to the exact fraction.
    iw, ih = max(1, int(math.ceil(w))), max(1, int(math.ceil(h)))
    small = cv2.resize(frame, (iw, ih), interpolation=cv2.INTER_AREA) if (iw, ih) != (fw, fh) else frame
    sx, sy = w / iw, h / ih
    # Corner-aligned: output pixel centre (i + 0.5) = scale * (source centre (j + 0.5)) + offset.
    m2 = np.array([[sx, 0, x0 - X0 + 0.5 * sx - 0.5], [0, sy, y0 - Y0 + 0.5 * sy - 0.5]], np.float32)
    img = cv2.warpAffine(small, m2, (X1 - X0, Y1 - Y0), flags=cv2.INTER_LANCZOS4, borderMode=cv2.BORDER_REPLICATE)
    ca = (cov * opacity)[..., None]
    region[:] = region * (1 - ca) + np.clip(img, 0, 1) * ca + (white * opacity)[..., None] * (1 - under)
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
def caption_card(title, sub, unit=2.5):
    """A caption on the menu surface (#242424, popover.rs): its corners, ring, top highlight and
    floating elevation at `unit` px a point. Returns a premultiplied RGBA float32 sprite."""
    tsize, ssize = 36, 30
    gap = 22
    pad_x, h = 40, 92
    tw = text_width(title, 600, tsize, -0.01)
    sw = text_width(sub, 400, ssize, -0.005) if sub else 0
    w = int(math.ceil(pad_x * 2 + tw + (gap + sw if sub else 0)))
    r = theme.PANEL_R * unit
    pad = 60
    drops = [dict(y=e["y"], blur=e["blur"], alpha=e["alpha"]) for e in theme.ELEVATION]
    sh, ring, hi, fill = elevation(w, h, r, pad, unit, drops)
    # Text, drawn on the card's own pixels.
    txt = Image.new("RGBA", (w + 2 * pad, h + 2 * pad), (0, 0, 0, 0))
    d = ImageDraw.Draw(txt)
    base = pad + h / 2
    f1, f2 = _font(600, tsize), _font(400, ssize)
    a1, d1 = f1.getmetrics()
    draw_text(d, (pad + pad_x, base - (a1 + d1) / 2 + 1), title, 600, tsize, theme.SURFACE_TEXT + (255,), -0.01)
    if sub:
        a2, d2 = f2.getmetrics()
        draw_text(d, (pad + pad_x + tw + gap, base - (a2 + d2) / 2 + 1), sub, 400, ssize, theme.TEXT_SECONDARY + (255,), -0.005)
    t = np.asarray(txt, dtype=np.float32) / 255.0
    # Premultiplied layers, bottom to top: drops (black), ring + highlight (white), fill, text.
    white = ring + hi
    alpha = sh
    rgb_ = np.zeros(fill.shape + (3,), np.float32)
    rgb_ = rgb_ * (1 - white[..., None]) + white[..., None]
    alpha = alpha * (1 - white) + white
    rgb_ = rgb_ * (1 - fill[..., None]) + rgb(theme.SURFACE)[None, None, :] * fill[..., None]
    alpha = alpha * (1 - fill) + fill
    ta = t[..., 3:4]
    rgb_ = rgb_ * (1 - ta) + t[..., :3] * ta
    alpha = alpha * (1 - ta[..., 0]) + ta[..., 0]
    return np.dstack([rgb_, alpha]), (w + 2 * pad, h + 2 * pad)


def blit(out, sprite, cx, cy, opacity=1.0, dy=0.0, scale=1.0):
    """Premultiplied RGBA sprite centred at (cx, cy + dy), scaled, with subpixel placement."""
    h, w = sprite.shape[:2]
    sw, sh_ = w * scale, h * scale
    m = np.array([[scale, 0, cx - sw / 2], [0, scale, cy - sh_ / 2 + dy]], np.float32)
    x0, y0 = int(math.floor(cx - sw / 2)) - 1, int(math.floor(cy - sh_ / 2 + dy)) - 1
    x1, y1 = x0 + int(sw) + 4, y0 + int(sh_) + 4
    x0c, y0c, x1c, y1c = max(x0, 0), max(y0, 0), min(x1, W), min(y1, H)
    if x1c <= x0c or y1c <= y0c:
        return out
    m[0, 2] -= x0c
    m[1, 2] -= y0c
    warped = cv2.warpAffine(sprite, m, (x1c - x0c, y1c - y0c), flags=cv2.INTER_LINEAR if scale >= 0.999 else cv2.INTER_AREA, borderValue=0)
    a = warped[..., 3:4] * opacity
    region = out[y0c:y1c, x0c:x1c]
    region[:] = region * (1 - a) + warped[..., :3] * opacity
    return out


# ── Cards for the intro and the end ──────────────────────────────────────────────────────────

@functools.lru_cache(maxsize=None)
def text_sprite(s, weight, size, color, tracking=0.0):
    """One line of Inter as a premultiplied RGBA sprite, drawn 2x and area-averaged."""
    ss = 2
    f = _font(weight, size * ss)
    tw = int(math.ceil(text_width(s, weight, size * ss, tracking))) + 8 * ss
    a, d = f.getmetrics()
    img = Image.new("RGBA", (tw, a + d + 8 * ss), (0, 0, 0, 0))
    draw_text(ImageDraw.Draw(img), (4 * ss, 4 * ss), s, weight, size * ss, tuple(color) + (255,), tracking)
    img = img.resize((img.width // ss, img.height // ss), Image.Resampling.LANCZOS)
    arr = np.asarray(img, dtype=np.float32) / 255.0
    return np.dstack([arr[..., :3] * arr[..., 3:4], arr[..., 3]])


@functools.lru_cache(maxsize=None)
def icon_sprite(path, size):
    """The app icon at `size` px (premultiplied RGBA, its own shadow included)."""
    img = Image.open(path).convert("RGBA").resize((size, size), Image.Resampling.LANCZOS)
    arr = np.asarray(img, dtype=np.float32) / 255.0
    return np.dstack([arr[..., :3] * arr[..., 3:4], arr[..., 3]])


@functools.lru_cache(maxsize=None)
def surface_card(w, h, radius_pt, unit=2.5):
    """An empty card on the menu surface (#242424) with the popover's ring, top highlight and
    floating elevation, `unit` px a point; premultiplied RGBA, padded 60 px."""
    pad = 60
    r = radius_pt * unit
    sh, ring, hi, fill = elevation(w, h, r, pad, unit, [dict(e) for e in theme.ELEVATION])
    white = ring + hi
    rgb_ = np.zeros(fill.shape + (3,), np.float32)
    rgb_ = rgb_ * (1 - white[..., None]) + white[..., None]
    alpha = sh * (1 - white) + white
    rgb_ = rgb_ * (1 - fill[..., None]) + rgb(theme.SURFACE)[None, None, :] * fill[..., None]
    alpha = alpha * (1 - fill) + fill
    return np.dstack([rgb_, alpha])
