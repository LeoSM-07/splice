#!/usr/bin/env python3
"""Render Splice's Open Graph / social-share artwork from the HTML templates in this folder.

    web/og/render.py              # every output
    web/og/render.py og-b avatar  # just the named targets
    web/og/render.py --list       # show target names

Requires python3, a local Chrome/Chromium and ffmpeg (set CHROME / FFMPEG to override the paths;
common macOS, Linux and Homebrew locations are tried). No Python packages. Chrome renders every
page at a raised device scale (2x for the cards and icons, 8x for the favicons) and ffmpeg
downsamples it to the final pixel size with a Lanczos filter, so type, the SVG mark and gradients
are all supersampled rather than rasterised at 1x. The templates pull their colours from
base.css, Inter from fonts/ (SIL OFL) and the mark straight from macos/AppIcon.svg, so the logo is
never redrawn. Outputs are written beside this script and copied into dist/ by web-build.sh.
"""
import base64
import os
import re
import shutil
import struct
import subprocess
import sys
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent.parent
ICON = ROOT / "macos" / "AppIcon.svg"

# name -> (template, output, width, height). Variant B (brand over the cropped app window) is the
# default og:image; variant A (minimal lockup) is kept alongside it as og-image-a.png.
TARGETS = {
    "og-b": ("og-b.html", "og-image.png", 1200, 630),
    "og-a": ("og-a.html", "og-image-a.png", 1200, 630),
    "avatar": ("avatar.html", "avatar.png", 1024, 1024),
    "touch": ("apple-touch-icon.html", "apple-touch-icon.png", 180, 180),
}

# Chrome's device scale factor for each render; ffmpeg downscales to the target size afterwards.
SUPERSAMPLE = 2
FAVICON_SUPERSAMPLE = 8

CHROME_CANDIDATES = [
    "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
    "/Applications/Chromium.app/Contents/MacOS/Chromium",
    "/Applications/Brave Browser.app/Contents/MacOS/Brave Browser",
    "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
    shutil.which("google-chrome") or "",
    shutil.which("google-chrome-stable") or "",
    shutil.which("chromium") or "",
    shutil.which("chromium-browser") or "",
    "/opt/homebrew/bin/chromium",
    "/usr/bin/chromium",
]

FFMPEG_CANDIDATES = [
    shutil.which("ffmpeg") or "",
    "/opt/homebrew/bin/ffmpeg",
    "/usr/local/bin/ffmpeg",
    "/usr/bin/ffmpeg",
]


def find_chrome() -> str:
    override = os.environ.get("CHROME")
    for path in ([override] if override else []) + CHROME_CANDIDATES:
        if path and Path(path).is_file() and os.access(path, os.X_OK):
            return path
    sys.exit("render.py: no Chrome/Chromium found; set CHROME=/path/to/chrome")


def find_ffmpeg() -> str:
    override = os.environ.get("FFMPEG")
    for path in ([override] if override else []) + FFMPEG_CANDIDATES:
        if path and Path(path).is_file() and os.access(path, os.X_OK):
            return path
    sys.exit("render.py: ffmpeg not found (needed for the Lanczos downscale); set FFMPEG=/path/to/ffmpeg")


def icon_parts() -> tuple[str, str, str]:
    """(inner markup, the original <svg> open tag) of the app icon master."""
    src = ICON.read_text(encoding="utf-8")
    src = re.sub(r"<!--.*?-->", "", src, flags=re.S)
    m = re.search(r"<svg\b[^>]*>", src)
    if not m or "</svg>" not in src:
        sys.exit(f"render.py: could not parse {ICON}")
    inner = src[m.end():src.rindex("</svg>")].strip()
    return inner, m.group(0)


def font_data_uri(name: str) -> str:
    data = (HERE / "fonts" / name).read_bytes()
    return "data:font/ttf;base64," + base64.b64encode(data).decode("ascii")


def base_css() -> str:
    css = (HERE / "base.css").read_text(encoding="utf-8")
    for weight, name in ((400, "Inter-Regular.ttf"), (500, "Inter-Medium.ttf"), (600, "Inter-SemiBold.ttf")):
        css = css.replace("{{FONT_%d}}" % weight, font_data_uri(name))
    return css


def screenshot(chrome: str, profile: Path, url: str, out: Path, width: int, height: int, scale: int, transparent: bool = False) -> None:
    """Raw supersampled capture: width*scale x height*scale pixels for a width x height viewport."""
    if out.exists():
        out.unlink()
    cmd = [
        chrome,
        "--headless=new",
        "--disable-gpu",
        "--hide-scrollbars",
        f"--force-device-scale-factor={scale}",
        "--no-first-run",
        "--no-default-browser-check",
        "--disable-extensions",
        "--disable-background-networking",
        "--disable-sync",
        "--mute-audio",
        "--run-all-compositor-stages-before-draw",
        "--virtual-time-budget=1500",
        f"--user-data-dir={profile}",
        f"--window-size={width},{height}",
    ]
    if transparent:
        cmd.append("--default-background-color=00000000")
    cmd += [f"--screenshot={out}", url]
    proc = subprocess.run(cmd, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
    if not out.is_file() or out.stat().st_size == 0:
        tail = "\n".join(proc.stderr.strip().splitlines()[-6:])
        sys.exit(f"render.py: Chrome produced no screenshot for {url}\n{tail}")
    with out.open("rb") as fh:
        head = fh.read(24)
    if head[:8] != b"\x89PNG\r\n\x1a\n":
        sys.exit(f"render.py: Chrome output for {url} is not a PNG")
    raw_w, raw_h = struct.unpack(">II", head[16:24])
    if (raw_w, raw_h) != (width * scale, height * scale):
        sys.exit(f"render.py: Chrome drew {raw_w}x{raw_h} for {url}, expected {width * scale}x{height * scale}")


def downscale(ffmpeg: str, src: Path, dst: Path, width: int, height: int, transparent: bool = False) -> None:
    """Lanczos-resample a supersampled capture to its final size (RGB, or RGBA for icons)."""
    pixel_format = "rgba" if transparent else "rgb24"
    vf = f"scale={width}:{height}:flags=lanczos+accurate_rnd,format={pixel_format}"
    if dst.exists():
        dst.unlink()
    cmd = [ffmpeg, "-y", "-loglevel", "error", "-i", str(src), "-vf", vf, "-frames:v", "1", "-update", "1", str(dst)]
    proc = subprocess.run(cmd, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
    if proc.returncode != 0 or not dst.is_file() or dst.stat().st_size == 0:
        sys.exit(f"render.py: ffmpeg could not downscale {src}\n{proc.stderr.strip()}")


def render_png(chrome: str, ffmpeg: str, profile: Path, tmp: Path, url: str, out: Path, width: int, height: int, scale: int, transparent: bool = False) -> None:
    raw = tmp / (out.name + ".raw.png")
    screenshot(chrome, profile, url, raw, width, height, scale, transparent)
    downscale(ffmpeg, raw, out, width, height, transparent)


def write_ico(path: Path, pngs: list[tuple[int, bytes]]) -> None:
    """Pack PNG blobs into a Windows .ico (PNG-compressed entries, supported everywhere)."""
    header = struct.pack("<HHH", 0, 1, len(pngs))
    entries, data, offset = b"", b"", 6 + 16 * len(pngs)
    for size, blob in pngs:
        entries += struct.pack("<BBBBHHII", size & 0xFF, size & 0xFF, 0, 0, 1, 32, len(blob), offset)
        data += blob
        offset += len(blob)
    path.write_bytes(header + entries + data)


def render_favicons(chrome: str, ffmpeg: str, profile: Path, tmp: Path) -> None:
    icon_inner, _ = icon_parts()
    # The favicon crops the master to the slab's 824 px box so the mark fills a 16 px tab cleanly.
    (HERE / "favicon.svg").write_text(
        '<svg xmlns="http://www.w3.org/2000/svg" width="64" height="64" viewBox="100 100 824 824">\n'
        + icon_inner + "\n</svg>\n",
        encoding="utf-8",
    )
    blobs = []
    for size in (16, 32, 48):
        svg = tmp / f"favicon-{size}.svg"
        svg.write_text(
            f'<svg xmlns="http://www.w3.org/2000/svg" width="{size}" height="{size}" viewBox="100 100 824 824">\n'
            + icon_inner + "\n</svg>\n",
            encoding="utf-8",
        )
        png = tmp / f"favicon-{size}-out.png"
        render_png(chrome, ffmpeg, profile, tmp, svg.as_uri(), png, size, size, FAVICON_SUPERSAMPLE, transparent=True)
        blobs.append((size, png.read_bytes()))
    write_ico(HERE / "favicon.ico", blobs)
    (HERE / "favicon-16x16.png").write_bytes(blobs[0][1])
    (HERE / "favicon-32x32.png").write_bytes(blobs[1][1])


def main() -> None:
    args = sys.argv[1:]
    if "--list" in args:
        print("\n".join(TARGETS))
        return
    wanted = [a for a in args if not a.startswith("-")]
    unknown = [a for a in wanted if a not in TARGETS and a not in ("favicons", "all")]
    if unknown:
        sys.exit("render.py: unknown target(s): " + ", ".join(unknown))
    if not wanted:
        wanted = ["all"]
    chrome = find_chrome()
    ffmpeg = find_ffmpeg()
    icon_inner, _ = icon_parts()
    css = base_css()

    with tempfile.TemporaryDirectory(prefix="splice-og-") as td:
        tmp = Path(td)
        profile = tmp / "chrome-profile"
        names = list(TARGETS) if "all" in wanted else wanted
        for name in names:
            template, output, width, height = TARGETS[name]
            html = (HERE / template).read_text(encoding="utf-8")
            html = html.replace("{{BASE_CSS}}", css).replace("{{LOGO}}", icon_inner)
            page = tmp / template
            page.write_text(html, encoding="utf-8")
            render_png(chrome, ffmpeg, profile, tmp, page.as_uri(), HERE / output, width, height, SUPERSAMPLE)
            print(f"wrote web/og/{output} ({width}x{height}, rendered at {SUPERSAMPLE}x then Lanczos-downscaled)")
        if "all" in wanted or "favicons" in wanted:
            render_favicons(chrome, ffmpeg, profile, tmp)
            print(f"wrote web/og/favicon.svg, favicon.ico, favicon-16x16.png, favicon-32x32.png (rendered at {FAVICON_SUPERSAMPLE}x, Lanczos-downscaled)")


if __name__ == "__main__":
    main()
